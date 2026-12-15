//! Build contributions once from the clicked target and selection. Mouse and keyboard
//! navigation consume the same enabled rows, including optional flyouts.
use super::{ExplorerShell, FileAction, FileActions, FileMenuPath, Transfer, archive};
use crate::{assets, ux::SizeRequest};
use electro_goose::{
    TabId,
    remote::transport::RemoteSession,
    remote_workspace::{EntryKind, RemotePath},
};
use gpui::{
    Context, MouseButton, Pixels, Point, Window, div, point, prelude::*, px, relative, svg,
};
use std::{path::PathBuf, sync::Arc};

pub(super) enum Selection {
    Local(Vec<PathBuf>),
    Remote {
        folder: RemotePath,
        session: Arc<RemoteSession>,
        names: Vec<Vec<u8>>,
    },
}

pub(super) struct MenuContext {
    pub remote: bool,
    pub into_folder: bool,
    pub count: usize,
    pub item: Option<FileMenuPath>,
    pub selection: Option<Selection>,
    sizes: Option<SizeRequest>,
}

impl MenuContext {
    pub(super) fn capture(
        shell: &ExplorerShell,
        id: TabId,
        item: Option<FileMenuPath>,
        into_folder: bool,
        count: usize,
        remote: bool,
    ) -> Self {
        let selection = if count == 0 || item.is_none() {
            None
        } else if let Some(state) = shell.remote.state(id) {
            shell.remote.session(id).and_then(|session| {
                let names = state
                    .selected_entries()
                    .map(|e| {
                        matches!(e.kind, EntryKind::File | EntryKind::Directory)
                            .then(|| e.name.clone())
                    })
                    .collect::<Option<Vec<_>>>()?;
                (names.len() == count).then(|| Selection::Remote {
                    folder: state.path.clone(),
                    session,
                    names,
                })
            })
        } else {
            shell.tabs.get(id).and_then(|tab| {
                let paths = tab
                    .explorer
                    .selected_entries()
                    .map(|e| (e.is_dir || e.identity.is_some()).then(|| e.path.clone()))
                    .collect::<Option<Vec<_>>>()?;
                (paths.len() == count).then_some(Selection::Local(paths))
            })
        };
        Self {
            remote,
            into_folder,
            count,
            sizes: shell.size_request(id, item.is_none()),
            item,
            selection,
        }
    }

    pub fn filename(&self) -> Option<&[u8]> {
        match self.item.as_ref()? {
            FileMenuPath::Local(path) => Some(path.file_name()?.as_encoded_bytes()),
            FileMenuPath::Remote(path) => path.as_bytes().rsplit(|b| *b == b'/').next(),
        }
    }

    fn supports_paste(&self, files: &FileActions) -> bool {
        let local = files.clipboard_entry();
        if self.remote {
            local.is_some_and(|entry| matches!(entry.transfer, Transfer::Copy))
        } else {
            local.is_some() || files.remote_clipboard.is_some()
        }
    }

    fn rows(&self, files: &FileActions) -> Vec<Row> {
        let actions = match (self.count > 0, self.remote) {
            (true, true) => super::REMOTE_ITEM_ACTIONS,
            (true, false) => super::ITEM_ACTIONS,
            (false, _) => super::FOLDER_ACTIONS,
        };
        let mut rows: Vec<_> = actions
            .iter()
            .copied()
            .filter(|action| {
                action.available() && (*action != FileAction::Rename || self.count == 1)
            })
            .map(|action| self.file_row(action, files))
            .collect();

        // Context-specific contributions sit between the standard actions and Get Info.
        if let Some(request) = &self.sizes {
            rows.push(Row {
                label: request.label(),
                icon: if matches!(request, SizeRequest::Stop(_)) {
                    assets::STOP_ICON
                } else {
                    assets::FOLDER_ICON
                },
                shortcut: "",
                enabled: true,
                command: Command::FolderSizes,
            });
        }
        archive::contribute(self, &mut rows);
        rows.push(self.file_row(FileAction::Info, files));
        rows
    }

