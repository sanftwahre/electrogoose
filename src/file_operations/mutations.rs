#[cfg(any(target_os = "macos", target_os = "linux"))]
mod archive;
mod media;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod transfer;
#[cfg(target_os = "macos")]
mod trash;

use super::{FileHistory, OperationError, PROGRESS_INTERVAL, at};
use crate::media::DirectoryIdentity;
pub use media::{MediaCopyRequest, MediaMutationOutcome, MediaUndoRecord};
use std::{
    ffi::{OsStr, OsString},
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task,
};

const LOG_INTERVAL: Duration = Duration::from_secs(1);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A single filesystem change. Transfer destinations are exact paths, including the new name.
/// An existing destination is a conflict. Use `Trash` for recoverable removal on macOS.
#[derive(Debug)]
pub enum FileMutation {
    Archive {
        sources: Vec<PathBuf>,
        destination: PathBuf,
        options: crate::archive::ArchiveOptions,
    },
    Copy {
        source: PathBuf,
        destination: PathBuf,
    },
    Move {
        source: PathBuf,
        destination: PathBuf,
    },
    Rename {
        source: PathBuf,
        name: OsString,
    },
    CreateDirectory {
        path: PathBuf,
    },
    Trash {
        path: PathBuf,
    },
    /// Permanently remove one entry, including a directory's contents.
    Delete {
        path: PathBuf,
    },
    CopyMedia(MediaCopyRequest),
    UndoMedia(MediaUndoRecord),
    RecoverMedia {
        destination: PathBuf,
        destination_directory: DirectoryIdentity,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MutationStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MutationPhase {
    Preparing,
    Recovering,
    Hashing,
    Copying,
    Publishing,
    Undoing,
}

/// Content bytes processed in the current phase. Regular-file copies report the expected
/// total. Folder copies report bytes across all files with an unknown total.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MutationProgress {
    pub status: MutationStatus,
    pub phase: MutationPhase,
    pub bytes_copied: u64,
    pub total_bytes: Option<u64>,
}

impl MutationProgress {
    /// Percentage of file content transferred, rounded down. The operation may still be flushing.
    pub fn percent_copied(self) -> Option<u8> {
        let total = self.total_bytes?;
        if total == 0 {
            return Some(100);
        }
        let copied = self.bytes_copied.min(total);
        Some((u128::from(copied) * 100 / u128::from(total)) as u8)
    }
}

/// The committed path (when available) and any issues after the change committed.
#[derive(Debug)]
pub struct MutationOutcome {
    pub path: Option<PathBuf>,
    pub cleanup_warning: Option<OperationError>,
    pub history_warning: Option<OperationError>,
    pub media: Option<MediaMutationOutcome>,
}

impl MutationOutcome {
    fn at(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            cleanup_warning: None,
            history_warning: None,
            media: None,
        }
    }
}

/// Observe one accepted mutation. Dropping the handle leaves it running.
pub struct MutationHandle {
    id: u64,
    cancelled: Arc<AtomicBool>,
    progress: watch::Receiver<MutationProgress>,
    result: oneshot::Receiver<Result<MutationOutcome, OperationError>>,
}

/// Request cancellation while another task awaits the mutation's result.
#[derive(Clone)]
pub struct MutationCancellation(Arc<AtomicBool>);

impl MutationCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl MutationHandle {
    /// Process-local ID used in the operation log.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn progress(&self) -> MutationProgress {
        *self.progress.borrow()
    }

    /// Wait for the next snapshot. Intermediate updates may coalesce.
    pub async fn next_progress(&mut self) -> Option<MutationProgress> {
        self.progress.changed().await.ok()?;
        Some(*self.progress.borrow_and_update())
    }

    /// Request cancellation before a mutation commits. Copies also check between chunks.
    /// An operation that passes its commit check can still complete successfully.
    pub fn cancel(&self) {
        self.cancellation().cancel();
    }

    pub fn cancellation(&self) -> MutationCancellation {
        MutationCancellation(self.cancelled.clone())
    }

    pub async fn result(self) -> Result<MutationOutcome, OperationError> {
        self.result.await.map_err(|_| OperationError::QueueClosed)?
    }
}

