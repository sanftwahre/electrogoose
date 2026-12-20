//! Bounded, asynchronous execution of filesystem requests outside the UI thread.

mod history;
mod mutations;
pub use history::{FileHistory, HistoryEntry, RecordedMutation, RecordedPath};
pub use mutations::{
    FileMutation, MediaCopyRequest, MediaMutationOutcome, MediaUndoRecord, MutationCancellation,
    MutationHandle, MutationOutcome, MutationPhase, MutationProgress, MutationStatus,
};

use crate::explorer::Entry;
use crate::media::{DirectoryIdentity, FileIdentity};
use std::{
    error::Error,
    ffi::OsStr,
    fmt, fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot, watch},
    task::{self, JoinSet},
};

const QUEUE_CAPACITY: usize = 64;
const CONCURRENT_OPERATIONS: usize = 2;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

/// Revalidate both identities on the mutation worker after preview and queueing.
#[derive(Debug)]
pub struct ExpectedFile {
    pub directory: DirectoryIdentity,
    pub file: FileIdentity,
}

/// A file reviewed in Diff Mode and the deepest existing destination folder.
pub struct ReviewedCopy {
    pub source: PathBuf,
    pub expected: ExpectedFile,
    pub destination: PathBuf,
    pub ancestor: PathBuf,
    pub ancestor_identity: DirectoryIdentity,
}

/// Instructions owned by a queued filesystem operation.
#[derive(Debug)]
pub enum FileOperation {
    ReadDirectory(PathBuf),
    /// Explicit sorts require the entire folder, across page boundaries.
    ReadSorted(PathBuf, crate::FileSort),
    /// Begin a bounded listing. An empty path resolves to the working directory.
    Browse(PathBuf, usize),
    Continue(DirectoryCursor),
    /// Browse the working directory, falling back to the filesystem root.
    ReadWorkingDirectory,
}

/// The latest status of an operation. A directory's total is unknown during a scan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OperationProgress {
    Queued,
    Running { entries_scanned: usize },
    Completed { entries_scanned: usize },
    Failed { entries_scanned: usize },
}

/// The result of reading a directory, including entries that could not be inspected.
#[derive(Debug)]
pub struct DirectoryRead {
    pub path: PathBuf,
    pub identity: DirectoryIdentity,
    pub entries: Vec<Entry>,
    pub unreadable_entries: usize,
    pub next: Option<DirectoryCursor>,
}

pub const PAGE_SIZE: usize = 192;

/// Single-owner continuation. No worker stays occupied between scroll events.
#[derive(Debug)]
pub struct DirectoryCursor {
    path: PathBuf,
    identity: DirectoryIdentity,
    directory: Option<fs::ReadDir>,
    runtime: Handle,
}

impl Drop for DirectoryCursor {
    fn drop(&mut self) {
        // Closing a directory on a mounted volume can block too.
        if let Some(directory) = self.directory.take() {
            self.runtime.spawn_blocking(move || drop(directory));
        }
    }
}

#[derive(Debug)]
pub enum OperationError {
    QueueFull,
    QueueClosed,
    OpenDirectory {
        path: PathBuf,
        source: io::Error,
    },
    Filesystem {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    Cleanup {
        failure: Box<OperationError>,
        cleanup: Box<OperationError>,
    },
    Worker(task::JoinError),
    Cancelled,
}

impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueFull => f.write_str("The file operation queue is full. Try again."),
            Self::QueueClosed => f.write_str("The file operation queue is unavailable."),
            Self::OpenDirectory { path, source } => {
                write!(f, "Could not open {}: {source}", path.display())
            }
            Self::Filesystem {
                action,
                path,
                source,
            } => {
                write!(f, "Could not {action} {}: {source}", path.display())
            }
            Self::Cleanup { failure, cleanup } => write!(f, "{failure} {cleanup}"),
            Self::Worker(error) => write!(f, "The file operation could not finish: {error}"),
            Self::Cancelled => f.write_str("The file operation was cancelled."),
        }
    }
}

impl Error for OperationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::OpenDirectory { source, .. } | Self::Filesystem { source, .. } => Some(source),
            Self::Cleanup { failure, .. } => Some(failure),
            Self::Worker(error) => Some(error),
            _ => None,
        }
    }
}

/// An accepted operation's progress and result. Dropping it abandons a directory scan.
pub struct OperationHandle {
    progress: watch::Receiver<OperationProgress>,
    result: oneshot::Receiver<Result<DirectoryRead, OperationError>>,
}

