//! On-demand recursive sizes. Like keyboard focus, row indices are stable
//! across appended pages only within one listing and hidden-file setting.
use super::*;
use crate::address_bar::Address;
use electro_goose::{
    file_info::{State, Target},
    remote::transport::RemoteSession,
    remote_workspace::EntryKind,
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) enum FolderSize {
    Queued,
    Counting,
    Complete(u128),
    Partial(u128, String),
    Failed(String),
}

impl FolderSize {
    fn finished(state: &State) -> Self {
        match state {
            State::Failed(error) => Self::Failed(error.clone()),
            State::Ready(info) if info.kind != EntryKind::Directory => {
                Self::Failed("No longer a folder".into())
            }
            State::Ready(info) if !info.scanning => {
                let totals = &info.contents;
                match &totals.first_error {
                    Some(error) => Self::Partial(totals.bytes, error.clone()),
                    None => Self::Complete(totals.bytes),
                }
            }
            _ => Self::Failed("Folder scan interrupted".into()),
        }
    }
}

type Revision = (u64, bool);
type Folder = (usize, Address);

pub(crate) enum SizeRequest {
    Selected(Revision, Vec<Folder>),
    All(Revision),
    Stop(Revision),
}

impl SizeRequest {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Selected(_, folders) if folders.len() == 1 => "Calculate Folder Size",
            Self::Selected(..) => "Calculate Folder Sizes",
            Self::All(_) => "Calculate All Folder Sizes",
            Self::Stop(_) => "Stop Calculating Sizes",
        }
    }
}

#[derive(Default)]
pub(super) struct Scans {
    revision: Revision,
    sizes: HashMap<usize, FolderSize>,
    queue: VecDeque<Folder>,
    // Only the explicit background action follows the listing onto later pages.
    all_from: Option<usize>,
    worker: Option<Task<()>>,
}

impl Scans {
    fn enqueue(&mut self, folders: impl IntoIterator<Item = Folder>) {
        for (index, path) in folders {
            if !matches!(
                self.sizes.get(&index),
                Some(FolderSize::Queued | FolderSize::Counting)
            ) {
                self.sizes.insert(index, FolderSize::Queued);
                self.queue.push_back((index, path));
            }
        }
    }

    fn next(&mut self) -> Option<Folder> {
        let (index, path) = self.queue.pop_front()?;
        self.sizes.insert(index, FolderSize::Counting);
        Some((index, path))
    }

    // One active traversal per tab, even for very large selections.
    fn start(
        &mut self,
        id: TabId,
        runtime: tokio::runtime::Handle,
        session: Option<Arc<RemoteSession>>,
        cx: &mut Context<ExplorerShell>,
    ) {
        let mut next = self.next();
        let revision = self.revision;
        self.worker = Some(cx.spawn(async move |this, cx| {
            // Coalesce fast completions without repainting an unchanged row
            // for every intermediate update from a long traversal.
            let mut last = Instant::now();
            let mut dirty = false;
            while let Some((index, path)) = next {
                let target = match path {
                    Address::Local(path) => Some(Target::Local(path)),
                    Address::Remote(path) => session.clone().map(|s| Target::Remote(s, path)),
                };
                let size = if let Some(target) = target {
                    let mut rx = target.inspect(&runtime, true);
                    while rx.changed().await.is_ok() {
                        if dirty && last.elapsed() >= Duration::from_millis(100) {
                            dirty = false;
                            let _ = this.update(cx, |_, cx| cx.notify());
                            last = Instant::now();
                        }
                    }
                    FolderSize::finished(&rx.borrow())
                } else {
                    FolderSize::Failed("Disconnected".into())
                };
                dirty = true;
                next = this
                    .update(cx, |shell, cx| {
                        let scans = shell.ux.folder_sizes.get_mut(&id)?;
                        if scans.revision != revision {
                            return None;
                        }
                        scans.sizes.insert(index, size);
                        let next = scans.next();
                        if next.is_none() {
                            scans.worker = None;
                            cx.notify();
                        }
                        next
                    })
                    .ok()
                    .flatten();
            }
        }));
    }
}

impl Ux {
    pub(crate) fn folder_size(&self, id: TabId, index: usize) -> Option<FolderSize> {
        self.folder_sizes.get(&id)?.sizes.get(&index).cloned()
    }
}

impl ExplorerShell {
    pub(crate) fn size_request(&self, id: TabId, background: bool) -> Option<SizeRequest> {
        let source = Source::new(self.tabs.get(id)?, &self.remote);
        let revision = source.revision();
        if background {
            if self.ux.folder_sizes.get(&id).is_some_and(|s| {
                s.revision == revision && (s.worker.is_some() || s.all_from.is_some())
            }) {
                return Some(SizeRequest::Stop(revision));
            }
            let folders = match source {
                Source::Local(s) => s.counts().0,
                Source::Remote(s) => s.counts().0,
            };
            return (folders > 0 || source.partial()).then_some(SizeRequest::All(revision));
        }
        let folders: Vec<_> = (0..source.count())
            .filter(|&i| source.selected(i))
            .filter_map(|i| Some((i, source.folder(i)?)))
            .collect();
        (!folders.is_empty()).then_some(SizeRequest::Selected(revision, folders))
    }

    pub(crate) fn calculate_sizes(&mut self, id: TabId, request: SizeRequest) {
        let Some(tab) = self.tabs.get(id) else { return };
        let revision = Source::new(tab, &self.remote).revision();
        let scans = self.ux.folder_sizes.entry(id).or_default();
        if scans.revision != revision {
            *scans = Scans {
                revision,
                ..Default::default()
            };
        }
        match request {
            SizeRequest::Selected(r, folders) if r == revision => scans.enqueue(folders),
            SizeRequest::All(r) if r == revision => scans.all_from = Some(0),
            SizeRequest::Stop(r) if r == revision => {
                scans.worker = None;
                scans.all_from = None;
                scans.queue.clear();
                scans
                    .sizes
                    .retain(|_, size| !matches!(size, FolderSize::Queued | FolderSize::Counting));
            }
            _ => {}
        }
    }

    pub(crate) fn sync_folder_sizes(&mut self, cx: &mut Context<Self>) {
        let mut pages = Vec::new();
        self.ux.folder_sizes.retain(|&id, scans| {
            let Some(tab) = self.tabs.get(id) else {
                return false;
            };
            let source = Source::new(tab, &self.remote);
            if source.revision() != scans.revision {
                // Dropping the task closes the inspection receiver and cancels I/O.
                return false;
            }
            if let Some(start) = scans.all_from.take() {
                let end = source.count();
                scans.enqueue((start..end).filter_map(|i| Some((i, source.folder(i)?))));
                if source.partial() {
                    scans.all_from = Some(end);
                    pages.push(id);
                }
            }
            if scans.worker.is_none() && !scans.queue.is_empty() {
                scans.start(id, self.runtime.clone(), self.remote.session(id), cx);
            }
            true
        });
        for id in pages {
            if self.remote.contains(id) {
                self.load_more_remote(id, cx);
            } else {
                self.load_more(id, cx);
            }
        }
    }
}
