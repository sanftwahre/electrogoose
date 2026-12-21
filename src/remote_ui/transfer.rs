//! Keep raw names and confirmed publication separate from display strings.
//! Persist transfer results before delivering them to the originating workspaces.
use super::*;
use electro_goose::{
    explorer::{UploadIdentity, UploadSource},
    remote::{
        sftp_transfer::{
            self as sftp, DownloadStatus, FolderUploadIssue, FolderUploadResult, UploadRequest,
            UploadStatus,
        },
        transfer_log,
    },
};
use std::io;

use crate::operations::transfers::{Outcome, Progress};

struct UploadMeter<'a>(&'a Progress, usize);

impl sftp::UploadProgress for UploadMeter<'_> {
    fn bytes(&self, transferred: u64) {
        self.0
            .send_modify(|state| state.advance_at(self.1, transferred));
    }

    fn syncing(&self, active: bool) {
        self.0.send_modify(|state| state.syncing(self.1, active));
    }
}

enum Next {
    Start(sftp::TransferControl),
    Skip,
    Stop,
}

#[derive(Default)]
pub(super) struct Report {
    pub published: Vec<Vec<u8>>,
    pub details: Vec<String>,
    first_failure: Option<String>,
    first_notice: Option<String>,
    log_error: Option<String>,
    total: usize,
    skipped: usize,
    conflicts: usize,
    failed: usize,
    cancelled: usize,
    unconfirmed: usize,
    warnings: usize,
}

impl Report {
    fn new(total: usize) -> Self {
        Self {
            total,
            ..Self::default()
        }
    }

    pub fn interrupted(error: tokio::task::JoinError) -> Self {
        Self {
            first_failure: Some(error.to_string()),
            details: vec![error.to_string()],
            unconfirmed: 1,
            ..Self::default()
        }
    }

    fn counts(&self, action: &str) -> String {
        if self.total == 0 {
            return "Transfer interrupted".into();
        }
        let mut summary = format!("{action} {} of {} items", self.published.len(), self.total);
        for (count, label) in [
            (self.conflicts, "already exist"),
            (self.skipped, "skipped"),
            (self.failed, "failed"),
            (self.cancelled, "cancelled"),
            (self.unconfirmed, "unconfirmed"),
            (self.warnings, "warnings"),
        ] {
            if count > 0 {
                summary.push_str(&format!(" · {count} {label}"));
            }
        }
        summary
    }

    pub fn summary(&self, action: &str) -> String {
        let mut summary = self.counts(action);
        if let Some(message) = self.first_failure.as_ref().or(self.first_notice.as_ref()) {
            summary.push_str(" · ");
            summary.push_str(&message.replace(char::is_control, " "));
        }
        if self.unconfirmed > 0 {
            summary.push_str(". Check the destination before retrying.");
        } else if self.conflicts > 0 {
            summary.push_str(". Choose a different name or folder.");
        }
        if let Some(error) = &self.log_error {
            summary.push_str(&format!(
                " · Could not write ~/.eg/{} · {error}. See workspace Logs.",
                transfer_log::FILE_NAME
            ));
        } else if self.published.len() != self.total || self.warnings > 0 || self.unconfirmed > 0 {
            summary.push_str(&format!(" · Details in ~/.eg/{}", transfer_log::FILE_NAME));
        }
        summary
    }

    fn failure(&mut self, message: String) {
        self.first_failure.get_or_insert_with(|| message.clone());
        self.details.push(message);
    }

    fn notice(&mut self, message: String) {
        self.first_notice.get_or_insert_with(|| message.clone());
        self.details.push(message);
    }

    fn failed(&mut self, name: &str, error: impl std::fmt::Display) -> Outcome {
        self.failed += 1;
        self.failure(format!("{name} · {error}"));
        Outcome::Failed
    }

    fn upload_status(&mut self, name: Vec<u8>, status: UploadStatus) -> Outcome {
        let label = String::from_utf8_lossy(&name);
        if let UploadStatus::Published {
            bytes,
            cleanup_warning,
        } = status
        {
            self.details
                .push(format!("Uploaded {label} ({})", amount(bytes)));
            if let Some(error) = cleanup_warning {
                self.warnings += 1;
                self.notice(format!("Cleanup after uploading {label} · {error}"));
            }
            self.published.push(name);
            Outcome::Completed
        } else {
            self.upload_issue(&label, status)
        }
    }