impl OperationHandle {
    pub fn progress(&self) -> OperationProgress {
        *self.progress.borrow()
    }

    /// Wait for the next published update. Intermediate updates may coalesce.
    pub async fn next_progress(&mut self) -> Option<OperationProgress> {
        self.progress.changed().await.ok()?;
        Some(*self.progress.borrow_and_update())
    }

    pub async fn result(mut self) -> Result<DirectoryRead, OperationError> {
        (&mut self.result)
            .await
            .map_err(|_| OperationError::QueueClosed)?
    }
}

/// Submit filesystem work to an application-owned Tokio runtime.
#[derive(Clone)]
pub struct FileOperationQueue {
    sender: mpsc::Sender<QueuedOperation>,
    mutations: mpsc::Sender<Vec<mutations::QueuedMutation>>,
}

impl FileOperationQueue {
    pub fn new(runtime: &Handle) -> Self {
        Self::with_history(runtime, None)
    }

    /// Send committed mutations to the supplied local history journal.
    pub fn with_history(runtime: &Handle, history: Option<FileHistory>) -> Self {
        let (sender, receiver) = mpsc::channel(QUEUE_CAPACITY);
        let (mutations, mutation_receiver) = mpsc::channel(QUEUE_CAPACITY);
        runtime.spawn(run_queue(receiver));
        runtime.spawn(mutations::run_queue(mutation_receiver, history));
        Self { sender, mutations }
    }

    /// Enqueue without waiting for a worker or for queue capacity.
    pub fn submit(&self, operation: FileOperation) -> Result<OperationHandle, OperationError> {
        let (progress, progress_rx) = watch::channel(OperationProgress::Queued);
        let (result, result_rx) = oneshot::channel();
        self.sender
            .try_send(QueuedOperation {
                operation,
                progress,
                result,
            })
            .map_err(queue_error)?;
        Ok(OperationHandle {
            progress: progress_rx,
            result: result_rx,
        })
    }

    /// Enqueue one mutation without blocking. Mutations run in order on a separate worker.
    pub fn submit_mutation(
        &self,
        mutation: FileMutation,
    ) -> Result<MutationHandle, OperationError> {
        let (job, handle) = mutations::QueuedMutation::new(mutation);
        self.mutations.try_send(vec![job]).map_err(queue_error)?;
        Ok(handle)
    }

    pub fn submit_reviewed_copy(
        &self,
        copy: ReviewedCopy,
    ) -> Result<MutationHandle, OperationError> {
        let (mut job, handle) = mutations::QueuedMutation::new(FileMutation::Copy {
            source: copy.source,
            destination: copy.destination,
        });
        job.expected = Some(copy.expected);
        job.destination_folder = Some((copy.ancestor, copy.ancestor_identity));
        self.mutations.try_send(vec![job]).map_err(queue_error)?;
        Ok(handle)
    }

    /// Run a previewed batch, rejecting any file that changed after the scan.
    pub fn submit_checked_mutations(
        &self,
        mutations: Vec<(FileMutation, ExpectedFile)>,
    ) -> Result<Vec<MutationHandle>, OperationError> {
        let slot = self.mutations.try_reserve().map_err(queue_error)?;
        let (jobs, handles) = mutations
            .into_iter()
            .map(|(mutation, expected)| {
                let (mut job, handle) = mutations::QueuedMutation::new(mutation);
                job.expected = Some(expected);
                (job, handle)
            })
            .unzip();
        slot.send(jobs);
        Ok(handles)
    }

    /// Enqueue an entire group in one slot. Each item runs in order and reports its own
    /// result. A failed item does not stop later items.
    pub fn submit_mutations(
        &self,
        mutations: Vec<FileMutation>,
    ) -> Result<Vec<MutationHandle>, OperationError> {
        if mutations.is_empty() {
            return Ok(Vec::new());
        }
        let slot = self.mutations.try_reserve().map_err(queue_error)?;
        let (jobs, handles) = mutations
            .into_iter()
            .map(mutations::QueuedMutation::new)
            .unzip();
        slot.send(jobs);
        Ok(handles)
    }
}

fn queue_error<T>(error: mpsc::error::TrySendError<T>) -> OperationError {
    match error {
        mpsc::error::TrySendError::Full(_) => OperationError::QueueFull,
        mpsc::error::TrySendError::Closed(_) => OperationError::QueueClosed,
    }
}

