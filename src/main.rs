mod activity;
mod address_bar;
#[cfg(target_os = "macos")]
mod app_icon;
mod assets;
mod chat;
mod connection_dialog;
mod diff;
mod explorer_view;
mod file_actions;
#[cfg(all(test, target_os = "macos"))]
mod file_interaction_tests;
mod file_list;
mod file_scrollbar;
mod media_mode;
mod media_preview;
mod modal;
mod name_input;
mod open;
mod operations;
mod remote_ui;
mod resize;
mod session;
mod settings_ui;
mod shortcuts;
use shortcuts::{Shortcuts, apply_shortcuts};
mod terminal;
mod theme;
mod ux;
mod window_placement;

use electro_goose::explorer::{Entry, Listing, SelectionMode};
use electro_goose::file_operations::{
    FileHistory, FileOperation, FileOperationQueue, OperationProgress,
};
use electro_goose::remote_workspace::RemoteListing;
use electro_goose::settings::{Settings, SettingsFile, user_data_directory};
use electro_goose::{
    Command, CommandPalette, DockEdge, DockLayout, FileView, GroupId, Tab, TabId, Tabs,
};
use explorer_view::{
    FILE_TILE_HEIGHT, FILE_TILE_WIDTH, FileItem, breadcrumb_bar, empty_folder_message,
    explorer_message, explorer_path_bar, explorer_status_bar, file_list_header,
};
use file_actions::{FileActions, FileDrag, FileMenuPath};
use file_scrollbar::FileScrollbarDrag;
use gpui::{
    AnyElement, App, Application, Context, FocusHandle, KeyBinding, KeyDownEvent, Menu, MenuItem,
    MouseButton, MouseDownEvent, NavigationDirection, Pixels, Point, PromptLevel, ScrollHandle,
    Task, Window, WindowBounds, WindowOptions, actions, anchored, div, point, prelude::*, px,
    relative, size, svg,
};
use media_mode::MediaRole;
use resize::{ResizeDrag, ResizeHandles, ResizeTarget};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};
use theme::Theme;
use window_placement::WindowPlacement;

actions!(
    explorer,
    [
        OpenFind,
        RevealMatch,
        Activate,
        OpenSettings,
        OpenWorkspaces,
        SaveWorkspaces,
        OpenPalette,
        ClosePalette,
        SelectAllFiles,
        NextCommand,
        PreviousCommand,
        Quit,
        CloseWindow,
        OpenShortcuts,
        About
    ]
);

const APP_NAME: &str = "Elgo";

#[derive(Clone)]
struct TabDrag {
    id: TabId,
    title: String,
}
impl Render for TabDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        div()
            .px_3()
            .py_2()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.accent)
            .shadow_lg()
            .child(self.title.clone())
    }
}

enum DirectoryNavigation {
    Open(PathBuf),
    History(NavigationDirection),
}

#[derive(Clone, Copy)]
enum NewWorkspace {
    Local,
    Ssh,
    Docked(DockEdge),
}

struct NewWorkspaceMenu {
    group: GroupId,
    position: Point<Pixels>,
    choices: [NewWorkspace; 2],
}

struct ExplorerShell {
    ux: ux::Ux,
    journal: Option<FileHistory>,
    focus: FocusHandle,
    address: Option<address_bar::AddressEditor>,
    settings_focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    palette: Option<ux::Palette>,
    preferences: Option<settings_ui::Preferences>,
    ai_config: electro_goose::assistant::Config,
    ai_file: Option<settings_ui::JsonFile>,
    chats: HashMap<TabId, chat::Chat>,
    chat_session: u64,
    settings_file: Option<SettingsFile>,
    shortcuts: Shortcuts,
    shortcut_file: Option<settings_ui::ShortcutFile>,
    tabs: Tabs,
    file_operations: FileOperationQueue,
    operations: operations::Operations,
    files: FileActions,
    terminals: HashMap<TabId, terminal::Terminal>,
    diff: Option<diff::DiffMode>,
    media: media_mode::MediaMode,
    directory_loads: HashMap<TabId, Task<()>>,
    file_scrolls: HashMap<TabId, ScrollHandle>,
    scrollbar_drag: FileScrollbarDrag,
    resize_drag: ResizeDrag,
    column_menu: Option<explorer_view::ColumnMenu>,
    tab_menu: Option<(TabId, Point<Pixels>)>,
    new_workspace_menu: Option<NewWorkspaceMenu>,
    theme: Theme,
    plex_available: bool,
    storage_warning: Option<String>,
    workspace_file_busy: bool,
    remote: remote_ui::RemoteUi,
    runtime: tokio::runtime::Handle,
}

impl ExplorerShell {
    fn new(
        file_operations: FileOperationQueue,
        settings: Settings,
        plex_available: bool,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        cx.observe_window_activation(window, |shell, window, cx| {
            if !window.is_window_active() {
                shell.end_marquee(cx);
            }
        })
        .detach();
        let settings_focus = cx.focus_handle();
        focus.focus(window);
        Self {
            ux: ux::Ux::new(cx),
            journal: None,
            focus,
            address: None,
            settings_focus,
            previous_focus: None,
            palette: None,
            preferences: None,
            ai_config: Default::default(),
            ai_file: None,
            chats: HashMap::new(),
            chat_session: 0,
            settings_file: None,
            shortcuts: Shortcuts::default(),
            shortcut_file: None,
            tabs: Tabs::with_settings(settings),
            file_operations,
            operations: Default::default(),
            files: FileActions::default(),
            terminals: HashMap::new(),
            diff: None,
            media: media_mode::MediaMode::new(cx),
            directory_loads: HashMap::new(),
            file_scrolls: HashMap::new(),
            scrollbar_drag: FileScrollbarDrag::default(),
            resize_drag: ResizeDrag::default(),
            column_menu: None,
            tab_menu: None,
            new_workspace_menu: None,
            theme: Theme::default(),
            plex_available,
            storage_warning: None,
            workspace_file_busy: false,
            remote: remote_ui::RemoteUi::default(),
            runtime,
        }
    }

    fn navigate(&mut self, id: TabId, path: PathBuf, cx: &mut Context<Self>) {
        self.load_directory(id, Some(DirectoryNavigation::Open(path)), cx);
    }

    fn navigate_with_mouse(
        &mut self,
        event: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let MouseButton::Navigate(direction) = event.button
            && self.palette.is_none()
            && self.ux.look.is_none()
            && !self.ux.about
            && !self.files.dialog_open()
            && !self.remote.dialog_open()
            && !self.operations.open()
            && self.column_menu.is_none()
            && self.tab_menu.is_none()
            && self.new_workspace_menu.is_none()
            && !cx.has_active_drag()
            && let Some(id) = self.tabs.active_id()
        {
            cx.stop_propagation();
            if self.remote.contains(id) {
                self.navigate_remote_history(
                    id,
                    matches!(direction, NavigationDirection::Back),
                    cx,
                );
            } else {
                self.load_directory(id, Some(DirectoryNavigation::History(direction)), cx);
            }
        }
    }

    fn load_directory(
        &mut self,
        id: TabId,
        navigation: Option<DirectoryNavigation>,
        cx: &mut Context<Self>,
    ) {
        self.start_listing(id, navigation, false, cx);
    }

