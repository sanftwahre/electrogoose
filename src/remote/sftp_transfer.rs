//! Regular-file SFTP upload with a durable recovery record.
//!
//! The caller must use a trusted remote destination directory. SFTP v3 cannot
//! pin its ancestors against replacement by other remote processes.

pub mod edit;

use super::transport::RemoteSession;
use crate::media::FileIdentity;
use russh_sftp::{
    client::rawsession::RawSftpSession,
    protocol::{FileAttributes, OpenFlags},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

const CHUNK: usize = 32768;
const TIMEOUT: Duration = Duration::from_secs(30);
// Flushing a large file to disk can take much longer than a single write.
const SYNC_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// A single file or tree can be paused or cancelled independently. The shared
/// cancellation flag also interrupts a paused item when its whole batch stops.
#[derive(Clone, Default)]
pub struct TransferControl {
    batch_cancel: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
}

impl From<Arc<AtomicBool>> for TransferControl {
    fn from(batch_cancel: Arc<AtomicBool>) -> Self {
        Self {
            batch_cancel,
            state: Default::default(),
        }
    }
}

impl TransferControl {
    const RUNNING: u8 = 0;
    const PAUSED: u8 = 1;
    const CANCELLED: u8 = 2;

    pub fn pause(&self) {
        let _ = self.state.compare_exchange(
            Self::RUNNING,
            Self::PAUSED,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    pub fn resume(&self) {
        let _ = self.state.compare_exchange(
            Self::PAUSED,
            Self::RUNNING,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    pub fn cancel(&self) {
        self.state.store(Self::CANCELLED, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.state.load(Ordering::Relaxed) == Self::PAUSED
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.load(Ordering::Relaxed) == Self::CANCELLED
            || self.batch_cancel.load(Ordering::Relaxed)
    }

    /// Wait between requests, never inside a timed SFTP request. Return true
    /// on cancellation so the normal staging cleanup path still runs.
    pub async fn checkpoint(&self) -> bool {
        while self.is_paused() && !self.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        self.is_cancelled()
    }
}

/// Captured connection identity and destination for a single regular file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UploadRequest {
    pub profile: String,
    pub revision: u64,
    pub endpoint: String,
    pub fingerprint: String,
    pub remote_directory: Vec<u8>,
    pub remote_name: Vec<u8>,
    #[serde(with = "native_path")]
    pub source: PathBuf,
}

mod native_path {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::{
        ffi::OsString,
        os::unix::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
    };

    pub fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        path.as_os_str().as_bytes().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<PathBuf, D::Error> {
        Vec::<u8>::deserialize(deserializer).map(|bytes| PathBuf::from(OsString::from_vec(bytes)))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Recovery {
    version: u8,
    request: UploadRequest,
    stage: Vec<u8>,
    target: Vec<u8>,
    phase: String,
}

/// Result of publishing the staged file. Failed operations retain their
/// recovery record and remote stage for inspection.
#[derive(Debug)]
pub enum UploadStatus {
    Published {
        bytes: u64,
        cleanup_warning: Option<String>,
    },
    Conflict {
        recovery: PathBuf,
    },
    Cancelled {
        recovery: PathBuf,
    },
    Failed {
        error: String,
        recovery: PathBuf,
    },
    Unconfirmed {
        error: String,
        recovery: PathBuf,
    },
}

fn component(value: &[u8]) -> bool {
    !value.is_empty()
        && value != b"."
        && value != b".."
        && !value.contains(&b'/')
        && !value.contains(&0)
}

fn join(folder: &[u8], name: &[u8]) -> Vec<u8> {
    let mut result = folder.to_vec();
    if !result.ends_with(b"/") {
        result.push(b'/');
    }
    result.extend_from_slice(name);
    result
}

fn write_record(path: &Path, record: &Recovery) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("recovery directory missing"))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, record)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    File::open(parent)?.sync_all()
}

async fn record(path: &Path, state: &Recovery, phase: &str) -> io::Result<()> {
    let path = path.to_owned();
    let mut state = state.clone();
    state.phase = phase.to_owned();
    tokio::task::spawn_blocking(move || {
        write_record(&path, &state).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("write recovery record ({}): {e}", state.phase),
            )
        })
    })
    .await
    .map_err(io::Error::other)?
}

async fn rpc<T>(
    future: impl std::future::Future<Output = Result<T, russh_sftp::client::error::Error>>,
) -> Result<T, String> {
    tokio::time::timeout(TIMEOUT, future)
        .await
        .map_err(|_| "SFTP request timed out".to_owned())?
        .map_err(|error| error.to_string())
}

async fn clean_upload_stage(
    sftp: &RawSftpSession,
    handle: Option<russh_sftp::protocol::SftpHandle>,
    journal: &Path,
    state: &Recovery,
    staged_file: &[u8],
    stage: &[u8],
) -> Result<(), String> {
    if let Some(handle) = handle {
        rpc(sftp.close(handle)).await?;
    }
    record(journal, state, "removing_stage_file")
        .await
        .map_err(|e| e.to_string())?;
    rpc(sftp.remove(staged_file.to_vec())).await?;
    record(journal, state, "removing_stage_directory")
        .await
        .map_err(|e| e.to_string())?;
    rpc(sftp.rmdir(stage.to_vec())).await?;
    record(journal, state, "cleaned")
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Acknowledged bytes are cumulative within the requested file or tree.
/// Syncing waits for the server and does not advance the byte count.
pub trait UploadProgress {
    fn bytes(&self, transferred: u64);
    fn syncing(&self, _active: bool) {}
}

impl<F: Fn(u64)> UploadProgress for F {
    fn bytes(&self, transferred: u64) {
        self(transferred);
    }
}

/// Upload a file using a destination-local private stage and an exclusive hard
/// link. The recovery directory must be private and controlled by the user.
/// A caller can surface `recovery` to help inspect interrupted jobs.
pub async fn upload_file(
    session: &RemoteSession,
    request: UploadRequest,
    expected_source: FileIdentity,
    recovery_directory: &Path,
    control: impl Into<TransferControl>,
    progress: impl UploadProgress,
) -> io::Result<UploadStatus> {
    let channel = upload_channel(session, "hardlink@openssh.com").await?;
    channel
        .upload(
            request,
            expected_source,
            recovery_directory,
            control.into(),
            progress,
        )
        .await
}

/// Keep a bounded set of subsystems for one copy operation. A server can
/// block a whole subsystem during fsync, so each active file gets its own.
pub struct UploadBatch<'a> {
    session: &'a RemoteSession,
    channels: Vec<UploadChannel>,
    limit: usize,
}

impl<'a> UploadBatch<'a> {
    pub fn new(session: &'a RemoteSession, limit: usize) -> Self {
        Self {
            session,
            channels: Vec::new(),
            limit: limit.clamp(1, 8),
        }
    }

    pub async fn channels(&mut self, files: usize) -> io::Result<&[UploadChannel]> {
        let wanted = files.min(self.limit);
        while self.channels.len() < wanted {
            match upload_channel(self.session, "hardlink@openssh.com").await {
                Ok(channel) => self.channels.push(channel),
                Err(error) if self.channels.is_empty() => return Err(error),
                // Other readers can occupy the remaining SSH session slots.
                // Continue on the available channels without replaying any file.
                Err(_) => {
                    self.limit = self.channels.len();
                    break;
                }
            }
        }
        Ok(&self.channels[..wanted.min(self.channels.len())])
    }
}

/// A reusable, dedicated SFTP subsystem for one file at a time.
pub struct UploadChannel {
    sftp: RawSftpSession,
    fsync: bool,
}

#[derive(Debug)]
enum SyncError {
    Cancelled,
    Failed(String),
}

impl UploadChannel {
    pub async fn upload(
        &self,
        request: UploadRequest,
        expected_source: FileIdentity,
        recovery_directory: &Path,
        control: TransferControl,
        progress: impl UploadProgress,
    ) -> io::Result<UploadStatus> {
        if !request.remote_directory.starts_with(b"/")
            || request.remote_directory.contains(&0)
            || !component(&request.remote_name)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid remote destination",
            ));
        }
        upload_file_on(
            self,
            request,
            expected_source,
            recovery_directory,
            control,
            &progress,
            Publication::New,
        )
        .await
    }

    fn new(sftp: RawSftpSession, fsync: bool) -> Self {
        // russh-sftp also enforces its own 10-second default. Only this
        // dedicated channel needs the longer ceiling. The ordinary requests
        // are still individually bounded by TIMEOUT.
        sftp.set_timeout(SYNC_TIMEOUT.as_secs());
        Self { sftp, fsync }
    }

    async fn sync_file(
        &self,
        handle: &russh_sftp::protocol::SftpHandle,
        control: &TransferControl,
    ) -> Result<(), SyncError> {
        use russh_sftp::client::error::Error as SftpError;
        let result = tokio::select! {
            _ = wait_for_cancel(control) => return Err(SyncError::Cancelled),
            result = tokio::time::timeout(SYNC_TIMEOUT, self.sftp.fsync(handle.clone())) => result,
        };
        match result {
            Ok(Ok(_)) => Ok(()),
            Err(_) | Ok(Err(SftpError::Timeout)) => Err(SyncError::Failed(format!(
                "server did not confirm disk sync within {} seconds",
                SYNC_TIMEOUT.as_secs()
            ))),
            Ok(Err(error)) => Err(SyncError::Failed(error.to_string())),
        }
    }
}

