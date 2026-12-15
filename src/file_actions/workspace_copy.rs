//! Direct workspace transfers share the drag-and-drop and paste queues but
//! never touch either clipboard. A remembered destination belongs to one
//! source, in one exact workspace configuration, for this session only.

use super::{ExplorerShell, Listing, TRANSFERS_AVAILABLE, Transfer, transfer_mutations};
use crate::{
    TextTooltip, assets,
    modal::{button, dialog_panel, form_actions},
    remote_ui::RemoteUi,
};
use electro_goose::{
    DockLayout, GroupId, Tab, TabId, Tabs,
    media::DirectoryIdentity,
    remote::transport::RemoteSession,
    remote_workspace::{RemoteListing, RemotePath},
};
use gpui::{AnyElement, Context, KeyDownEvent, ScrollHandle, Window, div, prelude::*, px};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Weak},
};

// Weak references distinguish reconnects without keeping a connection alive.
struct Connection(Weak<RemoteSession>);

impl PartialEq for Connection {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

#[derive(PartialEq)]
enum Location {
    Local(PathBuf, Option<DirectoryIdentity>),
    Remote(RemotePath, Option<Connection>),
}

#[derive(PartialEq)]
struct Workspace {
    id: TabId,
    group: GroupId,
    minimized: bool,
    location: Location,
}

#[derive(PartialEq)]
struct Configuration {
    layout: DockLayout,
    workspaces: Vec<Workspace>,
}

impl Configuration {
    fn capture(tabs: &Tabs, remote: &RemoteUi) -> Self {
        let workspaces = tabs
            .all()
            .iter()
            .map(|tab| {
                let id = tab.id();
                let location = if let Some(state) = remote.state(id) {
                    Location::Remote(
                        state.path.clone(),
                        remote
                            .session(id)
                            .map(|session| Connection(Arc::downgrade(&session))),
                    )
                } else {
                    Location::Local(
                        tab.explorer.path.clone(),
                        tab.explorer.directory_identity().cloned(),
                    )
                };
                Workspace {
                    id,
                    group: tab.group(),
                    minimized: tab.is_minimized(),
                    location,
                }
            })
            .collect();
        Self {
            layout: tabs.layout().clone(),
            workspaces,
        }
    }
}

#[derive(Default)]
pub(super) struct WorkspaceCopy {
    configuration: Option<Configuration>,
    remembered: HashMap<TabId, TabId>,
    pub(super) dialog: Option<Dialog>,
}

impl WorkspaceCopy {
    fn destination(&mut self, source: TabId, configuration: Configuration) -> Option<TabId> {
        if self.configuration.as_ref() != Some(&configuration) {
            self.remembered.clear();
            self.configuration = Some(configuration);
        }
        self.remembered.get(&source).copied()
    }
}

struct Destination {
    tab: TabId,
    title: String,
    path: String,
    blocked: Option<&'static str>,
}

impl Destination {
    fn new(source: &Tab, target: &Tab, remote: &RemoteUi) -> Self {
        let tab = target.id();
        let from_server = remote.contains(source.id());
        let (path, blocked) = if let Some(state) = remote.state(tab) {
            let reason = if from_server {
                Some("Choose a local folder for downloads")
            } else if remote.session(tab).is_none() {
                Some("Reconnect to this server first")
            } else if !matches!(state.listing, RemoteListing::Ready(_)) {
                Some("Remote folder unavailable")
            } else {
                None
            };
            let server = remote.title(tab).unwrap_or("SFTP");
            (
                format!(
                    "{server} · {}",
                    String::from_utf8_lossy(state.path.as_bytes())
                ),
                reason,
            )
        } else {
            let folder = &target.explorer.path;
            let reason = if !matches!(target.explorer.listing, Listing::Ready { .. }) {
                Some("Folder unavailable")
            } else if !from_server
                && (source.explorer.path == *folder
                    || target
                        .explorer
                        .directory_identity()
                        .is_some_and(|id| Some(id) == source.explorer.directory_identity()))
            {
                Some("Same folder as the source")
            } else if !from_server
                && folder
                    .ancestors()
                    .any(|path| source.explorer.is_selected(path))
            {
                Some("Inside the selection")
            } else {
                None
            };
            (folder.display().to_string(), reason)
        };
        let blocked = blocked.or_else(|| {
            ((from_server || remote.contains(tab)) && remote.transferring_into(tab))
                .then_some("Wait for the current transfer to finish")
        });
        let mut title = target.title();
        if target.is_minimized() {
            title.push_str(" · Minimized");
        }
        Self {
            tab,
            title,
            path,
            blocked,
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Focus {
    List,
    Remember,
    Cancel,
    Copy,
}

pub(super) struct Dialog {
    source: TabId,
    selection: Selection,
    summary: String,
    rows: Vec<Destination>,
    selected: Option<usize>,
    scroll: ScrollHandle,
    remember: bool,
    focus: Focus,
}

impl Dialog {
    fn step(&mut self, reverse: bool) {
        let Some(mut current) = self.selected else {
            return;
        };
        let n = self.rows.len();
        for _ in 0..n {
            current = (current + if reverse { n - 1 } else { 1 }) % n;
            if self.rows[current].blocked.is_none() {
                self.selected = Some(current);
                self.focus = Focus::List;
                self.scroll.scroll_to_item(current);
                break;
            }
        }
    }

    fn tab(&mut self, reverse: bool) {
        use Focus::*;
        let Some(selected) = self.selected else {
            return;
        };
        self.focus = match (self.focus, reverse) {
            (List, false) | (Cancel, true) if self.rows.len() > 1 => Remember,
            (List | Remember, false) | (Copy, true) => Cancel,
            (Cancel, false) | (List, true) => Copy,
            (Copy, false) | (Remember | Cancel, true) => List,
        };
        if self.focus == List {
            self.scroll.scroll_to_item(selected);
        }
    }
}

// A local refresh may replace a file while leaving its name selected. Remote
// workspaces already advance their selection generation on every reload.
#[derive(PartialEq)]
struct Selection {
    count: usize,
    generation: u64,
    local_listing: Option<u64>,
}

fn selection(tab: &Tab, remote: &RemoteUi) -> Option<Selection> {
    if let Some(state) = remote.state(tab.id()) {
        (matches!(state.listing, RemoteListing::Ready(_)) && remote.session(tab.id()).is_some())
            .then(|| Selection {
                count: state.selection_count(),
                generation: state.selection_generation(),
                local_listing: None,
            })
    } else {
        matches!(tab.explorer.listing, Listing::Ready { .. }).then(|| Selection {
            count: tab.explorer.selection_count(),
            generation: tab.explorer.selection_generation(),
            local_listing: Some(tab.explorer.listing_generation()),
        })
    }
}

impl ExplorerShell {
    pub(crate) fn workspace_copy_open(&self) -> bool {
        self.files.workspace_copy.dialog.is_some()
    }

    pub(crate) fn copy_to_workspace(
        &mut self,
        choose: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.media.active()
            || self.files.dialog_open()
            || self.remote.dialog_open()
            || cx.has_active_drag()
        {
            return;
        }
        let Some(source) = self.tabs.active() else {
            return;
        };
        let id = source.id();
        if !TRANSFERS_AVAILABLE {
            self.file_message(
                id,
                "Workspace copies are unavailable on this platform.".into(),
                cx,
            );
            return;
        }
        let Some(selected_items) = selection(source, &self.remote) else {
            self.file_message(
                id,
                "Open a connected, readable source folder first.".into(),
                cx,
            );
            return;
        };
        let count = selected_items.count;
        if count == 0 {
            self.file_message(id, "Select files or folders to copy first.".into(), cx);
            return;
        }
        let remembered = self
            .files
            .workspace_copy
            .destination(id, Configuration::capture(&self.tabs, &self.remote));
        let rows: Vec<_> = self
            .tabs
            .all()
            .iter()
            .filter(|tab| tab.id() != id)
            .map(|target| Destination::new(source, target, &self.remote))
            .collect();
        if rows.is_empty() {
            self.file_message(id, "Open another workspace to copy to.".into(), cx);
            return;
        }
        let first = rows.iter().position(|row| row.blocked.is_none());
        let saved = rows
            .iter()
            .position(|row| row.blocked.is_none() && Some(row.tab) == remembered);
        let selected = saved.or(first);
        if !choose
            && (rows.len() == 1 || saved.is_some())
            && let Some(selected) = selected
        {
            self.send_selection(id, rows[selected].tab, cx);
            return;
        }
        let scroll = ScrollHandle::new();
        if let Some(index) = selected {
            scroll.scroll_to_item(index);
        }
        let items = if count == 1 {
            "1 item".to_owned()
        } else {
            format!("{count} items")
        };
        self.files.workspace_copy.dialog = Some(Dialog {
            source: id,
            selection: selected_items,
            summary: if selected.is_none() {
                "No available destination. Open a different folder and try again.".into()
            } else {
                format!("{items} from {}", source.title())
            },
            rows,
            selected,
            scroll,
            remember: saved.is_some(),
            focus: if selected.is_some() {
                Focus::List
            } else {
                Focus::Cancel
            },
        });
        self.focus.focus(window);
        cx.notify();
    }

    fn finish_workspace_copy(&mut self, submit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.files.workspace_copy.dialog.take() else {
            return;
        };
        self.focus.focus(window);
        cx.notify();
        if !submit {
            return;
        }
        let id = dialog.source;
        let Some(index) = dialog.selected else { return };
        let target = dialog.rows[index].tab;
        let valid =
            self.tabs.active_id() == Some(id)
                && self.files.workspace_copy.configuration.as_ref()
                    == Some(&Configuration::capture(&self.tabs, &self.remote))
                && self.tabs.get(id).zip(self.tabs.get(target)).is_some_and(
                    |(source, destination)| {
                        selection(source, &self.remote).as_ref() == Some(&dialog.selection)
                            && Destination::new(source, destination, &self.remote)
                                .blocked
                                .is_none()
                    },
                );
        if !valid {
            self.file_message(
                self.tabs.active_id().unwrap_or(id),
                "Selection or workspace changed. Choose a destination again.".into(),
                cx,
            );
            return;
        }
        let saved = &mut self.files.workspace_copy.remembered;
        if dialog.remember {
            saved.insert(id, target);
        } else {
            saved.remove(&id);
        }
        self.send_selection(id, target, cx);
    }

    fn send_selection(&mut self, id: TabId, target: TabId, cx: &mut Context<Self>) {
        let Some((source, destination)) = self.tabs.get(id).zip(self.tabs.get(target)) else {
            return;
        };
        let folder = &destination.explorer.path;
        if self.remote.contains(id) {
            if let Some(copy) = self.remote.copy_selection(id) {
                self.download_remote_files(target, folder.clone(), copy, None, cx);
            } else {
                self.file_message(
                    id,
                    "Reconnect and select the remote files again.".into(),
                    cx,
                );
            }
        } else if self.remote.contains(target) {
            let sources = source
                .explorer
                .selected_entries()
                .map(|entry| entry.upload_source())
                .collect();
            self.upload_remote_files_into(target, id, sources, None, cx);
        } else {
            let paths = source.explorer.selected_entries().map(|entry| &entry.path);
            match transfer_mutations(Transfer::Copy, paths, folder) {
                Ok(batch) => {
                    self.submit_batch(target, batch, super::BatchOrigin::WorkspaceCopy(id), cx)
                }
                Err(error) => self.file_message(id, error, cx),
            }
        }
    }

    pub(crate) fn workspace_copy_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.files.workspace_copy.dialog else {
            return;
        };
        cx.stop_propagation();
        window.prevent_default();
        let stroke = &event.keystroke;
        let m = stroke.modifiers;
        if m.control || m.platform || m.alt || (m.shift && stroke.key != "tab") {
            return;
        }
        match stroke.key.as_str() {
            "up" | "down" => dialog.step(stroke.key == "up"),
            _ if event.is_held => return,
            "tab" => dialog.tab(m.shift),
            "escape" => self.finish_workspace_copy(false, window, cx),
            "space" | "enter" => match dialog.focus {
                Focus::Remember => dialog.remember = !dialog.remember,
                Focus::List if stroke.key == "space" => {
                    if dialog.rows.len() > 1 {
                        dialog.remember = !dialog.remember;
                    }
                }
                Focus::Cancel => self.finish_workspace_copy(false, window, cx),
                Focus::List | Focus::Copy => self.finish_workspace_copy(true, window, cx),
            },
            _ => return,
        }
        cx.notify();
    }
}

impl ExplorerShell {
    pub(crate) fn render_workspace_copy(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = &self.files.workspace_copy.dialog else {
            return div().into_any_element();
        };
        let theme = self.theme;
        let mut list = div()
            .id("workspace-copy-destinations")
            .track_scroll(&dialog.scroll)
            .min_h_0()
            .max_h(px(340.))
            .overflow_y_scroll()
            .px_6()
            .pb_4();
        for (index, row) in dialog.rows.iter().enumerate() {
            let selected = dialog.selected == Some(index);
            let focused = selected && dialog.focus == Focus::List;
            let path = row.path.clone();
            let id = row.tab.value();
            list = list.child(
                div()
                    .id(("workspace-copy-row", id))
                    .debug_selector(move || format!("workspace-copy-row-{id}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if focused {
                        theme.accent
                    } else {
                        gpui::transparent_black()
                    })
                    .when(selected, |el| el.bg(theme.selected))
                    .when(row.blocked.is_some(), |el| el.text_color(theme.muted))
                    .when(row.blocked.is_none(), |el| {
                        el.cursor_pointer()
                            .when(!selected, |el| el.hover(move |s| s.bg(theme.elevated)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(dialog) = &mut this.files.workspace_copy.dialog {
                                    dialog.selected = Some(index);
                                    dialog.focus = Focus::List;
                                    cx.notify();
                                }
                            }))
                    })
                    .tooltip(move |_, cx| {
                        cx.new(|_| TextTooltip {
                            text: path.clone().into(),
                            theme,
                        })
                        .into()
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(row.title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(theme.muted)
                                    .child(row.path.clone()),
                            )
                            .when_some(row.blocked, |el, reason| {
                                el.child(div().text_size(px(12.)).child(reason))
                            }),
                    )
                    .when(selected, |el| {
                        el.child(div().text_color(theme.accent).child("✓"))
                    }),
            );
        }
        let available = dialog.selected.is_some();
        let remember = (available && dialog.rows.len() > 1).then(|| {
            div()
                .id("workspace-copy-remember")
                .debug_selector(|| "workspace-copy-remember".into())
                .flex()
                .items_center()
                .gap_2()
                .mx_6()
                .my_2()
                .p_1()
                .rounded(px(6.))
                .border_1()
                .border_color(if dialog.focus == Focus::Remember {
                    theme.accent
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .hover(move |s| s.bg(theme.elevated))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(dialog) = &mut this.files.workspace_copy.dialog {
                        dialog.remember = !dialog.remember;
                        dialog.focus = Focus::List;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex_none()
                        .size(px(16.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.muted)
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(dialog.remember, |el| {
                            el.bg(theme.accent)
                                .border_color(theme.accent)
                                .text_color(theme.surface)
                                .child("✓")
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.))
                        .child("Remember for this workspace layout")
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .child("Space to toggle · Applies to these folders this session."),
                        ),
                )
        });
        let panel = dialog_panel(
            "Copy to workspace",
            assets::COPY_ICON,
            if available {
                "↑ ↓  Choose"
            } else {
                "Esc  Close"
            },
            theme,
        )
        .debug_selector(|| "workspace-copy".into())
        .child(
            div()
                .px_6()
                .pb_2()
                .text_color(theme.muted)
                .text_size(px(13.))
                .child(dialog.summary.clone()),
        )
        .child(list)
        .children(remember)
        .child(
            form_actions(theme)
                .child(
                    button(
                        "workspace-copy-cancel",
                        if available { "Cancel" } else { "Close" },
                        theme,
                        !available,
                    )
                    .when(dialog.focus == Focus::Cancel, |el| {
                        el.border_color(theme.accent)
                    })
                    .on_click(
                        cx.listener(|this, _, w, cx| this.finish_workspace_copy(false, w, cx)),
                    ),
                )
                .when(available, |el| {
                    el.child(
                        button("workspace-copy-submit", "Copy", theme, true)
                            .when(dialog.focus == Focus::Copy, |el| {
                                el.border_2().border_color(theme.text)
                            })
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.finish_workspace_copy(true, w, cx)
                            })),
                    )
                }),
        );
        crate::modal::overlay("modal-workspace-copy", theme)
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembered_routes_are_source_specific_and_invalidate_when_workspaces_change() {
        let mut tabs = Tabs::default();
        let source = tabs.active_id().unwrap();
        let other = tabs.open();
        let target = tabs.open();
        let remote = RemoteUi::default();
        let mut state = WorkspaceCopy::default();
        let snapshot = |tabs: &Tabs| Configuration::capture(tabs, &remote);
        assert_eq!(state.destination(source, snapshot(&tabs)), None);
        state.remembered.insert(source, target);
        tabs.activate(other);
        assert_eq!(state.destination(other, snapshot(&tabs)), None);
        tabs.activate(source);
        assert_eq!(state.destination(source, snapshot(&tabs)), Some(target));

        tabs.get_mut(target).unwrap().explorer.path.push("changed");
        assert_eq!(state.destination(source, snapshot(&tabs)), None);
        state.remembered.insert(source, target);
        tabs.minimize(other);
        assert_eq!(state.destination(source, snapshot(&tabs)), None);
        state.remembered.insert(source, target);
        tabs.close(target);
        tabs.open();
        assert_eq!(state.destination(source, snapshot(&tabs)), None);
    }

    #[test]
    fn picker_skips_missing_same_and_nested_folders_in_both_directions() {
        let mut tabs = Tabs::default();
        let source = tabs.active_id().unwrap();
        let source_tab = tabs.get_mut(source).unwrap();
        source_tab.explorer.path = "/in".into();
        source_tab.explorer.listing = Listing::Ready {
            entries: vec![electro_goose::explorer::Entry {
                name: "child".into(),
                path: "/in/child".into(),
                is_dir: true,
                hidden: false,
                size: None,
                modified: None,
                access: Default::default(),
                identity: None,
                directory_identity: None,
            }],
            warning: None,
        };
        source_tab.explorer.select_all();
        let remote = RemoteUi::default();
        let mut rows = Vec::new();
        for path in ["/a", "/in", "/in/child/b", "/missing", "/b"] {
            let id = tabs.open();
            let tab = tabs.get_mut(id).unwrap();
            tab.explorer.path = path.into();
            if path != "/missing" {
                tab.explorer.listing = Listing::Ready {
                    entries: Vec::new(),
                    warning: None,
                };
            }
            rows.push(Destination::new(
                tabs.get(source).unwrap(),
                tabs.get(id).unwrap(),
                &remote,
            ));
        }
        assert!(rows[0].blocked.is_none() && rows[4].blocked.is_none());
        assert!(rows[1..4].iter().all(|row| row.blocked.is_some()));
        let mut dialog = Dialog {
            source,
            selection: selection(tabs.get(source).unwrap(), &remote).unwrap(),
            summary: String::new(),
            rows,
            selected: Some(0),
            scroll: ScrollHandle::new(),
            remember: false,
            focus: Focus::List,
        };
        dialog.step(false);
        assert_eq!(dialog.selected, Some(4));
        dialog.step(true);
        assert_eq!(dialog.selected, Some(0));
        dialog.tab(true);
        assert!(dialog.focus == Focus::Copy);
        dialog.tab(false);
        assert!(dialog.focus == Focus::List);
        dialog.tab(false);
        assert!(dialog.focus == Focus::Remember);
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn forced_picker_fits_small_windows_and_rejects_a_changed_selection(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::file_interaction_tests::open_workspaces;
        let runtime = crate::build_runtime().unwrap();
        let input = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        std::fs::write(input.path().join("a"), "first").unwrap();
        std::fs::write(input.path().join("b"), "second").unwrap();
        let (view, cx, first, _) =
            open_workspaces(cx, &runtime, input.path(), output.path(), false);
        cx.simulate_resize(gpui::size(px(360.), px(280.)));
        cx.simulate_keystrokes("cmd-a shift-f8");
        cx.run_until_parked();
        let panel = cx.debug_bounds("workspace-copy").unwrap();
        let submit = cx.debug_bounds("workspace-copy-submit").unwrap();
        assert_eq!(panel.size.width, px(328.));
        assert!(submit.bottom() <= panel.bottom() - px(12.));
        assert!(cx.debug_bounds("workspace-copy-remember").is_none());
        cx.update(|_, cx| {
            view.update(cx, |shell, _| {
                let source = &mut shell.tabs.get_mut(first).unwrap().explorer;
                source.clear_selection();
                source.select_all();
            })
        });
        cx.simulate_click(submit.center(), gpui::Modifiers::none());
        cx.cx.read(|cx| {
            let shell = view.read(cx);
            assert!(!shell.workspace_copy_open());
            assert!(!shell.operations.busy());
            assert!(
                shell
                    .files
                    .status(first)
                    .is_some_and(|message| message.contains("changed"))
            );
        });
        assert_eq!(std::fs::read_dir(output.path()).unwrap().count(), 0);
    }
}