    fn load_more(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some((generation, cursor)) = self
            .workspace_mut(id)
            .and_then(|tab| tab.explorer.begin_page())
        else {
            return;
        };
        let request = self.file_operations.submit(FileOperation::Continue(cursor));
        let task = cx.spawn(async move |this, cx| {
            let result = match request {
                Ok(operation) => operation.result().await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.workspace_mut(id)
                    && tab.explorer.append_page(generation, result)
                {
                    if let Some(task) = this.directory_loads.remove(&id) {
                        task.detach();
                    }
                    this.reveal_arrivals(id, cx);
                    cx.notify();
                }
            });
        });
        self.directory_loads.insert(id, task);
    }

    fn start_listing(
        &mut self,
        id: TabId,
        navigation: Option<DirectoryNavigation>,
        select_all: bool,
        cx: &mut Context<Self>,
    ) {
        // Media navigation and explicit Select All need the complete sequence.
        let media = self.media.role(id).is_some();
        if self.remote.contains(id) {
            return;
        }
        let navigated = navigation.is_some();
        self.ux.available.remove(&id);
        self.ux.reveal.remove(&id);
        let previous = self
            .workspace(id)
            .map(|tab| tab.explorer.path.clone())
            .unwrap_or_default();
        if navigated
            && !media
            && let Some(tab) = self.workspace(id)
        {
            let n = tab.explorer.loaded_count();
            let offset = self
                .file_scrolls
                .get(&id)
                .map(ScrollHandle::offset)
                .unwrap_or_default();
            self.ux.remember(id, previous.clone(), offset, n);
            self.ux.find = None;
        }
        let Some(tab) = self.workspace_mut(id) else {
            return;
        };
        let limit = if select_all {
            usize::MAX
        } else if navigated {
            0
        } else {
            tab.explorer.loaded_count()
        };
        let generation = match navigation {
            Some(DirectoryNavigation::Open(path)) => Some(tab.explorer.navigate(path)),
            Some(DirectoryNavigation::History(NavigationDirection::Back)) => tab.explorer.go_back(),
            Some(DirectoryNavigation::History(NavigationDirection::Forward)) => {
                tab.explorer.go_forward()
            }
            None => Some(tab.explorer.reload()),
        };
        let Some(generation) = generation else {
            return;
        };
        if navigated {
            tab.enter_local_folder(&previous);
        }
        let sort = tab.folder_sort();
        let path = tab.explorer.path.clone();
        if navigated {
            self.ux.searches.remove(&id);
        }
        let restore = navigated
            .then(|| self.ux.positions.get(&(id, path.clone())).copied())
            .flatten();
        let limit = restore.map_or(limit, |(_, n)| n.max(limit));
        if navigated && path != previous && !previous.as_os_str().is_empty() {
            self.ux.begin_slide(id, previous.starts_with(&path));
        }
        let request = if let Some(sort) = sort {
            FileOperation::ReadSorted(path, sort)
        } else if !media {
            FileOperation::Browse(path, limit)
        } else if path.as_os_str().is_empty() {
            FileOperation::ReadWorkingDirectory
        } else {
            FileOperation::ReadDirectory(path)
        };
        self.files.invalidate_drag(id);
        self.directory_loads.remove(&id);
        if navigated {
            self.operations.forget_arrivals(id);
            self.media_navigation_started(id);
            if let Some(scroll) = self.file_scrolls.get(&id) {
                scroll.set_offset(Point::default());
            }
            if self.media.role(id) == Some(MediaRole::Source) {
                self.sync_media_preview(cx);
            }
        }
        let mut operation = match self.file_operations.submit(request) {
            Ok(operation) => operation,
            Err(error) => {
                if let Some(tab) = self.workspace_mut(id) {
                    tab.explorer.finish(generation, Err(error));
                }
                self.operations.forget_arrivals(id);
                self.log_listing(id);
                self.media_listing_finished(id, navigated, cx);
                cx.notify();
                return;
            }
        };
        let task = cx.spawn(async move |this, cx| {
            while let Some(progress @ OperationProgress::Running { .. }) =
                operation.next_progress().await
            {
                let _ = this.update(cx, |this, cx| {
                    if let Some(tab) = this.workspace_mut(id)
                        && tab.explorer.update_progress(generation, progress)
                    {
                        cx.notify();
                    }
                });
            }
            let result = operation.result().await;
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            let space = result.as_ref().ok().map(|dir| {
                let path = dir.path.clone();
                cx.background_executor().spawn(async move {
                    let fs = rustix::fs::statvfs(&path).ok()?;
                    fs.f_bavail.checked_mul(fs.f_frsize)
                })
            });
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.workspace_mut(id)
                    && tab.explorer.finish(generation, result)
                {
                    if select_all && matches!(tab.explorer.listing, Listing::Ready { .. }) {
                        tab.explorer.select_all();
                    }
                    if navigated && !media && matches!(tab.explorer.listing, Listing::Ready { .. })
                    {
                        if previous.parent() == Some(tab.explorer.path.as_path()) {
                            tab.explorer.select(&previous, SelectionMode::Replace);
                        }
                        if let Some((offset, _)) = restore
                            && let Some(scroll) = this.file_scrolls.get(&id)
                        {
                            scroll.set_offset(offset);
                        }
                    }
                    if let Some(task) = this.directory_loads.remove(&id) {
                        task.detach();
                    }
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    if let Some(space) = space {
                        cx.spawn(async move |this, cx| {
                            if let Some(bytes) = space.await {
                                let _ = this.update(cx, |this, cx| {
                                    if this.workspace(id).is_some_and(|t| {
                                        t.explorer.listing_generation() == generation
                                    }) {
                                        this.ux.available.insert(id, bytes);
                                        cx.notify();
                                    }
                                });
                            }
                        })
                        .detach();
                    }
                    this.reveal_arrivals(id, cx);
                    this.log_listing(id);
                    this.media_listing_finished(id, navigated, cx);
                    cx.notify();
                }
            });
        });
        self.directory_loads.insert(id, task);
        cx.notify();
    }

    fn close_tab(&mut self, id: TabId) {
        self.operations.close_tab(id);
        self.ux.forget(id);
        self.remote.close(id);
        self.directory_loads.remove(&id);
        self.file_scrolls.remove(&id);
        self.terminals.remove(&id);
        self.chats.remove(&id);
        self.files.close_tab(id);
        self.tabs.close(id);
    }

    fn reset_workspaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.media.active() {
            self.toggle_media_mode(window, cx);
            if self.media.active() {
                return;
            }
        }
        let ids: Vec<_> = self.workspaces().map(Tab::id).collect();
        for id in ids {
            self.close_tab(id);
        }
        self.ux = ux::Ux::new(cx);
        self.media.clear_layout();
        self.files = FileActions::default();
        self.address = None;
        self.focus.focus(window);
        cx.notify();
    }

    fn show_workspace_menu(
        &mut self,
        id: TabId,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() || self.files.dialog_open() {
            return;
        }
        let viewport = window.viewport_size();
        self.tab_menu = Some((
            id,
            gpui::point(
                position.x.min((viewport.width - px(276.)).max(px(0.))),
                position.y.min((viewport.height - px(250.)).max(px(0.))),
            ),
        ));
        self.new_workspace_menu = None;
        self.dismiss_media_context();
        cx.stop_propagation();
        cx.notify();
    }

    fn resize(&mut self, steps: i8, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.active_mut() {
            tab.split.resize(steps);
        }
        cx.notify();
    }
    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if self.ux.about
            || self.files.dialog_open()
            || self.remote.dialog_open()
            || cx.has_active_drag()
        {
            return;
        }
        if !command.in_mode(self.media.active()) || self.operations.open() {
            return;
        }
        self.files.dismiss_menu();
        let panel_focused = self.chat_focused(window, cx)
            || self
                .terminals
                .values()
                .any(|term| term.focus.is_focused(window));
        let previous_tab = self.tabs.active_id();
        let find_focused = self.find_focused(window, cx);
        self.ux.record(command);
        match command {
            Command::Diff => self.open_diff(window, cx),
            Command::Find => self.open_find(window, cx),
            Command::Shortcuts => self.open_shortcuts(window, cx),
            Command::Palette => self.open_palette(&OpenPalette, window, cx),
            Command::CopyWorkspace | Command::ChooseWorkspace => {
                self.copy_to_workspace(command == Command::ChooseWorkspace, window, cx)
            }
            Command::AiChat => {
                if let Some(tab) = previous_tab {
                    self.toggle_chat(tab, window, cx);
                }
            }
            Command::Operations => {
                if let Some(tab) = previous_tab {
                    self.show_operations(tab, None, window, cx);
                }
            }
            Command::SelectAll => self.select_all_files(&SelectAllFiles, window, cx),
            Command::OpenSettings => self.open_settings(&OpenSettings, window, cx),
            Command::NarrowList => self.resize(-1, cx),
            Command::WidenList => self.resize(1, cx),
            Command::NewTab => {
                self.tabs.open();
            }
            Command::CloseTab => {
                if let Some(id) = self.tabs.active_id() {
                    self.close_tab(id);
                }
            }
            Command::MinimizeTab => {
                if let Some(id) = self.tabs.active_id() {
                    self.tabs.minimize(id);
                }
            }
            Command::RestoreTab => self.tabs.restore_next(),
            Command::Overview => {
                self.open_palette(&OpenPalette, window, cx);
                if let Some(palette) = &mut self.palette {
                    palette.set_query("@".into(), cx);
                }
            }
            Command::MoveTabLeft => self.tabs.move_active(false),
            Command::MoveTabRight => self.tabs.move_active(true),
            Command::NextTab => self.tabs.cycle_group(true),
            Command::PreviousTab => self.tabs.cycle_group(false),
            Command::NextWorkspace => self.tabs.cycle(true),
            Command::PreviousWorkspace => self.tabs.cycle(false),
            Command::ToggleMediaMode
                if !self.media.active()
                    && self
                        .tabs
                        .active_id()
                        .is_some_and(|id| self.remote.contains(id)) =>
            {
                if let Some(id) = self.tabs.active_id() {
                    self.file_message(
                        id,
                        "Choose a local workspace to enter Media Mode.".into(),
                        cx,
                    );
                }
            }
            Command::ToggleMediaMode => self.toggle_media_mode(window, cx),
            Command::ChooseDestination => self.choose_destination(cx),
            Command::CopyMedia => self.copy_media(window, cx),
            Command::UndoMedia => self.undo_media(window, cx),
            Command::SaveWorkspaces => self.save_workspaces(window, cx),
            Command::OpenWorkspaces => self.open_workspaces(window, cx),
            Command::ResetWorkspaces => {
                let answer = window.prompt(
                    PromptLevel::Warning,
                    "Reset workspaces to one home folder?",
                    Some("This closes all workspaces, including terminals and SSH connections. Your settings and window position will stay the same."),
                    &["Cancel", "Reset Workspaces"], cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    if matches!(answer.await, Ok(1)) {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.reset_workspaces(window, cx);
                        });
                    }
                })
                .detach();
            }
            Command::ConnectServer => self.open_connection(None, window, cx),
            other => self.workspace_command(other, window, cx),
        }
        if (panel_focused || find_focused || self.address.is_some())
            && previous_tab != self.tabs.active_id()
        {
            self.address = None;
            self.focus.focus(window);
        }
        cx.notify();
    }
    fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_none()
            && !self.ux.about
            && !self.files.dialog_open()
            && !self.remote.dialog_open()
            && !cx.has_active_drag()
        {
            self.column_menu = None;
            self.tab_menu = None;
            self.new_workspace_menu = None;
            self.files.dismiss_menu();
            self.previous_focus = window.focused(cx);
            self.dismiss_media_context();
            self.palette = Some(ux::Palette::new(self, window, cx));
            cx.notify();
        }
    }
    fn dismiss_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self.ux.panel = None;
            self.ux.job = None;
            self.ux.profiles = None;
            self.previous_focus
                .take()
                .unwrap_or_else(|| self.focus.clone())
                .focus(window);
            cx.notify();
        }
    }
    fn close_palette(&mut self, _: &ClosePalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.ux.about {
            self.ux.about = false;
            cx.notify();
            return;
        }
        if self.cancel_marquee(cx) {
            return;
        }
        if cx.stop_active_drag(window) {
            self.cancel_spring(cx);
            return;
        }
        if self.cancel_remote_dialog(window, cx) || self.dismiss_file_dialog(window, cx) {
            return;
        }
        if self.files.dismiss_menu() {
            cx.notify();
            return;
        }
        if self.column_menu.take().is_some() || self.tab_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.new_workspace_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.dismiss_media_context() {
            cx.notify();
            return;
        }
        if self.palette.is_none()
            && (self.ux.look.take().is_some() || self.ux.find.take().is_some())
        {
            cx.notify();
            return;
        }
        if self.palette.is_none()
            && !self.media.active()
            && let Some(id) = self.tabs.active_id()
            && self.ux.searches.contains_key(&id)
        {
            self.close_find(id, window, cx);
            return;
        }
        if self.palette.is_none() && self.cancel_remote_transfer(cx) {
            return;
        }
        if self.palette.is_none() && self.media.active() {
            self.media.cancel();
        } else if self.palette.is_none()
            && self.files.cancel_cut()
            && let Some(id) = self.tabs.active_id()
        {
            self.file_message(id, "Cut cancelled. Files are unchanged.".into(), cx);
        } else if self.browse_ready(window, cx)
            && let Some(id) = self.tabs.active_id()
        {
            self.ux.clear_file_cursor(id);
            if self.remote.contains(id) {
                self.remote.clear_selection(id);
            } else if let Some(tab) = self.tabs.get_mut(id) {
                tab.explorer.clear_selection();
            }
            cx.notify();
        }
        self.dismiss_palette(window, cx);
    }
    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        if self.activate_column_menu(cx)
            || self.confirm_remote_dialog(window, cx)
            || self.confirm_file_dialog(window, cx)
            || self.activate_file_menu(window, cx)
            || self.activate_media_context(cx)
        {
            return;
        }
        if let Some(palette) = &self.palette {
            if palette.input.read(cx).is_composing() {
                cx.propagate();
            } else if let Some(row) = self.choices(palette).get(palette.search.selected_index()) {
                self.choose(row.action.clone(), window, cx);
            }
        } else if self.ux.look.is_none() && self.browse_ready(window, cx) {
            if self.media.active() {
                if let Some(id) = self.focused_media_list(window) {
                    self.open_selected_item(id, window, cx);
                }
            } else if let Some(id) = self.tabs.active_id()
                && !self.reveal_nested_match(id, window, cx)
            {
                self.open_selected_item(id, window, cx);
            }
        }
    }
    fn next_command(&mut self, _: &NextCommand, window: &mut Window, cx: &mut Context<Self>) {
        if self.step_column_menu(true, cx) || self.select_file_menu_item(true, cx) {
            return;
        }
        if self.palette.is_some() {
            self.step_choice(true, cx);
        } else if self.media.active() && self.ux.look.is_none() {
            self.media_list_move(true, window, cx);
        } else {
            self.step_file(true, window, cx);
        }
    }
    fn previous_command(
        &mut self,
        _: &PreviousCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.step_column_menu(false, cx) || self.select_file_menu_item(false, cx) {
            return;
        }
        if self.palette.is_some() {
            self.step_choice(false, cx);
        } else if self.media.active() && self.ux.look.is_none() {
            self.media_list_move(false, window, cx);
        } else {
            self.step_file(false, window, cx);
        }
    }
    fn select_all_files(&mut self, _: &SelectAllFiles, _: &mut Window, cx: &mut Context<Self>) {
        if !cx.has_active_drag()
            && let Some(id) = self.tabs.active_id()
            && self.remote.contains(id)
        {
            self.select_all_remote(id, cx);
            cx.notify();
            return;
        }
        if !cx.has_active_drag()
            && !self
                .tabs
                .active_id()
                .is_some_and(|id| self.remote.contains(id))
            && let Some(tab) = self.tabs.active_mut()
            && matches!(tab.explorer.listing, Listing::Ready { .. })
        {
            if tab.explorer.partial() {
                let id = tab.id();
                self.start_listing(id, None, true, cx);
            } else {
                tab.explorer.select_all();
            }
            self.files.dismiss_menu();
            cx.notify();
        }
    }
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_copy_open() {
            self.workspace_copy_key(event, window, cx);
            return;
        }
        if self.ux.about || self.column_menu.is_some() {
            return;
        }
        if self.files.menu_open() && self.file_menu_arrow(&event.keystroke.key, cx) {
            cx.stop_propagation();
            return;
        }
        if self.remote.dialog_open() || self.files.dialog_open() {
            if event.keystroke.key == "tab"
                && !event.keystroke.modifiers.control
                && !event.keystroke.modifiers.platform
                && !event.keystroke.modifiers.alt
            {
                if event.keystroke.modifiers.shift {
                    window.focus_prev();
                } else {
                    window.focus_next();
                }
                cx.stop_propagation();
            }
            return;
        }
        if self.palette.is_some() {
            self.palette_key(event, window, cx);
            return;
        }
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        if self.handle_shortcut(event, window, cx) || self.browse_key(event, window, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if !self.media_shortcuts_available(cx) || self.address.is_some() {
            return;
        } else if key.key == "tab" && !modifiers.control && !modifiers.platform && !modifiers.alt {
            if modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
        } else {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for ExplorerShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            self.ux.reorder = None;
            self.ux.docking = None;
            self.cancel_spring(cx);
        }
        let settings = self
            .preferences
            .as_ref()
            .map_or(self.tabs.settings(), |page| page.draft);
        self.theme = Theme::resolve(settings, window.appearance());
        window.set_rem_size(px(self.theme.font_size + 3.));
        if self.diff.is_some() {
            return self.render_diff(cx);
        }
        if self.preferences.is_some() {
            self.sync_look(cx);
        }
        if let Some(page) = &self.preferences {
            return page
                .render(self.theme, self.plex_available, &self.settings_focus, cx)
                .into_any_element();
        }
        let unloaded: Vec<_> = self
            .tabs
            .all()
            .iter()
            .filter(|tab| {
                !self.remote.contains(tab.id()) && matches!(tab.explorer.listing, Listing::Unloaded)
            })
            .map(|tab| (tab.id(), tab.explorer.path.clone()))
            .collect();
        for (id, path) in unloaded {
            self.navigate(id, path, cx);
        }
        for tab in self
            .tabs
            .all()
            .iter()
            .filter(|tab| self.media.role(tab.id()).is_none())
        {
            self.file_scrolls.entry(tab.id()).or_default();
        }
        self.sync_folder_sizes(cx);
        self.sync_searches(window, cx);
        self.sync_chats(cx);
        self.reveal_active_tab();
        self.advance_slides(window, cx);
        self.ux.thumbs.begin_frame();
        self.sync_look(cx);
        self.sync_column_menu();
        let theme = self.theme;
        let handles = ResizeHandles::default();
        let docked = render_layout(self, self.tabs.layout(), Vec::new(), theme, &handles, cx);
        let resize_drag = self.resize_drag.clone();
        let scrollbar_drag = self.scrollbar_drag.clone();
        let release_drag = move |event: &gpui::MouseUpEvent, window: &mut Window, _: &mut App| {
            if event.button == MouseButton::Left {
                scrollbar_drag.end();
                if resize_drag.end() {
                    window.refresh();
                }
            }
        };
        let mut root = div()
            .id("app")
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(Self::navigate_with_mouse))
            .capture_any_mouse_up(release_drag.clone())
            .on_mouse_up_out(MouseButton::Left, release_drag)
            // GPUI evaluates even negated binding predicates against a nonempty stack.
            .key_context(if self.workspace_copy_open() {
                "WorkspaceCopy"
            } else if self.browse_ready(window, cx) && self.ux.look.is_none() {
                if self.media.active() {
                    "MediaWorkspace"
                } else {
                    "FileWorkspace"
                }
            } else {
                "Shell"
            })
            .on_action(cx.listener(|this, _: &OpenFind, window, cx| {
                if this.palette.is_none() && this.ux.look.is_none() && !this.operations.open() {
                    this.run_command(Command::Find, window, cx);
                }
            }))
            .on_action(cx.listener(Self::select_all_files))
            .on_action(cx.listener(|this, _: &OpenShortcuts, window, cx| {
                this.run_command(Command::Shortcuts, window, cx)
            }))
            .on_drag_move::<FileDrag>(|_, window, cx| {
                cx.set_active_drag_cursor_style(gpui::CursorStyle::OperationNotAllowed, window);
            })
            .on_drag_move::<remote_ui::RemoteFileDrag>(|_, window, cx| {
                cx.set_active_drag_cursor_style(gpui::CursorStyle::OperationNotAllowed, window);
            })
            .on_modifiers_changed(|_, window, cx| {
                if cx.has_active_drag() {
                    window.refresh();
                }
            })
            .on_action(cx.listener(Self::activate))
            .on_action(cx.listener(|this, _: &SaveWorkspaces, window, cx| {
                this.run_command(Command::SaveWorkspaces, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenWorkspaces, window, cx| {
                this.run_command(Command::OpenWorkspaces, window, cx);
            }))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::close_palette))
            .on_action(cx.listener(Self::next_command))
            .on_action(cx.listener(Self::previous_command))
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(cx.listener(|this, _: &About, window, cx| {
                if this.palette.is_none()
                    && !this.remote.dialog_open()
                    && !this.files.dialog_open()
                    && !this.operations.open()
                {
                    this.ux.about = true;
                    this.focus.focus(window);
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::key_down))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            .when_some(
                settings_ui::family(settings, self.plex_available),
                |el, family| el.font_family(family),
            )
            .when_some(self.storage_warning.clone(), |el, warning| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .px_3()
                        .py_2()
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(warning),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(docked)
                    .child(handles.overlay(self.resize_drag.clone(), theme, cx)),
            );
        root = root.child(self.marquee_overlay(window, cx));
        if let Some(overlay) = self.look_overlay(cx) {
            root = root.child(overlay);
        }
        if let Some((id, position)) = self.tab_menu
            && let Some(tab) = self.tabs.all().iter().find(|tab| tab.id() == id)
        {
            let media_workspace = self.media.role(id).is_some();
            let options = [
                (
                    "workspace-preview",
                    Command::TogglePreview,
                    "Preview",
                    tab.preview_visible,
                ),
                (
                    "workspace-icons",
                    Command::Icons,
                    "Icons",
                    tab.file_view == FileView::Icons,
                ),
                (
                    "workspace-list",
                    Command::List,
                    "List",
                    tab.file_view == FileView::List,
                ),
                (
                    "workspace-hidden",
                    Command::ToggleHidden,
                    "Show hidden files",
                    self.remote
                        .show_hidden(id)
                        .unwrap_or(tab.explorer.show_hidden),
                ),
            ];
            let mut menu = div()
                .absolute()
                .left(position.x)
                .top(position.y)
                .w(px(266.))
                .max_w_full()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .rounded(px(8.));
            for (key, command, label, checked) in options {
                if media_workspace && key == "workspace-preview" {
                    continue;
                }
                menu = menu.child(
                    div()
                        .id(key)
                        .px_3()
                        .py_2()
                        .cursor_pointer()
                        .hover(move |el| el.bg(theme.elevated))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.tab_menu = None;
                                this.change_view(id, command, cx);
                            }),
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(format!("{}  {label}", if checked { "✓" } else { "　" }))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted)
                                .child(self.shortcuts.label(command)),
                        ),
                );
            }
            menu = menu.when(!media_workspace, |menu| {
                menu.child(
                    div()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(context_item(
                            "menu-minimize",
                            "Minimize Workspace",
                            id,
                            false,
                            theme,
                            cx,
                        ))
                        .child(context_item("menu-close", "Close tab", id, true, theme, cx)),
                )
            });
            root = root.child(
                div()
                    .id("menu-dismiss")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.tab_menu = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.tab_menu = None;
                            cx.notify();
                        }),
                    )
                    .child(menu),
            );
        }
        if let Some(NewWorkspaceMenu {
            group,
            position,
            choices,
        }) = self.new_workspace_menu.as_ref()
        {
            let group = *group;
            let menu = div()
                .min_w(px(144.))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .shadow_lg()
                .rounded(px(8.))
                .overflow_hidden()
                .children(choices.iter().copied().map(|choice| {
                    let (id, label, icon) = match choice {
                        NewWorkspace::Local => ("new-local", "Local", assets::FOLDER_ICON),
                        NewWorkspace::Ssh => ("new-ssh", "SSH", assets::RECONNECT_ICON),
                        NewWorkspace::Docked(DockEdge::Left | DockEdge::Right) => (
                            "new-horizontal",
                            "New horizontal workspace",
                            assets::SQUARE_HALF_ICON,
                        ),
                        NewWorkspace::Docked(DockEdge::Top | DockEdge::Bottom) => (
                            "new-vertical",
                            "New vertical workspace",
                            assets::SQUARE_HALF_BOTTOM_ICON,
                        ),
                    };
                    div()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .flex()
                        .items_center()
                        .gap_2()
                        .whitespace_nowrap()
                        .px_3()
                        .py_2()
                        .cursor_pointer()
                        .hover(move |el| el.bg(theme.elevated))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.new_workspace_menu = None;
                                match choice {
                                    NewWorkspace::Local => {
                                        this.tabs.open_in(group);
                                    }
                                    NewWorkspace::Ssh => {
                                        this.open_connection(Some(group), window, cx);
                                    }
                                    NewWorkspace::Docked(edge) => {
                                        this.tabs.open_docked(group, edge);
                                    }
                                }
                                cx.notify();
                            }),
                        )
                        .child(
                            svg()
                                .path(icon)
                                .size(px(16.))
                                .flex_shrink_0()
                                .text_color(theme.text),
                        )
                        .child(label)
                }));
            root = root.child(
                div()
                    .id("new-workspace-menu-dismiss")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.new_workspace_menu = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.new_workspace_menu = None;
                            cx.notify();
                        }),
                    )
                    .child(anchored().position(*position).child(menu)),
            );
        }
        if let Some(menu) = self.render_column_menu(window, cx) {
            root = root.child(menu);
        }
        if let Some(menu) = file_actions::render_file_menu(self, window, cx) {
            root = root.child(menu);
        }
        if let Some(menu) = self.render_media_context(window, cx) {
            root = root.child(menu);
        }
        if self.workspace_copy_open() {
            root = root.child(self.render_workspace_copy(cx));
        }
        if let Some(dialog) = file_actions::render_file_dialog(self, cx) {
            root = root.child(dialog);
        }
        if let Some(dialog) = self.render_connection_dialog(cx) {
            root = root.child(dialog);
        }
        if let Some(modal) = self.palette_modal(window, cx) {
            root = root.child(modal);
        }
        if let Some(overlay) = self.operations_overlay(window, cx) {
            return div()
                .key_context("Operations")
                .relative()
                .size_full()
                .child(root)
                .child(overlay)
                .into_any_element();
        }
        root.into_any_element()
    }
}