async fn wait_for_cancel(control: &TransferControl) {
    while !control.is_cancelled() {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

async fn upload_channel(session: &RemoteSession, extension: &str) -> io::Result<UploadChannel> {
    let (sftp, version) = session
        .raw_sftp()
        .await
        .map_err(|e| io::Error::other(format!("open SFTP upload channel: {e}")))?;
    if version.extensions.get(extension).map(String::as_str) != Some("1") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("server does not support {extension}"),
        ));
    }
    let fsync = version
        .extensions
        .get("fsync@openssh.com")
        .is_some_and(|v| v == "1");
    Ok(UploadChannel::new(sftp, fsync))
}

enum Publication<'a> {
    New,
    Edit {
        original: &'a edit::Baseline,
        snapshot: &'a Path,
    },
}

async fn upload_file_on(
    channel: &UploadChannel,
    request: UploadRequest,
    expected_source: FileIdentity,
    recovery_directory: &Path,
    control: TransferControl,
    progress: &impl UploadProgress,
    publication: Publication<'_>,
) -> io::Result<UploadStatus> {
    // The recovery record points to the working copy even when the upload
    // reads a short-lived snapshot of a particular save.
    let source_path = match publication {
        Publication::New => request.source.clone(),
        Publication::Edit { snapshot, .. } => snapshot.to_owned(),
    };
    let sftp = &channel.sftp;
    let canonical_directory = rpc(sftp.realpath(request.remote_directory.clone()))
        .await
        .map_err(|e| io::Error::other(format!("resolve destination: {e}")))?;
    let canonical_directory = canonical_directory
        .files
        .first()
        .ok_or_else(|| io::Error::other("server omitted canonical destination"))?
        .filename
        .as_bytes()
        .to_vec();
    if matches!(publication, Publication::Edit { .. })
        && canonical_directory != request.remote_directory
    {
        return Err(io::Error::other("Remote parent directory changed"));
    }
    let recheck_path = source_path.clone();
    let (mut source, initial) = tokio::task::spawn_blocking(move || {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(source_path)
            .map_err(|e| io::Error::new(e.kind(), format!("open local file: {e}")))?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || FileIdentity::from_metadata(&metadata) != expected_source {
            return Err(io::Error::other("source changed before upload"));
        }
        Ok::<_, io::Error>((file, metadata))
    })
    .await
    .map_err(io::Error::other)??;
    let recovery_dir = recovery_directory.to_owned();
    let (journal, token) = tokio::task::spawn_blocking(move || {
        let file = tempfile::Builder::new()
            .prefix("upload-")
            .tempfile_in(&recovery_dir)?;
        let token = file
            .path()
            .file_name()
            .ok_or_else(|| io::Error::other("invalid recovery name"))?
            .as_bytes()
            .to_vec();
        let (_file, path) = file.keep().map_err(|error| error.error)?;
        Ok::<_, io::Error>((path, token))
    })
    .await
    .map_err(io::Error::other)??;
    // Each stage is a unique directory directly under the destination.
    let stage = join(
        &request.remote_directory,
        &[b".electro-goose-copy-".as_slice(), token.as_slice()].concat(),
    );
    let staged_file = join(&stage, b"item");
    let target = join(&request.remote_directory, &request.remote_name);
    let state = Recovery {
        version: 1,
        request,
        stage: stage.clone(),
        target: target.clone(),
        phase: String::new(),
    };
    record(&journal, &state, "creating_stage").await?;
    let failure = |error: String| UploadStatus::Failed {
        error,
        recovery: journal.clone(),
    };
    let attributes = FileAttributes {
        permissions: Some(0o700),
        ..Default::default()
    };
    if let Err(error) = rpc(sftp.mkdir(stage.clone(), attributes)).await {
        return Ok(failure(format!("create remote staging folder: {error}")));
    }
    if let Err(error) = record(&journal, &state, "creating_file").await {
        return Ok(failure(error.to_string()));
    }
    let attributes = FileAttributes {
        // The private staging directory protects the file until publication.
        permissions: Some(match publication {
            Publication::New => 0o644,
            Publication::Edit { .. } => 0o600,
        }),
        ..Default::default()
    };
    let handle = match rpc(sftp.open(
        staged_file.clone(),
        OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
        attributes,
    ))
    .await
    {
        Ok(handle) => handle.handle,
        Err(error) => return Ok(failure(format!("open remote staging file: {error}"))),
    };
    macro_rules! abort_upload {
        ($message:expr, $cancelled:expr, $handle:expr) => {{
            let cleaned =
                clean_upload_stage(sftp, $handle, &journal, &state, &staged_file, &stage).await;
            match cleaned {
                Ok(()) if $cancelled => return Ok(UploadStatus::Cancelled { recovery: journal }),
                Ok(()) => return Ok(failure($message)),
                Err(cleanup) => {
                    return Ok(failure(format!("{}; cleanup failed: {cleanup}", $message)));
                }
            }
        }};
    }
    let mut offset = 0u64;
    loop {
        if control.checkpoint().await {
            abort_upload!("upload cancelled".to_owned(), true, Some(handle.clone()));
        }
        let read = tokio::task::spawn_blocking(move || {
            let mut data = vec![0; CHUNK];
            let count = loop {
                match source.read(&mut data) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    result => break result?,
                }
            };
            data.truncate(count);
            Ok::<_, io::Error>((source, data))
        })
        .await;
        let (file, data) = match read {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => abort_upload!(
                format!("read local file at byte {offset}: {error}"),
                false,
                Some(handle.clone())
            ),
            Err(error) => abort_upload!(
                format!("read local file at byte {offset}: {error}"),
                false,
                Some(handle.clone())
            ),
        };
        source = file;
        if data.is_empty() {
            break;
        }
        let count = data.len() as u64;
        if offset.saturating_add(count) > initial.len() {
            abort_upload!(
                "source grew during upload".to_owned(),
                false,
                Some(handle.clone())
            );
        }
        if let Err(error) = rpc(sftp.write(handle.clone(), offset, data)).await {
            abort_upload!(
                format!("write remote file at byte {offset}: {error}"),
                false,
                Some(handle.clone())
            );
        }
        offset += count;
        progress.bytes(offset);
    }
    let expected_length = initial.len();
    use std::os::unix::fs::MetadataExt;
    let timestamps = match (
        u32::try_from(initial.atime()),
        u32::try_from(initial.mtime()),
    ) {
        (Ok(atime), Ok(mtime)) => Some((atime, mtime)),
        _ => None,
    };
    let source_check = tokio::task::spawn_blocking(move || {
        let current = source.metadata()?;
        let at_path = fs::symlink_metadata(recheck_path)?;
        let expected = FileIdentity::from_metadata(&initial);
        Ok::<_, io::Error>(
            !at_path.is_file()
                || FileIdentity::from_metadata(&current) != expected
                || FileIdentity::from_metadata(&at_path) != expected,
        )
    })
    .await;
    let source_changed = match source_check {
        Ok(Ok(changed)) => changed,
        Ok(Err(error)) => abort_upload!(
            format!("recheck local file: {error}"),
            false,
            Some(handle.clone())
        ),
        Err(error) => abort_upload!(
            format!("recheck local file: {error}"),
            false,
            Some(handle.clone())
        ),
    };
    if source_changed || offset != expected_length {
        abort_upload!(
            "local source changed during upload".to_owned(),
            false,
            Some(handle.clone())
        );
    }
    match staged_length(sftp, &handle).await {
        Ok(size) if size == offset => {}
        Ok(size) => abort_upload!(
            format!("verify remote size: expected {offset} bytes, found {size}"),
            false,
            Some(handle.clone())
        ),
        Err(error) => abort_upload!(
            format!("verify remote size: {error}"),
            false,
            Some(handle.clone())
        ),
    }
    if let Some((atime, mtime)) = timestamps {
        let attributes = FileAttributes {
            atime: Some(atime),
            mtime: Some(mtime),
            ..Default::default()
        };
        if let Err(error) = rpc(sftp.fsetstat(handle.clone(), attributes)).await {
            abort_upload!(
                format!("set remote timestamps: {error}"),
                false,
                Some(handle.clone())
            );
        }
    }
    if let Publication::Edit { original, .. } = publication
        && let Err(error) = original.prepare(sftp, &handle).await
    {
        abort_upload!(error, false, Some(handle.clone()));
    }
    if channel.fsync {
        progress.syncing(true);
        let result = channel.sync_file(&handle, &control).await;
        progress.syncing(false);
        match result {
            Ok(()) => {}
            Err(SyncError::Cancelled) => {
                abort_upload!(
                    "upload cancelled during disk sync".to_owned(),
                    true,
                    Some(handle.clone())
                );
            }
            Err(SyncError::Failed(error)) => {
                abort_upload!(
                    format!("sync remote file after {offset} bytes: {error} · file not published"),
                    false,
                    Some(handle.clone())
                );
            }
        }
    }
    if let Err(error) = rpc(sftp.close(handle)).await {
        return Ok(failure(format!("close remote staging file: {error}")));
    }
    if control.checkpoint().await {
        abort_upload!("upload cancelled".to_owned(), true, None);
    }
    let current_directory = match rpc(sftp.realpath(state.request.remote_directory.clone())).await {
        Ok(directory) => directory,
        Err(error) => abort_upload!(format!("recheck destination: {error}"), false, None),
    };
    if current_directory
        .files
        .first()
        .is_none_or(|file| file.filename.as_bytes() != canonical_directory)
    {
        abort_upload!("remote destination changed".to_owned(), false, None);
    }
    if let Err(error) = record(&journal, &state, "publishing").await {
        abort_upload!(error.to_string(), false, None);
    }
    if control.checkpoint().await {
        abort_upload!("upload cancelled".to_owned(), true, None);
    }
    if let Publication::Edit { original, .. } = publication {
        if let Err(error) = original.check(sftp, &control).await {
            abort_upload!(error, false, None);
        }
        if control.is_cancelled() {
            abort_upload!("upload cancelled".to_owned(), true, None);
        }
        // SFTP has no conditional rename. Keep the gap after the final check
        // to one request and never retry a rename with an unknown outcome.
    }
    let publish = async {
        match publication {
            Publication::New => sftp.hardlink(staged_file.clone(), target.clone()).await,
            Publication::Edit { .. } => {
                sftp.posix_rename(staged_file.clone(), target.clone()).await
            }
        }
    };
    match tokio::time::timeout(TIMEOUT, publish)
        .await
        .unwrap_or(Err(russh_sftp::client::error::Error::Timeout))
    {
        Ok(_) => {}
        Err(russh_sftp::client::error::Error::Status(status))
            if !matches!(
                status.status_code,
                russh_sftp::protocol::StatusCode::NoConnection
                    | russh_sftp::protocol::StatusCode::ConnectionLost
            ) =>
        {
            if matches!(publication, Publication::New)
                && status.status_code == russh_sftp::protocol::StatusCode::Failure
                && rpc(sftp.lstat(target)).await.is_ok()
            {
                if let Err(error) =
                    clean_upload_stage(sftp, None, &journal, &state, &staged_file, &stage).await
                {
                    return Ok(failure(format!(
                        "destination conflict; cleanup failed: {error}"
                    )));
                }
                return Ok(UploadStatus::Conflict { recovery: journal });
            }
            abort_upload!(
                format!(
                    "publish remote file: {}: {}",
                    status.status_code, status.error_message
                ),
                false,
                None
            );
        }
        Err(error) => {
            return Ok(UploadStatus::Unconfirmed {
                error: format!("publish remote file: {error}"),
                recovery: journal,
            });
        }
    }
    let cleanup = async {
        if matches!(publication, Publication::New) {
            record(&journal, &state, "removing_stage_file")
                .await
                .map_err(|e| e.to_string())?;
            rpc(sftp.remove(staged_file)).await?;
        }
        record(&journal, &state, "removing_stage_directory")
            .await
            .map_err(|e| e.to_string())?;
        rpc(sftp.rmdir(stage)).await?;
        tokio::task::spawn_blocking({
            let journal = journal.clone();
            move || fs::remove_file(journal)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        Ok::<(), String>(())
    }
    .await;
    Ok(UploadStatus::Published {
        bytes: offset,
        cleanup_warning: cleanup.err(),
    })
}

async fn staged_length(
    sftp: &RawSftpSession,
    handle: &russh_sftp::protocol::SftpHandle,
) -> Result<u64, String> {
    rpc(sftp.fstat(handle.clone()))
        .await?
        .attrs
        .size
        .ok_or_else(|| "server omitted staged size".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{Packet, StatusCode};

    struct SlowDisk {
        delay: Duration,
        status: StatusCode,
    }

    impl russh_sftp::server::Handler for SlowDisk {
        type Error = StatusCode;

        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }

        async fn extended(
            &mut self,
            id: u32,
            request: String,
            _: Vec<u8>,
        ) -> Result<Packet, StatusCode> {
            assert_eq!(request, "fsync@openssh.com");
            tokio::time::sleep(self.delay).await;
            Ok(Packet::error(id, self.status))
        }
    }

    async fn slow_upload(delay: Duration, status: StatusCode) -> UploadChannel {
        let (client, server) = tokio::io::duplex(1024);
        russh_sftp::server::run(server, SlowDisk { delay, status }).await;
        let sftp = RawSftpSession::new(client);
        sftp.init().await.unwrap();
        UploadChannel::new(sftp, true)
    }

    #[tokio::test(start_paused = true)]
    async fn sync_waits_past_both_normal_timeouts_for_server_confirmation() {
        let delay = Duration::from_secs(45);
        let channel = slow_upload(delay, StatusCode::Ok).await;
        let started = tokio::time::Instant::now();
        channel
            .sync_file(&"item".into(), &TransferControl::default())
            .await
            .unwrap();
        assert!(started.elapsed() >= delay);
        // The same channel still bounds ordinary requests at 30 seconds.
        let started = tokio::time::Instant::now();
        assert!(rpc(channel.sftp.fsync("item")).await.is_err());
        assert!(started.elapsed() < delay);
    }

    #[tokio::test(start_paused = true)]
    async fn sync_rejects_disk_errors_and_missing_acknowledgements() {
        let cancel = TransferControl::default();
        let channel = slow_upload(Duration::from_secs(15), StatusCode::Failure).await;
        assert!(matches!(channel.sync_file(&"item".into(), &cancel).await,
            Err(SyncError::Failed(message)) if message.contains("Failure")));
        let channel = slow_upload(SYNC_TIMEOUT + Duration::from_secs(1), StatusCode::Ok).await;
        let started = tokio::time::Instant::now();
        assert!(matches!(channel.sync_file(&"item".into(), &cancel).await,
            Err(SyncError::Failed(message)) if message.contains("300 seconds")));
        assert!(started.elapsed() >= SYNC_TIMEOUT);
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_interrupts_the_sync_wait() {
        let channel = slow_upload(SYNC_TIMEOUT, StatusCode::Ok).await;
        let cancel = TransferControl::default();
        let started = tokio::time::Instant::now();
        let handle = "item".into();
        let (result, ()) = tokio::join!(channel.sync_file(&handle, &cancel), async {
            tokio::time::sleep(Duration::from_secs(2)).await;
            cancel.cancel();
        });
        assert!(matches!(result, Err(SyncError::Cancelled)));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn validates_remote_components_and_preserves_bytes() {
        assert!(component(b"hello\xff"));
        for name in [b"".as_slice(), b"..", b".", b"a/b", b"a\0b"] {
            assert!(!component(name));
        }
        assert_eq!(join(b"/tmp", b"\xff"), b"/tmp/\xff");
    }

    #[test]
    fn recovery_round_trips_native_source_paths() {
        use std::os::unix::ffi::OsStringExt;
        let source = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/\xff".to_vec()));
        let request = UploadRequest {
            profile: "profile".into(),
            revision: 1,
            endpoint: "host:22".into(),
            fingerprint: "fingerprint".into(),
            remote_directory: b"/tmp".to_vec(),
            remote_name: b"\xff".to_vec(),
            source: source.clone(),
        };
        let json = serde_json::to_vec(&request).unwrap();
        let decoded: UploadRequest = serde_json::from_slice(&json).unwrap();
        assert_eq!(decoded.source, source);
        assert_eq!(decoded.remote_name, b"\xff");
    }

    #[test]
    fn local_folder_scan_detects_directories_and_skips_links() {
        use rustix::fs::{self as unix, Mode, OFlags};
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let filename = "name";
        fs::write(root.path().join(filename), b"file").unwrap();
        fs::create_dir(root.path().join("folder")).unwrap();
        symlink("folder", root.path().join("link")).unwrap();
        let dir = unix::open(
            root.path(),
            OFlags::RDONLY | OFlags::DIRECTORY,
            Mode::empty(),
        )
        .unwrap();
        let entries = list_local_directory(&dir, 3).unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| matches!(entry, LocalChild::File { name, .. } if name == b"name"))
        );
        assert!(
            entries.iter().any(
                |entry| matches!(entry, LocalChild::Directory { name, .. } if name == b"folder")
            )
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| matches!(entry, LocalChild::Skipped))
                .count(),
            1
        );
        assert!(list_local_directory(&dir, 2).is_err());
    }

    #[test]
    fn local_stage_reports_cleanup_failure_without_removing_other_files() {
        use rustix::fs::{self as unix, Mode, OFlags};
        let root = tempfile::tempdir().unwrap();
        let stage_path = root.path().join("stage");
        fs::create_dir(&stage_path).unwrap();
        fs::write(stage_path.join("item"), b"stage").unwrap();
        fs::write(stage_path.join("other"), b"preserve").unwrap();
        let open_dir = |path: &Path| {
            unix::open(path, OFlags::RDONLY | OFlags::DIRECTORY, Mode::empty()).unwrap()
        };
        let mut stage = LocalStage {
            parent: open_dir(root.path()),
            directory: open_dir(&stage_path),
            file: File::open(stage_path.join("item")).unwrap(),
            name: "stage".into(),
            published: false,
        };
        assert!(stage.cleanup().is_err());
        assert_eq!(fs::read(stage_path.join("other")).unwrap(), b"preserve");
    }
}

