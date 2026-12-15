use super::*;
use address_bar::Address;
use electro_goose::remote_workspace::EntryKind;

impl ExplorerShell {
    pub(crate) fn handle_shortcut(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use Command::*;
        let Some(command) =
            self.shortcuts
                .resolve(&event.keystroke, self.media.active(), shifted_period(cx))
        else {
            return false;
        };
        if self.files.menu_open()
            || self.media_menu_open()
            || self.tab_menu.is_some()
            || self.new_workspace_menu.is_some()
            || self.operations.open()
            || cx.has_active_drag()
        {
            return false;
        }
        let available = if self.address.is_some() || self.find_focused(window, cx) {
            matches!(
                command,
                NextTab | PreviousTab | NextWorkspace | PreviousWorkspace
            ) || (self.address.is_none() && matches!(command, Find | FindNext | FindPrevious))
        } else if self.ux.look.is_some() {
            matches!(
                command,
                Look | Cinema | CopyMedia | UndoMedia | ToggleMediaMode | Strip
            )
        } else if self.media.active() {
            self.media_shortcuts_available(cx)
                && (self.browse_ready(window, cx)
                    || matches!(
                        command,
                        CopyMedia
                            | UndoMedia
                            | ContextMenu
                            | ToggleMediaMode
                            | OpenSettings
                            | Palette
                            | Shortcuts
                    ))
        } else {
            self.browse_ready(window, cx)
        };
        if !available {
            return false;
        }
        if !event.is_held
            || matches!(
                command,
                NarrowList
                    | WidenList
                    | FindNext
                    | FindPrevious
                    | FocusPreviousItem
                    | FocusNextItem
            )
        {
            self.run_command(command, window, cx);
        }
        true
    }

    pub(crate) fn offers_command(&self, command: Command) -> bool {
        use Command::*;
        let Some(tab) = self.tabs.active() else {
            return matches!(
                command,
                NewTab
                    | RestoreTab
                    | Overview
                    | OpenSettings
                    | Shortcuts
                    | OpenWorkspaces
                    | SaveWorkspaces
                    | ResetWorkspaces
                    | ConnectServer
                    | Operations
                    | Saved
                    | ToggleMediaMode
            );
        };
        let id = tab.id();
        let remote = self.remote.state(id);
        let count = remote.map_or_else(|| tab.explorer.selection_count(), |s| s.selection_count());
        if remote.is_some()
            && matches!(
                command,
                ShelfAdd | ShelfPaste | Look | ToggleMediaMode | Rename | Cut | TogglePreview
            )
        {
            return false;
        }
        match command {
            FindNext | FindPrevious => self.ux.searches.contains_key(&id),
            Cut | Copy | Delete | Rename => {
                file_actions::TRANSFERS_AVAILABLE && count > 0 && (command != Rename || count == 1)
            }
            Paste | CopyWorkspace | ChooseWorkspace => file_actions::TRANSFERS_AVAILABLE,
            OpenFolder => count == 1 && self.selected_folder(id).is_some(),
            _ => true,
        }
    }