fn context_item(
    id: &'static str,
    label: &'static str,
    tab: TabId,
    close: bool,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> impl IntoElement {
    div()
        .id(id)
        .px_3()
        .py_2()
        .cursor_pointer()
        .hover(move |el| el.bg(theme.elevated))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.tab_menu = None;
                if close {
                    this.close_tab(tab);
                } else {
                    this.tabs.minimize(tab);
                }
                cx.notify();
            }),
        )
        .child(label)
}

fn render_layout(
    shell: &ExplorerShell,
    layout: &DockLayout,
    path: Vec<bool>,
    theme: Theme,
    handles: &ResizeHandles,
    cx: &mut Context<ExplorerShell>,
) -> AnyElement {
    match layout {
        DockLayout::Group(group) => render_group(shell, *group, theme, handles, cx),
        DockLayout::Split {
            horizontal,
            share,
            first,
            second,
        } => {
            let mut first_path = path.clone();
            first_path.push(false);
            let mut second_path = path.clone();
            second_path.push(true);
            let a = render_layout(shell, first, first_path, theme, handles, cx);
            let b = render_layout(shell, second, second_path, theme, handles, cx);
            let first_share = DockLayout::first_share(*horizontal, *share, first, second);
            div()
                .id(gpui::SharedString::from(format!("dock-split-{path:?}")))
                .relative()
                .size_full()
                .flex()
                .when(!horizontal, |el| el.flex_col())
                .child(
                    div()
                        .min_w_0()
                        .min_h_0()
                        .when(*horizontal, |el| el.w(relative(first_share)).h_full())
                        .when(!horizontal, |el| el.h(relative(first_share)).w_full())
                        .child(a),
                )
                .child(
                    div()
                        .min_w_0()
                        .min_h_0()
                        .when(*horizontal, |el| el.w(relative(1.0 - first_share)).h_full())
                        .when(!horizontal, |el| el.h(relative(1.0 - first_share)).w_full())
                        .child(b),
                )
                .child(handles.measure(ResizeTarget::Dock(path), *horizontal, first_share))
                .into_any_element()
        }
    }
}