pub(super) struct QueuedMutation {
    pub(super) destination_folder: Option<(PathBuf, DirectoryIdentity)>,
    pub(super) expected: Option<super::ExpectedFile>,
    operation: FileMutation,
    reporter: Reporter,
    result: oneshot::Sender<Result<MutationOutcome, OperationError>>,
}

impl QueuedMutation {
    pub(super) fn new(operation: FileMutation) -> (Self, MutationHandle) {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let queued_at = Instant::now();
        let snapshot = MutationProgress {
            status: MutationStatus::Queued,
            phase: MutationPhase::Preparing,
            bytes_copied: 0,
            total_bytes: None,
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let (progress, progress_rx) = watch::channel(snapshot);
        let (result, result_rx) = oneshot::channel();
        let job = Self {
            destination_folder: None,
            expected: None,
            operation,
            reporter: Reporter {
                id,
                cancelled: cancelled.clone(),
                may_cancel: true,
                progress,
                snapshot,
                queued_at,
                last_update: queued_at,
                last_log: queued_at,
            },
            result,
        };
        let handle = MutationHandle {
            id,
            cancelled,
            progress: progress_rx,
            result: result_rx,
        };
        (job, handle)
    }
}

fn run_mutation(
    operation: FileMutation,
    reporter: &mut Reporter,
    history: Option<&FileHistory>,
) -> Result<MutationOutcome, OperationError> {
    let started = Instant::now();
    reporter.log(format_args!(
        "queued operation={:?} waited_ms={}",
        operation,
        reporter.queued_at.elapsed().as_millis(),
    ));
    let outcome = reporter.check_cancelled().and_then(|()| {
        reporter.set_status(MutationStatus::Running);
        reporter.log(format_args!("started"));
        let writer = history
            .filter(|_| !matches!(operation, FileMutation::RecoverMedia { .. }))
            .map(FileHistory::writer)
            .transpose();
        let mut outcome = execute(&operation, reporter)?;
        if !matches!(outcome.media, Some(MediaMutationOutcome::AlreadyExists)) {
            outcome.history_warning = match writer {
                Ok(Some(writer)) => writer.record(&operation, &outcome).err(),
                Ok(None) => None,
                Err(error) => Some(error),
            };
        }
        Ok(outcome)
    });
    let status = match &outcome {
        Ok(_) => MutationStatus::Completed,
        Err(OperationError::Cancelled) => MutationStatus::Cancelled,
        Err(_) => MutationStatus::Failed,
    };
    reporter.set_status(status);
    reporter.log(format_args!(
        "finished status={status:?} bytes_copied={} total_bytes={:?} elapsed_ms={} outcome={outcome:?}",
        reporter.snapshot.bytes_copied,
        reporter.snapshot.total_bytes,
        started.elapsed().as_millis(),
    ));
    outcome
}

pub(super) async fn run_queue(
    mut receiver: mpsc::Receiver<Vec<QueuedMutation>>,
    history: Option<FileHistory>,
) {
    while let Some(jobs) = receiver.recv().await {
        for QueuedMutation {
            expected,
            destination_folder,
            operation,
            mut reporter,
            result,
        } in jobs
        {
            let id = reporter.id;
            let progress = reporter.progress.clone();
            let history = history.clone();
            let outcome = task::spawn_blocking(move || {
                if let Some(expected) = expected
                    && let Err(error) = expected.verify(&operation)
                {
                    reporter.set_status(MutationStatus::Failed);
                    return Err(error);
                }
                if let Some((ancestor, identity)) = destination_folder {
                    reporter.check_cancelled()?;
                    if let FileMutation::Copy { destination, .. } = &operation {
                        prepare_destination(destination, &ancestor, identity)?;
                    }
                }
                run_mutation(operation, &mut reporter, history.as_ref())
            })
            .await
            .unwrap_or_else(|error| {
                progress.send_modify(|state| state.status = MutationStatus::Failed);
                write_log(id, format_args!("worker failed error={error:?}"));
                Err(OperationError::Worker(error))
            });
            let _ = result.send(outcome);
        }
    }
}

// Never follow a link inserted in place of a missing subfolder.
fn prepare_destination(
    destination: &Path,
    ancestor: &Path,
    identity: DirectoryIdentity,
) -> Result<(), OperationError> {
    let metadata = at(
        fs::symlink_metadata(ancestor),
        ancestor,
        "inspect destination",
    )?;
    if !metadata.is_dir() || DirectoryIdentity::from_metadata(&metadata) != identity {
        return invalid_path(ancestor, "destination changed since comparison");
    }
    let Some(relative) = destination
        .parent()
        .and_then(|p| p.strip_prefix(ancestor).ok())
    else {
        return invalid_path(destination, "outside destination folder");
    };
    let mut folder = ancestor.to_owned();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return invalid_path(destination, "invalid subfolder");
        };
        folder.push(name);
        match fs::create_dir(&folder) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if !at(fs::symlink_metadata(&folder), &folder, "inspect subfolder")?.is_dir() {
                    return invalid_path(&folder, "expected a directory");
                }
            }
            Err(error) => return at(Err(error), &folder, "create subfolder"),
        }
    }
    Ok(())
}