fn at<T, E: Into<io::Error>>(
    result: Result<T, E>,
    path: &Path,
    action: &'static str,
) -> Result<T, OperationError> {
    result.map_err(|source| OperationError::Filesystem {
        action,
        path: path.to_owned(),
        source: source.into(),
    })
}

struct QueuedOperation {
    operation: FileOperation,
    progress: watch::Sender<OperationProgress>,
    result: oneshot::Sender<Result<DirectoryRead, OperationError>>,
}

async fn run_queue(mut receiver: mpsc::Receiver<QueuedOperation>) {
    let mut workers = JoinSet::new();
    loop {
        if workers.len() == CONCURRENT_OPERATIONS {
            let _ = workers.join_next().await;
        }
        let Some(job) = receiver.recv().await else {
            break;
        };
        if !job.progress.is_closed() {
            workers.spawn(job.run());
        }
    }
    while workers.join_next().await.is_some() {}
}

impl QueuedOperation {
    async fn run(self) {
        let Self {
            operation,
            progress,
            result,
        } = self;
        let scan_progress = progress.clone();
        // Batch the directory iteration and metadata calls into one blocking job.
        let outcome = task::spawn_blocking(move || {
            if scan_progress.is_closed() {
                return Err(OperationError::Cancelled);
            }
            let cwd = || std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
            let resolve = |path: PathBuf| {
                if path.as_os_str().is_empty() {
                    cwd()
                } else {
                    path
                }
            };
            let (path, limit, cursor, sort) = match operation {
                FileOperation::ReadDirectory(path) => {
                    (path, usize::MAX, None, Some(crate::FileSort::default()))
                }
                FileOperation::ReadSorted(path, sort) => {
                    (resolve(path), usize::MAX, None, Some(sort))
                }
                FileOperation::ReadWorkingDirectory => {
                    (cwd(), usize::MAX, None, Some(crate::FileSort::default()))
                }
                FileOperation::Browse(path, limit) => {
                    (resolve(path), limit.max(PAGE_SIZE), None, None)
                }
                FileOperation::Continue(cursor) => {
                    (cursor.path.clone(), PAGE_SIZE, Some(cursor), None)
                }
            };
            read_directory(path, limit, cursor, sort, &scan_progress)
        })
        .await
        .unwrap_or_else(|error| Err(OperationError::Worker(error)));

        let entries_scanned = match *progress.borrow() {
            OperationProgress::Running { entries_scanned } => entries_scanned,
            _ => 0,
        };
        progress.send_replace(if outcome.is_ok() {
            OperationProgress::Completed { entries_scanned }
        } else {
            OperationProgress::Failed { entries_scanned }
        });
        let _ = result.send(outcome);
    }
}

fn read_directory(
    path: PathBuf,
    limit: usize,
    cursor: Option<DirectoryCursor>,
    sort: Option<crate::FileSort>,
    progress: &watch::Sender<OperationProgress>,
) -> Result<DirectoryRead, OperationError> {
    let mut entries_scanned = 0;
    progress.send_replace(OperationProgress::Running { entries_scanned });
    let identify = || {
        fs::metadata(&path)
            .map(|metadata| DirectoryIdentity::from_metadata(&metadata))
            .map_err(|source| OperationError::OpenDirectory {
                path: path.clone(),
                source,
            })
    };
    let identity = identify()?;
    let mut directory = match cursor {
        Some(mut cursor) if cursor.identity == identity => {
            cursor.directory.take().ok_or(OperationError::Cancelled)?
        }
        Some(_) => {
            return Err(OperationError::OpenDirectory {
                path,
                source: io::Error::other("The folder was replaced. Refresh to continue."),
            });
        }
        None => fs::read_dir(&path).map_err(|source| OperationError::OpenDirectory {
            path: path.clone(),
            source,
        })?,
    };
    let mut entries = Vec::new();
    let mut unreadable_entries = 0;
    let mut last_update = Instant::now();
    while entries_scanned < limit {
        if progress.is_closed() {
            return Err(OperationError::Cancelled);
        }
        let Some(item) = directory.next() else {
            break;
        };
        let entry = item.and_then(|item| {
            let metadata = item.metadata()?;
            let name = item.file_name();
            Ok(Entry {
                path: item.path(),
                hidden: is_hidden(&name, &metadata),
                name,
                is_dir: metadata.is_dir(),
                size: metadata.is_file().then_some(metadata.len()),
                modified: metadata.modified().ok(),
                access: (&metadata).into(),
                identity: metadata
                    .is_file()
                    .then(|| FileIdentity::from_metadata(&metadata)),
                directory_identity: metadata
                    .is_dir()
                    .then(|| DirectoryIdentity::from_metadata(&metadata)),
            })
        });
        match entry {
            Ok(entry) => entries.push(entry),
            Err(_) => unreadable_entries += 1,
        }
        entries_scanned += 1;
        if last_update.elapsed() >= PROGRESS_INTERVAL {
            progress.send_replace(OperationProgress::Running { entries_scanned });
            last_update = Instant::now();
        }
    }
    progress.send_replace(OperationProgress::Running { entries_scanned });
    // Refresh and Select All can request several pages together. Preserve
    // the same order as incremental scrolling when the directory is unchanged.
    let chunk_size = if sort.is_none() {
        PAGE_SIZE
    } else {
        entries.len().max(1)
    };
    for page in entries.chunks_mut(chunk_size) {
        if progress.is_closed() {
            return Err(OperationError::Cancelled);
        }
        sort.unwrap_or_default().local(page);
    }
    if identity != identify()? {
        return Err(OperationError::OpenDirectory {
            path,
            source: io::Error::other("The folder changed during the scan."),
        });
    }
    let next = (entries_scanned == limit).then(|| DirectoryCursor {
        path: path.clone(),
        identity: identity.clone(),
        directory: Some(directory),
        runtime: Handle::current(),
    });
    Ok(DirectoryRead {
        next,
        path,
        identity,
        entries,
        unreadable_entries,
    })
}

