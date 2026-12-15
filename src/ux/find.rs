//! Persistent Find visits the visible workspace first, then its descendants.
//! The short-lived type-to-find interaction remains local to loaded entries.
mod bar;
mod pattern;
mod results;
pub(super) use results::Target;
mod tree;
use super::*;
use crate::address_bar::Address;
use electro_goose::remote_workspace::EntryKind;
use gpui::Subscription;
use name_input::NameInput;
pub(crate) use pattern::regex_runs;
use pattern::{Hit, Options, Pattern};

pub(crate) struct Bar {
    input: Entity<NameInput>,
    _observe: Subscription,
    focus: FocusHandle,
    options: Options,
    recursive: bool,
    scan: Scan,
}

#[derive(Default)]
struct Scan {
    query: String,
    generation: u64,
    hidden: bool,
    processed: usize,
    hits: Vec<Hit>,
    pending: VecDeque<Address>,
    nested: Vec<tree::ResultRow>,
    scroll: gpui::UniformListScrollHandle,
    checked: usize,
    skipped: usize,
    limited: bool,
    current: Option<usize>,
    selection: Option<u64>,
    reveal_first: bool,
    pattern: Option<Pattern>,
    job: Option<Task<()>>,
    error: Option<String>,
}

impl Source<'_> {
    fn entry(&self, index: usize) -> Option<(String, bool)> {
        match self {
            Self::Local(s) => s
                .visible_entry(index)
                .map(|e| (e.name.to_string_lossy().into_owned(), e.is_dir)),
            Self::Remote(s) => s.visible_entry(index).map(|e| {
                (
                    String::from_utf8_lossy(&e.name).into_owned(),
                    e.kind == EntryKind::Directory,
                )
            }),
        }
    }
}

impl Bar {
    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus.is_focused(window) || self.focus.contains_focused(window, cx)
    }
}

impl ExplorerShell {
    pub(crate) fn search_progress(&self, tab: &Tab) -> Option<String> {
        if let Some(target) = self.ux.find_targets.get(&tab.id()) {
            return Some(format!(
                "Locating “{}”…",
                String::from_utf8_lossy(&target.name)
            ));
        }
        let scan = &self.ux.searches.get(&tab.id())?.scan;
        let source = Source::new(tab, &self.remote);
        if scan.query.is_empty() || scan.error.is_some() {
            return None;
        }
        if scan.limited {
            return Some(format!(
                "Showing the first {} subfolder matches · Refine your search",
                scan.nested.len()
            ));
        }
        let busy = scan.job.is_some() || source.partial();
        if !busy && scan.skipped == 0 {
            return None;
        }
        let mut status = format!(
            "{} · {} checked · {} found",
            if busy { "Searching…" } else { "Incomplete" },
            scan.checked_count(),
            scan.total()
        );
        if scan.skipped > 0 {
            status.push_str(&format!(" · {} unreadable", scan.skipped));
        }
        Some(status)
    }