/// Result of downloading one regular remote file to a local directory.
#[derive(Debug)]
pub enum DownloadStatus {
    Published { bytes: u64 },
    Cancelled,
    Conflict,
}

struct LocalStage {
    parent: rustix::fd::OwnedFd,
    directory: rustix::fd::OwnedFd,
    file: File,
    name: String,
    published: bool,
}

impl Drop for LocalStage {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

impl LocalStage {
    fn cleanup(&mut self) -> io::Result<()> {
        use rustix::fs::{self as unix, AtFlags};
        if !self.published {
            let open = unix::fstat(&self.file).map_err(io::Error::from)?;
            match unix::statat(&self.directory, "item", AtFlags::SYMLINK_NOFOLLOW) {
                Ok(current) if open.st_dev == current.st_dev && open.st_ino == current.st_ino => {
                    unix::unlinkat(&self.directory, "item", AtFlags::empty())
                        .map_err(io::Error::from)?;
                }
                Err(rustix::io::Errno::NOENT) => {}
                Ok(_) => return Err(io::Error::other("staged file was replaced")),
                Err(error) => return Err(error.into()),
            }
        }
        let open = unix::fstat(&self.directory).map_err(io::Error::from)?;
        match unix::statat(&self.parent, self.name.as_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(current) if open.st_dev == current.st_dev && open.st_ino == current.st_ino => {
                unix::unlinkat(&self.parent, self.name.as_str(), AtFlags::REMOVEDIR)
                    .map_err(io::Error::from)?;
            }
            Err(rustix::io::Errno::NOENT) => {}
            Ok(_) => return Err(io::Error::other("staging directory was replaced")),
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}

/// Download a single file to an exclusively created local stage, then publish
/// it with a descriptor-relative no-replace rename.
pub async fn download_file(
    session: &RemoteSession,
    remote_path: Vec<u8>,
    destination: PathBuf,
    control: impl Into<TransferControl>,
    progress: impl Fn(u64),
) -> io::Result<DownloadStatus> {
    let control = control.into();
    use rustix::fs::{self as unix, Mode, OFlags};
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination has no parent"))?
        .to_owned();
    let name = destination
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination has no name"))?
        .to_owned();
    let parent_copy = parent.clone();
    let directory = tokio::task::spawn_blocking(move || {
        unix::open(
            parent_copy,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)
    })
    .await
    .map_err(io::Error::other)??;
    download_file_in_dir(
        session,
        remote_path,
        parent,
        name,
        directory,
        control,
        progress,
    )
    .await
}

async fn download_file_in_dir(
    session: &RemoteSession,
    remote_path: Vec<u8>,
    parent: PathBuf,
    name: std::ffi::OsString,
    directory: rustix::fd::OwnedFd,
    control: TransferControl,
    progress: impl Fn(u64),
) -> io::Result<DownloadStatus> {
    use russh_sftp::{client::error::Error as SftpError, protocol::StatusCode};
    use rustix::{
        fd::AsFd,
        fs::{self as unix, Mode, OFlags, RenameFlags},
    };
    use std::os::unix::ffi::OsStrExt;

    if !remote_path.starts_with(b"/") || remote_path.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid remote source",
        ));
    }
    if !component(name.as_bytes()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid destination name",
        ));
    }
    let stage_parent_path = parent.clone();
    let (directory, stage_directory, identity, mut stage_file, stage_name) =
        tokio::task::spawn_blocking(move || {
            let dir = directory;
            let metadata = File::from(dir.try_clone()?).metadata()?;
            let mut random = [0u8; 16];
            File::open("/dev/urandom")?.read_exact(&mut random)?;
            let mut stage = String::from(".electro-goose-download-");
            for byte in random {
                use std::fmt::Write as _;
                write!(&mut stage, "{byte:02x}").map_err(io::Error::other)?;
            }
            unix::mkdirat(&dir, stage.as_str(), Mode::from_raw_mode(0o700))
                .map_err(io::Error::from)?;
            let staged = unix::statat(&dir, stage.as_str(), unix::AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| {
                    io::Error::other(format!(
                        "could not inspect stage {}: {error}",
                        stage_parent_path.join(&stage).display()
                    ))
                })?;
            let stage_dir = unix::openat(
                &dir,
                stage.as_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| {
                io::Error::other(format!(
                    "could not open stage {}: {error}",
                    stage_parent_path.join(&stage).display()
                ))
            })?;
            let opened = unix::fstat(&stage_dir).map_err(io::Error::from)?;
            if staged.st_dev != opened.st_dev || staged.st_ino != opened.st_ino {
                return Err(io::Error::other(format!(
                    "staging directory changed at {}",
                    stage_parent_path.join(&stage).display()
                )));
            }
            let fd = unix::openat(
                &stage_dir,
                "item",
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map_err(io::Error::from)?;
            Ok::<_, io::Error>((
                dir,
                stage_dir,
                crate::media::DirectoryIdentity::from_metadata(&metadata),
                File::from(fd),
                stage,
            ))
        })
        .await
        .map_err(io::Error::other)??;
    let mut cleanup = LocalStage {
        parent: directory.try_clone()?,
        directory: stage_directory.try_clone()?,
        file: stage_file.try_clone()?,
        name: stage_name.clone(),
        published: false,
    };
    let cleanup_path = parent.join(&cleanup.name);
    let operation = async {
        let (sftp, _) = session.raw_sftp().await.map_err(io::Error::other)?;
        let source = rpc(sftp.lstat(remote_path.clone()))
            .await
            .map_err(io::Error::other)?
            .attrs;
        if !source.is_regular() || source.size.is_none() {
            return Err(io::Error::other(
                "remote source is not a regular file with a known size",
            ));
        }
        let handle = rpc(sftp.open(remote_path, OpenFlags::READ, FileAttributes::default()))
            .await
            .map_err(io::Error::other)?
            .handle;
        let opened = rpc(sftp.fstat(handle.clone()))
            .await
            .map_err(io::Error::other)?
            .attrs;
        if !same_remote(&source, &opened) {
            return Err(io::Error::other("remote source changed before download"));
        }
        let mut offset = 0u64;
        let result = loop {
            if control.checkpoint().await {
                break Ok(DownloadStatus::Cancelled);
            }
            let response =
                tokio::time::timeout(TIMEOUT, sftp.read(handle.clone(), offset, CHUNK as u32))
                    .await;
            let data = match response {
                Ok(Ok(data)) => data.data,
                Ok(Err(SftpError::Status(status))) if status.status_code == StatusCode::Eof => {
                    break Ok(DownloadStatus::Published { bytes: offset });
                }
                Ok(Err(error)) => break Err(io::Error::other(error)),
                Err(_) => {
                    break Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "SFTP read timed out",
                    ));
                }
            };
            if data.is_empty()
                || offset.saturating_add(data.len() as u64) > source.size.unwrap_or(0)
            {
                break Err(io::Error::other("unexpected remote file length"));
            }
            offset += data.len() as u64;
            stage_file = tokio::task::spawn_blocking(move || {
                stage_file.write_all(&data)?;
                Ok::<_, io::Error>(stage_file)
            })
            .await
            .map_err(io::Error::other)??;
            progress(offset);
        };
        let after = rpc(sftp.fstat(handle.clone()))
            .await
            .map(|value| value.attrs)
            .map_err(io::Error::other);
        let close = rpc(sftp.close(handle)).await.map_err(io::Error::other);
        let prepared = match (result, after, close) {
            (Ok(DownloadStatus::Published { .. }), Ok(after), Ok(_))
                if offset == source.size.unwrap_or(0) && same_remote(&source, &after) =>
            {
                Ok(true)
            }
            (Ok(DownloadStatus::Cancelled), _, _) => Ok(false),
            (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => Err(error),
            _ => Err(io::Error::other("remote source changed during download")),
        };
        control.checkpoint().await;
        tokio::task::spawn_blocking(move || {
            (|| {
                if !prepared? || control.is_cancelled() {
                    return Ok(DownloadStatus::Cancelled);
                }
                stage_file.sync_all()?;
                let current = fs::metadata(&parent)?;
                if crate::media::DirectoryIdentity::from_metadata(&current) != identity {
                    return Err(io::Error::other("destination directory changed"));
                }
                let opened = unix::fstat(&stage_file).map_err(io::Error::from)?;
                let staged =
                    unix::statat(&stage_directory, "item", unix::AtFlags::SYMLINK_NOFOLLOW)
                        .map_err(io::Error::from)?;
                if opened.st_dev != staged.st_dev || opened.st_ino != staged.st_ino {
                    return Err(io::Error::other("download stage changed"));
                }
                match unix::renameat_with(
                    stage_directory.as_fd(),
                    "item",
                    directory.as_fd(),
                    &name,
                    RenameFlags::NOREPLACE,
                ) {
                    Ok(()) => Ok(DownloadStatus::Published { bytes: offset }),
                    Err(error) if error == rustix::io::Errno::EXIST => Ok(DownloadStatus::Conflict),
                    Err(error) => Err(error.into()),
                }
            })()
        })
        .await
        .map_err(io::Error::other)?
    }
    .await;
    cleanup.published = matches!(operation, Ok(DownloadStatus::Published { .. }));
    let cleanup_result = tokio::task::spawn_blocking(move || cleanup.cleanup())
        .await
        .map_err(io::Error::other)?;
    match (operation, cleanup_result) {
        (result, Ok(())) => result,
        (result, Err(error)) => Err(io::Error::other(format!(
            "{result:?}; could not clean staging at {}: {error}",
            cleanup_path.display()
        ))),
    }
}