struct TextTooltip {
    text: gpui::SharedString,
    theme: Theme,
}

impl Render for TextTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(400.))
            .px_2()
            .py_1()
            .rounded(px(6.))
            .border_1()
            .border_color(self.theme.border)
            .bg(self.theme.surface)
            .shadow_sm()
            .text_size(px(12.))
            .text_color(self.theme.text)
            .child(self.text.clone())
    }
}

fn render_breadcrumbs(
    shell: &ExplorerShell,
    path: &Path,
    id: TabId,
    accepts_files: bool,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> impl IntoElement {
    let mut prefix = PathBuf::new();
    let components = path.components().map(|component| {
        prefix.push(component.as_os_str());
        (
            component.as_os_str().to_string_lossy().into_owned(),
            prefix.to_string_lossy().into_owned(),
            prefix.clone(),
        )
    });
    let breadcrumbs = breadcrumb_bar(id, theme, components, |el, destination, current| {
        let path = destination.clone();
        let sibling = destination.clone();
        el.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if event.modifiers.alt {
                    this.siblings(id, &sibling, window, cx);
                } else {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                        sibling.to_string_lossy().into_owned(),
                    ));
                    this.file_message(id, "Path copied".into(), cx);
                }
                cx.stop_propagation();
            }),
        )
        .when(!current, |el| {
            el.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.focus_workspace(id, window, cx);
                this.navigate(id, path.clone(), cx);
            }))
        })
        .when(accepts_files, |el| {
            file_actions::drop_target(el, id, &destination, theme, cx).when(!current, |el| {
                ux::local_spring_target(el, id, destination, cx)
            })
        })
    });
    let bar = shell.address_bar(
        id,
        breadcrumbs,
        address_bar::Address::Local(path.to_owned()),
        cx,
    );
    explorer_path_bar(bar, None, theme)
}

