//! Window-local Media Mode, with filesystem work delegated to the operation queue.

mod controls;

#[cfg(all(test, target_os = "macos"))]
mod tests;

use crate::{
    ExplorerShell,
    media_preview::{MediaPreview, PreviewKey},
};
use electro_goose::{
    Tab, TabId, Tabs,
    explorer::{Listing, SelectionMode},
    file_operations::{
        FileMutation, MediaCopyRequest, MediaMutationOutcome, MediaUndoRecord,
        MutationCancellation, MutationOutcome, MutationPhase, MutationProgress, MutationStatus,
        OperationError,
    },
    media::{DirectoryIdentity, MediaKind, MergeSelection},
};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Entity, FocusHandle, PathPromptOptions, Pixels,
    Point, Window, div, prelude::*,
};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::file_list::FileListScroll;
pub(super) use controls::render_preview;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MediaRole {
    Source,
    Destination,
}

impl MediaRole {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::Destination => "Destination",
        }
    }
}

pub(super) struct MediaMode {
    active: bool,
    other_tabs: Option<Tabs>,
    ids: Option<(TabId, TabId)>,
    previous_focus: Option<FocusHandle>,
    source_focus: FocusHandle,
    destination_focus: FocusHandle,
    source_scroll: FileListScroll,
    destination_scroll: FileListScroll,
    picker_open: bool,
    preferred_selection: Option<PathBuf>,
    initial_selection_pending: bool,
    view_generation: u64,
    preview_key: Option<PreviewKey>,
    pub(crate) preview: Entity<MediaPreview>,
    drafts: HashMap<PathBuf, controls::VideoDraft>,
    undo: Vec<MediaUndoRecord>,
    pending: Option<PendingMedia>,
    arrival: Option<(DirectoryIdentity, OsString)>,
    advancing: bool,
    status: Option<String>,
    review_note: Option<String>,
    pass_notice: Option<gpui::Task<()>>,
    recovery_warning: Option<String>,
    open_menu: Option<(PreviewKey, Point<Pixels>)>,
}

struct PendingMedia {
    cancellation: MutationCancellation,
    path: PathBuf,
    progress: MutationProgress,
}

struct CopyCapture {
    view: u64,
    source_workspace: TabId,
    destination_workspace: TabId,
    source_folder: PathBuf,
    source_directory: DirectoryIdentity,
    source_selection: u64,
    selected: PreviewKey,
}

struct OperationCapture {
    destination: PathBuf,
    identity: DirectoryIdentity,
    copy: Option<CopyCapture>,
}

impl MediaMode {
    pub(super) fn new(cx: &mut Context<ExplorerShell>) -> Self {
        let preview = cx.new(|_| MediaPreview::default());
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        Self {
            active: false,
            other_tabs: None,
            ids: None,
            previous_focus: None,
            source_focus: cx.focus_handle().tab_stop(true),
            destination_focus: cx.focus_handle().tab_stop(true),
            source_scroll: FileListScroll::default(),
            destination_scroll: FileListScroll::default(),
            picker_open: false,
            preferred_selection: None,
            initial_selection_pending: false,
            view_generation: 0,
            preview_key: None,
            preview,
            drafts: HashMap::new(),
            undo: Vec::new(),
            pending: None,
            arrival: None,
            advancing: false,
            status: None,
            review_note: None,
            pass_notice: None,
            recovery_warning: None,
            open_menu: None,
        }
    }

    pub(super) fn layouts<'a>(&'a self, current: &'a Tabs) -> (&'a Tabs, Option<&'a Tabs>) {
        match &self.other_tabs {
            Some(normal) if self.active => (normal, Some(current)),
            other => (current, other.as_ref()),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || self.picker_open
    }

    pub(super) fn clear_layout(&mut self) {
        self.arrival = None;
        self.advancing = false;
        self.other_tabs = None;
        self.ids = None;
        self.preferred_selection = None;
        self.initial_selection_pending = false;
        self.source_scroll = FileListScroll::default();
        self.destination_scroll = FileListScroll::default();
    }

    pub(super) fn restore_layout(&mut self, tabs: Tabs, ids: (TabId, TabId)) {
        self.ids = Some(ids);
        self.other_tabs = Some(tabs);
    }

