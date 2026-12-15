//! Media eligibility, filesystem identity, and Compy's merge selection contract.

use serde::Serialize;
use std::{fs::Metadata, path::Path, time::SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
}

impl MediaKind {
    /// Recognize a media extension independently of the installed decoders.
    pub fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "avif" | "bmp" | "gif" | "heic" | "heif" | "ico" | "jfif" | "jpeg" | "jpg" | "png"
            | "tif" | "tiff" | "webp" => Some(Self::Photo),
            "3gp" | "3g2" | "asf" | "avi" | "flv" | "m2ts" | "m4v" | "mkv" | "mov" | "mp4"
            | "mpeg" | "mpg" | "mts" | "ogv" | "ts" | "vob" | "webm" | "wmv" => Some(Self::Video),
            _ => None,
        }
    }
}

/// A filesystem node, independent of its spelling and of changes to its contents.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}

impl DirectoryIdentity {
    pub fn from_metadata(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                device: metadata.dev(),
                inode: metadata.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                created: metadata.created().ok(),
            }
        }
    }
}

/// A version of a regular file, captured during a directory scan without following links.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    node: DirectoryIdentity,
    length: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl FileIdentity {
    pub fn modified_seconds(&self) -> Option<u64> {
        self.modified?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
    }
    pub fn size_bytes(&self) -> u64 {
        self.length
    }

    pub fn from_metadata(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            node: DirectoryIdentity::from_metadata(metadata),
            length: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

/// Compy merge settings captured for a copy. All range values are in seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum MergeSelection {
    #[default]
    Default,
    Whole,
    Range {
        start: f64,
        end: f64,
        duration: f64,
    },
}

#[derive(Serialize)]
struct Sidecar {
    version: u8,
    #[serde(flatten)]
    selection: SidecarSelection,
}

#[derive(Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum SidecarSelection {
    Whole,
    Range { start: f64, end: f64 },
}

impl MergeSelection {
    pub fn validate(self) -> Result<(), String> {
        if let Self::Range {
            start,
            end,
            duration,
        } = self
        {
            if !duration.is_finite() || duration <= 0.0 {
                return Err("Start–end needs a known video duration.".into());
            }
            if !start.is_finite()
                || !end.is_finite()
                || start < 0.0
                || start >= end
                || end > duration
            {
                return Err("Enter finite times with 0 ≤ start < end ≤ duration.".into());
            }
        }
        Ok(())
    }

    pub fn sidecar(self) -> Result<Option<Vec<u8>>, String> {
        self.validate()?;
        let selection = match self {
            Self::Default => return Ok(None),
            Self::Whole => SidecarSelection::Whole,
            Self::Range { start, end, .. } => SidecarSelection::Range { start, end },
        };
        serde_json::to_vec(&Sidecar {
            version: 1,
            selection,
        })
        .map(Some)
        .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn classifies_compy_defaults_and_ignores_audio_and_settings() {
        for extension in ["JPG", "jpeg", "png", "webp", "gif", "heic"] {
            assert_eq!(
                MediaKind::from_path(Path::new(&format!("a.{extension}"))),
                Some(MediaKind::Photo)
            );
        }
        for extension in ["MP4", "mov", "mkv", "webm"] {
            assert_eq!(
                MediaKind::from_path(Path::new(&format!("a.{extension}"))),
                Some(MediaKind::Video)
            );
        }
        for name in ["a.json", "a.m4a", "a.mp3", "folder"] {
            assert_eq!(MediaKind::from_path(Path::new(name)), None);
        }
    }

    #[test]
    fn emits_compy_v1_sidecars_only_for_overrides() {
        let read = |selection: MergeSelection| {
            serde_json::from_slice::<Value>(&selection.sidecar().unwrap().unwrap()).unwrap()
        };
        assert_eq!(MergeSelection::Default.sidecar().unwrap(), None);
        assert_eq!(
            read(MergeSelection::Whole),
            json!({"version": 1, "mode": "whole"})
        );
        assert_eq!(
            read(MergeSelection::Range {
                start: 2.5,
                end: 12.0,
                duration: 12.0
            }),
            json!({"version": 1, "mode": "range", "start": 2.5, "end": 12.0})
        );
        for (start, end, duration) in [
            (0.0, 1.0, f64::NAN),
            (-0.1, 1.0, 4.0),
            (1.0, 1.0, 4.0),
            (2.0, 1.0, 4.0),
            (0.0, 4.1, 4.0),
            (f64::NAN, 4.0, 4.0),
            (0.0, f64::INFINITY, 4.0),
        ] {
            assert!(
                MergeSelection::Range {
                    start,
                    end,
                    duration
                }
                .sidecar()
                .is_err()
            );
        }
    }
}