fn render_explorer(
    shell: &ExplorerShell,
    tab: &Tab,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> impl IntoElement {
    let id = tab.id();
    let state = &tab.explorer;
    let role = shell.media.role(id);
    let normal_scroll = shell.file_scrolls.get(&id);
    let ready = matches!(state.listing, Listing::Ready { .. });
    let accepts_files = ready && file_actions::TRANSFERS_AVAILABLE && role.is_none();
    let mut body = div()
        .id(("files", id.value()))
        .debug_selector(|| match role {
            Some(MediaRole::Source) => "media-source-list".into(),
            Some(MediaRole::Destination) => "media-destination-list".into(),
            None => format!("files-{}", id.value()),
        })
        .flex_1()
        .min_h_0()
        .bg(theme.surface)
        .flex()
        .flex_col()
        .overflow_hidden()
        .when_some(role, |el, role| {
            el.track_focus(shell.media.focus(role))
                .focus(move |el| el.border_t_1().border_color(theme.accent))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.focus_workspace(id, window, cx);
                    }),
                )
        })
        .when(ready, |el| {
            el.on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if event.standard_click()
                    && let Some(tab) = this.tabs.get_mut(id)
                {
                    this.ux.clear_file_cursor(id);
                    tab.explorer.clear_selection();
                    this.sync_media_preview(cx);
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    if role.is_none() {
                        this.open_file_menu(id, None, false, event.position, window, cx);
                    }
                }),
            )
        })
        .when(accepts_files, |el| {
            file_actions::drop_target(el, id, &state.path, theme, cx)
        });
    body = body.children(shell.operations.incoming_rows(
        id,
        operations::Folder::Local(state.path.clone()),
        theme,
    ));
    let (folders, files) = state.counts();
    let entry_count = folders + files;
    match &state.listing {
        Listing::Unloaded | Listing::Loading(_) => {
            let message: String = match state.listing {
                Listing::Loading(OperationProgress::Queued) => "Folder scan queued…".into(),
                Listing::Loading(OperationProgress::Running { entries_scanned })
                    if entries_scanned > 0 =>
                {
                    format!("Scanning folder… {entries_scanned} entries scanned")
                }
                _ => "Scanning folder…".into(),
            };
            body = body.child(explorer_message(message, false, theme));
        }
        Listing::Error(error) => body = body.child(explorer_message(error.clone(), true, theme)),
        Listing::Ready { warning, .. } => {
            if let Some(warning) = warning {
                body = body.child(
                    div()
                        .flex_shrink_0()
                        .px_4()
                        .py_2()
                        .text_color(theme.muted)
                        .child(warning.clone()),
                );
            }
            if entry_count == 0 && state.partial() {
                let shell = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = shell.update(cx, |shell, cx| shell.load_more(id, cx));
                });
                body = body.child(explorer_message("Scanning folder…", false, theme));
            } else if entry_count == 0 {
                body = body.child(if role == Some(MediaRole::Destination) {
                    ux::empty(theme, "Ready for your first photo.", assets::GOOSE_PHOTO)
                } else {
                    ux::empty(
                        theme,
                        empty_folder_message(state.show_hidden),
                        assets::GOOSE_BOX,
                    )
                });
            } else {
                if tab.file_view == FileView::List {
                    body = body.child(file_list_header(tab, theme, cx));
                }
                let scroll = match role {
                    Some(role) => shell.media.scroll(role).clone(),
                    None => file_list::FileListScroll::from_base(
                        normal_scroll.cloned().unwrap_or_default(),
                    ),
                };
                body = body.child(file_list::render_file_list(
                    tab,
                    entry_count,
                    &scroll,
                    theme,
                    cx,
                ));
            }
        }
    }
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .child(render_breadcrumbs(
            shell,
            &state.path,
            id,
            accepts_files,
            theme,
            cx,
        ))
        .children(shell.find_bar(id, theme, cx))
        .children(shell.subfolder_results(id, theme, cx))
        .overflow_hidden()
        .child(shell.ux.folder_transition(id, body))
        .when(entry_count > 0, |el| {
            let scroll = if let Some(role) = role {
                Some(shell.media.scroll(role).scroll_handle())
            } else {
                normal_scroll.cloned()
            };
            el.when_some(scroll, |el, scroll| {
                el.child(shell.scrollbar_drag.render(id, scroll, theme))
            })
        })
}

fn arrival_marker(
    el: gpui::Stateful<gpui::Div>,
    index: usize,
    theme: Theme,
) -> gpui::Stateful<gpui::Div> {
    use gpui::AnimationExt;
    let mark = div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(px(4.))
        .bg(theme.amber);
    let el = el.border_color(theme.accent).bg(theme.selected);
    if theme.motion {
        el.child(mark.with_animation(
            ("arrival", index),
            gpui::Animation::new(std::time::Duration::from_millis(150)),
            |line, t| line.w(px(4. + 6. * (1. - t))),
        ))
    } else {
        el.child(mark)
    }
}

