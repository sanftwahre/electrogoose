//! A local journal of committed mutations in the order they ran.

use super::{FileMutation, MediaMutationOutcome, MutationOutcome, OperationError, at};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions, TryLockError},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const HEADER: &[u8] = b"{\"version\":1}\n";

/// A committed change and its completion time in milliseconds since the Unix epoch.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct HistoryEntry {
    pub completed_at_ms: u128,
    pub operation: RecordedMutation,
}

/// Paths before and after an operation, including the OS-provided Trash destination.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordedMutation {
    Archive {
        sources: Vec<RecordedPath>,
        destination: RecordedPath,
        extract: bool,
    },
    Copy {
        source: RecordedPath,
        destination: RecordedPath,
    },
    Move {
        source: RecordedPath,
        destination: RecordedPath,
    },
    Rename {
        source: RecordedPath,
        destination: RecordedPath,
    },
    CreateDirectory {
        path: RecordedPath,
    },
    Trash {
        original: RecordedPath,
        trashed: Option<RecordedPath>,
    },
    Delete {
        path: RecordedPath,
    },
    CopyMedia {
        source: RecordedPath,
        destination: RecordedPath,
        sidecar: Option<RecordedPath>,
    },
    UndoMedia {
        media: RecordedPath,
        sidecar: Option<RecordedPath>,
    },
}

/// A native path that round-trips even when the filesystem name is not UTF-8.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "PathEncoding", into = "PathEncoding")]
pub struct RecordedPath(pub PathBuf);

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum PathEncoding {
    Text(PathBuf),
    Native(OsString),
}

impl From<PathEncoding> for RecordedPath {
    fn from(path: PathEncoding) -> Self {
        Self(match path {
            PathEncoding::Text(path) => path,
            PathEncoding::Native(path) => path.into(),
        })
    }
}

impl From<RecordedPath> for PathEncoding {
    fn from(RecordedPath(path): RecordedPath) -> Self {
        if path.to_str().is_some() {
            Self::Text(path)
        } else {
            Self::Native(path.into_os_string())
        }
    }
}

impl RecordedMutation {
    fn from_outcome(mutation: &FileMutation, outcome: &MutationOutcome) -> io::Result<Self> {
        fn absolute(path: &Path) -> io::Result<RecordedPath> {
            std::path::absolute(path).map(RecordedPath)
        }

        Ok(match mutation {
            FileMutation::Archive {
                sources,
                destination,
                options,
            } => Self::Archive {
                sources: sources
                    .iter()
                    .map(|path| absolute(path))
                    .collect::<io::Result<_>>()?,
                destination: absolute(destination)?,
                extract: options.extract,
            },
            FileMutation::Copy {
                source,
                destination,
            } => Self::Copy {
                source: absolute(source)?,
                destination: absolute(destination)?,
            },
            FileMutation::Move {
                source,
                destination,
            } => Self::Move {
                source: absolute(source)?,
                destination: absolute(destination)?,
            },
            FileMutation::Rename { source, name } => Self::Rename {
                source: absolute(source)?,
                destination: absolute(&source.with_file_name(name))?,
            },
            FileMutation::CreateDirectory { path } => Self::CreateDirectory {
                path: absolute(path)?,
            },
            FileMutation::Trash { path } => Self::Trash {
                original: absolute(path)?,
                trashed: outcome.path.as_deref().map(absolute).transpose()?,
            },
            FileMutation::Delete { path } => Self::Delete {
                path: absolute(path)?,
            },
            FileMutation::CopyMedia(request) => {
                let Some(MediaMutationOutcome::Copied(record)) = &outcome.media else {
                    return Err(io::Error::other("media copy did not commit"));
                };
                Self::CopyMedia {
                    source: absolute(&request.source)?,
                    destination: absolute(record.media_path())?,
                    sidecar: record.sidecar_path().map(absolute).transpose()?,
                }
            }
            FileMutation::UndoMedia(record) => Self::UndoMedia {
                media: absolute(record.media_path())?,
                sidecar: record.sidecar_path().map(absolute).transpose()?,
            },
            FileMutation::RecoverMedia { .. } => {
                return Err(io::Error::other("media recovery is not recorded"));
            }
        })
    }
}

/// The mutation journal shared by app instances using the same data directory.
#[derive(Clone)]
pub struct FileHistory {
    path: PathBuf,
}

impl FileHistory {
    /// Create the journal if needed and recover any interrupted final write.
    pub fn open(directory: &Path) -> Result<Self, OperationError> {
        let history = Self {
            path: directory.join("history.jsonl"),
        };
        at(
            history.initialize(),
            &history.path,
            "open operation history at",
        )?;
        Ok(history)
    }

