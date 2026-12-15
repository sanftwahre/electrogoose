//! Read-only file inspection. Each dialog owns a receiver. Dropping the last
//! receiver stops its scan, including pending SFTP requests.
use crate::{
    remote::transport::RemoteSession,
    remote_workspace::{EntryKind, RemotePath},
};
use russh_sftp::protocol::FileAttributes;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{runtime::Handle, sync::watch};

#[derive(Clone)]
pub enum Target {
    Local(PathBuf),
    Remote(Arc<RemoteSession>, RemotePath),
}

#[derive(Clone, Debug)]
pub struct Details {
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub contents: Totals,
    pub scanning: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Totals {
    pub files: u64,
    pub folders: u64,
    pub links: u64,
    pub other: u64,
    pub bytes: u128,
    pub first_error: Option<String>,
}

impl Totals {
    fn add(&mut self, kind: EntryKind, size: Option<u64>) {
        match kind {
            EntryKind::Directory => self.folders += 1,
            EntryKind::File => {
                self.files += 1;
                if let Some(size) = size {
                    self.bytes += u128::from(size);
                } else {
                    self.first_error
                        .get_or_insert_with(|| "Missing file size".into());
                }
            }
            EntryKind::Symlink => self.links += 1,
            EntryKind::Unknown => self.other += 1,
        }
    }
}

#[derive(Clone, Debug)]
pub enum State {
    Loading,
    Ready(Details),
    Failed(String),
}

impl Target {
    /// Count immediate entries by default. Recursive scans count regular file
    /// sizes by directory entry, including hidden files and excluding link targets.
    pub fn inspect(&self, runtime: &Handle, recursive: bool) -> watch::Receiver<State> {
        let (tx, rx) = watch::channel(State::Loading);
        match self.clone() {
            Self::Local(path) => {
                runtime.spawn_blocking(move || {
                    let result = local(path, recursive, &tx);
                    finish(tx, result);
                });
            }
            Self::Remote(session, path) => {
                runtime.spawn(async move {
                    tokio::select! {
                        _ = tx.closed() => {}
                        result = remote(&session, path, recursive, &tx) => finish(tx, result),
                    }
                });
            }
        }
        rx
    }
}

fn finish(tx: watch::Sender<State>, result: Result<Details, String>) {
    let state = match result {
        Ok(mut details) => {
            details.scanning = false;
            State::Ready(details)
        }
        Err(error) => State::Failed(error),
    };
    let _ = tx.send(state);
}

fn progress(tx: &watch::Sender<State>, details: &Details, last: &mut Instant) {
    if last.elapsed() >= Duration::from_millis(100) {
        let _ = tx.send(State::Ready(details.clone()));
        *last = Instant::now();
    }
}

fn local_kind(meta: &fs::Metadata) -> EntryKind {
    if meta.is_dir() {
        EntryKind::Directory
    } else if meta.is_file() {
        EntryKind::File
    } else if meta.is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Unknown
    }
}

fn local(path: PathBuf, recursive: bool, tx: &watch::Sender<State>) -> Result<Details, String> {
    let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    let mut info = Details {
        kind: local_kind(&meta),
        size: (!meta.is_dir()).then_some(meta.len()),
        mode: Some(meta.mode()),
        uid: Some(meta.uid()),
        gid: Some(meta.gid()),
        created: meta.created().ok(),
        modified: meta.modified().ok(),
        contents: Totals::default(),
        scanning: meta.is_dir(),
    };
    if !info.scanning {
        return Ok(info);
    }
    let _ = tx.send(State::Ready(info.clone()));
    let mut last = Instant::now();
    let mut pending = vec![path];
    while let Some(folder) = pending.pop() {
        if tx.is_closed() {
            break;
        }
        // A queued subfolder could have become a link since its parent was read.
        let entries = fs::symlink_metadata(&folder).and_then(|meta| {
            if !meta.is_dir() {
                return Err(std::io::ErrorKind::NotADirectory.into());
            }
            fs::read_dir(&folder)
        });
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) => {
                info.contents
                    .first_error
                    .get_or_insert_with(|| format!("{} · {error}", folder.display()));
                continue;
            }
        };
        for entry in entries {
            if tx.is_closed() {
                return Ok(info);
            }
            // DirEntry::metadata does not follow symbolic links.
            match entry.and_then(|item| item.metadata().map(|meta| (item, meta))) {
                Ok((item, meta)) => {
                    info.contents.add(local_kind(&meta), Some(meta.len()));
                    if recursive && meta.is_dir() {
                        pending.push(item.path());
                    }
                }
                Err(error) => {
                    info.contents
                        .first_error
                        .get_or_insert_with(|| format!("{} · {error}", folder.display()));
                }
            }
            progress(tx, &info, &mut last);
        }
    }
    Ok(info)
}

