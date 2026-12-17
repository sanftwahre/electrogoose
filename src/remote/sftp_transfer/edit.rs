//! Private working copies, bound to the original SFTP connection and file.
use super::*;
use crate::remote_workspace::{EntryKind, RemoteEntry};
use russh_sftp::protocol::SftpHandle;
use sha2::{Digest, Sha256};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use tempfile::{NamedTempFile, TempDir};

pub(super) struct Baseline {
    entry: RemoteEntry,
    digest: [u8; 32],
}

impl Baseline {
    // The stage is private. Do not publish with a changed owner, group or mode.
    pub(super) async fn prepare(
        &self,
        sftp: &RawSftpSession,
        handle: &SftpHandle,
    ) -> Result<(), String> {
        let access = &self.entry.access;
        let mode = access.mode.ok_or("Missing remote permissions")? & 0o7777;
        if mode & 0o7000 != 0 {
            return Err("Cannot replace files with special permission bits".into());
        }
        rpc(sftp.fsetstat(
            handle.clone(),
            FileAttributes {
                permissions: Some(mode),
                ..Default::default()
            },
        ))
        .await?;
        let attrs = rpc(sftp.fstat(handle.clone())).await?.attrs;
        if attrs.permissions != access.mode || attrs.uid != access.uid || attrs.gid != access.gid {
            return Err("Cannot preserve remote permissions or ownership".into());
        }
        Ok(())
    }

    pub(super) async fn check(
        &self,
        sftp: &RawSftpSession,
        control: &TransferControl,
    ) -> Result<(), String> {
        let entry = &self.entry;
        if remote_digest(sftp, entry, control).await? != self.digest {
            return Err("The remote file changed. Compare both copies before retrying.".into());
        }
        check_attributes(sftp, entry).await
    }
}

async fn check_attributes(sftp: &RawSftpSession, entry: &RemoteEntry) -> Result<(), String> {
    let attrs = rpc(sftp.lstat(entry.path.as_bytes().to_vec())).await?.attrs;
    if !attrs.is_regular()
        || attrs.size != entry.size
        || attrs.mtime != entry.modified
        || attrs.permissions != entry.access.mode
        || attrs.uid != entry.access.uid
        || attrs.gid != entry.access.gid
    {
        return Err("Remote file or permissions changed. Refresh and compare both copies.".into());
    }
    Ok(())
}

/// Dropping an edit after launch retains the user's working copy for recovery.
pub struct RemoteEdit {
    session: Arc<RemoteSession>,
    control: TransferControl,
    directory: TempDir,
    request: UploadRequest,
    baseline: Baseline,
    local: FileIdentity,
}

impl RemoteEdit {
    pub async fn download(
        session: Arc<RemoteSession>,
        entry: RemoteEntry,
        endpoint: String,
        fingerprint: String,
        control: TransferControl,
    ) -> Result<Self, String> {
        let path = entry.path.as_bytes();
        if entry.kind != EntryKind::File
            || !component(&entry.name)
            || path.rsplit(|b| *b == b'/').next() != Some(entry.name.as_slice())
        {
            return Err("Select a regular remote file.".into());
        }
        let parent = path[..(path.len() - entry.name.len() - 1).max(1)].to_vec();
        let channel = upload_channel(&session, "posix-rename@openssh.com")
            .await
            .map_err(|e| e.to_string())?;
        check_attributes(&channel.sftp, &entry).await?;
        let resolved = rpc(channel.sftp.realpath(parent.clone())).await?;
        if resolved
            .files
            .first()
            .is_none_or(|f| f.filename.as_bytes() != parent)
        {
            return Err("Remote parent directory changed".into());
        }
        drop(channel);
        let directory = blocking(|| {
            tempfile::Builder::new()
                .prefix("elgo-edit-")
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir()
        })
        .await?;
        let source = directory
            .path()
            .join(std::ffi::OsStr::from_bytes(&entry.name));
        let result = download_file(
            &session,
            path.to_vec(),
            source.clone(),
            control.clone(),
            |_| {},
        )
        .await
        .map_err(|e| e.to_string())?;
        if !matches!(result, DownloadStatus::Published { bytes } if Some(bytes) == entry.size) {
            return Err("Download cancelled or the remote file changed.".into());
        }
        let copy = source.clone();
        let (local, digest, _) = blocking(move || read_copy(&copy, false)).await?;
        let request = UploadRequest {
            profile: endpoint.clone(),
            revision: 0,
            endpoint,
            fingerprint,
            remote_directory: parent,
            remote_name: entry.name.clone(),
            source,
        };
        Ok(Self {
            session,
            control,
            directory,
            request,
            baseline: Baseline { entry, digest },
            local,
        })
    }

    pub fn path(&self) -> &Path {
        &self.request.source
    }

    pub fn identity(&self) -> &FileIdentity {
        &self.local
    }

    /// Call once the launcher has accepted the file. A disconnect, failed
    /// upload or application shutdown must never discard subsequent edits.
    pub fn retain_on_drop(&mut self) {
        self.directory.disable_cleanup(true);
    }