    pub(crate) fn find_focused(&self, window: &Window, cx: &App) -> bool {
        self.ux.searches.values().any(|bar| bar.focused(window, cx))
    }

    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.active_id() else {
            return;
        };
        self.address = None;
        self.column_menu = None;
        self.tab_menu = None;
        self.new_workspace_menu = None;
        let initial = self.ux.query(id).unwrap_or_default();
        self.ux.find = None;
        self.ux.find_timeout = None;
        let bar = self.ux.searches.entry(id).or_insert_with(|| {
            let input = cx.new(|cx| {
                let mut input = NameInput::new(initial, self.theme, cx).with_id("find-input");
                input.placeholder = Some("File or folder name");
                input
            });
            Bar {
                _observe: cx.observe(&input, |_, _, cx| cx.notify()),
                input,
                focus: cx.focus_handle(),
                options: Options::default(),
                recursive: true,
                scan: Scan::default(),
            }
        });
        bar.input.update(cx, |input, cx| {
            input.select_all(cx);
            input.focus.focus(window);
        });
        cx.notify();
    }

    pub(crate) fn close_find(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.ux.searches.remove(&id);
        self.focus_workspace(id, window, cx);
        cx.notify();
    }

    pub(crate) fn step_search(&mut self, id: TabId, forward: bool, cx: &mut Context<Self>) {
        let Some(bar) = self.ux.searches.get_mut(&id) else {
            return;
        };
        let scan = &mut bar.scan;
        let n = scan.total();
        let input = bar.input.read(cx);
        if n == 0 || input.is_composing() || scan.query != input.text() {
            return;
        }
        let next = if forward {
            scan.current.map_or(0, |i| (i + 1) % n)
        } else {
            scan.current.unwrap_or(0).checked_sub(1).unwrap_or(n - 1)
        };
        self.select_match(id, next, cx);
    }

    fn select_match(&mut self, id: TabId, next: usize, cx: &mut Context<Self>) {
        let Some(bar) = self.ux.searches.get_mut(&id) else {
            return;
        };
        let scan = &mut bar.scan;
        scan.current = Some(next);
        if let Some(hit) = scan.hits.get(next) {
            let index = hit.index;
            self.pick_file(id, index, cx);
            return;
        }
        scan.scroll
            .scroll_to_item(next - scan.hits.len(), gpui::ScrollStrategy::Center);
        // A nested match is outside the file list. Don't leave an unrelated
        // selection that a subsequent file action could operate on.
        if self.remote.contains(id) {
            self.remote.clear_selection(id);
        } else if let Some(tab) = self.tabs.get_mut(id) {
            tab.explorer.clear_selection();
        }
        if let Some(tab) = self.tabs.get(id) {
            scan.selection = Some(Source::new(tab, &self.remote).selection());
        }
        cx.notify();
    }

    pub(crate) fn sync_searches(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.media.active() {
            return;
        }
        self.sync_find_targets(cx);
        let mut requests = Vec::new();
        let mut reveal = None;
        for (&id, bar) in &mut self.ux.searches {
            let Some(tab) = self.tabs.get(id) else {
                continue;
            };
            let source = Source::new(tab, &self.remote);
            if bar.input.read(cx).theme() != self.theme {
                bar.input.update(cx, |input, _| input.set_theme(self.theme));
            }
            let input = bar.input.read(cx);
            let query = if input.is_composing() {
                ""
            } else {
                input.text()
            };
            let focused = self.tabs.active_id() == Some(id) && bar.focused(window, cx);
            let scan = &mut bar.scan;
            scan.sync(query, &source);
            if std::mem::take(&mut scan.reveal_first) && focused && scan.total() > 0 {
                reveal = Some(id);
            }
            if scan.query.is_empty() || scan.error.is_some() || scan.job.is_some() {
                continue;
            }
            if scan.pattern.is_none() || scan.processed < source.count() {
                scan.search_batch(id, &source, bar.options, bar.recursive, cx);
            } else if source.partial() {
                requests.push(id);
            } else if !scan.pending.is_empty() {
                scan.search_tree(id, &self.runtime, self.remote.session(id), cx);
            }
        }
        for id in requests {
            if self.remote.contains(id) {
                self.load_more_remote(id, cx)
            } else {
                self.load_more(id, cx)
            }
        }
        if let Some(id) = reveal {
            self.select_match(id, 0, cx);
        }
    }
}

impl Scan {
    fn total(&self) -> usize {
        self.hits.len() + self.nested.len()
    }

    fn checked_count(&self) -> usize {
        self.processed + self.checked
    }

