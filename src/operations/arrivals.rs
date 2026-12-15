//! A pending transfer is not a directory entry. Only highlight a published
//! name once it appears in a fresh listing of the intended destination.
use super::*;
use electro_goose::remote_workspace::RemotePath;
use std::{collections::HashSet, time::Instant};

#[derive(Eq, PartialEq)]
pub(crate) enum Folder {
    Local(PathBuf),
    Remote(RemotePath),
}

pub(super) struct Incoming {
    folder: Folder,
    names: Vec<String>,
    completed: usize,
}

#[derive(Default)]
pub(super) struct Arrivals {
    pending: HashMap<TabId, Pending>,
    remote: HashMap<TabId, HashMap<RemotePath, Instant>>,
}

#[derive(Default)]
struct Pending {
    names: HashSet<Vec<u8>>,
    scanned: usize,
    revealed: bool,
}

impl Operations {
    pub(crate) fn incoming(&mut self, key: Key, folder: Folder, names: Vec<String>) {
        if let Some(op) = self.active.iter_mut().find(|op| op.key == key) {
            op.incoming = Some(Incoming {
                folder,
                names,
                completed: 0,
            });
        }
    }

    pub(crate) fn completed_items(&mut self, key: Key, count: usize) {
        if let Some(incoming) = self
            .active
            .iter_mut()
            .find(|op| op.key == key)
            .and_then(|op| op.incoming.as_mut())
        {
            incoming.completed = count;
        }
    }

    fn pending_rows(&self, id: TabId, folder: &Folder) -> impl Iterator<Item = &str> {
        self.active
            .iter()
            .filter(move |op| op.tab == id)
            .filter_map(|op| op.incoming.as_ref())
            .filter(move |incoming| &incoming.folder == folder)
            .flat_map(|incoming| {
                incoming
                    .names
                    .iter()
                    .skip(incoming.completed)
                    .map(String::as_str)
            })
    }

    pub(crate) fn incoming_rows(
        &self,
        id: TabId,
        folder: Folder,
        theme: Theme,
    ) -> Option<gpui::Div> {
        let mut rows = self.pending_rows(id, &folder);
        let mut pane = div()
            .debug_selector(move || format!("incoming-{}", id.value()))
            .flex_shrink_0()
            .max_h(relative(0.35))
            .overflow_hidden()
            .border_l_2()
            .border_color(theme.accent)
            .bg(theme.selected)
            .text_size(px(theme.font_size))
            .text_color(theme.text);
        let first = rows.next()?;
        for name in std::iter::once(first).chain(rows.by_ref().take(2)) {
            pane = pane.child(
                div()
                    .px_3()
                    .py_1()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.muted)
                            .child("↓ Incoming"),
                    )
                    .child(div().min_w_0().truncate().child(name.to_owned())),
            );
        }
        if rows.next().is_some() {
            pane = pane.child(
                div()
                    .px_3()
                    .text_color(theme.muted)
                    .child("More items in Operations…"),
            );
        }
        Some(pane)
    }

    pub(crate) fn expect_arrivals(&mut self, id: TabId, names: impl IntoIterator<Item = Vec<u8>>) {
        let mut names = names.into_iter().peekable();
        if names.peek().is_none() {
            return;
        }
        let pending = self.arrivals.pending.entry(id).or_default();
        pending.names.extend(names);
        pending.scanned = 0;
        pending.revealed = false;
    }

    pub(crate) fn forget_arrivals(&mut self, id: TabId) {
        self.arrivals.pending.remove(&id);
        self.arrivals.remote.remove(&id);
    }

    pub(crate) fn remote_arrived(&self, id: TabId, path: &RemotePath) -> bool {
        self.arrivals
            .remote
            .get(&id)
            .is_some_and(|paths| paths.contains_key(path))
    }
}

impl ExplorerShell {
    pub(crate) fn refresh_local_arrivals(
        &mut self,
        id: TabId,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.workspace(id) {
            let parent = &tab.explorer.path;
            let names: Vec<_> = paths
                .iter()
                .filter(|path| path.parent() == Some(parent))
                .filter_map(|path| {
                    path.file_name()
                        .map(|name| name.as_encoded_bytes().to_vec())
                })
                .collect();
            self.operations.expect_arrivals(id, names);
        }
        self.load_directory(id, None, cx);
    }