    fn upload_issue(&mut self, label: &str, status: UploadStatus) -> Outcome {
        let (outcome, recovery) = match status {
            UploadStatus::Conflict { recovery } => {
                self.conflicts += 1;
                self.notice(format!("{label} · destination exists"));
                (Outcome::Conflict, recovery)
            }
            UploadStatus::Cancelled { recovery } => {
                self.cancelled += 1;
                self.notice(format!("Cancelled {label}"));
                (Outcome::Cancelled, recovery)
            }
            UploadStatus::Failed { error, recovery } => {
                self.failed(label, error);
                (Outcome::Failed, recovery)
            }
            UploadStatus::Unconfirmed { recovery, error } => {
                self.unconfirmed += 1;
                self.failure(format!("Outcome unconfirmed for {label} · {error}"));
                (Outcome::Unconfirmed, recovery)
            }
            UploadStatus::Published { .. } => unreachable!(),
        };
        self.details
            .push(format!("Recovery record · {}", recovery.display()));
        outcome
    }

    fn folder_status(&mut self, name: Vec<u8>, result: FolderUploadResult) -> Outcome {
        let label = String::from_utf8_lossy(&name);
        let copied = result.copied_files;
        self.details.push(format!(
            "Folder {label} · {copied} files, {} folders, {} skipped",
            result.created_directories, result.skipped_entries
        ));
        if result.skipped_entries > 0 {
            self.warnings += 1;
            self.notice(format!(
                "{label} · skipped {} links or special files",
                result.skipped_entries
            ));
        }
        for warning in result.warnings {
            self.warnings += 1;
            self.notice(format!("{label} · {warning}"));
        }
        let Some(issue) = result.incomplete else {
            self.published.push(name);
            return Outcome::Completed;
        };
        let noun = if copied == 1 { "file" } else { "files" };
        let partial = format!("Folder {label} incomplete · {copied} {noun} copied");
        match issue {
            FolderUploadIssue::Cancelled => {
                self.cancelled += 1;
                self.notice(format!("Cancelled · {partial}"));
                Outcome::Cancelled
            }
            FolderUploadIssue::Failed(error) => self.failed(&partial, error),
            FolderUploadIssue::File { path, status } => {
                self.upload_issue(&format!("{partial} · {}", path.display()), status)
            }
        }
    }

    fn download_status(&mut self, name: Vec<u8>, status: DownloadStatus) -> Outcome {
        let label = String::from_utf8_lossy(&name);
        match status {
            DownloadStatus::Published { bytes } => {
                self.details
                    .push(format!("Downloaded {label} ({})", amount(bytes)));
                self.published.push(name);
                Outcome::Completed
            }
            DownloadStatus::Cancelled => {
                self.cancelled += 1;
                self.notice(format!("Cancelled {label}"));
                Outcome::Cancelled
            }
            DownloadStatus::Conflict => {
                self.conflicts += 1;
                self.notice(format!("Skipped {label} · destination exists"));
                Outcome::Conflict
            }
        }
    }

    async fn next(&mut self, index: usize, progress: &Progress) -> Next {
        let control = progress.borrow().current_control();
        if !control.checkpoint().await {
            return Next::Start(control);
        }
        if progress.borrow().cancel.load(Ordering::Relaxed) {
            self.cancelled += self.total - index;
            self.notice("Remaining items cancelled".into());
            progress.send_modify(|state| state.finish_remaining(Outcome::Cancelled));
            Next::Stop
        } else {
            self.cancelled += 1;
            self.notice(format!("Cancelled item {}", index + 1));
            progress.send_modify(|state| state.finish_item(Outcome::Cancelled));
            Next::Skip
        }
    }
}