    pub(super) fn update_defaults(&mut self, settings: crate::Settings) {
        if let Some(other) = &mut self.other_tabs {
            other.set_defaults(settings);
        }
    }

    pub(super) fn active(&self) -> bool {
        self.active
    }

    pub(super) fn role(&self, id: TabId) -> Option<MediaRole> {
        let (source, destination) = self.ids?;
        if id == source {
            Some(MediaRole::Source)
        } else if id == destination {
            Some(MediaRole::Destination)
        } else {
            None
        }
    }

    pub(super) fn focus(&self, role: MediaRole) -> &FocusHandle {
        match role {
            MediaRole::Source => &self.source_focus,
            MediaRole::Destination => &self.destination_focus,
        }
    }

    pub(super) fn scroll(&self, role: MediaRole) -> &FileListScroll {
        match role {
            MediaRole::Source => &self.source_scroll,
            MediaRole::Destination => &self.destination_scroll,
        }
    }

    pub(super) fn cancel(&self) {
        if let Some(pending) = &self.pending {
            pending.cancellation.cancel();
        }
    }

    pub(super) fn preview_content(&self, theme: crate::Theme, cx: &gpui::App) -> AnyElement {
        let preview = self.preview.read(cx);
        let content = preview.content();
        // Wait for the decoded frame before animating. Selection and decoding start immediately.
        if self.advancing
            && theme.motion
            && preview.has_frame()
            && let Some(key) = preview.target()
        {
            div()
                .absolute()
                .inset_0()
                .child(content)
                .with_animation(
                    ("media-advance", key.generation),
                    Animation::new(Duration::from_millis(125)),
                    |el, t| el.opacity(0.55 + 0.45 * t),
                )
                .into_any_element()
        } else {
            content
        }
    }

    pub(super) fn pass_notice(&self, theme: crate::Theme) -> Option<gpui::Div> {
        self.pass_notice.as_ref()?;
        Some(
            gpui::div()
                .absolute()
                .top(gpui::px(12.))
                .right(gpui::px(12.))
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .rounded(gpui::px(10.))
                .shadow_md()
                .bg(theme.surface)
                .text_color(theme.text)
                .child(
                    gpui::svg()
                        .path(crate::assets::GOOSE_DONE)
                        .w(gpui::px(54.))
                        .h(gpui::px(45.))
                        .text_color(theme.muted),
                )
                .child("Pass complete"),
        )
    }

    pub(super) fn status(&self, role: MediaRole) -> Option<String> {
        if role == MediaRole::Destination {
            return self.recovery_warning.clone();
        }
        if let Some(pending) = &self.pending {
            let phase = match (pending.progress.status, pending.progress.phase) {
                (MutationStatus::Queued, _) => "Queued",
                (_, MutationPhase::Preparing) => "Checking",
                (_, MutationPhase::Hashing) => "Comparing media",
                (_, MutationPhase::Copying) => "Copying",
                (_, MutationPhase::Publishing) => "Publishing",
                (_, MutationPhase::Recovering) => "Checking interrupted transfers",
                (_, MutationPhase::Undoing) => "Moving media to Trash",
            };
            let percent = pending
                .progress
                .percent_copied()
                .map_or(String::new(), |value| format!(" · {value}%"));
            return Some(format!(
                "{phase} {}{percent} · Esc to cancel",
                pending.path.display()
            ));
        }
        self.status.as_ref().map(|message| match &self.review_note {
            Some(note) => format!("{message} · {note}"),
            None => message.clone(),
        })
    }
}

impl ExplorerShell {
    pub(super) fn workspace(&self, id: TabId) -> Option<&Tab> {
        self.tabs
            .get(id)
            .or_else(|| self.media.other_tabs.as_ref()?.get(id))
    }