    pub(crate) fn workspace_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use Command::*;
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let id = tab.id();
        if let Some(action) = file_actions::FileAction::for_command(command) {
            self.shortcut_file_action(&action, window, cx);
            return;
        }
        match command {
            FocusPreviousItem | FocusNextItem | ToggleSelection => {
                self.focus_file_item(id, command, cx);
            }
            FocusLeft | FocusRight | FocusUp | FocusDown => {
                let edge = match command {
                    FocusLeft => DockEdge::Left,
                    FocusRight => DockEdge::Right,
                    FocusUp => DockEdge::Top,
                    _ => DockEdge::Bottom,
                };
                if let Some(next) = self.tabs.neighbor(edge) {
                    self.focus_workspace(next, window, cx);
                }
            }
            SplitRight | SplitBelow => {
                let edge = if command == SplitRight {
                    DockEdge::Right
                } else {
                    DockEdge::Bottom
                };
                self.tabs.open_docked(tab.group(), edge);
            }
            Address | Back | Forward | Parent | Refresh => {
                self.folder_command(id, command, window, cx)
            }
            OpenFolder => self.open_selected_folder(id, cx),
            FindNext | FindPrevious => self.step_search(id, command == FindNext, cx),
            ContextMenu if self.media.active() => {
                self.open_media_context(window.mouse_position(), window, cx)
            }
            ContextMenu => {
                let selected = if let Some(state) = self.remote.state(id) {
                    state.selected_entries().next().map(|e| {
                        (
                            FileMenuPath::Remote(e.path.clone()),
                            e.kind == EntryKind::Directory,
                        )
                    })
                } else {
                    tab.explorer
                        .selected_entries()
                        .next()
                        .map(|e| (FileMenuPath::Local(e.path.clone()), e.is_dir))
                };
                let (item, folder) =
                    selected.map_or((None, false), |(item, dir)| (Some(item), dir));
                let size = window.viewport_size();
                self.open_file_menu(
                    id,
                    item,
                    folder,
                    point(size.width * 0.4, size.height * 0.35),
                    window,
                    cx,
                );
            }
            Logs => self.toggle_log(id, cx),
            Terminal => self.toggle_terminal(id, window, cx),
            ToggleHidden | TogglePreview | Icons | List => self.change_view(id, command, cx),
            _ => self.ux_command(command, window, cx),
        }
    }

    pub(crate) fn change_view(&mut self, id: TabId, command: Command, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(id) {
            match command {
                Command::ToggleHidden => {
                    self.ux.clear_file_cursor(id);
                    if !self.remote.toggle_hidden(id) {
                        tab.explorer.toggle_hidden()
                    }
                }
                Command::TogglePreview => tab.preview_visible = !tab.preview_visible,
                Command::Icons => tab.file_view = FileView::Icons,
                Command::List => tab.file_view = FileView::List,
                _ => return,
            }
            self.sync_media_preview(cx);
            cx.notify();
        }
    }

    fn selected_folder(&self, id: TabId) -> Option<Address> {
        if let Some(state) = self.remote.state(id) {
            let entry = state.selected_entries().next()?;
            (state.selection_count() == 1 && entry.kind == EntryKind::Directory)
                .then(|| Address::Remote(entry.path.clone()))
        } else {
            let state = &self.tabs.get(id)?.explorer;
            let entry = state.selected_entries().next()?;
            (state.selection_count() == 1 && entry.is_dir)
                .then(|| Address::Local(entry.path.clone()))
        }
    }

    pub(crate) fn open_selected_folder(&mut self, id: TabId, cx: &mut Context<Self>) {
        match self.selected_folder(id) {
            Some(Address::Remote(path)) => self.load_remote(id, Some(path), cx),
            Some(Address::Local(path)) => self.navigate(id, path, cx),
            None => {}
        }
    }

    fn folder_command(
        &mut self,
        id: TabId,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use Command::{Address as Edit, Back, Forward, Parent, Refresh};
        if let Some(state) = self.remote.state(id) {
            if self.remote.session(id).is_none() {
                self.file_message(id, "Reconnect to browse this folder.".into(), cx);
                return;
            }
            match command {
                Edit => self.edit_address(id, &Address::Remote(state.path.clone()), window, cx),
                Back | Forward => self.navigate_remote_history(id, command == Back, cx),
                Parent => {
                    if state.path.as_bytes() != b"/"
                        && let Some(parent) = address_bar::remote_destination(&state.path, "..")
                    {
                        self.load_remote(id, Some(parent), cx);
                    }
                }
                Refresh => self.load_remote(id, None, cx),
                _ => {}
            }
        } else if let Some(tab) = self.tabs.get(id) {
            match command {
                Edit => {
                    self.edit_address(id, &Address::Local(tab.explorer.path.clone()), window, cx)
                }
                Back | Forward => {
                    let direction = if command == Back {
                        NavigationDirection::Back
                    } else {
                        NavigationDirection::Forward
                    };
                    self.load_directory(id, Some(DirectoryNavigation::History(direction)), cx);
                }
                Parent => {
                    if let Some(parent) = tab.explorer.path.parent() {
                        self.navigate(id, parent.to_owned(), cx)
                    }
                }
                Refresh => self.load_directory(id, None, cx),
                _ => {}
            }
        }
    }
}
