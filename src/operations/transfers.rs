//! Snapshot of the SFTP worker. Watch notifications can coalesce,
//! so each snapshot retains the outcome and byte count of every finished item.
use super::*;
use electro_goose::{
    explorer::{UploadIdentity, UploadSource},
    remote::sftp_transfer::TransferControl,
    remote_workspace::{EntryKind, RemoteEntry},
};
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    sync::{Arc, atomic::AtomicBool},
};
use tokio::sync::watch;

pub(crate) type Progress = watch::Sender<Transfer>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Completed,
    Conflict,
    Skipped,
    Failed,
    Cancelled,
    Unconfirmed,
}

#[derive(Clone)]
pub(crate) enum Source {
    Local(UploadSource),
    Remote(RemoteEntry),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Server {
    pub tab: TabId,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub fingerprint: String,
    pub key: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) struct Row {
    pub batch: usize,
    pub position: usize,
}

pub(super) struct Item {
    pub original: Source,
    pub control: TransferControl,
    pub name: String,
    pub source: String,
    pub size: Option<u64>,
    pub done: u64,
    pub syncing: bool,
    pub outcome: Option<Outcome>,
}

fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .replace(char::is_control, " ")
}

impl Item {
    fn new(path: &Path, size: Option<u64>, original: Source, cancel: &Arc<AtomicBool>) -> Self {
        Self {
            original,
            control: TransferControl::from(cancel.clone()),
            name: label(path),
            source: path.parent().map(label).unwrap_or_default(),
            size,
            done: 0,
            syncing: false,
            outcome: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Upload,
    Download,
}

pub(crate) struct Transfer {
    direction: Direction,
    pub server: Option<Server>,
    pub cancel: Arc<AtomicBool>,
    pub retry_of: Option<Row>,
    pub(super) folder: PathBuf,
    pub(super) destination: String,
    pub(super) items: Vec<Item>,
    pub(super) known: u128,
    pub(super) unknown: usize,
    pub(super) bytes: u128,
    pub(super) completed: usize,
    pub(super) published: usize,
    pub(super) batch_end: usize,
}

impl Transfer {
    pub fn upload(sources: &[UploadSource], destination: &[u8]) -> Self {
        let cancel = Arc::default();
        let items = sources
            .iter()
            .map(|source| {
                let size = match &source.identity {
                    Some(UploadIdentity::File(file)) => Some(file.size_bytes()),
                    _ => None,
                };
                Item::new(&source.path, size, Source::Local(source.clone()), &cancel)
            })
            .collect();
        Self::new(
            Direction::Upload,
            Path::new(OsStr::from_bytes(destination)),
            items,
            cancel,
        )
    }

    pub fn download(entries: &[RemoteEntry], destination: &Path) -> Self {
        let cancel = Arc::default();
        let items = entries
            .iter()
            .map(|entry| {
                let path = Path::new(OsStr::from_bytes(entry.path.as_bytes()));
                let size = entry.size.filter(|_| entry.kind == EntryKind::File);
                Item::new(path, size, Source::Remote(entry.clone()), &cancel)
            })
            .collect();
        Self::new(Direction::Download, destination, items, cancel)
    }

    fn new(
        direction: Direction,
        destination: &Path,
        items: Vec<Item>,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        Self {
            direction,
            server: None,
            cancel,
            retry_of: None,
            folder: destination.to_owned(),
            destination: label(destination),
            known: items
                .iter()
                .filter_map(|item| item.size)
                .map(u128::from)
                .sum(),
            unknown: items.iter().filter(|item| item.size.is_none()).count(),
            items,
            bytes: 0,
            completed: 0,
            published: 0,
            batch_end: 0,
        }
    }

    pub fn start_batch(&mut self, end: usize) {
        self.batch_end = end;
    }

    pub fn control(&self, index: usize) -> TransferControl {
        self.items[index].control.clone()
    }

    pub fn syncing(&mut self, index: usize, active: bool) {
        self.items[index].syncing = active;
    }

    pub fn current_control(&self) -> TransferControl {
        self.items[self.completed].control.clone()
    }

    // Take the failed attempt out of the totals before starting its replacement.
    fn remove_attempt(&mut self, position: usize) {
        let item = self.items.remove(position);
        self.completed -= 1;
        self.bytes -= u128::from(item.done);
        match item.size {
            Some(size) => self.known -= u128::from(size),
            None => self.unknown -= 1,
        }
    }

    pub(super) fn operation(&self) -> &'static str {
        match self.direction {
            Direction::Upload => "Upload",
            Direction::Download => "Download",
        }
    }

    /// The worker reports an absolute offset within the current file or folder.
    pub fn advance(&mut self, bytes: u64) {
        self.advance_at(self.completed, bytes);
    }

    pub fn advance_at(&mut self, index: usize, bytes: u64) {
        let Some(item) = self.items.get_mut(index) else {
            return;
        };
        self.bytes = self.bytes - u128::from(item.done) + u128::from(bytes);
        item.done = bytes;
        // A changed source can outgrow its listing before publication.
        if let Some(size) = item.size.filter(|&size| size < bytes) {
            self.known -= u128::from(size);
            self.unknown += 1;
            item.size = None;
        }
    }

    pub fn finish_item(&mut self, outcome: Outcome) {
        self.finish_at(self.completed, outcome);
    }

    pub fn finish_at(&mut self, index: usize, outcome: Outcome) {
        let Some(item) = self
            .items
            .get_mut(index)
            .filter(|item| item.outcome.is_none())
        else {
            return;
        };
        if outcome == Outcome::Completed {
            self.published += 1;
            match item.size.replace(item.done) {
                Some(old) => self.known -= u128::from(old),
                None => self.unknown -= 1,
            }
            self.known += u128::from(item.done);
        }
        item.outcome = Some(outcome);
        item.syncing = false;
        // Incoming names are removed in source order. Never skip a slower
        // sibling just because a later item was published first.
        while self
            .items
            .get(self.completed)
            .is_some_and(|item| item.outcome.is_some())
        {
            self.completed += 1;
        }
    }

    pub fn finish_remaining(&mut self, outcome: Outcome) {
        while self.completed < self.items.len() {
            self.finish_item(outcome);
        }
    }

    pub fn status(&self) -> (&'static str, usize, u64, Option<u64>) {
        let end = self.batch_end.max(self.completed + 1).min(self.items.len());
        let mut active = self.items[self.completed..end]
            .iter()
            .filter(|item| item.outcome.is_none())
            .peekable();
        let paused = active.peek().is_some() && active.clone().all(|item| item.control.is_paused());
        let syncing = active.any(|item| item.syncing);
        let action = match (self.direction, syncing) {
            _ if paused => "Paused",
            (_, true) => "Syncing to disk on server",
            (Direction::Upload, _) => "Uploading",
            (Direction::Download, _) => "Downloading",
        };
        let total = u64::try_from(self.known).ok().filter(|_| self.unknown == 0);
        (
            action,
            self.completed,
            self.bytes.try_into().unwrap_or(u64::MAX),
            total,
        )
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Endpoints {
    pub source: TabId,
    pub target: TabId,
}

pub(super) struct Batch {
    pub active: bool,
    pub route: String,
    pub updates: Progress,
    pub endpoints: Endpoints,
    pub visible_in: Vec<TabId>,
}

impl Operations {
    pub(super) fn batches_in(&self, tab: TabId) -> impl Iterator<Item = (usize, &Batch)> {
        self.batches
            .iter()
            .enumerate()
            .filter(move |(_, batch)| batch.visible_in.contains(&tab))
    }

    pub(super) fn remove_finished_batches(&mut self, tab: TabId) {
        self.batches.retain_mut(|batch| {
            if !batch.active {
                batch.visible_in.retain(|&id| id != tab);
            }
            batch.active || !batch.visible_in.is_empty()
        });
    }

    pub fn start_transfer(
        &mut self,
        endpoints: Endpoints,
        detail: String,
        transfer: Transfer,
    ) -> (Progress, watch::Receiver<Transfer>) {
        let Endpoints { source, target: id } = endpoints;
        // Keep the last group per workspace, even for instant copies.
        if let Some(overlay) = &mut self.overlay {
            overlay.actions = None;
            overlay.notice = None;
        }
        if let Some(row) = transfer.retry_of {
            let batch = &self.batches[row.batch];
            batch
                .updates
                .send_modify(|t| t.remove_attempt(row.position));
            if batch.updates.borrow().items.is_empty() {
                self.batches.remove(row.batch);
            }
            if let Some(overlay) = &self.overlay {
                let index = self
                    .batches_in(overlay.tab)
                    .map(|(_, batch)| batch.updates.borrow().items.len())
                    .sum();
                overlay
                    .transfers
                    .scroll_to_item(index, gpui::ScrollStrategy::Bottom);
            }
        } else {
            for tab in [source, id] {
                if self.batches_in(tab).any(|(_, batch)| batch.active) {
                    continue;
                }
                self.remove_finished_batches(tab);
                if let Some(overlay) = &self.overlay
                    && overlay.tab == tab
                {
                    overlay
                        .transfers
                        .0
                        .borrow()
                        .base_handle
                        .set_offset(Default::default());
                }
            }
        }
        let (action, _, bytes, total) = transfer.status();
        let route = detail.replace(char::is_control, " ");
        self.start(Key::Remote(id), id, vec![source], detail);
        self.transfer(id, action, bytes, total);
        let (progress, updates) = watch::channel(transfer);
        self.batches.push(Batch {
            active: true,
            route,
            updates: progress.clone(),
            endpoints,
            visible_in: vec![source, id],
        });
        (progress, updates)
    }
}