impl super::ExpectedFile {
    fn verify(&self, operation: &FileMutation) -> Result<(), OperationError> {
        let path = match operation {
            FileMutation::Copy { source: path, .. }
            | FileMutation::Trash { path }
            | FileMutation::Rename { source: path, .. } => path,
            _ => return Err(OperationError::Cancelled),
        };
        let Some(parent) = path.parent() else {
            return invalid_path(path, "missing parent");
        };
        let directory = at(fs::metadata(parent), parent, "recheck folder")?;
        let file = at(fs::symlink_metadata(path), path, "recheck file")?;
        if !file.is_file()
            || self.directory != DirectoryIdentity::from_metadata(&directory)
            || self.file != crate::media::FileIdentity::from_metadata(&file)
        {
            return invalid_path(path, "file or folder changed since preview");
        }
        Ok(())
    }
}

struct Reporter {
    id: u64,
    cancelled: Arc<AtomicBool>,
    may_cancel: bool,
    progress: watch::Sender<MutationProgress>,
    snapshot: MutationProgress,
    queued_at: Instant,
    last_update: Instant,
    last_log: Instant,
}

impl Reporter {
    fn check_cancelled(&self) -> Result<(), OperationError> {
        if self.may_cancel && self.cancelled.load(Ordering::Relaxed) {
            return Err(OperationError::Cancelled);
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn finish_cleanup<T>(&mut self, cleanup: impl FnOnce(&mut Self) -> T) -> T {
        let may_cancel = std::mem::replace(&mut self.may_cancel, false);
        let result = cleanup(self);
        self.may_cancel = may_cancel;
        result
    }

    fn set_status(&mut self, status: MutationStatus) {
        self.snapshot.status = status;
        self.progress.send_replace(self.snapshot);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn set_total(&mut self, bytes: u64) {
        self.phase(MutationPhase::Copying, Some(bytes));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn phase(&mut self, phase: MutationPhase, total: Option<u64>) {
        self.snapshot.phase = phase;
        self.snapshot.bytes_copied = 0;
        self.snapshot.total_bytes = total;
        self.progress.send_replace(self.snapshot);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn copied(&mut self, bytes: u64) {
        let first_chunk = self.snapshot.bytes_copied == 0;
        self.snapshot.bytes_copied = self.snapshot.bytes_copied.saturating_add(bytes);
        if first_chunk || self.last_update.elapsed() >= PROGRESS_INTERVAL {
            self.progress.send_replace(self.snapshot);
            self.last_update = Instant::now();
        }
        if first_chunk || self.last_log.elapsed() >= LOG_INTERVAL {
            let copied = self.snapshot.bytes_copied;
            match (self.snapshot.total_bytes, self.snapshot.percent_copied()) {
                (Some(total), Some(percent)) => self.log(format_args!(
                    "phase={:?} {percent}% ({copied}/{total} bytes)",
                    self.snapshot.phase
                )),
                _ => self.log(format_args!(
                    "phase={:?} {copied} bytes",
                    self.snapshot.phase
                )),
            }
            self.last_log = Instant::now();
        }
    }

    fn log(&self, event: fmt::Arguments<'_>) {
        write_log(self.id, event);
    }
}

fn write_log(id: u64, event: fmt::Arguments<'_>) {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let line = format!(
        "file_operation timestamp_ms={} id={id} {event}\n",
        timestamp.as_millis()
    );
    // A closed stderr must never interrupt a mutation or its cleanup.
    let _ = io::stderr().lock().write_all(line.as_bytes());
}

fn execute(
    operation: &FileMutation,
    reporter: &mut Reporter,
) -> Result<MutationOutcome, OperationError> {
    match operation {
        FileMutation::Archive {
            sources,
            destination,
            options,
        } => {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            return archive::run(sources, destination, options, reporter);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            return unsupported(destination, "archive");
        }
        FileMutation::Copy {
            source,
            destination,
        } => {
            validate_path(source)?;
            validate_path(destination)?;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            return transfer::copy(source, destination, reporter);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            return unsupported(destination, "copy");
        }
        FileMutation::Move {
            source,
            destination,
        } => move_entry(source, destination, reporter),
        FileMutation::Rename { source, name } => {
            if Path::new(name).file_name() != Some(name.as_os_str()) {
                return invalid_path(source, "a new name must be one filename");
            }
            let destination = source.with_file_name(name);
            move_entry(source, &destination, reporter)
        }
        FileMutation::CreateDirectory { path } => {
            validate_path(path)?;
            reporter.check_cancelled()?;
            at(fs::create_dir(path), path, "create folder")?;
            Ok(MutationOutcome::at(path.clone()))
        }
        FileMutation::Trash { path } => {
            validate_path(path)?;
            reporter.check_cancelled()?;
            #[cfg(target_os = "macos")]
            return trash::trash(path, reporter);
            #[cfg(not(target_os = "macos"))]
            return unsupported(path, "move to Trash");
        }
        FileMutation::Delete { path } => {
            validate_path(path)?;
            reporter.check_cancelled()?;
            let metadata = at(
                fs::symlink_metadata(path),
                path,
                "inspect item for deletion",
            )?;
            if metadata.is_dir() {
                at(
                    fs::remove_dir_all(path),
                    path,
                    "delete folder and its contents (some entries may already have been deleted)",
                )?;
            } else {
                at(fs::remove_file(path), path, "permanently delete")?;
            }
            Ok(MutationOutcome {
                path: None,
                cleanup_warning: None,
                history_warning: None,
                media: None,
            })
        }
        FileMutation::CopyMedia(request) => media::copy(request, reporter),
        FileMutation::UndoMedia(record) => media::undo(record, reporter),
        FileMutation::RecoverMedia {
            destination,
            destination_directory,
        } => media::recover(destination, destination_directory, reporter),
    }
}

fn move_entry(
    source: &Path,
    destination: &Path,
    reporter: &Reporter,
) -> Result<MutationOutcome, OperationError> {
    validate_path(source)?;
    validate_path(destination)?;
    reporter.check_cancelled()?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        transfer::move_entry(source, destination)?;
        Ok(MutationOutcome::at(destination.to_owned()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    unsupported(destination, "move or rename")
}

fn validate_path(path: &Path) -> Result<(), OperationError> {
    entry_name(path).map(|_| ())
}

fn entry_name(path: &Path) -> Result<&OsStr, OperationError> {
    // `file_name` by itself normalizes final slashes and `.` components. Require an
    // explicit final entry so a mutation can't resolve `link/` to the link's target.
    if let Some(name) = path.file_name().filter(|name| {
        path.as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
    }) {
        return Ok(name);
    }
    invalid_path(path, "the path must end in a filename")
}

#[cfg(test)]
mod tests;

fn invalid_path<T>(path: &Path, reason: &'static str) -> Result<T, OperationError> {
    at(
        Err(io::Error::new(io::ErrorKind::InvalidInput, reason)),
        path,
        "use path",
    )
}

#[cfg(not(target_os = "macos"))]
fn unsupported<T>(path: &Path, action: &'static str) -> Result<T, OperationError> {
    at(
        Err(io::Error::from(io::ErrorKind::Unsupported)),
        path,
        action,
    )
}
