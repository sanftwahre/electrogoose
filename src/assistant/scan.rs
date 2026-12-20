use super::{Action, Date, Media, Request, Style, agent::Observation, duplicates};
use crate::{
    file_operations::{ExpectedFile, FileMutation, is_hidden},
    media::{DirectoryIdentity, FileIdentity},
};
use chrono::{DateTime, Local, NaiveDate};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone)]
pub struct Folder {
    pub path: PathBuf,
    pub identity: DirectoryIdentity,
    pub show_hidden: bool,
    pub selection: HashSet<PathBuf>,
}

pub(super) type ListedFiles = Vec<(PathBuf, FileIdentity)>;

pub struct Report {
    pub request: Request,
    pub summary: String,
    pub changes: Vec<(FileMutation, ExpectedFile)>,
}

fn local_date(time: io::Result<SystemTime>) -> Result<NaiveDate, String> {
    time.map(|t| DateTime::<Local>::from(t).date_naive())
        .map_err(|e| format!("Timestamp unavailable · {e}"))
}

impl Request {
    fn matches(&self, path: &Path, metadata: &fs::Metadata) -> Result<bool, String> {
        if let Some(media) = self.media {
            use crate::media::MediaKind;
            let expected = match media {
                Media::Video => MediaKind::Video,
                Media::Photo => MediaKind::Photo,
            };
            if MediaKind::from_path(path) != Some(expected) {
                return Ok(false);
            }
        }
        let name = path.file_name().and_then(|s| s.to_str());
        if self.name.as_deref().is_some_and(|s| Some(s) != name)
            || self.contains.as_ref().is_some_and(|s| {
                !name.is_some_and(|n| n.to_lowercase().contains(&s.to_lowercase()))
            })
            || self.extension.as_ref().is_some_and(|s| {
                !path
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(s))
            })
        {
            return Ok(false);
        }
        if self.from.is_none() && self.to.is_none() {
            return Ok(true);
        }
        let within =
            |date| self.from.is_none_or(|d| date >= d) && self.to.is_none_or(|d| date <= d);
        if self.date != Date::Created && within(local_date(metadata.modified())?) {
            return Ok(true);
        }
        Ok(self.date != Date::Modified && within(local_date(metadata.created())?))
    }

    /// Run off the UI thread. Fail closed on unreadable entries or incomplete date metadata.
    pub fn scan(&self, folder: &Folder) -> Result<Report, String> {
        self.scan_until(folder, &|| false)
    }

    pub fn scan_until(
        &self,
        folder: &Folder,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Report, String> {
        let verify = || {
            let meta = fs::metadata(&folder.path).map_err(|e| e.to_string())?;
            if !meta.is_dir() || DirectoryIdentity::from_metadata(&meta) != folder.identity {
                return Err("Folder changed. Refresh the workspace and try again.".to_string());
            }
            Ok(())
        };
        let mut pipeline = self.pipeline()?;
        verify()?;
        let mut stack = vec![folder.path.clone()];
        let mut files = Vec::new();
        let mut count = 0usize;
        let mut bytes = 0u128;
        while let Some(dir) = stack.pop() {
            let failure = |e: io::Error| format!("Cannot scan {:?} · {e}", dir);
            for item in fs::read_dir(&dir).map_err(failure)? {
                if cancelled() {
                    return Err("Scan cancelled.".into());
                }
                let item = item.map_err(failure)?;
                let path = item.path();
                if self.selected && !folder.selection.contains(&path) {
                    continue;
                }
                let meta = item
                    .metadata()
                    .map_err(|e| format!("Cannot inspect {path:?} · {e}"))?;
                if !folder.show_hidden && is_hidden(&item.file_name(), &meta) {
                    continue;
                }
                if meta.is_dir() && self.recursive {
                    stack.push(path);
                    continue;
                }
                if !meta.is_file()
                    || !pipeline.accepts(meta.len())
                    || !self
                        .matches(&path, &meta)
                        .map_err(|e| format!("{path:?} · {e}"))?
                {
                    continue;
                }
                let relative = path
                    .strip_prefix(&folder.path)
                    .map_err(|_| "Unexpected file outside folder.")?;
                if self
                    .scope
                    .iter()
                    .any(|(group, key)| group.key(relative) != *key)
                {
                    continue;
                }
                count += 1;
                bytes += u128::from(meta.len());
                if pipeline.reduces() {
                    pipeline.push(relative, meta.len());
                    continue;
                }
                if self.changes_files() && count > 1000 {
                    return Err(
                        "More than 1,000 changes. Narrow your filter to review a smaller batch."
                            .into(),
                    );
                }
                if self.action == Action::Duplicates
                    || self.changes_files()
                    || (self.action == Action::List && count <= 200)
                {
                    files.push((path, meta));
                }
            }
        }
        verify()?;
        let mut request = self.clone();
        let mut observation = Observation::new(count, bytes);
        if pipeline.reduces() || self.action == Action::Duplicates {
            let summary = if self.action == Action::Duplicates {
                let result = duplicates::report(folder, files, &mut observation, cancelled)?;
                verify()?;
                result
            } else {
                pipeline.summary(self.action, &mut observation)
            };
            request.observation = Some(observation.into());
            return Ok(Report {
                request,
                summary,
                changes: Vec::new(),
            });
        }
        request.observation = Some(observation.into());
        files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if self.listed.is_some() || self.action == Action::List {
            let current: ListedFiles = files
                .iter()
                .map(|(path, meta)| (path.clone(), FileIdentity::from_metadata(meta)))
                .collect();
            if self
                .listed
                .as_ref()
                .is_some_and(|old| count != current.len() || **old != current)
            {
                return Err("The listed files changed. List them again before continuing.".into());
            }
            request.listed =
                (self.action == Action::List && count == current.len()).then(|| current.into());
        }
        let mut changes = Vec::new();
        let mut lines = Vec::new();
        let mut targets = HashSet::new();
        for (index, (path, meta)) in files.into_iter().enumerate() {
            let name = path.file_name().ok_or("Missing filename.")?;
            let mutation = match self.action {
                Action::List => {
                    lines.push(format!(
                        "{:?}",
                        path.strip_prefix(&folder.path).unwrap_or(&path)
                    ));
                    continue;
                }
                Action::Delete => {
                    lines.push(format!("{name:?} → Trash"));
                    FileMutation::Trash { path }
                }
                Action::Rename => {
                    let new = self.rename(&path, &meta, index + 1)?;
                    if name == std::ffi::OsStr::new(&new) {
                        continue;
                    }
                    let target = path.with_file_name(&new);
                    if !targets.insert(new.to_lowercase())
                        || target.try_exists().map_err(|e| e.to_string())?
                        || target.is_symlink()
                    {
                        return Err(format!(
                            "Conflicting destination {target:?}. Choose a different pattern. No files changed."
                        ));
                    }
                    lines.push(format!("{name:?} → {new:?}"));
                    FileMutation::Rename {
                        source: path,
                        name: new.into(),
                    }
                }
                _ => return Err("Unsupported operation.".into()),
            };
            changes.push((
                mutation,
                ExpectedFile {
                    directory: folder.identity.clone(),
                    file: FileIdentity::from_metadata(&meta),
                },
            ));
        }
        let mut summary = format!(
            "{count} matching file{} · {bytes} byte{}",
            if count == 1 { "" } else { "s" },
            if bytes == 1 { "" } else { "s" }
        );
        if self.changes_files() {
            summary.push_str(&format!(" · {} proposed changes", changes.len()));
        }
        if self.action == Action::List && count > lines.len() {
            summary.push_str(" · showing 200");
        }
        for line in lines {
            summary.push('\n');
            summary.push_str(&line);
        }
        Ok(Report {
            request,
            summary,
            changes,
        })
    }

    fn rename(&self, path: &Path, meta: &fs::Metadata, n: usize) -> Result<String, String> {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Cannot rename a non-Unicode filename.")?;
        let ext = path
            .extension()
            .map(|s| {
                s.to_str()
                    .map(|s| format!(".{s}"))
                    .ok_or("Cannot rename a non-Unicode extension.")
            })
            .transpose()?
            .unwrap_or_default();
        let stem = match self.style {
            None => stem.to_owned(),
            Some(Style::Uppercase) => stem.to_uppercase(),
            Some(Style::Lowercase) => stem.to_lowercase(),
            Some(style) => stem
                .split(|c: char| !c.is_alphanumeric())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(if style == Style::SnakeCase { "_" } else { "-" })
                .to_lowercase(),
        };
        // Expand once so braces in a real filename are always literal.
        let mut rest = self.template.as_deref().unwrap_or("{stem}{ext}");
        let mut new = String::new();
        while let Some((literal, token)) = rest.split_once('{') {
            new.push_str(literal);
            let (key, tail) = token.split_once('}').ok_or("Unclosed rename token.")?;
            match key {
                "stem" => new.push_str(&stem),
                "ext" => new.push_str(&ext),
                "n" | "nn" | "nnn" => new.push_str(&format!("{n:0width$}", width = key.len())),
                "date" => new.push_str(&local_date(meta.modified())?.to_string()),
                _ => return Err(format!("Unknown rename token {key:?}.")),
            }
            rest = tail;
        }
        new.push_str(rest);
        if new.trim().is_empty()
            || new.len() > 255
            || new.contains(char::is_control)
            || Path::new(&new).file_name() != Some(new.as_ref())
        {
            return Err(format!("Invalid destination filename {new:?}."));
        }
        Ok(new)
    }
}