    fn initialize(&self) -> io::Result<()> {
        if !self.path.try_exists()? {
            let directory = self.path.parent().unwrap_or(Path::new("."));
            let mut initial = tempfile::NamedTempFile::new_in(directory)?;
            initial.write_all(HEADER)?;
            initial.as_file().sync_all()?;
            match initial.persist_noclobber(&self.path) {
                Ok(_) => {}
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.error),
            }
        }
        let mut file = self.open_file(true)?;
        read_header(&mut file)?;
        match file.try_lock() {
            Ok(()) => recover_tail(&mut file),
            Err(TryLockError::WouldBlock) => Ok(()),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    fn open_file(&self, append: bool) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).append(append);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            use rustix::fs::OFlags;
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
        }
        let file = options.open(&self.path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular file",
            ));
        }
        Ok(file)
    }

    /// Read committed entries from oldest to newest.
    pub fn entries(&self) -> Result<Vec<HistoryEntry>, OperationError> {
        let read = || {
            let mut file = self.open_file(false)?;
            file.lock_shared()?;
            read_header(&mut file)?;
            BufReader::new(file)
                .lines()
                .map(|line| {
                    serde_json::from_str(&line?)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
                })
                .collect()
        };
        at(read(), &self.path, "read operation history from")
    }

    pub(super) fn writer(&self) -> Result<HistoryWriter<'_>, OperationError> {
        let file = at(
            self.lock_for_append(),
            &self.path,
            "open operation history at",
        )?;
        Ok(HistoryWriter {
            path: &self.path,
            file,
        })
    }

    fn lock_for_append(&self) -> io::Result<File> {
        let mut file = self.open_file(true)?;
        file.lock()?;
        read_header(&mut file)?;
        recover_tail(&mut file)?;
        Ok(file)
    }
}

/// Keep the lock through the mutation and its append so app instances agree on order.
pub(super) struct HistoryWriter<'a> {
    path: &'a Path,
    file: File,
}

impl HistoryWriter<'_> {
    pub(super) fn record(
        mut self,
        mutation: &FileMutation,
        outcome: &MutationOutcome,
    ) -> Result<(), OperationError> {
        let mut append = || {
            let entry = HistoryEntry {
                completed_at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis(),
                operation: RecordedMutation::from_outcome(mutation, outcome)?,
            };
            let mut line = serde_json::to_vec(&entry)?;
            line.push(b'\n');
            self.file.write_all(&line)?;
            self.file.sync_data()
        };
        at(append(), self.path, "save operation history to")
    }
}

fn read_header(file: &mut File) -> io::Result<()> {
    let mut header = [0; HEADER.len()];
    file.read_exact(&mut header)?;
    if header != HEADER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unrecognized history format",
        ));
    }
    Ok(())
}

fn recover_tail(file: &mut File) -> io::Result<()> {
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    if last == *b"\n" {
        return Ok(());
    }

    // Only an interrupted, unterminated record can be incomplete. Preserve earlier records.
    let mut offset = HEADER.len() as u64;
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(&mut *file);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        if line.ends_with(b"\n") {
            offset += line.len() as u64;
            line.clear();
            continue;
        }
        match serde_json::from_slice::<HistoryEntry>(&line) {
            Ok(_) => file.write_all(b"\n")?,
            Err(error) if error.is_eof() => file.set_len(offset)?,
            Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
        }
        return file.sync_data();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_append_keeps_previous_records_and_accepts_new_ones() {
        let directory = tempfile::tempdir().unwrap();
        let history = FileHistory::open(directory.path()).unwrap();
        let path = directory.path().join("new folder");
        let mutation = FileMutation::CreateDirectory { path: path.clone() };
        let outcome = MutationOutcome {
            path: Some(path),
            cleanup_warning: None,
            history_warning: None,
            media: None,
        };
        history
            .writer()
            .unwrap()
            .record(&mutation, &outcome)
            .unwrap();
        let before = std::fs::read(&history.path).unwrap();

        history
            .open_file(true)
            .unwrap()
            .write_all(b"{\"completed_at_ms\":")
            .unwrap();
        let reopened = FileHistory::open(directory.path()).unwrap();
        assert_eq!(std::fs::read(&reopened.path).unwrap(), before);
        reopened
            .writer()
            .unwrap()
            .record(&mutation, &outcome)
            .unwrap();
        assert_eq!(reopened.entries().unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn trash_paths_round_trip_as_native_paths() {
        use std::os::unix::ffi::OsStringExt;

        let original = PathBuf::from(OsString::from_vec(b"/folder/non-utf8-\xff".to_vec()));
        let trashed = PathBuf::from("/.Trash/relocated");
        let mutation = FileMutation::Trash {
            path: original.clone(),
        };
        let outcome = MutationOutcome {
            path: Some(trashed.clone()),
            cleanup_warning: None,
            history_warning: None,
            media: None,
        };
        let recorded = RecordedMutation::from_outcome(&mutation, &outcome).unwrap();
        let encoded = serde_json::to_vec(&recorded).unwrap();
        assert_eq!(
            serde_json::from_slice::<RecordedMutation>(&encoded).unwrap(),
            RecordedMutation::Trash {
                original: RecordedPath(original),
                trashed: Some(RecordedPath(trashed)),
            }
        );
    }
}