    fn search_tree(
        &mut self,
        id: TabId,
        runtime: &tokio::runtime::Handle,
        session: Option<std::sync::Arc<electro_goose::remote::transport::RemoteSession>>,
        cx: &mut Context<ExplorerShell>,
    ) {
        let Some(pattern) = self.pattern.clone() else {
            return;
        };
        let batches = tree::start(
            runtime,
            std::mem::take(&mut self.pending),
            session,
            pattern,
            self.hidden,
        );
        self.job = Some(cx.spawn(async move |this, cx| {
            while let Ok(batch) = batches.recv().await {
                if this
                    .update(cx, |this, cx| {
                        let Some(bar) = this.ux.searches.get_mut(&id) else {
                            return;
                        };
                        let scan = &mut bar.scan;
                        scan.reveal_first |= scan.total() == 0 && !batch.rows.is_empty();
                        scan.nested.extend(batch.rows);
                        scan.checked += batch.checked;
                        scan.skipped += batch.skipped;
                        scan.limited |= batch.limited;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(bar) = this.ux.searches.get_mut(&id)
                    && let Some(task) = bar.scan.job.take()
                {
                    task.detach();
                    cx.notify();
                }
            });
        }));
    }

    fn sync(&mut self, query: &str, source: &Source<'_>) {
        let (generation, hidden) = source.revision();
        if self.query != query
            || (self.generation, self.hidden) != (generation, hidden)
            || self.processed > source.count()
        {
            // Dropping the old task cancels its continuation. A worker can
            // finish only its bounded batch and cannot publish stale hits.
            *self = Self {
                query: query.to_owned(),
                generation,
                hidden,
                ..Self::default()
            };
        }
        if self.selection != Some(source.selection()) {
            self.selection = Some(source.selection());
            self.reveal_first = false;
            if !self
                .current
                .and_then(|i| self.hits.get(i))
                .is_some_and(|hit| source.selected(hit.index))
            {
                self.current = self.hits.iter().position(|hit| source.selected(hit.index));
            }
        }
    }

    fn search_batch(
        &mut self,
        id: TabId,
        source: &Source<'_>,
        options: Options,
        recursive: bool,
        cx: &mut Context<ExplorerShell>,
    ) {
        // Keep current-folder hits indexed in the visible listing. Only
        // directories need their original paths copied for traversal.
        let end = (self.processed + 512).min(source.count());
        let batch: Vec<_> = (self.processed..end)
            .filter_map(|i| source.entry(i).map(|entry| (i, entry)))
            .collect();
        if recursive {
            self.pending
                .extend((self.processed..end).filter_map(|i| source.folder(i)));
        }
        let compiled = self.pattern.take();
        let query = self.query.clone();
        let worker = cx.background_executor().spawn(async move {
            let pattern = match compiled {
                Some(pattern) => pattern,
                None => Pattern::compile(&query, options)?,
            };
            let hits: Vec<_> = batch
                .into_iter()
                .filter_map(|(i, (name, dir))| pattern.hit(i, &name, dir))
                .collect();
            Ok::<_, String>((pattern, hits))
        });
        self.job = Some(cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |this, cx| {
                let Some(bar) = this.ux.searches.get_mut(&id) else {
                    return;
                };
                let scan = &mut bar.scan;
                if let Some(task) = scan.job.take() {
                    task.detach()
                }
                match result {
                    Ok((pattern, hits)) => {
                        scan.reveal_first = scan.hits.is_empty() && !hits.is_empty();
                        scan.hits.extend(hits);
                        scan.processed = end;
                        scan.pattern = Some(pattern);
                    }
                    Err(error) => scan.error = Some(error),
                }
                cx.notify();
            });
        }));
    }
}

impl Ux {
    pub(crate) fn highlights(
        &self,
        id: TabId,
        index: usize,
        name: &str,
    ) -> Vec<std::ops::Range<usize>> {
        if let Some(bar) = self.searches.get(&id) {
            let hits = &bar.scan.hits;
            return hits
                .binary_search_by_key(&index, |hit| hit.index)
                .map(|i| hits[i].ranges.clone())
                .unwrap_or_default();
        }
        crate::explorer_view::match_range(name, self.query(id).as_deref())
            .into_iter()
            .collect()
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;

#[test]
fn remote_match_preserves_original_name_bytes() {
    use electro_goose::remote_workspace::{RemoteEntry, RemotePath};
    let root = RemotePath::new(b"/".to_vec()).unwrap();
    let name = b"doc-\xff.txt".to_vec();
    let path = root.child(&name).unwrap();
    let mut workspace = electro_goose::remote_workspace::RemoteWorkspace::new(root, 1);
    let request = workspace.reload();
    let entry = RemoteEntry {
        path: path.clone(),
        name,
        kind: EntryKind::File,
        size: None,
        modified: None,
        access: Default::default(),
    };
    assert!(workspace.finish(request, Ok(vec![entry])));
    let (display, dir) = Source::Remote(&workspace).entry(0).unwrap();
    let pattern = Pattern::compile("TXT", Options::default()).unwrap();
    let hit = pattern.hit(0, &display, dir).unwrap();
    assert_eq!(&display[hit.ranges[0].clone()], "txt");
    assert_eq!(workspace.visible_entry(hit.index).unwrap().path, path);
}