fn remote_kind(meta: &FileAttributes) -> EntryKind {
    if meta.is_dir() {
        EntryKind::Directory
    } else if meta.is_regular() {
        EntryKind::File
    } else if meta.is_symlink() {
        EntryKind::Symlink
    } else {
        EntryKind::Unknown
    }
}

async fn remote(
    session: &RemoteSession,
    path: RemotePath,
    recursive: bool,
    tx: &watch::Sender<State>,
) -> Result<Details, String> {
    let meta = session
        .sftp()
        .symlink_metadata(path.as_bytes().to_vec())
        .await
        .map_err(|e| e.to_string())?;
    let mut info = Details {
        kind: remote_kind(&meta),
        size: if meta.is_dir() { None } else { meta.size },
        mode: meta.permissions,
        uid: meta.uid,
        gid: meta.gid,
        // SFTP v3 provides access and modification times, no birth time.
        created: None,
        modified: meta
            .mtime
            .map(|t| UNIX_EPOCH + Duration::from_secs(t.into())),
        contents: Totals::default(),
        scanning: meta.is_dir(),
    };
    if !info.scanning {
        return Ok(info);
    }
    let _ = tx.send(State::Ready(info.clone()));
    let mut last = Instant::now();
    let mut pending = vec![path];
    while let Some(folder) = pending.pop() {
        let entries = match session.list_checked_directory(&folder).await {
            Ok(entries) => entries,
            Err(error) => {
                info.contents.first_error.get_or_insert_with(|| {
                    format!("{} · {error}", String::from_utf8_lossy(folder.as_bytes()))
                });
                continue;
            }
        };
        for file in entries {
            let kind = remote_kind(&file.attrs);
            if file.attrs.permissions.is_none() {
                info.contents
                    .first_error
                    .get_or_insert_with(|| "Server omitted entry types".into());
            }
            info.contents.add(kind, file.attrs.size);
            if recursive && kind == EntryKind::Directory {
                let child = folder
                    .child(file.filename.as_bytes())
                    .ok_or("Invalid remote folder name")?;
                pending.push(child);
            }
            progress(tx, &info, &mut last);
        }
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    async fn inspect(target: &Target, recursive: bool) -> Details {
        let mut rx = target.inspect(&Handle::current(), recursive);
        while rx.changed().await.is_ok() {}
        let State::Ready(info) = rx.borrow().clone() else {
            panic!("unexpected state {:?}", rx.borrow());
        };
        assert!(!info.scanning);
        assert!(info.contents.first_error.is_none());
        info
    }

    #[tokio::test]
    async fn direct_and_recursive_scans_include_hidden_entries_without_following_links() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        let nested = root.join("nested ü");
        fs::create_dir_all(nested.join("empty")).unwrap();
        fs::write(root.join(".hidden"), b"abc").unwrap();
        fs::write(nested.join("file"), b"defg").unwrap();
        symlink(root, nested.join("loop")).unwrap();
        symlink(root.join("missing"), root.join("broken")).unwrap();

        let folder = Target::Local(root.to_owned());
        let direct = inspect(&folder, false).await.contents;
        assert_eq!(
            (direct.files, direct.folders, direct.links, direct.bytes),
            (1, 1, 1, 3)
        );
        let all = inspect(&folder, true).await.contents;
        assert_eq!((all.files, all.folders, all.links, all.bytes), (2, 2, 2, 7));
        let link = inspect(&Target::Local(nested.join("loop")), true).await;
        assert_eq!(link.kind, EntryKind::Symlink);
        assert_eq!(link.contents.files, 0);
    }

    #[tokio::test]
    async fn file_metadata_matches_disk_and_missing_items_report_an_error() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("sample");
        fs::write(&path, b"sample").unwrap();
        let meta = path.metadata().unwrap();
        let target = Target::Local(path.clone());
        let info = inspect(&target, false).await;
        assert_eq!(info.kind, EntryKind::File);
        assert_eq!(info.size, Some(6));
        assert_eq!(info.mode, Some(meta.mode()));
        assert_eq!(info.created, meta.created().ok());
        assert_eq!(info.modified, meta.modified().ok());
        fs::remove_file(&path).unwrap();
        let mut rx = target.inspect(&Handle::current(), false);
        rx.changed().await.unwrap();
        assert!(matches!(*rx.borrow(), State::Failed(_)));
    }

    #[test]
    fn missing_sizes_mark_totals_partial_and_large_totals_do_not_wrap() {
        let mut totals = Totals::default();
        for len in [Some(u64::MAX), None, Some(1)] {
            totals.add(EntryKind::File, len);
        }
        assert_eq!(totals.files, 3);
        assert_eq!(totals.bytes, u128::from(u64::MAX) + 1);
        assert!(totals.first_error.is_some());
    }
}