fn same_remote(first: &FileAttributes, second: &FileAttributes) -> bool {
    first.is_regular()
        && second.is_regular()
        && first.size.is_some()
        && first.size == second.size
        && first.mtime == second.mtime
}

/// Why a folder stopped. Preserve per-file status and recovery information.
#[derive(Debug)]
pub enum FolderUploadIssue {
    Cancelled,
    Failed(String),
    File { path: PathBuf, status: UploadStatus },
}

/// Outcome for a folder upload. Successfully published children remain in the
/// remote folder if a later child fails or cancellation is requested.
#[derive(Debug)]
pub struct FolderUploadResult {
    pub copied_files: usize,
    pub created_directories: usize,
    pub skipped_entries: usize,
    pub incomplete: Option<FolderUploadIssue>,
    pub warnings: Vec<String>,
}

enum LocalChild {
    Directory {
        name: Vec<u8>,
        fd: rustix::fd::OwnedFd,
    },
    File {
        name: Vec<u8>,
        identity: FileIdentity,
    },
    Skipped,
}

fn list_local_directory(
    directory: &rustix::fd::OwnedFd,
    remaining: usize,
) -> io::Result<Vec<LocalChild>> {
    use rustix::{
        fd::AsFd,
        fs::{self as unix, AtFlags, Dir, FileType, Mode, OFlags},
    };
    let mut reader = Dir::read_from(directory.as_fd()).map_err(io::Error::from)?;
    let mut result = Vec::new();
    let mut opened_directories = 0usize;
    while let Some(entry) = reader.read() {
        let entry = entry.map_err(io::Error::from)?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        if result.len() >= remaining {
            return Err(io::Error::other("folder entry limit exceeded"));
        }
        let name_os = std::ffi::OsStr::from_bytes(name);
        let inspect_error = |error: rustix::io::Errno| {
            let error = io::Error::from(error);
            io::Error::new(
                error.kind(),
                format!("{}: {error}", Path::new(name_os).display()),
            )
        };
        let stat =
            unix::statat(directory, name_os, AtFlags::SYMLINK_NOFOLLOW).map_err(inspect_error)?;
        let entry = match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => {
                if opened_directories >= 64 {
                    return Err(io::Error::other(format!(
                        "{}: too many subdirectories in one folder",
                        Path::new(name_os).display()
                    )));
                }
                let fd = unix::openat(
                    directory,
                    name_os,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(inspect_error)?;
                let open = unix::fstat(&fd).map_err(inspect_error)?;
                if stat.st_dev != open.st_dev || stat.st_ino != open.st_ino {
                    return Err(io::Error::other(format!(
                        "{}: source directory changed",
                        Path::new(name_os).display()
                    )));
                }
                opened_directories += 1;
                LocalChild::Directory {
                    name: name.to_vec(),
                    fd,
                }
            }
            FileType::RegularFile => {
                let fd = unix::openat(
                    directory,
                    name_os,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(inspect_error)?;
                let file = File::from(fd);
                let metadata = file.metadata().map_err(|e| {
                    io::Error::new(e.kind(), format!("{}: {e}", Path::new(name_os).display()))
                })?;
                use std::os::unix::fs::MetadataExt;
                if stat.st_dev as u64 != metadata.dev() || stat.st_ino as u64 != metadata.ino() {
                    return Err(io::Error::other(format!(
                        "{}: source file changed",
                        Path::new(name_os).display()
                    )));
                }
                LocalChild::File {
                    name: name.to_vec(),
                    identity: FileIdentity::from_metadata(&metadata),
                }
            }
            _ => LocalChild::Skipped,
        };
        result.push(entry);
    }
    Ok(result)
}

fn folder_attributes() -> FileAttributes {
    FileAttributes {
        permissions: Some(0o755),
        ..Default::default()
    }
}

/// Create a standalone folder with the same mode as an uploaded directory.
pub async fn create_remote_folder(session: &RemoteSession, path: Vec<u8>) -> io::Result<()> {
    let (sftp, _) = session.raw_sftp().await.map_err(io::Error::other)?;
    sftp.mkdir(path, folder_attributes())
        .await
        .map_err(io::Error::other)?;
    Ok(())
}

async fn make_remote_directory(
    sftp: &RawSftpSession,
    request: &UploadRequest,
    journal_directory: &Path,
) -> io::Result<(Vec<u8>, Option<String>)> {
    if !request.remote_directory.starts_with(b"/")
        || request.remote_directory.contains(&0)
        || !component(&request.remote_name)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid remote directory name",
        ));
    }
    let target = join(&request.remote_directory, &request.remote_name);
    let journal_dir = journal_directory.to_owned();
    let journal = tokio::task::spawn_blocking(move || {
        let file = tempfile::Builder::new()
            .prefix("mkdir-")
            .tempfile_in(journal_dir)?;
        let (_, path) = file.keep().map_err(|error| error.error)?;
        Ok::<_, io::Error>(path)
    })
    .await
    .map_err(io::Error::other)??;
    let state = Recovery {
        version: 1,
        request: request.clone(),
        stage: Vec::new(),
        target: target.clone(),
        phase: String::new(),
    };
    record(&journal, &state, "creating_directory").await?;
    let created = tokio::time::timeout(TIMEOUT, sftp.mkdir(target.clone(), folder_attributes()))
        .await
        .unwrap_or(Err(russh_sftp::client::error::Error::Timeout));
    if let Err(error) = created {
        // OpenSSH reports a name collision as a generic SFTP v3 failure.
        // Inspect only after a definite rejection. Never merge into that tree.
        if matches!(&error, russh_sftp::client::error::Error::Status(status)
            if status.status_code == russh_sftp::protocol::StatusCode::Failure)
            && rpc(sftp.lstat(target.clone())).await.is_ok()
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "destination {} already exists · no files replaced · recovery record {}",
                    String::from_utf8_lossy(&target),
                    journal.display()
                ),
            ));
        }
        return Err(io::Error::other(format!(
            "create remote folder {}: {error}; recovery record {}",
            String::from_utf8_lossy(&target),
            journal.display()
        )));
    }
    if let Err(error) = record(&journal, &state, "directory_created").await {
        return Ok((
            target,
            Some(format!(
                "folder created but recovery update failed: {error}; record {}",
                journal.display()
            )),
        ));
    }
    let journal_for_error = journal.clone();
    let cleanup = tokio::task::spawn_blocking(move || fs::remove_file(journal)).await;
    let warning = match cleanup {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!(
            "folder created but recovery cleanup failed: {error}; record {}",
            journal_for_error.display()
        )),
        Err(error) => Some(format!(
            "folder created but recovery cleanup failed: {error}; record {}",
            journal_for_error.display()
        )),
    };
    Ok((target, warning))
}