    pub(super) fn workspace_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        if self.tabs.get(id).is_some() {
            self.tabs.get_mut(id)
        } else {
            self.media.other_tabs.as_mut()?.get_mut(id)
        }
    }

    pub(super) fn workspaces(&self) -> impl Iterator<Item = &Tab> {
        self.tabs
            .all()
            .iter()
            .chain(self.media.other_tabs.iter().flat_map(Tabs::all))
    }

    pub(super) fn toggle_media_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.media.active()
            && self
                .tabs
                .active_id()
                .is_some_and(|id| self.remote.contains(id))
        {
            return;
        }
        if self.media.picker_open || self.files.dialog_open() || cx.has_active_drag() {
            return;
        }
        self.tab_menu = None;
        self.new_workspace_menu = None;
        self.files.dismiss_menu();
        self.media.open_menu = None;
        self.media.arrival = None;
        self.ux.look = None;
        self.media.view_generation = self.media.view_generation.wrapping_add(1);
        if self.media.active {
            self.media.active = false;
            self.sync_media_preview(cx);
            if let Some(tabs) = &mut self.media.other_tabs {
                std::mem::swap(&mut self.tabs, tabs);
            }
            self.media
                .previous_focus
                .take()
                .unwrap_or_else(|| self.focus.clone())
                .focus(window);
        } else {
            self.media.previous_focus = window.focused(cx);
            if self.media.other_tabs.is_none() {
                self.media.preferred_selection = self.tabs.active().and_then(|tab| {
                    (tab.explorer.selection_count() == 1)
                        .then(|| tab.explorer.selected_entries().next())
                        .flatten()
                        .filter(|entry| entry.media_kind().is_some())
                        .map(|entry| entry.path.clone())
                });
                self.media.initial_selection_pending = true;
                let (tabs, source, destination) = self.tabs.media_workspaces();
                self.media.ids = Some((source, destination));
                self.media.other_tabs = Some(tabs);
            }
            if let Some(tabs) = &mut self.media.other_tabs {
                std::mem::swap(&mut self.tabs, tabs);
            }
            self.media.active = true;
            if let Some(id) = self.tabs.active_id().and_then(|id| self.media.role(id)) {
                self.media.focus(id).focus(window);
            }
            self.sync_media_preview(cx);
        }
        cx.notify();
    }

    pub(super) fn focus_workspace(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() || self.files.dialog_open() {
            return;
        }
        if let Some(role) = self.media.role(id) {
            self.media.focus(role).focus(window);
        } else {
            self.focus.focus(window);
        }
        if self.tabs.active_id() != Some(id) {
            self.tabs.activate(id);
            cx.notify();
        }
    }

    pub(super) fn choose_destination(&mut self, cx: &mut Context<Self>) {
        if !self.media.active || self.media.picker_open {
            return;
        }
        self.media.picker_open = true;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Destination Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = choice.await;
            let _ = this.update(cx, |this, cx| {
                this.media.picker_open = false;
                if let Some((_, id)) = this.media.ids {
                    match result {
                        Ok(Ok(Some(paths))) => {
                            if let Some(path) = paths.into_iter().next() {
                                this.navigate(id, path, cx);
                            }
                        }
                        Ok(Ok(None)) => {}
                        Ok(Err(error)) => {
                            this.file_message(id, format!("Could not choose a folder. {error}"), cx)
                        }
                        Err(error) => {
                            this.file_message(id, format!("Could not choose a folder. {error}"), cx)
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn media_navigation_started(&mut self, id: TabId) {
        if let Some(role) = self.media.role(id) {
            self.media.scroll(role).reset();
            match role {
                MediaRole::Source => self.media.initial_selection_pending = true,
                MediaRole::Destination => {
                    self.media.recovery_warning = None;
                    self.media.arrival = None;
                }
            }
        }
    }

    pub(super) fn media_listing_finished(
        &mut self,
        id: TabId,
        navigated: bool,
        cx: &mut Context<Self>,
    ) {
        match self.media.role(id) {
            Some(MediaRole::Source) => {
                if self.media.initial_selection_pending
                    && self
                        .workspace(id)
                        .is_some_and(|tab| matches!(tab.explorer.listing, Listing::Ready { .. }))
                {
                    self.media.initial_selection_pending = false;
                    let preferred = self.media.preferred_selection.take();
                    if let Some(index) = self
                        .workspace_mut(id)
                        .and_then(|tab| tab.explorer.select_initial_media(preferred.as_deref()))
                    {
                        self.reveal_media_row(id, index);
                    }
                }
                self.sync_media_preview(cx);
            }
            Some(MediaRole::Destination) if navigated => self.recover_media_destination(id, cx),
            Some(MediaRole::Destination) => {
                // The worker returns a canonical path. Match the verified directory and
                // published filename, then use the spelling from this fresh listing.
                if let Some((directory, name)) = self.media.arrival.take()
                    && let Some(tab) = self.tabs.get(id)
                    && tab.explorer.directory_identity() == Some(&directory)
                {
                    self.operations
                        .expect_arrivals(id, [name.into_encoded_bytes()]);
                    self.reveal_arrivals(id, cx);
                }
            }
            _ => {}
        }
    }

    fn recover_media_destination(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(tab) = self.workspace(id) else {
            return;
        };
        let Some(identity) = tab.explorer.directory_identity().cloned() else {
            return;
        };
        let destination = tab.explorer.path.clone();
        let mutation = FileMutation::RecoverMedia {
            destination: destination.clone(),
            destination_directory: identity.clone(),
        };
        match self.file_operations.submit_mutation(mutation) {
            Ok(handle) => cx
                .spawn(async move |this, cx| {
                    let result = handle.result().await;
                    let _ = this.update(cx, |this, cx| {
                        let warning = match result {
                            Ok(outcome) => {
                                // Recovery can restore entries after the first scan of the folder.
                                if outcome.path.is_some() {
                                    this.refresh_media_destination(&destination, &identity, cx);
                                }
                                outcome.cleanup_warning.map(|error| error.to_string())
                            }
                            Err(error) => Some(error.to_string()),
                        };
                        if let Some(warning) = warning {
                            if this
                                .workspace(id)
                                .is_some_and(|tab| tab.explorer.path == destination)
                            {
                                this.media.recovery_warning = Some(warning.clone());
                            }
                            if !this.media.active
                                && let Some(id) = this.tabs.active_id()
                            {
                                this.file_message(id, warning, cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach(),
            Err(error) => self.media.recovery_warning = Some(error.to_string()),
        }
    }

    fn reveal_media_row(&self, id: TabId, index: usize) {
        if let Some(role) = self.media.role(id) {
            self.media.scroll(role).reveal(index);
        }
    }

    pub(super) fn media_list_move(
        &mut self,
        forward: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.focused_media_list(window) else {
            return false;
        };
        let Some(tab) = self.tabs.get(id) else {
            return false;
        };
        let selected = tab
            .explorer
            .visible_entries()
            .position(|entry| tab.explorer.is_selected(&entry.path));
        let next = {
            let mut entries = tab.explorer.visible_entries().enumerate();
            match (selected, forward) {
                (Some(index), true) => entries.nth(index + 1),
                (Some(index), false) if index > 0 => entries.nth(index - 1),
                (None, true) => entries.next(),
                (None, false) => entries.last(),
                _ => None,
            }
            .map(|(index, entry)| (index, entry.path.clone()))
        };
        if let Some((index, path)) = next {
            if let Some(tab) = self.tabs.get_mut(id) {
                tab.explorer.select(&path, SelectionMode::Replace);
            }
            self.tabs.activate(id);
            self.reveal_media_row(id, index);
            self.sync_media_preview(cx);
            cx.notify();
        }
        true
    }

    pub(super) fn media_open_selected_folder(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(id) = self.focused_media_list(window)
            && let Some(path) = self
                .tabs
                .get(id)
                .and_then(|tab| tab.explorer.selected_entries().next())
                .filter(|entry| entry.is_dir)
                .map(|entry| entry.path.clone())
        {
            self.navigate(id, path, cx);
        }
    }

    fn focused_media_list(&self, window: &Window) -> Option<TabId> {
        if !self.media.active
            || self.palette.is_some()
            || self.files.dialog_open()
            || self.media.picker_open
        {
            return None;
        }
        let (source, destination) = self.media.ids?;
        if self.media.source_focus.is_focused(window) {
            Some(source)
        } else if self.media.destination_focus.is_focused(window) {
            Some(destination)
        } else {
            None
        }
    }

    pub(super) fn sync_media_preview(&mut self, cx: &mut Context<Self>) {
        let target = if self.media.active {
            self.media.ids.and_then(|(source, _)| {
                let tab = self.tabs.get(source)?;
                let entry = tab.explorer.selected_entries().next()?;
                Some((
                    PreviewKey {
                        workspace: source,
                        path: entry.path.clone(),
                        identity: entry.identity.clone()?,
                        generation: tab.explorer.selection_generation(),
                    },
                    entry.media_kind()?,
                ))
            })
        } else {
            None
        };
        if let Some((key, _)) = &target {
            self.ux.reviewed.insert(key.path.clone());
        }
        // Filtering or reloading can change the count without changing the preview.
        if self.media.active {
            let remaining = self
                .media
                .ids
                .and_then(|(id, _)| self.tabs.get(id))
                .map_or(0, |tab| {
                    tab.explorer
                        .visible_entries()
                        .filter(|e| e.media_kind().is_some() && !self.ux.reviewed.contains(&e.path))
                        .count()
                });
            if remaining != self.ux.remaining {
                self.ux.remaining = remaining;
                self.media.review_note = None;
                self.media.pass_notice = None;
            }
        }
        if self.media.preview_key.as_ref() == target.as_ref().map(|(key, _)| key) {
            return;
        }
        self.media.advancing = false;
        self.media.open_menu = None;
        self.media.review_note = None;
        self.media.pass_notice = None;
        if let Some((key, _)) = &target {
            self.media
                .drafts
                .retain(|path, draft| path != &key.path || draft.identity == key.identity);
        }
        self.media.preview_key = target.as_ref().map(|(key, _)| key.clone());
        self.media
            .preview
            .update(cx, |preview, cx| preview.select(target, cx));
    }

    pub(super) fn media_menu_open(&self) -> bool {
        self.media.open_menu.is_some()
    }

    pub(super) fn media_shortcuts_available(&self, cx: &Context<Self>) -> bool {
        self.media.active
            && !self.media.picker_open
            && self.palette.is_none()
            && !self.files.dialog_open()
            && !cx.has_active_drag()
    }

    pub(super) fn copy_media(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.media_shortcuts_available(cx) || self.media.pending.is_some() {
            return;
        }
        let captured = self.capture_media_copy(cx);
        match captured {
            Ok((request, capture)) => {
                self.submit_media(FileMutation::CopyMedia(request), capture, window, cx)
            }
            Err(message) => self.media_message(message, cx),
        }
    }

    fn capture_media_copy(
        &self,
        cx: &gpui::App,
    ) -> Result<(MediaCopyRequest, OperationCapture), String> {
        let (source, destination) = self.media.ids.ok_or("Media Mode is unavailable.")?;
        let source_tab = self.tabs.get(source).ok_or("Source is unavailable.")?;
        let destination_tab = self
            .tabs
            .get(destination)
            .ok_or("Destination is unavailable.")?;
        let entry = source_tab
            .explorer
            .selected_entries()
            .next()
            .filter(|entry| entry.media_kind().is_some())
            .ok_or("Select a photo or video in Source.")?;
        let selected = self
            .media
            .preview_key
            .as_ref()
            .filter(|key| key.path == entry.path)
            .ok_or("The Source selection changed. Try again.")?
            .clone();
        let source_directory = source_tab
            .explorer
            .directory_identity()
            .cloned()
            .ok_or("Open a readable Source folder.")?;
        let destination_directory = destination_tab
            .explorer
            .directory_identity()
            .cloned()
            .filter(|_| matches!(destination_tab.explorer.listing, Listing::Ready { .. }))
            .ok_or("Choose an accessible Destination folder in the command palette.")?;
        if source_directory == destination_directory {
            return Err("Source and Destination must be different folders.".into());
        }
        let selection =
            if self.tabs.settings().video_json && entry.media_kind() == Some(MediaKind::Video) {
                self.media
                    .drafts
                    .get(&entry.path)
                    .map(|draft| {
                        draft.selection(self.media.preview.read(cx).playback().merge_duration, cx)
                    })
                    .unwrap_or_default()
            } else {
                MergeSelection::Default
            };
        let path = destination_tab.explorer.path.clone();
        Ok((
            MediaCopyRequest {
                source: entry.path.clone(),
                source_identity: selected.identity.clone(),
                source_directory: source_directory.clone(),
                destination: path.clone(),
                destination_directory: destination_directory.clone(),
                selection,
            },
            OperationCapture {
                destination: path,
                identity: destination_directory,
                copy: Some(CopyCapture {
                    view: self.media.view_generation,
                    source_workspace: source,
                    destination_workspace: destination,
                    source_folder: source_tab.explorer.path.clone(),
                    source_directory,
                    source_selection: source_tab.explorer.selection_generation(),
                    selected,
                }),
            },
        ))
    }

    pub(super) fn undo_media(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.media_shortcuts_available(cx) || self.media.pending.is_some() {
            return;
        }
        let Some(record) = self.media.undo.last().cloned() else {
            self.media_message("No media copy to undo".into(), cx);
            return;
        };
        let destination = record
            .media_path()
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_owned();
        let identity = record.directory_identity().clone();
        self.submit_media(
            FileMutation::UndoMedia(record),
            OperationCapture {
                destination,
                identity,
                copy: None,
            },
            window,
            cx,
        );
    }

    fn submit_media(
        &mut self,
        mutation: FileMutation,
        captured: OperationCapture,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((source, destination)) = self.media.ids else {
            return;
        };
        let mut handle = match self.file_operations.submit_mutation(mutation) {
            Ok(handle) => handle,
            Err(error) => {
                self.media_message(error.to_string(), cx);
                return;
            }
        };
        self.media.pass_notice = None;
        self.media.pending = Some(PendingMedia {
            cancellation: handle.cancellation(),
            path: captured.destination.clone(),
            progress: handle.progress(),
        });
        let key = crate::operations::Key::Media;
        let sources = if captured.copy.is_some() {
            vec![source]
        } else {
            vec![]
        };
        self.operations
            .start(key, destination, sources, String::new());
        if let Some(c) = &captured.copy
            && let Some(name) = c.selected.path.file_name()
        {
            self.operations.incoming(
                key,
                crate::operations::Folder::Local(captured.destination.clone()),
                vec![name.to_string_lossy().into_owned()],
            );
        }
        self.operations.update(
            key,
            self.media.status(MediaRole::Source).unwrap_or_default(),
            None,
        );
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(progress) = handle.next_progress().await {
                if !matches!(
                    progress.status,
                    MutationStatus::Queued | MutationStatus::Running
                ) {
                    break;
                }
                let _ = this.update(cx, |this, cx| {
                    if let Some(pending) = &mut this.media.pending {
                        pending.progress = progress;
                        this.operations.update(
                            key,
                            this.media.status(MediaRole::Source).unwrap_or_default(),
                            progress.percent_copied().map(|n| n as f32 / 100.),
                        );
                    }
                    cx.notify();
                });
            }
            let result = handle.result().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_media(captured, result, window, cx)
            });
        })
        .detach();
    }

    fn finish_media(
        &mut self,
        captured: OperationCapture,
        result: Result<MutationOutcome, OperationError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.media.pending = None;
        let mut message;
        let mut review_note = None;
        match result {
            Ok(outcome) => {
                let path = outcome.path.as_deref().unwrap_or(&captured.destination);
                message = match outcome.media {
                    Some(MediaMutationOutcome::Copied(record)) => {
                        if let Some(c) = &captured.copy {
                            self.ux.copied.insert(c.selected.path.clone());
                            if self.media.active
                                && self.media.view_generation == c.view
                                && let Some(tab) = self.tabs.get(c.destination_workspace)
                                && tab.explorer.directory_identity()
                                    == Some(record.directory_identity())
                                && let Some(name) = record.media_path().file_name()
                            {
                                self.media.arrival =
                                    Some((record.directory_identity().clone(), name.to_owned()));
                            }
                        }
                        self.media.undo.push(record);
                        format!("Copied to {}", path.display())
                    }
                    Some(MediaMutationOutcome::AlreadyExists) => {
                        format!("Already exists · {}", path.display())
                    }
                    Some(MediaMutationOutcome::Undone) => {
                        self.media.undo.pop();
                        format!("Moved to Trash · {}", path.display())
                    }
                    None => "The media operation returned no result.".into(),
                };
                if let Some(copy) = captured.copy
                    && self.media.active
                    && self.media.view_generation == copy.view
                    && self.media.ids == Some((copy.source_workspace, copy.destination_workspace))
                    && let Some(tab) = self.tabs.get_mut(copy.source_workspace)
                    && tab.explorer.path == copy.source_folder
                    && tab.explorer.directory_identity() == Some(&copy.source_directory)
                    && tab.explorer.selection_generation() == copy.source_selection
                    && tab.explorer.selected_entries().any(|entry| {
                        entry.path == copy.selected.path
                            && entry.identity.as_ref() == Some(&copy.selected.identity)
                    })
                {
                    if let Some(index) = tab.explorer.advance_media(&copy.selected.path) {
                        self.reveal_media_row(copy.source_workspace, index);
                        self.sync_media_preview(cx);
                        self.media.advancing = true;
                    } else if tab.explorer.partial()
                        || matches!(
                            tab.explorer.listing,
                            Listing::Ready {
                                warning: Some(_),
                                ..
                            }
                        )
                    {
                        review_note =
                            Some("End of visible media. Reload to check for missing files.".into());
                    } else if self.ux.remaining > 0 {
                        review_note = Some(format!(
                            "End of folder. {} remaining to review above.",
                            self.ux.remaining
                        ));
                    } else {
                        review_note = Some("Pass complete".into());
                        let timer = cx
                            .background_executor()
                            .timer(std::time::Duration::from_secs(2));
                        self.media.pass_notice = Some(cx.spawn(async move |this, cx| {
                            timer.await;
                            let _ = this.update(cx, |this, cx| {
                                this.media.pass_notice = None;
                                cx.notify();
                            });
                        }));
                    }
                    if self.palette.is_none()
                        && !self.files.dialog_open()
                        && !self.media.picker_open
                        && !self.operations.open()
                    {
                        self.focus_workspace(copy.source_workspace, window, cx);
                    }
                }
                for warning in [outcome.cleanup_warning, outcome.history_warning]
                    .into_iter()
                    .flatten()
                {
                    message.push_str(&format!(" · {warning}"));
                }
            }
            Err(error) => {
                let detail = format!("{} · {error}", captured.destination.display());
                if let Some(copy) = &captured.copy
                    && self.media.ids == Some((copy.source_workspace, copy.destination_workspace))
                {
                    for id in [copy.source_workspace, copy.destination_workspace] {
                        self.files.log_mut(id).push(detail.clone());
                    }
                    let summary = if matches!(error, OperationError::Cancelled) {
                        "Copy cancelled."
                    } else {
                        "Couldn’t finish the media copy."
                    };
                    message = format!(
                        "{summary} {} See Logs.",
                        crate::file_actions::recovery_hint(&error)
                    );
                } else {
                    // Keep any partial undo and Trash recovery instructions visible.
                    message = detail;
                }
            }
        }
        self.refresh_media_destination(&captured.destination, &captured.identity, cx);
        self.operations
            .finish(crate::operations::Key::Media, message.clone());
        self.media_message(message, cx);
        self.media.review_note = review_note;
    }

    fn refresh_media_destination(
        &mut self,
        path: &Path,
        identity: &DirectoryIdentity,
        cx: &mut Context<Self>,
    ) {
        let refresh: Vec<_> = self
            .workspaces()
            .filter(|tab| {
                tab.explorer.path == path || tab.explorer.directory_identity() == Some(identity)
            })
            .map(Tab::id)
            .collect();
        for id in refresh {
            self.load_directory(id, None, cx);
        }
    }

    fn media_message(&mut self, message: String, cx: &mut Context<Self>) {
        if !self.media.active
            && let Some(id) = self.tabs.active_id()
        {
            self.file_progress(id, message.clone(), cx);
        }
        if let Some((source, destination)) = self.media.ids {
            for id in [source, destination] {
                self.files.log_mut(id).push(message.clone());
            }
        }
        self.media.status = Some(message);
        self.media.review_note = None;
        cx.notify();
    }
}