fn render_file_entry(
    shell: &ExplorerShell,
    tab: &Tab,
    index: usize,
    entry: &Entry,
    selection_drag: Option<&FileDrag>,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> gpui::Stateful<gpui::Div> {
    let id = tab.id();
    let state = &tab.explorer;
    let role = shell.media.role(id);
    let path = entry.path.clone();
    let menu_path = path.clone();
    let is_dir = entry.is_dir;
    let selected = state.is_selected(&entry.path);
    let name = entry.name.to_string_lossy().into_owned();
    FileItem {
        id,
        index,
        view: tab.file_view,
        columns: tab.columns,
        access: entry.access,
        name: name.clone(),
        size: entry.size,
        folder_size: shell.ux.folder_size(id, index),
        modified: entry.modified,
        icon: assets::file_icon(entry.name.as_encoded_bytes(), is_dir),
        is_dir,
        hidden: entry.hidden,
        joins: (
            index
                .checked_sub(1)
                .and_then(|i| state.visible_entry(i))
                .is_some_and(|e| state.is_selected(&e.path)),
            state
                .visible_entry(index + 1)
                .is_some_and(|e| state.is_selected(&e.path)),
        ),
        thumbnail: if tab.file_view == FileView::Icons
            && entry.is_dir
            && shell.tabs.settings().folder_covers
        {
            shell.ux.thumbs.folder(tab, entry, theme, cx)
        } else if tab.file_view == FileView::Icons {
            shell.thumbnail(id, entry, cx)
        } else {
            None
        },
        highlights: shell.ux.highlights(id, index, &name),
        selected,
    }
    .render(theme, |target| {
        if role.is_some() {
            return target;
        }
        target
            .when(file_actions::TRANSFERS_AVAILABLE, |el| {
                el.on_drag(
                    selection_drag
                        .filter(|_| selected)
                        .cloned()
                        .unwrap_or_else(|| FileDrag {
                            tab: id,
                            sources: Rc::from([entry.path.clone()]),
                            upload_sources: Rc::from([entry.upload_source()]),
                            title: name.clone(),
                        }),
                    |drag: &FileDrag, _, _, cx| cx.new(|_| drag.clone()),
                )
            })
            .when(file_actions::TRANSFERS_AVAILABLE && is_dir, |el| {
                let target = file_actions::drop_target(el, id, &entry.path, theme, cx);
                ux::local_spring_target(target, id, entry.path.clone(), cx)
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    this.open_file_menu(
                        id,
                        Some(FileMenuPath::Local(menu_path.clone())),
                        is_dir,
                        event.position,
                        window,
                        cx,
                    );
                }),
            )
    })
    .when(shell.ux.arrivals.contains_key(&entry.path), |el| {
        arrival_marker(el, index, theme)
    })
    .when(shell.files.is_cut(&entry.path), |el| {
        el.opacity(0.6).child(
            svg()
                .path(assets::CUT_ICON)
                .size(px(15.))
                .text_color(theme.text)
                .absolute()
                .left_0()
                .top_0(),
        )
    })
    .when(role == Some(MediaRole::Source) && selected, |el| {
        el.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.open_media_context(event.position, window, cx);
            }),
        )
    })
    .on_click(
        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
            if !event.standard_click() {
                return;
            }
            cx.stop_propagation();
            this.focus_workspace(id, window, cx);
            let modifiers = event.modifiers();
            let mode = if role == Some(MediaRole::Source) {
                SelectionMode::Replace
            } else if modifiers.shift {
                SelectionMode::Range
            } else if modifiers.secondary() {
                SelectionMode::Toggle
            } else {
                SelectionMode::Replace
            };
            if let Some(tab) = this.tabs.get_mut(id) {
                this.ux.clear_file_cursor(id);
                tab.explorer.select(&path, mode);
                if event.click_count() == 2
                    && !modifiers.modified()
                    && tab.explorer.is_selected(&path)
                {
                    this.open_selected_item(id, window, cx);
                }
                this.sync_media_preview(cx);
                cx.notify();
            }
        }),
    )
}

fn format_size(bytes: u128) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB"];
    let power = (bytes.ilog2() / 10).min(units.len() as u32);
    let scale = 1_u128 << (10 * power);
    let tenths = (bytes / scale) * 10 + ((bytes % scale) * 10 + scale / 2) / scale;
    format!(
        "{}.{} {}",
        tenths / 10,
        tenths % 10,
        units[power as usize - 1]
    )
}

const WORKSPACE_HEADER_HEIGHT: Pixels = px(28.);