/// Upload a folder tree. Directory enumeration uses held no-follow directory
/// handles. Unsupported entries are counted and left at the source.
pub async fn upload_directory(
    session: &RemoteSession,
    request: UploadRequest,
    expected_source: crate::media::DirectoryIdentity,
    recovery_directory: &Path,
    control: impl Into<TransferControl>,
    progress: impl UploadProgress,
) -> io::Result<FolderUploadResult> {
    UploadBatch::new(
        session,
        crate::settings::Settings::default().sftp_upload_batch_size,
    )
    .directory(
        request,
        expected_source,
        recovery_directory,
        control.into(),
        progress,
    )
    .await
}

#[derive(Default)]
struct FolderMeter {
    bytes: std::sync::atomic::AtomicU64,
    syncing: std::sync::atomic::AtomicUsize,
}

struct ChildMeter<'a, P> {
    total: &'a FolderMeter,
    progress: &'a P,
    offset: std::sync::atomic::AtomicU64,
}

// All child futures are polled together in the same task. Only the totals
// are shared, and callbacks receive cumulative offsets for the whole tree.
impl<P: UploadProgress> UploadProgress for ChildMeter<'_, P> {
    fn bytes(&self, bytes: u64) {
        let delta = bytes - self.offset.swap(bytes, Ordering::Relaxed);
        let previous = self.total.bytes.fetch_add(delta, Ordering::Relaxed);
        self.progress.bytes(previous + delta);
    }

    fn syncing(&self, active: bool) {
        let count = &self.total.syncing;
        if active && count.fetch_add(1, Ordering::Relaxed) == 0 {
            self.progress.syncing(true);
        } else if !active && count.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.progress.syncing(false);
        }
    }
}