    // Called only after accepting the generation/session of a page.
    pub(crate) fn reveal_arrivals(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(mut pending) = self.operations.arrivals.pending.remove(&id) else {
            return;
        };
        let mut first = None;
        let partial;
        let remote = self.remote.state(id);
        if let Some(state) = remote {
            partial = state.partial();
            let (folders, files) = state.counts();
            let now = Instant::now();
            for i in pending.scanned..(folders + files) {
                if let Some(entry) = state.visible_entry(i)
                    && pending.names.remove(&entry.name)
                {
                    first.get_or_insert(i);
                    self.operations
                        .arrivals
                        .remote
                        .entry(id)
                        .or_default()
                        .insert(entry.path.clone(), now);
                }
            }
            pending.scanned = folders + files;
            if first.is_some() {
                let timer = cx.background_executor().timer(Duration::from_secs(3));
                cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(paths) = this.operations.arrivals.remote.get_mut(&id) {
                            paths.retain(|_, t| *t > now);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        } else if let Some(tab) = self.workspace(id) {
            let state = &tab.explorer;
            partial = state.partial();
            let (folders, files) = state.counts();
            let mut paths = Vec::new();
            for i in pending.scanned..(folders + files) {
                if let Some(entry) = state.visible_entry(i)
                    && pending.names.remove(entry.name.as_encoded_bytes())
                {
                    first.get_or_insert(i);
                    paths.push(entry.path.clone());
                }
            }
            pending.scanned = folders + files;
            self.highlight_arrivals(paths, cx);
        } else {
            return;
        }
        if let Some(index) = first
            && !pending.revealed
        {
            self.ux.reveal.insert(id, index);
            pending.revealed = true;
        }
        if partial && !pending.names.is_empty() {
            let seek = !pending.revealed;
            self.operations.arrivals.pending.insert(id, pending);
            // Stop prefetching after the first hit. Further pages highlight
            // remaining names as the user scrolls, without jumping again.
            if seek {
                if self.remote.contains(id) {
                    self.load_more_remote(id, cx);
                } else {
                    self.load_more(id, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_rows_are_scoped_to_the_folder_and_session_history_includes_sftp() {
        let mut tabs = Tabs::default();
        let dest = tabs.active_id().unwrap();
        let src = tabs.open();
        let mut ops = Operations::default();
        let upload = Key::Remote(dest);
        let copy = Key::Local(3);
        let remote = RemotePath::new(b"/dest".to_vec()).unwrap();
        ops.start(upload, dest, vec![src], "one → server /dest".into());
        ops.incoming(
            upload,
            Folder::Remote(remote.clone()),
            vec!["one".into(), "two".into()],
        );
        ops.update(upload, "Uploading".into(), Some(0.5));
        ops.start(copy, src, vec![dest], String::new());
        ops.update(copy, "Copying".into(), Some(0.25));
        assert_eq!(
            ops.indicator(dest).as_deref(),
            Some("↓ Receiving 50% · ↑ Sending 25%")
        );
        assert!(
            ops.pending_rows(dest, &Folder::Local("/dest".into()))
                .next()
                .is_none()
        );
        assert!(
            ops.pending_rows(src, &Folder::Remote(remote.clone()))
                .next()
                .is_none()
        );
        ops.completed_items(upload, 1);
        let folder = Folder::Remote(remote);
        assert!(ops.pending_rows(dest, &folder).eq(["two"]));
        ops.finish(upload, "Uploaded 2 of 2 items".into());
        assert!(ops.pending_rows(dest, &folder).next().is_none());
        ops.finish(copy, "Copied".into());
        let timeline = ops.remote_history();
        assert_eq!(timeline.len(), 1);
        assert!(timeline[0].1.contains("server /dest"));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn pending_rows_are_not_entries_and_committed_arrival_is_revealed(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::file_interaction_tests::{open_workspaces, wait_for};
        let runtime = build_runtime().unwrap();
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let name = "zz.txt";
        let file = src.path().join(name);
        std::fs::write(&file, b"source").unwrap();
        for i in 0..100 {
            std::fs::write(dest.path().join(format!("a{i:03}")), b"x").unwrap();
        }
        let (view, cx, from, to) = open_workspaces(cx, &runtime, src.path(), dest.path(), true);
        cx.simulate_resize(size(px(1200.), px(450.)));
        let key = Key::Local(999);
        view.update(cx, |shell, cx| {
            let state = &mut shell.tabs.get_mut(to).unwrap().explorer;
            state.select(&dest.path().join("a000"), SelectionMode::Replace);
            shell.operations.start(key, to, vec![from], String::new());
            shell
                .operations
                .incoming(key, Folder::Local(dest.path().into()), vec![name.into()]);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("incoming-2").is_some());
        assert!(cx.debug_bounds("entry-2-100").is_none());
        view.update(cx, |shell, cx| {
            assert_eq!(shell.tabs.get(to).unwrap().explorer.loaded_count(), 100);
            shell.operations.finish(key, "Cancelled".to_owned());
            shell.copy_shelf(to, [(file, from)].into(), dest.path().to_owned(), cx);
        });
        wait_for(cx, &view, |shell| {
            shell.ux.arrivals.contains_key(&dest.path().join(name))
        });
        cx.cx.read(|cx| {
            let operations = &view.read(cx).operations;
            assert!(
                operations
                    .pending_rows(to, &Folder::Local(dest.path().into()))
                    .next()
                    .is_none()
            );
        });
        assert!(cx.debug_bounds("entry-2-100").is_some());
        cx.cx.read(|cx| {
            let shell = view.read(cx);
            assert!(
                shell
                    .tabs
                    .get(to)
                    .unwrap()
                    .explorer
                    .is_selected(&dest.path().join("a000"))
            );
            assert_eq!(shell.tabs.active_id(), Some(from));
        });
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        cx.cx
            .read(|cx| assert!(view.read(cx).ux.arrivals.is_empty()));
    }
}