fn render_group(
    shell: &ExplorerShell,
    group: GroupId,
    theme: Theme,
    handles: &ResizeHandles,
    cx: &mut Context<ExplorerShell>,
) -> AnyElement {
    let selected = shell.tabs.selected_in(group);
    let selected_id = selected.map(|tab| tab.id());
    let media_role = selected_id.and_then(|id| shell.media.role(id));
    let underline = ux::motion::Underline::default();
    let mut strip = div()
        .id(("group-tabs", group.value()))
        .when_some(shell.ux.tab_scrolls.get(&group), |strip, scroll| {
            strip.track_scroll(scroll)
        })
        .relative()
        .debug_selector(move || format!("group-tabs-{}", group.value()))
        .h(WORKSPACE_HEADER_HEIGHT)
        .flex_shrink_0()
        .bg(theme.surface)
        .border_b_1()
        .border_color(theme.border)
        .line_height(px(20.))
        .flex()
        .items_center()
        .overflow_x_scroll();
    if let Some((role, id)) = media_role.zip(selected_id) {
        strip = strip.child(
            div()
                .id(("media-role", id.value()))
                .debug_selector(move || format!("media-role-{}", role.label().to_lowercase()))
                .flex_shrink_0()
                .px_3()
                .h_full()
                .flex()
                .items_center()
                .border_b_2()
                .border_color(theme.accent)
                .when(shell.tabs.active_id() == Some(id), |el| {
                    el.bg(theme.selected)
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.focus_workspace(id, window, cx)),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        this.show_workspace_menu(id, event.position, window, cx);
                    }),
                )
                .child(role.label()),
        );
    }
    for tab in shell
        .tabs
        .all()
        .iter()
        .filter(|tab| media_role.is_none() && tab.group() == group && !tab.is_minimized())
    {
        let id = tab.id();
        let is_selected = Some(id) == selected_id;
        let is_active = Some(id) == shell.tabs.active_id();
        let drag = TabDrag {
            id,
            title: shell
                .remote
                .title(id)
                .map(str::to_owned)
                .unwrap_or_else(|| tab.title()),
        };
        strip = strip.child(
            div()
                .id(("tab", id.value()))
                .h_full()
                .debug_selector(|| format!("tab-{}", id.value()))
                .flex()
                .items_center()
                .flex_shrink_0()
                .relative()
                .when(is_selected, |el| {
                    el.bg(theme.selected).child(underline.measure())
                })
                .hover(move |el| el.bg(theme.elevated))
                .on_drag_move::<TabDrag>(cx.listener(
                    move |shell, event: &gpui::DragMoveEvent<TabDrag>, _, cx| {
                        let drag = event.drag(cx);
                        let over = event.bounds.contains(&event.event.position) && drag.id != id;
                        if over {
                            let tabs = shell.tabs.all();
                            let after = shell
                                .tabs
                                .get(drag.id)
                                .is_some_and(|tab| tab.group() == group)
                                && tabs.iter().position(|t| t.id() == drag.id)
                                    < tabs.iter().position(|t| t.id() == id);
                            if shell.ux.reorder != Some((id, after)) {
                                shell.ux.reorder = Some((id, after));
                                cx.notify();
                            }
                        } else if shell.ux.reorder.is_some_and(|(tab, _)| tab == id) {
                            shell.ux.reorder = None;
                            cx.notify();
                        }
                    },
                ))
                .when(shell.ux.reorder == Some((id, false)), |el| {
                    el.child(ux::motion::insertion_gap(id, false, theme))
                })
                .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                    if this.palette.is_none() {
                        this.tabs.move_to(drag.id, id);
                        this.tab_menu = None;
                        cx.notify();
                    }
                }))
                .when(
                    file_actions::TRANSFERS_AVAILABLE
                        && !shell.remote.contains(id)
                        && matches!(tab.explorer.listing, Listing::Ready { .. }),
                    |el| file_actions::drop_target(el, id, &tab.explorer.path, theme, cx),
                )
                .when(shell.remote.contains(id), |el| {
                    el.on_drag_move::<FileDrag>(|e, w, cx| {
                        if e.bounds.contains(&e.event.position) {
                            cx.set_active_drag_cursor_style(gpui::CursorStyle::DragCopy, w);
                        }
                    })
                    .drag_over::<FileDrag>(move |style, _, _, _| style.bg(theme.selected))
                    .on_drop(cx.listener(
                        move |this, drag: &FileDrag, _, cx| {
                            cx.stop_propagation();
                            this.drop_local_on_remote(id, drag, None, cx);
                        },
                    ))
                })
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        this.show_workspace_menu(id, event.position, window, cx);
                    }),
                )
                .child(
                    div()
                        .id(("tab-label", id.value()))
                        .pl_3()
                        .h_full()
                        .flex()
                        .items_center()
                        .cursor_move()
                        .on_drag(drag, |drag: &TabDrag, _, _, cx| cx.new(|_| drag.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.palette.is_none() {
                                this.tabs.activate(id);
                                this.tab_menu = None;
                                cx.notify();
                            }
                        }))
                        .when_some(shell.ux.colors.get(&id), |el, c| {
                            el.child(div().mr_1().rounded_full().size(px(9.)).bg(*c))
                        })
                        .when(is_active, |el| {
                            el.child(
                                div()
                                    .mr_1()
                                    .rounded_full()
                                    .size(px(9.))
                                    .bg(theme.active_dot),
                            )
                        })
                        .when(is_selected && !is_active, |el| el.child("○ "))
                        .child(
                            shell
                                .remote
                                .title(id)
                                .map(str::to_owned)
                                .unwrap_or_else(|| tab.title()),
                        ),
                )
                .child(
                    div()
                        .id(("close-tab", id.value()))
                        .px_2()
                        .h_full()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .group("close-tab-icon")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.palette.is_none() {
                                    this.close_tab(id);
                                    this.tab_menu = None;
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            svg()
                                .path(assets::CLOSE_TAB_ICON)
                                .size(px(16.))
                                .text_color(theme.muted)
                                .group_hover("close-tab-icon", move |style| {
                                    style.text_color(theme.text)
                                }),
                        ),
                )
                .when(shell.ux.reorder == Some((id, true)), |el| {
                    el.child(ux::motion::insertion_gap(id, true, theme))
                }),
        );
    }
    if let Some(id) = selected_id.filter(|_| media_role.is_none()) {
        strip = strip.child(underline.draw(id, theme));
    }
    strip = strip.when(media_role.is_none(), |strip| {
        strip.children(
            [
                ("new-tab", "+", [NewWorkspace::Local, NewWorkspace::Ssh]),
                (
                    "new-tab-menu",
                    "▾",
                    [
                        NewWorkspace::Docked(DockEdge::Right),
                        NewWorkspace::Docked(DockEdge::Bottom),
                    ],
                ),
            ]
            .into_iter()
            .map(|(id, label, choices)| {
                div()
                    .id((id, group.value()))
                    .debug_selector(move || format!("{id}-{}", group.value()))
                    .flex_shrink_0()
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_color(theme.muted)
                    .when(id == "new-tab", |el| el.px_3().text_lg())
                    .hover(move |el| el.bg(theme.elevated).text_color(theme.text))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        if this.palette.is_none()
                            && !this.files.dialog_open()
                            && !this.remote.dialog_open()
                            && !cx.has_active_drag()
                        {
                            this.tab_menu = None;
                            this.files.dismiss_menu();
                            this.dismiss_media_context();
                            this.new_workspace_menu = Some(NewWorkspaceMenu {
                                group,
                                position: event.position() + point(px(0.), px(14.)),
                                choices,
                            });
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(label)
            }),
        )
    });
    for tab in shell
        .tabs
        .all()
        .iter()
        .filter(|tab| tab.group() == group && tab.is_minimized())
    {
        let id = tab.id();
        strip = strip.child(
            div()
                .id(("restore-tab", id.value()))
                .flex_shrink_0()
                .px_3()
                .h_full()
                .flex()
                .items_center()
                .text_sm()
                .text_color(theme.muted)
                .cursor_pointer()
                .hover(move |el| el.bg(theme.elevated))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.palette.is_none() {
                        this.tabs.activate(id);
                        cx.notify();
                    }
                }))
                .child(format!(
                    "Restore {}",
                    shell
                        .remote
                        .title(id)
                        .map(str::to_owned)
                        .unwrap_or_else(|| tab.title())
                )),
        );
    }
    let theme = if selected_id.is_some() && selected_id == shell.tabs.active_id() {
        theme.focused_workspace()
    } else {
        theme
    };
    let mut content = div()
        .id(("workspace", group.value()))
        .bg(theme.background)
        .relative()
        .flex_1()
        .min_h_0()
        .flex();
    if let Some(tab) = selected {
        let percent = tab.split.list_percent();
        content = content
            .child(
                div()
                    .when(tab.preview_visible, |el| {
                        el.w(relative(f32::from(percent) / 100.0))
                            .border_r_1()
                            .border_color(theme.border)
                    })
                    .when(!tab.preview_visible, |el| el.flex_1())
                    .h_full()
                    .min_w_0()
                    .when(shell.remote.contains(tab.id()), |el| {
                        el.child(shell.render_remote(tab, theme, cx))
                    })
                    .when(!shell.remote.contains(tab.id()), |el| {
                        el.child(render_explorer(shell, tab, theme, cx))
                    }),
            )
            .when(tab.preview_visible, |el| {
                if media_role == Some(MediaRole::Source) {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(media_mode::render_preview(shell, tab, theme, cx)),
                    )
                } else {
                    el.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(shell.normal_preview(tab, theme, cx)),
                    )
                }
            });
    } else {
        content = content.child(
            div()
                .p_6()
                .text_color(theme.muted)
                .child("This group has no visible tabs. Restore a workspace from its tab header."),
        );
    }
    for (edge, name) in [
        (DockEdge::Left, "left"),
        (DockEdge::Right, "right"),
        (DockEdge::Top, "top"),
        (DockEdge::Bottom, "bottom"),
    ] {
        if media_role.is_some() {
            break;
        }
        let zone = div()
            .id((name, group.value()))
            .debug_selector(move || format!("zone-{}-{}", name, group.value()))
            .absolute()
            .on_drag_move::<TabDrag>(cx.listener(
                move |this, e: &gpui::DragMoveEvent<TabDrag>, _, cx| {
                    let target = Some((group, edge));
                    let inside = e.bounds.contains(&e.event.position) && this.palette.is_none();
                    if inside {
                        let source = e.drag(cx).id;
                        let can_split = this
                            .tabs
                            .all()
                            .iter()
                            .any(|t| t.group() == group && t.id() != source);
                        if can_split && this.ux.docking != target {
                            this.ux.docking = target;
                            cx.notify();
                        }
                    } else if this.ux.docking == target {
                        this.ux.docking = None;
                        cx.notify();
                    }
                },
            ))
            .on_drop(cx.listener(move |this, drag: &TabDrag, _, cx| {
                if this.palette.is_none() {
                    this.tabs.dock(drag.id, group, edge);
                    this.tab_menu = None;
                    cx.notify();
                }
            }));
        let zone = match edge {
            DockEdge::Left => zone.left_0().top_0().bottom_0().w(px(32.)),
            DockEdge::Right => zone.right_0().top_0().bottom_0().w(px(32.)),
            DockEdge::Top => zone.top_0().left(px(32.)).right(px(32.)).h(px(32.)),
            DockEdge::Bottom => zone.bottom_0().left(px(32.)).right(px(32.)).h(px(32.)),
        };
        if shell.ux.docking == Some((group, edge)) {
            let preview = div()
                .debug_selector(move || format!("dock-preview-{name}-{}", group.value()))
                .absolute()
                .bg(theme.accent.opacity(0.15))
                .border_2()
                .border_color(theme.accent);
            content = content.child(match edge {
                DockEdge::Left => preview.left_0().top_0().bottom_0().w(relative(0.5)),
                DockEdge::Right => preview.right_0().top_0().bottom_0().w(relative(0.5)),
                DockEdge::Top => preview.top_0().left_0().right_0().h(relative(0.5)),
                DockEdge::Bottom => preview.bottom_0().left_0().right_0().h(relative(0.5)),
            });
        }
        content = content.child(zone);
    }
    if let Some(tab) = selected.filter(|tab| tab.preview_visible) {
        content = content.child(handles.measure(
            ResizeTarget::Preview(tab.id()),
            true,
            f32::from(tab.split.list_percent()) / 100.0,
        ));
    }
    let status = shell.operations.status(selected_id, || {
        selected.and_then(|tab| {
            shell
                .ux
                .find
                .as_ref()
                .filter(|(id, ..)| *id == tab.id())
                .map(|(_, _, s)| s.clone())
                .or_else(|| shell.search_progress(tab))
                .or_else(|| media_role.and_then(|role| shell.media.status(role)))
                .or_else(|| shell.files.status(tab.id()).map(str::to_owned))
        })
    });
    div()
        .id(("group", group.value()))
        .size_full()
        .flex()
        .flex_col()
        .border_1()
        .border_color(
            if selected_id
                .and_then(|id| shell.operations.indicator(id))
                .is_some()
            {
                theme.accent
            } else {
                theme.border
            },
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                if media_role.is_none()
                    && this.palette.is_none()
                    && let Some(id) = this.tabs.selected_in(group).map(|tab| tab.id())
                {
                    this.focus.focus(window);
                    if this.tabs.active_id() != Some(id) {
                        this.tabs.activate(id);
                        cx.notify();
                    }
                }
            }),
        )
        .when_some(selected_id, |el, id| {
            el.on_drag_move::<FileDrag>(
                cx.listener(move |this, event, _, cx| this.spring_leave(id, event, cx)),
            )
            .on_drag_move::<remote_ui::RemoteFileDrag>(
                cx.listener(move |this, event, _, cx| this.spring_leave(id, event, cx)),
            )
        })
        .child(strip)
        .child(handles.workspace(shell, selected_id, content, theme, cx))
        .when_some(selected, |el, tab| {
            let review = if media_role == Some(MediaRole::Source) {
                Some(format!(
                    "{} reviewed · {} copied · {} remaining · {}",
                    shell.ux.reviewed.len(),
                    shell.ux.copied.len(),
                    shell.ux.remaining,
                    shell.media.preview.read(cx).metadata()
                ))
            } else {
                None
            };
            let indicator = shell.operations.indicator(tab.id());
            let status = match (indicator, status.as_ref(), review.as_ref()) {
                (Some(label), Some(msg), _) => Some(format!("{label} · {msg}")),
                (Some(label), _, _) => Some(label),
                (_, Some(msg), Some(review)) => Some(format!("{msg} · {review}")),
                _ => status.clone(),
            };
            let (counts, selected, partial) = if let Some(state) = shell.remote.state(tab.id()) {
                (
                    matches!(state.listing, RemoteListing::Ready(_)).then(|| state.counts()),
                    state.selection_count(),
                    state.partial(),
                )
            } else {
                let state = &tab.explorer;
                (
                    matches!(state.listing, Listing::Ready { .. }).then(|| state.counts()),
                    state.selection_count(),
                    state.partial(),
                )
            };
            let free = shell
                .ux
                .available
                .get(&tab.id())
                .map(|n| format!("{} free", operations::amount(*n)));
            el.child(explorer_status_bar(
                group,
                counts,
                selected,
                (selected > 0)
                    .then(|| {
                        if let Some(remote) = shell.remote.state(tab.id()) {
                            remote
                                .selected_entries()
                                .try_fold(0u64, |sum, e| sum.checked_add(e.size?))
                        } else {
                            tab.explorer
                                .selected_entries()
                                .try_fold(0u64, |sum, e| sum.checked_add(e.size?))
                        }
                    })
                    .flatten(),
                status
                    .as_deref()
                    .or_else(|| partial.then_some("Loaded so far"))
                    .or(review.as_deref())
                    .or(free.as_deref()),
                shell.status_controls(tab.id(), cx),
                theme,
            ))
        })
        .into_any_element()
}