/// Keep logging independent of tab lifetime and off the GPUI thread.
pub(super) fn run(
    runtime: &tokio::runtime::Handle,
    action: &'static str,
    route: &str,
    transfer: impl Future<Output = Report> + Send + 'static,
) -> tokio::task::JoinHandle<Report> {
    let route = route.to_owned();
    let worker = runtime.spawn(transfer);
    runtime.spawn(async move {
        let mut report = worker.await.unwrap_or_else(Report::interrupted);
        let result = report.counts(action);
        let details = report.details.clone();
        let logged = tokio::task::spawn_blocking(move || {
            let directory = electro_goose::settings::user_data_directory()?;
            transfer_log::append(&directory, &route, &result, &details)
        })
        .await
        .map_err(io::Error::other)
        .and_then(|result| result);
        report.log_error = logged.err().map(|e| e.to_string());
        report
    })
}

pub(super) async fn upload(
    session: Arc<RemoteSession>,
    destination: Vec<u8>,
    endpoint: String,
    fingerprint: String,
    sources: Vec<UploadSource>,
    batch_size: usize,
    progress: Progress,
) -> Report {
    let mut report = Report::new(sources.len());
    let recovery = recovery_directory().await;
    let recovery = match recovery {
        Ok(directory) => directory,
        Err(error) => {
            report.failed = report.total;
            progress.send_modify(|state| state.finish_remaining(Outcome::Failed));
            report.failure(format!(
                "Could not prepare upload recovery records · {error}"
            ));
            return report;
        }
    };
    let mut batch = sftp::UploadBatch::new(&session, batch_size);
    let mut sources = sources.into_iter();
    while sources.len() > 0 {
        let i = report.total - sources.len();
        if progress.borrow().cancel.load(Ordering::Relaxed) {
            report.cancelled += report.total - i;
            report.notice("Remaining items cancelled".into());
            progress.send_modify(|state| state.finish_remaining(Outcome::Cancelled));
            break;
        }
        // A directory uses the entire pool for its children. Never multiply
        // the configured concurrency by starting several trees together.
        let count = sources
            .as_slice()
            .iter()
            .take(batch_size)
            .take_while(|s| matches!(s.identity, Some(UploadIdentity::File(_))))
            .count();
        let request = |source: PathBuf| -> Option<UploadRequest> {
            Some(UploadRequest {
                profile: endpoint.clone(),
                revision: 0,
                endpoint: endpoint.clone(),
                fingerprint: fingerprint.clone(),
                remote_directory: destination.clone(),
                remote_name: source.file_name()?.as_bytes().to_vec(),
                source,
            })
        };
        if count > 0 {
            use futures::{StreamExt, stream::FuturesUnordered};
            let channels = match batch.channels(count).await {
                Ok(channels) => channels,
                Err(error) => {
                    for source in sources.by_ref().take(count) {
                        report.failed(&source.path.to_string_lossy(), &error);
                        progress.send_modify(|state| state.finish_item(Outcome::Failed));
                    }
                    continue;
                }
            };
            progress.send_modify(|state| state.start_batch(i + channels.len()));
            let mut jobs = FuturesUnordered::new();
            for (offset, (channel, source)) in channels.iter().zip(sources.by_ref()).enumerate() {
                let index = i + offset;
                let Some(request) = request(source.path) else {
                    report.failed("Upload", "Invalid source name");
                    progress.send_modify(|state| state.finish_at(index, Outcome::Failed));
                    continue;
                };
                let Some(UploadIdentity::File(identity)) = source.identity else {
                    unreachable!()
                };
                let control = progress.borrow().control(index);
                let name = request.remote_name.clone();
                let meter = UploadMeter(&progress, index);
                let recovery = &recovery;
                jobs.push(async move {
                    let result = if control.checkpoint().await {
                        None
                    } else {
                        Some(
                            channel
                                .upload(request, identity, recovery, control, meter)
                                .await,
                        )
                    };
                    (index, name, result)
                });
            }
            while let Some((index, name, result)) = jobs.next().await {
                let outcome = match result {
                    Some(Ok(status)) => report.upload_status(name, status),
                    Some(Err(error)) => report.failed(&String::from_utf8_lossy(&name), error),
                    None => {
                        report.cancelled += 1;
                        report.notice(format!("Cancelled {}", String::from_utf8_lossy(&name)));
                        Outcome::Cancelled
                    }
                };
                progress.send_modify(|state| state.finish_at(index, outcome));
            }
            continue;
        }
        let source = sources.next().unwrap();
        let control = match report.next(i, &progress).await {
            Next::Start(control) => control,
            Next::Skip => continue,
            Next::Stop => break,
        };
        let outcome = match (source.identity, request(source.path.clone())) {
            (Some(UploadIdentity::Directory(identity)), Some(request)) => {
                let name = request.remote_name.clone();
                let label = String::from_utf8_lossy(&name);
                match batch
                    .directory(
                        request,
                        identity,
                        &recovery,
                        control,
                        UploadMeter(&progress, i),
                    )
                    .await
                {
                    Ok(result) => report.folder_status(name, result),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        report.conflicts += 1;
                        report.notice(format!("Skipped {label} · {error}"));
                        Outcome::Conflict
                    }
                    Err(error) => report.failed(&label, error),
                }
            }
            _ => report.failed(
                &source.path.to_string_lossy(),
                "Unsupported or unavailable source",
            ),
        };
        progress.send_modify(|state| state.finish_item(outcome));
    }
    report
}