impl UploadBatch<'_> {
    pub async fn directory(
        &mut self,
        request: UploadRequest,
        expected_source: crate::media::DirectoryIdentity,
        recovery_directory: &Path,
        control: TransferControl,
        progress: impl UploadProgress,
    ) -> io::Result<FolderUploadResult> {
        use rustix::fs::{self as unix, Mode, OFlags};
        if control.checkpoint().await {
            return Ok(FolderUploadResult {
                copied_files: 0,
                created_directories: 0,
                skipped_entries: 0,
                incomplete: Some(FolderUploadIssue::Cancelled),
                warnings: Vec::new(),
            });
        }
        self.channels(1).await?;
        let path = request.source.clone();
        let root = tokio::task::spawn_blocking(move || {
            let directory = unix::open(
                path,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| io::Error::other(format!("open local folder: {}", io::Error::from(e))))?;
            let metadata = File::from(directory.try_clone()?).metadata()?;
            if crate::media::DirectoryIdentity::from_metadata(&metadata) != expected_source {
                return Err(io::Error::other("source directory changed before upload"));
            }
            Ok::<_, io::Error>(directory)
        })
        .await
        .map_err(io::Error::other)??;
        if control.checkpoint().await {
            return Ok(FolderUploadResult {
                copied_files: 0,
                created_directories: 0,
                skipped_entries: 0,
                incomplete: Some(FolderUploadIssue::Cancelled),
                warnings: Vec::new(),
            });
        }
        let (remote_root, warning) =
            make_remote_directory(&self.channels[0].sftp, &request, recovery_directory).await?;
        let mut outcome = FolderUploadResult {
            copied_files: 0,
            created_directories: 1,
            skipped_entries: 0,
            incomplete: None,
            warnings: warning.into_iter().collect(),
        };
        let mut queue =
            std::collections::VecDeque::from([(root, request.source.clone(), remote_root, 0usize)]);
        let total = FolderMeter::default();
        let mut visited = 0usize;
        while let Some((directory, local, remote, depth)) = queue.pop_front() {
            if control.checkpoint().await {
                outcome.incomplete = Some(FolderUploadIssue::Cancelled);
                break;
            }
            let remaining = 10000usize.saturating_sub(visited);
            let entries =
                tokio::task::spawn_blocking(move || list_local_directory(&directory, remaining))
                    .await
                    .map_err(io::Error::other)
                    .and_then(|result| result);
            let entries = match entries {
                Ok(entries) => entries,
                Err(error) => {
                    outcome.incomplete = Some(FolderUploadIssue::Failed(format!(
                        "scan local folder {}: {error}",
                        local.display()
                    )));
                    break;
                }
            };
            visited += entries.len();
            let mut files = Vec::new();
            for entry in entries {
                if control.checkpoint().await {
                    outcome.incomplete = Some(FolderUploadIssue::Cancelled);
                    break;
                }
                match entry {
                    LocalChild::Skipped => outcome.skipped_entries += 1,
                    LocalChild::Directory { name, fd } => {
                        let mut child = request.clone();
                        child.source = local.join(std::ffi::OsStr::from_bytes(&name));
                        child.remote_directory = remote.clone();
                        child.remote_name = name;
                        if depth >= 128 || queue.len() >= 256 {
                            let reason = if depth >= 128 {
                                "folder depth limit exceeded"
                            } else {
                                "too many pending source directories"
                            };
                            outcome.incomplete = Some(FolderUploadIssue::Failed(format!(
                                "{}: {reason}",
                                child.source.display()
                            )));
                            break;
                        }
                        match make_remote_directory(
                            &self.channels[0].sftp,
                            &child,
                            recovery_directory,
                        )
                        .await
                        {
                            Ok((target, warning)) => {
                                outcome.created_directories += 1;
                                outcome.warnings.extend(warning);
                                queue.push_back((fd, child.source, target, depth + 1));
                            }
                            Err(error) => {
                                outcome.incomplete = Some(FolderUploadIssue::Failed(format!(
                                    "{}: {error}",
                                    child.source.display()
                                )));
                                break;
                            }
                        }
                    }
                    LocalChild::File { name, identity } => {
                        let mut child = request.clone();
                        child.source = local.join(std::ffi::OsStr::from_bytes(&name));
                        child.remote_directory = remote.clone();
                        child.remote_name = name;
                        files.push((child, identity));
                    }
                }
            }
            let mut files = files.into_iter();
            while outcome.incomplete.is_none() && files.len() > 0 {
                if control.checkpoint().await {
                    outcome.incomplete = Some(FolderUploadIssue::Cancelled);
                    break;
                }
                // The root channel is already open, so growth is best effort.
                let channels = self.channels(files.len()).await?;
                let jobs =
                    channels
                        .iter()
                        .zip(files.by_ref())
                        .map(|(channel, (child, identity))| {
                            let path = child.source.clone();
                            let meter = ChildMeter {
                                total: &total,
                                progress: &progress,
                                offset: Default::default(),
                            };
                            let upload = channel.upload(
                                child,
                                identity,
                                recovery_directory,
                                control.clone(),
                                meter,
                            );
                            async move { (path, upload.await) }
                        });
                // Drain the entire batch even on failure so every stage has a
                // known result and all successful siblings are counted.
                for (path, result) in futures::future::join_all(jobs).await {
                    let issue = match result {
                        Ok(UploadStatus::Published {
                            cleanup_warning, ..
                        }) => {
                            outcome.copied_files += 1;
                            if let Some(error) = cleanup_warning {
                                outcome
                                    .warnings
                                    .push(format!("{}: {error}", path.display()));
                            }
                            continue;
                        }
                        Ok(status) => FolderUploadIssue::File { path, status },
                        Err(error) => {
                            FolderUploadIssue::Failed(format!("{}: {error}", path.display()))
                        }
                    };
                    if outcome.incomplete.is_none() {
                        outcome.incomplete = Some(issue);
                    } else {
                        outcome
                            .warnings
                            .push(format!("Additional upload issue: {issue:?}"));
                    }
                }
            }
            if outcome.incomplete.is_some() {
                break;
            }
        }
        Ok(outcome)
    }
}