#[cfg(all(test, target_os = "macos"))]
fn bind_keys(cx: &mut App) {
    apply_shortcuts(&Shortcuts::default(), cx);
}

fn build_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
}

fn main() {
    let runtime = match build_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start the file operation runtime: {error}");
            return;
        }
    };
    let mut storage_warnings = Vec::new();
    let mut settings = Settings::default();
    let mut settings_file = None;
    let mut shortcuts = Shortcuts::default();
    let mut shortcut_file = None;
    let mut ai = None;
    let mut history = None;
    let mut window_placement = None;
    let mut window_state_path = None;
    let mut restored = None;
    match user_data_directory() {
        Ok(directory) => {
            match SettingsFile::open(&directory) {
                Ok((file, loaded)) => {
                    settings_file = Some(file);
                    settings = loaded;
                }
                Err(error) => storage_warnings.push(format!(
                    "Using default settings. Could not load {} · {error}",
                    directory.join("config.yml").display()
                )),
            }
            match settings_ui::JsonFile::open_ai(&directory) {
                Ok(loaded) => ai = Some(loaded),
                Err(error) => storage_warnings.push(format!("Could not load ai.json · {error}")),
            }
            match settings_ui::ShortcutFile::open(&directory) {
                Ok((file, loaded)) => {
                    shortcut_file = Some(file);
                    shortcuts = loaded;
                }
                Err(error) => storage_warnings.push(format!(
                    "Using default shortcuts. Could not load {} · {error}",
                    directory.join("shortcuts.json").display()
                )),
            }
            let session_path = directory.join("session.json");
            match session::Restored::load(&session_path, settings) {
                Ok(session) => restored = session,
                Err(error) => storage_warnings.push(format!(
                    "Could not restore workspaces from {} · {error}",
                    session_path.display()
                )),
            }
            let path = directory.join(WindowPlacement::FILE_NAME);
            match WindowPlacement::load(&path) {
                Ok(loaded) => window_placement = loaded,
                Err(error) => storage_warnings.push(format!(
                    "Could not restore the window from {} · {error}",
                    path.display()
                )),
            }
            window_state_path = Some(path);
            match FileHistory::open(&directory) {
                Ok(journal) => history = Some(journal),
                Err(error) => storage_warnings.push(error.to_string()),
            }
        }
        Err(error) => storage_warnings.push(format!("Could not open {APP_NAME} storage · {error}")),
    }
    for warning in &storage_warnings {
        eprintln!("{warning}");
    }
    let storage_warning = (!storage_warnings.is_empty()).then(|| storage_warnings.join("\n"));
    let file_operations = FileOperationQueue::with_history(runtime.handle(), history.clone());
    let runtime_handle = runtime.handle().clone();
    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            #[cfg(target_os = "macos")]
            app_icon::set();

            let plex_available =
                match cx
                    .text_system()
                    .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                        "../assets/fonts/IBMPlexSans-Regular.ttf"
                    ))]) {
                    Ok(()) => true,
                    Err(error) => {
                        eprintln!("Could not load IBM Plex Sans; using the system font: {error}");
                        false
                    }
                };
            cx.on_action(|_: &Quit, cx| cx.quit());
            apply_shortcuts(&shortcuts, cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let options = window_placement
                .as_ref()
                .and_then(|placement| placement.window_options(cx))
                .unwrap_or_else(|| WindowOptions {
                    window_bounds: Some(WindowBounds::centered(size(px(1000.), px(700.)), cx)),
                    ..WindowOptions::default()
                });
            if let Err(error) = cx.open_window(options, |window, cx| {
                #[cfg(target_os = "linux")]
                window.set_app_id("io.github.sanftwahre.elgo");
                cx.activate(false);
                cx.new(|cx| {
                    if let Some(path) = window_state_path {
                        session::remember(path.with_file_name("session.json"), cx);
                        WindowPlacement::remember(path, window_placement, window, cx);
                    }
                    let mut shell = ExplorerShell::new(
                        file_operations,
                        settings,
                        plex_available,
                        runtime_handle,
                        window,
                        cx,
                    );
                    if let Some(session) = restored {
                        session.apply(&mut shell, window, cx);
                    }
                    if let Some((file, config)) = ai {
                        shell.ai_file = Some(file);
                        shell.ai_config = config;
                    }
                    shell.journal = history;
                    shell.settings_file = settings_file;
                    shell.shortcuts = shortcuts;
                    shell.shortcut_file = shortcut_file;
                    shell.storage_warning = storage_warning;
                    shell
                })
            }) {
                eprintln!("Could not open the application window: {error}");
                cx.quit();
            }
        });
    // An in-flight directory call on a slow volume can outlive the window.
    runtime.shutdown_background();
}

#[cfg(test)]
mod runtime_tests {
    #[test]
    fn application_runtime_supports_ssh_timers_and_networking() {
        let runtime = super::build_runtime().unwrap();
        runtime.block_on(async {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(1), async {
                socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
                let listener = socket.listen(1).unwrap();
                assert_ne!(listener.local_addr().unwrap().port(), 0);
            })
            .await
            .unwrap();
        });
    }
}