    fn file_row(&self, action: FileAction, files: &FileActions) -> Row {
        let icon = match action {
            FileAction::Info if self.into_folder || self.item.is_none() => assets::FOLDER_ICON,
            FileAction::Info => assets::FILE_ICON,
            FileAction::Cut => assets::CUT_ICON,
            FileAction::Copy => assets::COPY_ICON,
            FileAction::Paste => assets::PASTE_ICON,
            FileAction::Rename => assets::RENAME_ICON,
            FileAction::NewFolder => assets::NEW_FOLDER_ICON,
            FileAction::Delete => assets::TRASH_ICON,
        };
        Row {
            label: action.label(self.into_folder, self.remote),
            icon,
            shortcut: "",
            enabled: action != FileAction::Paste || self.supports_paste(files),
            command: Command::File(action),
        }
    }
}

pub(super) enum Command {
    File(FileAction),
    FolderSizes,
    Archive(archive::Action),
    Submenu(Vec<Row>),
}

pub(super) struct Row {
    pub label: &'static str,
    pub icon: &'static str,
    pub shortcut: &'static str,
    pub enabled: bool,
    pub command: Command,
}

pub(super) struct FileMenu {
    pub tab: TabId,
    position: Point<Pixels>,
    context: MenuContext,
    rows: Vec<Row>,
    highlighted: Option<usize>,
    submenu: Option<usize>,
    child: Option<usize>,
}

impl FileMenu {
    pub(super) fn new(
        tab: TabId,
        position: Point<Pixels>,
        context: MenuContext,
        files: &FileActions,
    ) -> Self {
        let rows = context.rows(files);
        Self {
            tab,
            position,
            context,
            rows,
            highlighted: None,
            submenu: None,
            child: None,
        }
    }

    fn children(&self) -> Option<&[Row]> {
        match &self.rows.get(self.submenu?)?.command {
            Command::Submenu(rows) => Some(rows),
            _ => None,
        }
    }

    fn highlight(&mut self, index: usize, child: bool) {
        if child {
            self.child = Some(index);
        } else {
            self.highlighted = Some(index);
            self.submenu =
                Some(index).filter(|&i| matches!(self.rows[i].command, Command::Submenu(_)));
            self.child = None;
        }
    }

    fn step(&mut self, forward: bool) {
        let rows = self.children().unwrap_or(&self.rows);
        let current = if self.submenu.is_some() {
            self.child
        } else {
            self.highlighted
        };
        let count = rows.len();
        let start = current.unwrap_or(if forward { count.saturating_sub(1) } else { 0 });
        let next = (1..=count)
            .map(|n| {
                if forward {
                    (start + n) % count
                } else {
                    (start + count - n) % count
                }
            })
            .find(|&i| rows[i].enabled);
        if self.submenu.is_some() {
            self.child = next;
        } else {
            self.highlighted = next;
        }
    }
}

impl ExplorerShell {
    pub(crate) fn select_file_menu_item(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &mut self.files.menu else {
            return false;
        };
        menu.step(forward);
        cx.notify();
        true
    }