/// Summary of a successfully published folder download.
#[derive(Debug)]
pub struct FolderDownloadResult {
    pub copied_files: usize,
    pub skipped_entries: usize,
    pub status: DownloadStatus,
    pub staging_leftover: Option<PathBuf>,
}

/// Download a remote folder into a private local stage and publish the tree
/// atomically with no replacement after all readable children are copied.
pub async fn download_directory(
    session: &RemoteSession,
    remote_path: Vec<u8>,
    destination: PathBuf,
    control: impl Into<TransferControl>,
    progress: impl Fn(u64),
) -> io::Result<FolderDownloadResult> {
    let control = control.into();
    use rustix::{
        fd::AsFd,
        fs::{self as unix, Mode, OFlags, RenameFlags},
    };
    use std::os::unix::ffi::OsStringExt;
    if !remote_path.starts_with(b"/") || remote_path.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid remote folder",
        ));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination has no parent"))?
        .to_owned();
    let name = destination
        .file_name()
        .filter(|name| component(name.as_bytes()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid destination name"))?
        .to_owned();
    let (sftp, _) = session.raw_sftp().await.map_err(io::Error::other)?;
    let metadata = rpc(sftp.lstat(remote_path.clone()))
        .await
        .map_err(io::Error::other)?
        .attrs;
    if !metadata.is_dir() {
        return Err(io::Error::other("remote source is not a directory"));
    }
    let parent_copy = parent.clone();
    let (directory, container_fd, stage_fd, identity, stage_identity, stage) =
        tokio::task::spawn_blocking(move || {
            let dir = unix::open(
                &parent_copy,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io::Error::from)?;
            let metadata = File::from(dir.try_clone()?).metadata()?;
            let mut random = [0u8; 16];
            File::open("/dev/urandom")?.read_exact(&mut random)?;
            let mut stage_name = String::from(".electro-goose-download-");
            for byte in random {
                use std::fmt::Write as _;
                write!(&mut stage_name, "{byte:02x}").map_err(io::Error::other)?;
            }
            unix::mkdirat(&dir, stage_name.as_str(), Mode::from_raw_mode(0o700))
                .map_err(io::Error::from)?;
            let stage = parent_copy.join(&stage_name);
            let stage_fd = unix::openat(
                &dir,
                stage_name.as_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| {
                io::Error::other(format!("could not open stage {}: {error}", stage.display()))
            })?;
            unix::mkdirat(&stage_fd, "item", Mode::from_raw_mode(0o700)).map_err(|error| {
                io::Error::other(format!(
                    "could not create folder in {}: {error}",
                    stage.display()
                ))
            })?;
            let item_fd = unix::openat(
                &stage_fd,
                "item",
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| {
                io::Error::other(format!(
                    "could not open folder in {}: {error}",
                    stage.display()
                ))
            })?;
            let stage_identity = crate::media::DirectoryIdentity::from_metadata(
                &File::from(item_fd.try_clone()?).metadata()?,
            );
            let opened = unix::fstat(&dir).map_err(io::Error::from)?;
            let current = unix::stat(&parent_copy).map_err(io::Error::from)?;
            if opened.st_dev != current.st_dev || opened.st_ino != current.st_ino {
                return Err(io::Error::other(format!(
                    "destination directory changed; stage at {}",
                    stage.display()
                )));
            }
            Ok::<_, io::Error>((
                dir,
                stage_fd,
                item_fd,
                crate::media::DirectoryIdentity::from_metadata(&metadata),
                stage_identity,
                stage,
            ))
        })
        .await
        .map_err(io::Error::other)??;
    let mut summary = FolderDownloadResult {
        copied_files: 0,
        skipped_entries: 0,
        status: DownloadStatus::Cancelled,
        staging_leftover: Some(stage.clone()),
    };
    let retained_path = stage.clone();
    let work = async {
        let mut pending =
            std::collections::VecDeque::from([(remote_path, stage.join("item"), stage_fd, 0usize)]);
        let mut transferred = 0u64;
        let mut visited = 0usize;
        while let Some((remote, local, local_fd, depth)) = pending.pop_front() {
            if control.checkpoint().await {
                return Ok(summary);
            }
            let attrs = rpc(sftp.lstat(remote.clone()))
                .await
                .map_err(io::Error::other)?
                .attrs;
            if !attrs.is_dir() {
                return Err(io::Error::other("remote directory changed"));
            }
            let entries = session
                .list_directory(remote.clone(), 10000usize.saturating_sub(visited))
                .await
                .map_err(io::Error::other)?;
            visited += entries.len();
            for entry in entries {
                if control.checkpoint().await {
                    return Ok(summary);
                }
                let bytes = entry.filename.as_bytes();
                if !component(bytes) {
                    return Err(io::Error::other("invalid remote filename"));
                }
                let child_remote = join(&remote, bytes);
                let child_name = std::ffi::OsString::from_vec(bytes.to_vec());
                let child_local = local.join(&child_name);
                if entry.attrs.is_dir() {
                    if depth >= 128 {
                        return Err(io::Error::other("folder depth limit exceeded"));
                    }
                    let parent_fd = local_fd.try_clone()?;
                    let name_for_create = child_name.clone();
                    let child_fd = tokio::task::spawn_blocking(move || {
                        unix::mkdirat(&parent_fd, &name_for_create, Mode::from_raw_mode(0o700))
                            .map_err(io::Error::from)?;
                        unix::openat(
                            &parent_fd,
                            &name_for_create,
                            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                            Mode::empty(),
                        )
                        .map_err(io::Error::from)
                    })
                    .await
                    .map_err(io::Error::other)??;
                    pending.push_back((child_remote, child_local, child_fd, depth + 1));
                } else if entry.attrs.is_regular() {
                    match download_file_in_dir(
                        session,
                        child_remote,
                        local.clone(),
                        child_name,
                        local_fd.try_clone()?,
                        control.clone(),
                        |offset| progress(transferred.saturating_add(offset)),
                    )
                    .await?
                    {
                        DownloadStatus::Published { bytes } => {
                            transferred = transferred.saturating_add(bytes);
                            summary.copied_files += 1
                        }
                        DownloadStatus::Cancelled => return Ok(summary),
                        DownloadStatus::Conflict => {
                            return Err(io::Error::new(
                                io::ErrorKind::AlreadyExists,
                                "destination name collision in folder",
                            ));
                        }
                    }
                } else {
                    summary.skipped_entries += 1;
                }
            }
        }
        control.checkpoint().await;
        let (status, cleaned) = tokio::task::spawn_blocking(move || {
            if control.is_cancelled() {
                return Ok((DownloadStatus::Cancelled, false));
            }
            if crate::media::DirectoryIdentity::from_metadata(&fs::metadata(&parent)?) != identity {
                return Err(io::Error::other("destination directory changed"));
            }
            let stage_opened = unix::openat(
                &container_fd,
                "item",
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io::Error::from)?;
            let opened_metadata = File::from(stage_opened).metadata()?;
            if crate::media::DirectoryIdentity::from_metadata(&opened_metadata) != stage_identity {
                return Err(io::Error::other("staging directory changed"));
            }
            match unix::renameat_with(
                container_fd.as_fd(),
                "item",
                directory.as_fd(),
                &name,
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => {
                    let cleaned = if let Some(stage_name) = stage.file_name()
                        && let (Ok(open), Ok(current)) = (
                            unix::fstat(&container_fd),
                            unix::statat(&directory, stage_name, unix::AtFlags::SYMLINK_NOFOLLOW),
                        )
                        && open.st_dev == current.st_dev
                        && open.st_ino == current.st_ino
                    {
                        unix::unlinkat(&directory, stage_name, unix::AtFlags::REMOVEDIR).is_ok()
                    } else {
                        false
                    };
                    Ok((DownloadStatus::Published { bytes: transferred }, cleaned))
                }
                Err(error) if error == rustix::io::Errno::EXIST => {
                    Ok((DownloadStatus::Conflict, false))
                }
                Err(error) => Err(error.into()),
            }
        })
        .await
        .map_err(io::Error::other)??;
        summary.status = status;
        if cleaned {
            summary.staging_leftover = None;
        }
        Ok(summary)
    }
    .await;
    work.map_err(|error: io::Error| {
        io::Error::new(
            error.kind(),
            format!(
                "{error}; staging folder retained at {}",
                retained_path.display()
            ),
        )
    })
}

/// Hash an explicitly requested listed file. No remote commands or staging files.
pub async fn comparison_digest(
    session: &RemoteSession,
    entry: &crate::remote_workspace::RemoteEntry,
) -> Result<[u8; 32], String> {
    let (sftp, _channel) = session.raw_sftp().await.map_err(|e| e.to_string())?;
    remote_digest(&sftp, entry, &TransferControl::default()).await
}

async fn remote_digest(
    sftp: &RawSftpSession,
    entry: &crate::remote_workspace::RemoteEntry,
    control: &TransferControl,
) -> Result<[u8; 32], String> {
    use sha2::{Digest, Sha256};
    let path = entry.path.as_bytes().to_vec();
    let before = rpc(sftp.lstat(path.clone())).await?.attrs;
    if !before.is_regular() || before.size != entry.size || before.mtime != entry.modified {
        return Err("File changed since listing".into());
    }
    let size = before.size.ok_or("Unknown file size")?;
    let handle = rpc(sftp.open(path.clone(), OpenFlags::READ, FileAttributes::default()))
        .await?
        .handle;
    let result = async {
        let mut hash = Sha256::new();
        let mut offset = 0;
        if !same_remote(&before, &rpc(sftp.fstat(handle.clone())).await?.attrs) {
            return Err("File changed before reading".into());
        }
        while offset < size {
            if control.is_cancelled() {
                return Err("Cancelled".into());
            }
            let data = rpc(sftp.read(
                handle.clone(),
                offset,
                (size - offset).min(CHUNK as u64) as u32,
            ))
            .await?
            .data;
            if data.is_empty() || data.len() as u64 > size - offset {
                return Err("Unexpected remote length".into());
            }
            hash.update(&data);
            offset += data.len() as u64;
        }
        if !same_remote(&before, &rpc(sftp.fstat(handle.clone())).await?.attrs)
            || !same_remote(&before, &rpc(sftp.lstat(path)).await?.attrs)
        {
            return Err("File changed while reading".into());
        }
        Ok(hash.finalize().into())
    }
    .await;
    rpc(sftp.close(handle)).await?;
    result
}