pub fn is_hidden(name: &OsStr, metadata: &fs::Metadata) -> bool {
    let dotfile = name.as_encoded_bytes().starts_with(b".");
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        dotfile || metadata.st_flags() & 0x8000 != 0 // UF_HIDDEN
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        dotfile || metadata.file_attributes() & 0x2 != 0 // FILE_ATTRIBUTE_HIDDEN
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = metadata;
        dotfile
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_scan_reports_progress_and_preserves_directory_entries() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join(".folder")).unwrap();
        fs::write(root.path().join("file"), b"abc").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let queue = FileOperationQueue::new(runtime.handle());
        let mut scan = queue
            .submit(FileOperation::ReadDirectory(root.path().to_path_buf()))
            .unwrap();
        assert_eq!(scan.progress(), OperationProgress::Queued);

        runtime.block_on(async {
            let mut latest = OperationProgress::Queued;
            while let Some(progress) = scan.next_progress().await {
                latest = progress;
            }
            assert_eq!(latest, OperationProgress::Completed { entries_scanned: 2 });
            let listing = scan.result().await.unwrap();
            assert_eq!(listing.path, root.path());
            assert_eq!(listing.unreadable_entries, 0);
            let [folder, file] = listing.entries.as_slice() else {
                panic!("expected a folder followed by a file");
            };
            assert!(folder.is_dir && folder.hidden);
            assert_eq!(folder.name, ".folder");
            assert_eq!(file.name, "file");
            assert!(!file.hidden);
            assert_eq!(file.size, Some(3));
            #[cfg(unix)]
            for entry in [folder, file] {
                use std::os::unix::fs::MetadataExt;
                let meta = entry.path.symlink_metadata().unwrap();
                assert_eq!(entry.access.mode, Some(meta.mode()));
                assert_eq!(entry.access.uid, Some(meta.uid()));
                assert_eq!(entry.access.gid, Some(meta.gid()));
            }
        });
    }

    #[tokio::test]
    async fn explicit_sort_orders_the_entire_directory_across_pages() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..=PAGE_SIZE {
            fs::write(root.path().join(index.to_string()), vec![0; index]).unwrap();
        }
        let queue = FileOperationQueue::new(&Handle::current());
        let sort = crate::FileSort {
            column: crate::FileColumn::Size,
            descending: true,
        };
        let listing = queue
            .submit(FileOperation::ReadSorted(root.path().to_owned(), sort))
            .unwrap()
            .result()
            .await
            .unwrap();
        assert!(listing.next.is_none());
        assert_eq!(listing.entries.len(), PAGE_SIZE + 1);
        assert!(
            listing
                .entries
                .windows(2)
                .all(|pair| pair[0].size > pair[1].size)
        );
    }

    #[test]
    fn pages_resume_once_and_ignore_results_after_navigation() {
        use crate::explorer::Explorer;
        let root = tempfile::tempdir().unwrap();
        for index in 0..(PAGE_SIZE * 2 + 1) {
            fs::write(root.path().join(format!("item-{index}")), []).unwrap();
        }
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let queue = FileOperationQueue::new(runtime.handle());
        let read = |request| runtime.block_on(queue.submit(request).unwrap().result());
        let mut explorer = Explorer::default();
        let generation = explorer.navigate(root.path().to_owned());
        assert!(explorer.finish(
            generation,
            read(FileOperation::Browse(root.path().to_owned(), PAGE_SIZE))
        ));
        assert_eq!(explorer.counts(), (0, PAGE_SIZE));
        let first = explorer.visible_entry(0).unwrap().path.clone();
        let (_, cursor) = explorer.begin_page().unwrap();
        assert!(explorer.begin_page().is_none());
        assert!(explorer.append_page(generation, read(FileOperation::Continue(cursor))));
        assert_eq!(explorer.visible_entry(0).unwrap().path, first);
        assert_eq!(
            explorer
                .visible_entries()
                .map(|e| &e.path)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            2 * PAGE_SIZE
        );
        let (_, cursor) = explorer.begin_page().unwrap();
        explorer.navigate(root.path().join("elsewhere"));
        let last = read(FileOperation::Continue(cursor)).unwrap();
        assert_eq!(last.entries.len(), 1);
        assert!(last.next.is_none());
        assert!(!explorer.append_page(generation, Ok(last)));
        assert_eq!(explorer.counts(), (0, 0));
    }

    #[test]
    fn missing_directory_reports_failed_progress_and_an_io_error() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("missing");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let queue = FileOperationQueue::new(runtime.handle());
        let mut scan = queue
            .submit(FileOperation::ReadDirectory(path.clone()))
            .unwrap();

        runtime.block_on(async {
            let mut latest = OperationProgress::Queued;
            while let Some(progress) = scan.next_progress().await {
                latest = progress;
            }
            assert_eq!(latest, OperationProgress::Failed { entries_scanned: 0 });
            let error = scan.result().await.unwrap_err();
            assert!(
                matches!(error, OperationError::OpenDirectory { path: failed, source }
                if failed == path && source.kind() == io::ErrorKind::NotFound)
            );
        });
    }

    #[test]
    fn full_and_closed_queues_return_errors_without_waiting() {
        let (sender, receiver) = mpsc::channel(1);
        let (mutations, _mutation_receiver) = mpsc::channel(1);
        let queue = FileOperationQueue { sender, mutations };
        let queued = queue.submit(FileOperation::ReadWorkingDirectory).unwrap();
        assert_eq!(queued.progress(), OperationProgress::Queued);
        assert!(matches!(
            queue.submit(FileOperation::ReadWorkingDirectory),
            Err(OperationError::QueueFull)
        ));
        drop(receiver);
        assert!(matches!(
            queue.submit(FileOperation::ReadWorkingDirectory),
            Err(OperationError::QueueClosed)
        ));
    }

    #[test]
    fn mutation_group_reserves_one_slot_for_all_items() {
        let (sender, _receiver) = mpsc::channel(1);
        let (mutations, mut receiver) = mpsc::channel(1);
        let queue = FileOperationQueue { sender, mutations };
        let group = (0..QUEUE_CAPACITY + 1)
            .map(|i| FileMutation::CreateDirectory {
                path: i.to_string().into(),
            })
            .collect();
        let handles = queue.submit_mutations(group).unwrap();
        assert_eq!(handles.len(), QUEUE_CAPACITY + 1);
        let item = FileMutation::CreateDirectory {
            path: "extra".into(),
        };
        assert!(matches!(
            queue.submit_mutations(vec![item]),
            Err(OperationError::QueueFull)
        ));
        assert_eq!(receiver.try_recv().unwrap().len(), handles.len());
        assert!(receiver.is_empty());
    }

    #[test]
    fn abandoned_job_is_cancelled_before_attempting_io() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("missing");
        let (progress, progress_rx) = watch::channel(OperationProgress::Queued);
        let (result, result_rx) = oneshot::channel();
        let job = QueuedOperation {
            operation: FileOperation::ReadDirectory(path),
            progress,
            result,
        };
        drop(progress_rx);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            job.run().await;
            assert!(matches!(
                result_rx.await.unwrap(),
                Err(OperationError::Cancelled)
            ));
        });
    }
}