    pub(crate) fn file_menu_arrow(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &mut self.files.menu else {
            return false;
        };
        match key {
            "left" => {
                menu.submenu = None;
                menu.child = None;
            }
            "right" => {
                if let Some(index) = menu.highlighted {
                    menu.highlight(index, false);
                    if menu.submenu.is_some() {
                        menu.step(true);
                    }
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(crate) fn activate_file_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = &mut self.files.menu else {
            return false;
        };
        let Some(index) = menu.highlighted else {
            return true;
        };
        let row = menu
            .child
            .and_then(|i| menu.children()?.get(i))
            .unwrap_or(&menu.rows[index]);
        if !row.enabled {
            return true;
        }
        let id = menu.tab;
        match row.command {
            Command::Submenu(_) => {
                menu.highlight(index, false);
                menu.step(true);
                cx.notify();
            }
            Command::File(action) => {
                let target = match action {
                    FileAction::Info => menu.context.item.clone(),
                    FileAction::Paste if menu.context.into_folder => menu.context.item.clone(),
                    _ => None,
                };
                self.run_file_action(id, action, target.as_ref(), window, cx);
            }
            Command::FolderSizes => {
                let request = menu.context.sizes.take();
                self.files.dismiss_menu();
                if let Some(request) = request {
                    self.calculate_sizes(id, request);
                }
                cx.notify();
            }
            Command::Archive(action) => {
                let selection = menu.context.selection.take();
                self.files.dismiss_menu();
                if let Some(selection) = selection {
                    self.archive_action(id, selection, action, window, cx);
                }
                cx.notify();
            }
        }
        true
    }
}

pub(crate) fn render_file_menu(
    shell: &ExplorerShell,
    window: &Window,
    cx: &mut Context<ExplorerShell>,
) -> Option<impl IntoElement> {
    let menu = shell.files.menu.as_ref()?;
    let viewport = window.viewport_size();
    let width = px(238.).min(viewport.width);
    let row_height = px(34.);
    let clamp = |y: Pixels, count: usize| {
        y.clamp(
            px(0.),
            (viewport.height - row_height * count as f32 - px(10.)).max(px(0.)),
        )
    };
    let origin = point(
        menu.position.x.clamp(px(0.), viewport.width - width),
        clamp(menu.position.y, menu.rows.len()),
    );
    let theme = shell.theme;
    let panel = |rows: &[Row], position: Point<Pixels>, child: bool| {
        div()
            .id(if child { "file-submenu" } else { "file-menu" })
            .absolute()
            .left(position.x)
            .top(position.y)
            .w(width)
            .max_h(relative(1.))
            .overflow_y_scroll()
            .py_1()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(rows.iter().enumerate().map(|(index, row)| {
                let highlighted = if child { menu.child } else { menu.highlighted };
                let label = row.label;
                div()
                    .id(("file-menu-action", index))
                    .debug_selector(|| format!("file-menu-action-{index}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .mx_1()
                    .px_2()
                    .h(row_height)
                    .rounded(px(6.))
                    .text_sm()
                    .when(highlighted == Some(index), |el| el.bg(theme.selected))
                    .when(!row.enabled, |el| el.text_color(theme.muted).opacity(0.65))
                    .when(row.enabled, |el| {
                        el.cursor_pointer()
                            .hover(move |style| style.bg(theme.elevated))
                            .on_hover(cx.listener(move |this, hovered, _, cx| {
                                if *hovered && let Some(menu) = &mut this.files.menu {
                                    menu.highlight(index, child);
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(menu) = &mut this.files.menu {
                                        menu.highlight(index, child);
                                        this.activate_file_menu(window, cx);
                                    }
                                }),
                            )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(svg().path(row.icon).size(px(16.)).text_color(theme.muted))
                            .child(
                                div()
                                    .debug_selector(|| format!("menu-{label}"))
                                    .child(label),
                            ),
                    )
                    .child(div().text_color(theme.muted).child(match row.command {
                        Command::File(action) => shell.shortcuts.label(action.command()),
                        _ => row.shortcut.to_owned(),
                    }))
            }))
    };
    let dismiss = || {
        cx.listener(|this, _, _, cx| {
            this.files.dismiss_menu();
            cx.notify();
        })
    };
    let mut overlay = div()
        .id("file-menu-overlay")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, dismiss())
        .on_mouse_down(MouseButton::Right, dismiss())
        .child(panel(&menu.rows, origin, false));
    if let (Some(index), Some(rows)) = (menu.submenu, menu.children()) {
        let left = if origin.x + width * 2. <= viewport.width {
            origin.x + width
        } else {
            (origin.x - width).max(px(0.))
        };
        let top = clamp(origin.y + row_height * index as f32, rows.len());
        overlay = overlay.child(panel(rows, point(left, top), true));
    }
    Some(overlay)
}