pub(super) async fn download(
    session: Arc<RemoteSession>,
    destination: PathBuf,
    entries: Vec<RemoteEntry>,
    progress: Progress,
) -> Report {
    let mut report = Report::new(entries.len());
    for (i, entry) in entries.into_iter().enumerate() {
        let control = match report.next(i, &progress).await {
            Next::Start(control) => control,
            Next::Skip => continue,
            Next::Stop => break,
        };
        let update = |bytes| {
            progress.send_modify(|state| state.advance(bytes));
        };
        let target = destination.join(std::ffi::OsStr::from_bytes(&entry.name));
        let source = entry.path.as_bytes().to_vec();
        let label = String::from_utf8_lossy(&entry.name);
        let result = match entry.kind {
            EntryKind::File => sftp::download_file(&session, source, target, control, update).await,
            EntryKind::Directory => {
                sftp::download_directory(&session, source, target, control, update)
                    .await
                    .map(|result| {
                        report.details.push(format!(
                            "Folder {label} · {} files, {} skipped",
                            result.copied_files, result.skipped_entries
                        ));
                        report.warnings += usize::from(result.skipped_entries > 0);
                        if let Some(stage) = result.staging_leftover {
                            report.warnings += 1;
                            report
                                .details
                                .push(format!("Staging folder remains · {}", stage.display()));
                        }
                        result.status
                    })
            }
            _ => {
                report.skipped += 1;
                report.notice(format!("Skipped {label} · unsupported file type"));
                progress.send_modify(|state| state.finish_item(Outcome::Skipped));
                continue;
            }
        };
        let outcome = match result {
            Ok(status) => report.download_status(entry.name, status),
            Err(error) => report.failed(&label, error),
        };
        progress.send_modify(|state| state.finish_item(outcome));
    }
    report
}