    /// Wait for a quiet interval before reading a changed file. Editors may
    /// briefly remove the old name while replacing it with a new inode.
    pub async fn sync(&mut self, recovery: &Path) -> Result<bool, String> {
        let (local, digest, snapshot) = loop {
            if self.control.is_cancelled() {
                return Err("Save cancelled".into());
            }
            let path = self.path().to_owned();
            let first = blocking(move || identity(&path)).await;
            if first.as_ref() == Ok(&self.local) {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(750)).await;
            let path = self.path().to_owned();
            let current = blocking(move || identity(&path)).await?;
            if first.as_ref() != Ok(&current) {
                continue;
            }
            let path = self.path().to_owned();
            let result = blocking(move || read_copy(&path, true)).await;
            let path = self.path().to_owned();
            if blocking(move || identity(&path)).await? == current {
                break result?;
            }
        };
        if digest == self.baseline.digest {
            self.local = local;
            return Ok(false);
        }
        // Upload an immutable snapshot. A later save is picked up on the
        // next pass, even if it happened while this upload was in flight.
        let snapshot = snapshot.ok_or("Missing local snapshot")?;
        let snapshot_identity =
            FileIdentity::from_metadata(&snapshot.as_file().metadata().map_err(|e| e.to_string())?);
        let channel = upload_channel(&self.session, "posix-rename@openssh.com")
            .await
            .map_err(|e| e.to_string())?;
        let status = upload_file_on(
            &channel,
            self.request.clone(),
            snapshot_identity.clone(),
            recovery,
            self.control.clone(),
            &|_| {},
            Publication::Edit {
                original: &self.baseline,
                snapshot: snapshot.path(),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        match status {
            UploadStatus::Published {
                cleanup_warning,
                bytes,
            } => {
                let entry = &mut self.baseline.entry;
                entry.size = Some(bytes);
                entry.modified = snapshot_identity
                    .modified_seconds()
                    .and_then(|v| v.try_into().ok());
                self.baseline.digest = digest;
                self.local = local;
                if let Some(error) = cleanup_warning {
                    return Err(format!("Saved, but remote cleanup failed. {error}"));
                }
                Ok(true)
            }
            UploadStatus::Failed { error, recovery } => {
                Err(format!("{error} · Recovery record {}", recovery.display()))
            }
            UploadStatus::Unconfirmed { error, recovery } => Err(format!(
                "Save unconfirmed. {error} · Recovery record {}",
                recovery.display()
            )),
            UploadStatus::Cancelled { .. } => Err("Save cancelled".into()),
            UploadStatus::Conflict { .. } => Err("Remote file changed".into()),
        }
    }

    /// Only after the user confirms the document is closed. Leave any
    /// sidecars or other files the editor created in the temporary folder.
    pub async fn finish(mut self) -> Result<(), String> {
        self.retain_on_drop();
        blocking(move || {
            if identity(self.path())? != self.local {
                return Err(io::Error::other("Local edits are still pending"));
            }
            fs::remove_file(self.path())?;
            match fs::remove_dir(self.directory.path()) {
                Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
                result => result,
            }
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

fn identity(path: &Path) -> io::Result<FileIdentity> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other(
            "The temporary file was replaced with a link or special file",
        ));
    }
    Ok(FileIdentity::from_metadata(&metadata))
}

fn read_copy(
    path: &Path,
    snapshot: bool,
) -> io::Result<(FileIdentity, [u8; 32], Option<NamedTempFile>)> {
    let initial = identity(path)?;
    let mut file = File::from(rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::NONBLOCK
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )?);
    if FileIdentity::from_metadata(&file.metadata()?) != initial {
        return Err(io::Error::other("Local file changed before reading"));
    }
    let mut copy = if snapshot {
        Some(NamedTempFile::new_in(path.parent().ok_or_else(|| {
            io::Error::other("Missing temporary directory")
        })?)?)
    } else {
        None
    };
    let mut hash = Sha256::new();
    let mut buffer = vec![0; CHUNK];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        if let Some(copy) = &mut copy {
            copy.write_all(&buffer[..count])?;
        }
    }
    if identity(path)? != initial || FileIdentity::from_metadata(&file.metadata()?) != initial {
        return Err(io::Error::other("Local file changed while reading"));
    }
    Ok((initial, hash.finalize().into(), copy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn snapshot_is_independent_of_later_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a file.txt");
        let bytes = vec![b'a'; CHUNK + 1];
        fs::write(&path, &bytes).unwrap();
        let (original, digest, snapshot) = read_copy(&path, true).unwrap();
        let snapshot = snapshot.unwrap();
        fs::write(&path, b"next save").unwrap();
        assert_ne!(original, identity(&path).unwrap());
        assert_eq!(fs::read(snapshot.path()).unwrap(), bytes);
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(&bytes)));
    }

    #[test]
    fn local_links_and_directories_are_never_uploaded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("private");
        fs::write(&file, "private data").unwrap();
        let link = dir.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(read_copy(&link, true).is_err());
        assert!(read_copy(dir.path(), true).is_err());
        let hard_link = dir.path().join("hard_link");
        fs::hard_link(&file, &hard_link).unwrap();
        assert!(read_copy(&hard_link, true).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"private data");
    }
}