pub(super) async fn recovery_directory() -> io::Result<PathBuf> {
    tokio::task::spawn_blocking(|| {
        use std::os::unix::fs::DirBuilderExt;
        let directory = electro_goose::settings::user_data_directory()?.join("transfer-recovery");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&directory)?;
        Ok::<_, io::Error>(directory)
    })
    .await
    .map_err(io::Error::other)
    .and_then(|r| r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn cancelling_one_item_advances_the_queue_and_batch_cancel_wakes_pause() {
        let sources = ["one", "two", "three"].map(|name| UploadSource {
            path: name.into(),
            identity: None,
        });
        let (progress, _) = tokio::sync::watch::channel(Transfer::upload(&sources, b"/"));
        let mut report = Report::new(3);
        let first = progress.borrow().current_control();
        first.pause();
        first.cancel();
        first.resume();
        assert!(matches!(report.next(0, &progress).await, Next::Skip));
        assert_eq!(report.cancelled, 1);
        let Next::Start(second) = report.next(1, &progress).await else {
            panic!("second item skipped")
        };
        second.pause();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), second.checkpoint())
                .await
                .is_err()
        );
        second.resume();
        assert!(!second.checkpoint().await);
        progress.send_modify(|t| t.finish_item(Outcome::Completed));
        let third = progress.borrow().current_control();
        third.pause();
        let (next, ()) = tokio::join!(report.next(2, &progress), async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            progress.borrow().cancel.store(true, Ordering::Relaxed);
        });
        assert!(matches!(next, Next::Stop));
        assert_eq!(report.cancelled, 2);
        assert_eq!(progress.borrow().status().1, 3);
    }

    #[test]
    fn disk_sync_keeps_the_batch_progress_until_the_next_file() {
        use sftp::UploadProgress;
        let sources = ["first", "second"].map(|name| UploadSource {
            path: name.into(),
            identity: None,
        });
        let (progress, updates) = tokio::sync::watch::channel(
            crate::operations::transfers::Transfer::upload(&sources, b"/"),
        );
        let meter = UploadMeter(&progress, 0);
        meter.bytes(100);
        meter.syncing(true);
        assert_eq!(
            updates.borrow().status(),
            ("Syncing to disk on server", 0, 100, None)
        );
        meter.syncing(false);
        progress.send_modify(|state| state.finish_item(Outcome::Completed));
        UploadMeter(&progress, 1).bytes(50);
        assert_eq!(updates.borrow().status(), ("Uploading", 1, 150, None));
    }

    #[test]
    fn only_published_names_are_highlighted_and_diagnostics_stay_in_logs() {
        let mut result = Report::new(4);
        result.upload_status(
            vec![0xff],
            UploadStatus::Published {
                bytes: 5,
                cleanup_warning: None,
            },
        );
        result.upload_status(
            b"maybe".to_vec(),
            UploadStatus::Unconfirmed {
                error: "publish file: timed out".into(),
                recovery: "private-recovery-path".into(),
            },
        );
        result.download_status(b"exists".to_vec(), DownloadStatus::Conflict);
        result.download_status(b"partial".to_vec(), DownloadStatus::Cancelled);
        assert_eq!(result.published, [vec![0xff]]);
        let summary = result.summary("Transferred");
        for label in [
            "1 of 4",
            "1 unconfirmed",
            "1 cancelled",
            "maybe",
            "publish file: timed out",
            "~/.eg/transfers.log",
        ] {
            assert!(summary.contains(label));
        }
        assert!(!summary.contains("private-recovery-path"));
        assert!(
            result
                .details
                .iter()
                .any(|s| s.contains("private-recovery-path"))
        );
    }

    #[test]
    fn failed_child_and_partial_count_are_visible_even_after_an_earlier_success() {
        let mut report = Report::new(2);
        report.upload_status(
            b"ok".to_vec(),
            UploadStatus::Published {
                bytes: 42,
                cleanup_warning: None,
            },
        );
        report.folder_status(
            b"photos".to_vec(),
            FolderUploadResult {
                copied_files: 1,
                created_directories: 2,
                skipped_entries: 0,
                warnings: vec![],
                incomplete: Some(FolderUploadIssue::File {
                    path: "photos/trip/view.jpg".into(),
                    status: UploadStatus::Failed {
                        error: "write remote file at byte 32768: permission denied".into(),
                        recovery: "private-recovery-path".into(),
                    },
                }),
            },
        );
        let summary = report.summary("Uploaded");
        for part in [
            "1 failed",
            "1 file copied",
            "photos/trip/view.jpg",
            "byte 32768",
            "permission denied",
            "~/.eg/transfers.log",
        ] {
            assert!(summary.contains(part), "{summary}");
        }
        assert_eq!(report.published, [b"ok"]);
        assert!(!summary.contains("private-recovery-path"));
        assert!(report.details.join("\n").contains("private-recovery-path"));
    }

    #[test]
    fn log_error_does_not_hide_the_transfer_outcome() {
        let mut report = Report::new(1);
        report.failed("movie.mp4", "connection lost");
        report.log_error = Some("disk full".into());
        let summary = report.summary("Uploaded");
        assert!(summary.contains("movie.mp4 · connection lost"));
        assert!(summary.contains("Could not write ~/.eg/transfers.log · disk full"));
        assert!(!summary.contains("Details in"));
    }
}
