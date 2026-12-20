//! File commands and transfer gestures for the explorer workspaces.

mod archive;
mod info;
mod menu;
mod views;
mod workspace_copy;

pub(super) use menu::render_file_menu;
use menu::{FileMenu, MenuContext};

pub(super) use views::{FileDrag, drop_target, render_file_dialog};

use crate::{ExplorerShell, name_input::NameInput, remote_ui::RemoteDeletion};
use electro_goose::{
    TabId,
    explorer::{Listing, SelectionMode},
    file_operations::{FileMutation, MutationProgress, MutationStatus, OperationError},
    remote_workspace::RemotePath,
};
use gpui::{Context, Entity, Pixels, Point, Window, prelude::*};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FileAction {
    Cut,
    Copy,
    Paste,
    Rename,
    NewFolder,
    Delete,
    Info,
}

const ITEM_ACTIONS: &[FileAction] = &[
    FileAction::Cut,
    FileAction::Copy,
    FileAction::Paste,
    FileAction::Rename,
    FileAction::Delete,
];
const REMOTE_ITEM_ACTIONS: &[FileAction] =
    &[FileAction::Copy, FileAction::Paste, FileAction::Delete];
const FOLDER_ACTIONS: &[FileAction] = &[FileAction::Paste, FileAction::NewFolder];
pub(super) const TRANSFERS_AVAILABLE: bool = cfg!(any(target_os = "macos", target_os = "linux"));

impl FileAction {
    pub(super) fn command(self) -> crate::Command {
        use crate::Command;
        match self {
            Self::Cut => Command::Cut,
            Self::Copy => Command::Copy,
            Self::Paste => Command::Paste,
            Self::Rename => Command::Rename,
            Self::Delete => Command::Delete,
            Self::NewFolder => Command::NewFolder,
            Self::Info => Command::Info,
        }
    }

    pub(super) fn for_command(command: crate::Command) -> Option<Self> {
        ITEM_ACTIONS
            .iter()
            .copied()
            .chain([Self::Info, Self::NewFolder])
            .find(|action| action.command() == command && action.available())
    }

    fn label(self, into_folder: bool, remote: bool) -> &'static str {
        match self {
            Self::Info => "Get Info",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste if into_folder => "Paste into Folder",
            Self::Paste => "Paste",
            Self::Rename => "Rename",
            Self::NewFolder => "New Folder",
            Self::Delete if cfg!(target_os = "macos") && !remote => "Move to Trash",
            Self::Delete => "Delete Permanently",
        }
    }

    fn available(self) -> bool {
        match self {
            Self::Cut | Self::Copy | Self::Paste | Self::Rename | Self::Delete => {
                TRANSFERS_AVAILABLE
            }
            Self::NewFolder | Self::Info => true,
        }
    }
}

#[derive(Clone, Copy)]
enum Transfer {
    Copy,
    Move,
}

impl Transfer {
    fn from_modifier(copy: bool) -> Self {
        if copy { Self::Copy } else { Self::Move }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
        }
    }

    fn check_destination(source: &Path, folder: &Path) -> Result<(), &'static str> {
        if source.parent() == Some(folder) {
            return Err("The item is already in this folder.");
        }
        if folder.starts_with(source) {
            return Err("Choose a destination outside the source folder.");
        }
        Ok(())
    }

    fn mutation(self, source: &Path, folder: &Path) -> Result<FileMutation, &'static str> {
        Self::check_destination(source, folder)?;
        let name = source.file_name().ok_or("The source has no filename.")?;
        let source = source.to_owned();
        let destination = folder.join(name);
        Ok(match self {
            Self::Copy => FileMutation::Copy {
                source,
                destination,
            },
            Self::Move => FileMutation::Move {
                source,
                destination,
            },
        })
    }
}

enum BatchOrigin {
    Assistant(u64),
    InPlace,
    Paste { from: TabId, cut: bool },
    Drop(TabId),
    WorkspaceCopy(TabId),
    Shelf(HashSet<TabId>),
}

struct ClipboardEntry {
    tab: TabId,
    sources: BTreeSet<PathBuf>,
    upload_sources: Vec<electro_goose::explorer::UploadSource>,
    transfer: Transfer,
    pending_move: Option<u64>,
}

#[derive(Default)]
struct Status {
    log: crate::activity::Log,
    latest: Option<String>,
}

#[derive(Default)]
pub(super) struct FileActions {
    workspace_copy: workspace_copy::WorkspaceCopy,
    drags: HashMap<TabId, (u64, FileDrag)>,
    clipboard: Option<ClipboardEntry>,
    remote_clipboard: Option<crate::remote_ui::RemoteCopy>,
    menu: Option<FileMenu>,
    dialog: Option<FileDialog>,
    info: Option<info::InfoDialog>,
    archive: Option<archive::Dialog>,
    status: HashMap<TabId, Status>,
}

impl FileActions {
    pub(super) fn invalidate_drag(&mut self, id: TabId) {
        self.drags.remove(&id);
    }

    // GPUI asks for both measurement and visible rows during scrolling. Share
    // the immutable drag payload until selection or directory metadata changes.
    pub(super) fn selection_drag(&mut self, tab: &electro_goose::Tab) -> Option<FileDrag> {
        let state = &tab.explorer;
        let id = tab.id();
        if !TRANSFERS_AVAILABLE || state.selection_count() < 2 {
            self.invalidate_drag(id);
            return None;
        }
        let generation = state.selection_generation();
        if let Some((cached, drag)) = self.drags.get(&id)
            && *cached == generation
        {
            return Some(drag.clone());
        }
        let drag = FileDrag {
            tab: id,
            sources: state
                .selected_entries()
                .map(|entry| entry.path.clone())
                .collect(),
            upload_sources: state
                .selected_entries()
                .map(|entry| entry.upload_source())
                .collect(),
            title: format!("{} items", state.selection_count()),
        };
        self.drags.insert(id, (generation, drag.clone()));
        Some(drag)
    }

    pub(super) fn close_tab(&mut self, id: TabId) {
        self.workspace_copy = Default::default();
        self.close_info(id);
        if self.archive.as_ref().is_some_and(|dialog| dialog.tab == id) {
            self.archive = None;
        }
        if self.menu.as_ref().is_some_and(|menu| menu.tab == id) {
            self.menu = None;
        }
        self.status.remove(&id);
        self.invalidate_drag(id);
    }

    pub(super) fn dialog_open(&self) -> bool {
        self.dialog.is_some()
            || self.info.is_some()
            || self.archive.is_some()
            || self.workspace_copy.dialog.is_some()
    }

    pub(super) fn menu_open(&self) -> bool {
        self.menu.is_some()
    }
    pub(super) fn dismiss_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    pub(super) fn status(&self, id: TabId) -> Option<&str> {
        let status = self.status.get(&id)?;
        status.latest.as_deref()
    }

    pub(super) fn clear_status(&mut self, id: TabId) {
        self.status_mut(id).latest = None;
    }

    pub(super) fn log(&self, id: TabId) -> Option<&crate::activity::Log> {
        self.status.get(&id).map(|status| &status.log)
    }

    pub(super) fn log_mut(&mut self, id: TabId) -> &mut crate::activity::Log {
        &mut self.status_mut(id).log
    }

    fn status_mut(&mut self, id: TabId) -> &mut Status {
        self.status.entry(id).or_default()
    }

    fn clipboard_entry(&self) -> Option<&ClipboardEntry> {
        self.clipboard
            .as_ref()
            .filter(|entry| entry.pending_move.is_none())
    }

    pub(super) fn cancel_cut(&mut self) -> bool {
        if self
            .clipboard_entry()
            .is_some_and(|entry| matches!(entry.transfer, Transfer::Move))
        {
            self.clipboard = None;
            true
        } else {
            false
        }
    }
    pub(super) fn is_cut(&self, path: &Path) -> bool {
        self.clipboard.as_ref().is_some_and(|entry| {
            matches!(entry.transfer, Transfer::Move) && entry.sources.contains(path)
        })
    }
}

#[derive(Clone)]
pub(super) enum FileMenuPath {
    Local(PathBuf),
    Remote(RemotePath),
}

enum DialogTarget {
    NewFolder(PathBuf),
    Rename(PathBuf),
    Delete(Vec<PathBuf>),
    RemoteDelete(RemoteDeletion),
}

struct FileDialog {
    tab: TabId,
    target: DialogTarget,
    input: Option<Entity<NameInput>>,
    error: Option<&'static str>,
}

struct MutationDetails {
    action: &'static str,
    completed: &'static str,
    removed: Option<PathBuf>,
    destination: Option<PathBuf>,
    recursive_delete: bool,
    source: Option<PathBuf>,
}

impl MutationDetails {
    fn new(mutation: &FileMutation) -> Self {
        let (action, completed, removed, destination) = match mutation {
            FileMutation::Archive {
                destination,
                options,
                ..
            } => {
                let (action, completed) = if options.extract {
                    ("Uncompressing", "Uncompressed to")
                } else {
                    ("Compressing", "Compressed to")
                };
                (action, completed, None, Some(destination.clone()))
            }
            FileMutation::Copy { destination, .. } => {
                ("Copying", "Copied to", None, Some(destination.clone()))
            }
            FileMutation::Move {
                source,
                destination,
            } => (
                "Moving",
                "Moved to",
                Some(source.clone()),
                Some(destination.clone()),
            ),
            FileMutation::Rename { source, name } => (
                "Renaming",
                "Renamed to",
                Some(source.clone()),
                Some(source.with_file_name(name)),
            ),
            FileMutation::CreateDirectory { path } => (
                "Creating folder",
                "Created folder",
                None,
                Some(path.clone()),
            ),
            FileMutation::Trash { path } => (
                "Moving to Trash",
                "Moved to Trash",
                Some(path.clone()),
                None,
            ),
            FileMutation::Delete { path } => ("Deleting", "Deleted", Some(path.clone()), None),
            FileMutation::CopyMedia(_)
            | FileMutation::UndoMedia(_)
            | FileMutation::RecoverMedia { .. } => {
                unreachable!("Media Mode submits and reports its own operations")
            }
        };
        Self {
            action,
            completed,
            removed,
            destination,
            source: match mutation {
                FileMutation::Copy { source, .. }
                | FileMutation::Move { source, .. }
                | FileMutation::Rename { source, .. } => Some(source.clone()),
                _ => None,
            },
            recursive_delete: matches!(mutation, FileMutation::Delete { .. }),
        }
    }

    fn path(&self) -> Option<&Path> {
        self.destination.as_deref().or(self.removed.as_deref())
    }

    fn progress_text(&self, progress: MutationProgress) -> String {
        let path = self
            .path()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        if progress.status == MutationStatus::Queued {
            return format!("Queued · {} {path}", self.action.to_lowercase());
        }
        if progress.total_bytes.is_some() || progress.bytes_copied > 0 {
            let size =
                crate::operations::progress_text(progress.bytes_copied, progress.total_bytes);
            return format!("{} {size} · {path}", self.action);
        }
        format!("{} {path}…", self.action)
    }
}

pub(super) fn recovery_hint(error: &OperationError) -> &'static str {
    use std::io::ErrorKind;
    use zip::result::ZipError;
    if let OperationError::Filesystem { source, .. } = error
        && let Some(
            ZipError::InvalidPassword | ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED),
        ) = source
            .get_ref()
            .and_then(|err| err.downcast_ref::<ZipError>())
    {
        return "Choose Uncompress As… and enter the ZIP password.";
    }
    match error {
        OperationError::Filesystem { source, .. }
        | OperationError::OpenDirectory { source, .. } => match source.kind() {
            ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty => {
                "A name is already in use. Choose another name or destination."
            }
            ErrorKind::PermissionDenied => "Check access to the selected items and destination.",
            ErrorKind::NotFound => "An item or folder is missing. Refresh and select again.",
            ErrorKind::StorageFull => "Free some space on the destination drive and try again.",
            _ => "Check the affected items before retrying.",
        },
        OperationError::Cleanup { .. } => {
            "Some temporary files may remain. Inspect the destination before retrying."
        }
        OperationError::Cancelled => "Check which items were completed before retrying.",
        _ => "Check the affected items before retrying.",
    }
}

#[derive(Default)]
struct AffectedPaths {
    folders: HashSet<PathBuf>,
    removed: HashSet<PathBuf>,
    incomplete_deletes: HashSet<PathBuf>,
}

impl AffectedPaths {
    fn record(&mut self, details: &MutationDetails) {
        for path in [&details.destination, &details.removed]
            .into_iter()
            .flatten()
        {
            if let Some(parent) = path.parent() {
                self.folders.insert(parent.to_owned());
            }
        }
        self.removed.extend(details.removed.iter().cloned());
    }

    fn was_removed(&self, path: &Path) -> bool {
        path.ancestors()
            .any(|ancestor| self.removed.contains(ancestor))
    }

    fn affects(&self, path: &Path) -> bool {
        self.folders.contains(path)
            || self.was_removed(path)
            || path
                .ancestors()
                .any(|ancestor| self.incomplete_deletes.contains(ancestor))
    }
}

impl ExplorerShell {
    pub(super) fn open_file_menu(
        &mut self,
        id: TabId,
        item: Option<FileMenuPath>,
        into_folder: bool,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some()
            || self.files.dialog_open()
            || self.remote.dialog_open()
            || cx.has_active_drag()
        {
            return;
        }
        let remote = self.remote.contains(id);
        let selection_count = if remote {
            let path = match item.as_ref() {
                Some(FileMenuPath::Remote(path)) => Some(path),
                None => None,
                Some(FileMenuPath::Local(_)) => return,
            };
            let Some(count) = self.remote.select_for_menu(id, path) else {
                return;
            };
            count
        } else {
            let Some(tab) = self.tabs.get_mut(id) else {
                return;
            };
            if !matches!(tab.explorer.listing, Listing::Ready { .. }) {
                return;
            }
            match item.as_ref() {
                Some(FileMenuPath::Local(path)) => {
                    if !tab.explorer.is_selected(path) {
                        tab.explorer.select(path, SelectionMode::Replace);
                    }
                }
                None => tab.explorer.clear_selection(),
                Some(FileMenuPath::Remote(_)) => return,
            }
            tab.explorer.selection_count()
        };
        self.tabs.activate(id);
        self.focus.focus(window);
        self.tab_menu = None;
        self.new_workspace_menu = None;
        let context = MenuContext::capture(self, id, item, into_folder, selection_count, remote);
        self.files.menu = Some(FileMenu::new(id, position, context, &self.files));
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn shortcut_file_action(
        &mut self,
        action: &FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.tabs.active_id() {
            self.run_file_action(id, *action, None, window, cx);
        }
    }

    fn run_file_action(
        &mut self,
        id: TabId,
        action: FileAction,
        target: Option<&FileMenuPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !action.available()
            || self.palette.is_some()
            || self.files.dialog_open()
            || self.remote.dialog_open()
            || cx.has_active_drag()
        {
            return;
        }
        if self.files.dismiss_menu() {
            cx.notify();
        }
        if self.remote.contains(id) {
            match action {
                FileAction::Info => self.open_info(id, target, cx),
                FileAction::Copy => {
                    if let Some(copy) = self.remote.copy_selection(id) {
                        self.files.clipboard = None;
                        self.files.remote_clipboard = Some(copy);
                        self.file_message(id, "Ready to paste a remote copy".into(), cx);
                    }
                }
                FileAction::Paste => {
                    if let Some(entry) = self.files.clipboard_entry() {
                        if matches!(entry.transfer, Transfer::Copy) {
                            let sources = entry.upload_sources.clone();
                            let folder = match target {
                                Some(FileMenuPath::Remote(folder)) => Some(folder.clone()),
                                None => None,
                                Some(FileMenuPath::Local(_)) => return,
                            };
                            self.upload_remote_files_into(id, entry.tab, sources, folder, cx);
                        } else {
                            self.file_message(
                                id,
                                "Use Copy to transfer to a remote workspace".into(),
                                cx,
                            );
                        }
                    } else {
                        self.file_message(id, "Select local items to copy first".into(), cx);
                    }
                }
                FileAction::NewFolder => self.open_remote_folder_dialog(id, window, cx),
                FileAction::Delete => {
                    if let Some(deletion) = self.remote.deletion(id) {
                        self.open_file_dialog(id, DialogTarget::RemoteDelete(deletion), window, cx);
                    }
                }
                _ => self.file_message(
                    id,
                    "This action is unavailable in remote workspaces".into(),
                    cx,
                ),
            }
            return;
        }
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        if !matches!(tab.explorer.listing, Listing::Ready { .. }) {
            return;
        }
        match action {
            FileAction::Info => self.open_info(id, target, cx),
            FileAction::Copy | FileAction::Cut => {
                let mut selected = tab.explorer.selected_entries();
                if let Some(first) = selected.next() {
                    self.files.remote_clipboard = None;
                    let count = tab.explorer.selection_count();
                    let label = if count == 1 {
                        first.name.to_string_lossy().into_owned()
                    } else {
                        format!("{count} items")
                    };
                    self.files.clipboard = Some(ClipboardEntry {
                        tab: id,
                        sources: std::iter::once(first)
                            .chain(selected)
                            .map(|entry| entry.path.clone())
                            .collect(),
                        upload_sources: std::iter::once(first)
                            .chain(tab.explorer.selected_entries().skip(1))
                            .map(|entry| entry.upload_source())
                            .collect(),
                        transfer: Transfer::from_modifier(action == FileAction::Copy),
                        pending_move: None,
                    });
                    let message = if action == FileAction::Copy {
                        format!("Ready to paste a copy of {label}")
                    } else {
                        format!("Cut {label} · Paste to move")
                    };
                    self.file_message(id, message, cx);
                }
            }
            FileAction::Paste => {
                let folder = match target {
                    Some(FileMenuPath::Local(folder)) => folder,
                    None => &tab.explorer.path,
                    Some(FileMenuPath::Remote(_)) => return,
                };
                if let Some(copy) = self.files.remote_clipboard.clone() {
                    self.download_remote_files(id, folder.to_owned(), copy, None, cx);
                    return;
                }
                if let Some(entry) = self.files.clipboard_entry() {
                    let cut = matches!(entry.transfer, Transfer::Move);
                    let mutations = transfer_mutations(entry.transfer, &entry.sources, folder);
                    match mutations {
                        Ok(mutations) => self.submit_batch(
                            id,
                            mutations,
                            BatchOrigin::Paste {
                                from: entry.tab,
                                cut,
                            },
                            cx,
                        ),
                        Err(error) => self.file_message(id, error, cx),
                    }
                } else if self.files.clipboard.is_some() {
                    self.file_message(id, "The cut is being moved.".into(), cx);
                } else {
                    self.file_message(id, "Select an item to copy or cut first.".into(), cx);
                }
            }
            FileAction::NewFolder => {
                let target = DialogTarget::NewFolder(tab.explorer.path.clone());
                self.open_file_dialog(id, target, window, cx);
            }
            FileAction::Rename => {
                if tab.explorer.selection_count() != 1 {
                    return;
                }
                let target = tab
                    .explorer
                    .selected_entries()
                    .next()
                    .map(|item| DialogTarget::Rename(item.path.clone()));
                if let Some(target) = target {
                    self.open_file_dialog(id, target, window, cx);
                }
            }
            FileAction::Delete => {
                if tab.explorer.selection_count() > 0 {
                    let paths = tab
                        .explorer
                        .selected_entries()
                        .map(|entry| entry.path.clone())
                        .collect();
                    self.open_file_dialog(id, DialogTarget::Delete(paths), window, cx);
                }
            }
        }
    }

    fn open_file_dialog(
        &mut self,
        tab: TabId,
        target: DialogTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = match &target {
            DialogTarget::NewFolder(_) => Some(String::new()),
            DialogTarget::Rename(path) => Some(
                path.file_name()
                    .and_then(OsStr::to_str)
                    .filter(|name| !name.contains(['\n', '\r']))
                    .unwrap_or_default()
                    .to_owned(),
            ),
            DialogTarget::Delete(_) | DialogTarget::RemoteDelete(_) => None,
        };
        let theme = self.theme;
        let input = input.map(|text| cx.new(|cx| NameInput::new(text, theme, cx)));
        if let Some(input) = &input {
            input.read(cx).focus.focus(window);
        }
        self.files.dialog = Some(FileDialog {
            tab,
            target,
            input,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn dismiss_file_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.files.archive.take().is_none()
            && self.files.dialog.take().is_none()
            && self.files.info.take().is_none()
        {
            return false;
        }
        self.focus.focus(window);
        cx.notify();
        true
    }

    pub(super) fn confirm_file_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.files.archive.is_some() {
            self.confirm_archive(window, cx);
            return true;
        }
        if self.files.info.is_some() {
            return self.dismiss_file_dialog(window, cx);
        }
        let Some(dialog) = &mut self.files.dialog else {
            return false;
        };
        let id = dialog.tab;
        let mutations = match (&dialog.target, &dialog.input) {
            (DialogTarget::RemoteDelete(_), _) => {
                if let Some(FileDialog {
                    target: DialogTarget::RemoteDelete(deletion),
                    ..
                }) = self.files.dialog.take()
                {
                    self.focus.focus(window);
                    self.delete_remote_entries(id, deletion, cx);
                    cx.notify();
                }
                return true;
            }
            (DialogTarget::Delete(paths), _) => paths
                .iter()
                .cloned()
                .map(|path| {
                    if cfg!(target_os = "macos") {
                        FileMutation::Trash { path }
                    } else {
                        FileMutation::Delete { path }
                    }
                })
                .collect(),
            (target, Some(input)) => {
                let input = input.read(cx);
                if input.is_composing() {
                    cx.propagate();
                    return true;
                }
                let name = input.text();
                if !valid_name(name) {
                    dialog.error = Some("Enter a filename without slashes.");
                    cx.notify();
                    return true;
                }
                let mutation = match target {
                    DialogTarget::NewFolder(folder) => FileMutation::CreateDirectory {
                        path: folder.join(name),
                    },
                    DialogTarget::Rename(source)
                        if source.file_name() == Some(OsStr::new(name)) =>
                    {
                        self.dismiss_file_dialog(window, cx);
                        return true;
                    }
                    DialogTarget::Rename(source) => FileMutation::Rename {
                        source: source.clone(),
                        name: name.into(),
                    },
                    DialogTarget::Delete(_) | DialogTarget::RemoteDelete(_) => return true,
                };
                vec![mutation]
            }
            _ => return true,
        };
        self.dismiss_file_dialog(window, cx);
        self.submit_batch(id, mutations, BatchOrigin::InPlace, cx);
        true
    }

    pub(super) fn file_message(&mut self, id: TabId, message: String, cx: &mut Context<Self>) {
        self.files.log_mut(id).push(message.clone());
        self.file_progress(id, message, cx);
    }

    pub(super) fn file_progress(&mut self, id: TabId, message: String, cx: &mut Context<Self>) {
        self.files.status_mut(id).latest = Some(message);
        cx.notify();
    }

    pub(super) fn copy_shelf(
        &mut self,
        id: TabId,
        sources: BTreeMap<PathBuf, TabId>,
        dest: PathBuf,
        cx: &mut Context<Self>,
    ) {
        match transfer_mutations(Transfer::Copy, sources.keys(), &dest) {
            Ok(batch) => {
                let tabs = sources.into_values().collect();
                self.submit_batch(id, batch, BatchOrigin::Shelf(tabs), cx);
            }
            Err(error) => self.file_message(id, error, cx),
        }
    }

    pub(super) fn submit_assistant_batch(
        &mut self,
        tab: TabId,
        session: u64,
        changes: Vec<(FileMutation, electro_goose::file_operations::ExpectedFile)>,
        cx: &mut Context<Self>,
    ) {
        let details = changes
            .iter()
            .map(|(mutation, _)| MutationDetails::new(mutation))
            .collect();
        let operations = self.file_operations.submit_checked_mutations(changes);
        self.track_batch(
            tab,
            details,
            operations,
            BatchOrigin::Assistant(session),
            cx,
        );
    }

    // Direct workspace copies keep focus on the source. Report failures there
    // even when the receiving tab isn't visible.
    fn submit_batch(
        &mut self,
        tab: TabId,
        mutations: Vec<FileMutation>,
        origin: BatchOrigin,
        cx: &mut Context<Self>,
    ) {
        let details = mutations.iter().map(MutationDetails::new).collect();
        let operations = self.file_operations.submit_mutations(mutations);
        self.track_batch(tab, details, operations, origin, cx);
    }

    fn track_batch(
        &mut self,
        tab: TabId,
        details: Vec<MutationDetails>,
        operations: Result<Vec<electro_goose::file_operations::MutationHandle>, OperationError>,
        origin: BatchOrigin,
        cx: &mut Context<Self>,
    ) {
        let assistant = match origin {
            BatchOrigin::Assistant(session) => Some(session),
            _ => None,
        };
        let report_to = match origin {
            BatchOrigin::WorkspaceCopy(id) => Some(id),
            _ => None,
        };
        let operations = match operations {
            Ok(operations) => operations,
            Err(error) => {
                if let Some(session) = assistant {
                    self.finish_chat_batch(tab, session, error.to_string());
                }
                self.file_message(report_to.unwrap_or(tab), error.to_string(), cx);
                return;
            }
        };
        let (Some(first), Some(operation)) = (details.first(), operations.first()) else {
            return;
        };
        let id = operation.id();
        self.accept_spring(tab);
        let total = operations.len();
        let action = first.action;
        let completed = first.completed;
        let destination = first
            .destination
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned);
        if matches!(origin, BatchOrigin::Paste { cut: true, .. })
            && let Some(entry) = &mut self.files.clipboard
        {
            entry.pending_move = Some(id);
        }
        let key = crate::operations::Key::Local(id);
        let initial = batch_progress(first, operation.progress(), 1, total);
        self.files.log_mut(tab).push(initial.clone());
        let transfer = !matches!(origin, BatchOrigin::InPlace | BatchOrigin::Assistant(_));
        let mut source_tabs = match origin {
            BatchOrigin::InPlace | BatchOrigin::Assistant(_) => vec![],
            BatchOrigin::Paste { from, .. }
            | BatchOrigin::Drop(from)
            | BatchOrigin::WorkspaceCopy(from) => vec![from],
            BatchOrigin::Shelf(tabs) => tabs.into_iter().collect(),
        };
        // Clipboard and shelf entries can outlive the workspace that supplied them.
        source_tabs.retain(|&id| self.workspace(id).is_some());
        self.operations.start(key, tab, source_tabs, String::new());
        if transfer && let Some(folder) = &destination {
            let names = details
                .iter()
                .filter_map(|item| item.path()?.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect();
            self.operations
                .incoming(key, crate::operations::Folder::Local(folder.clone()), names);
        }
        self.operations.update(key, initial, None);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut affected = AffectedPaths::default();
            let mut message = String::new();
            let mut arrivals = Vec::new();
            let mut hint = None;
            let mut failed = 0;
            let mut issue_count = 0;
            for (index, (details, mut operation)) in details.into_iter().zip(operations).enumerate()
            {
                let mut progress = operation.progress();
                while matches!(
                    progress.status,
                    MutationStatus::Queued | MutationStatus::Running
                ) {
                    let _ = this.update(cx, |this, cx| {
                        let fraction = progress
                            .percent_copied()
                            .map(|percent| (index as f32 + percent as f32 / 100.) / total as f32);
                        this.operations.update(
                            key,
                            batch_progress(&details, progress, index + 1, total),
                            fraction,
                        );
                        cx.notify();
                    });
                    let Some(next) = operation.next_progress().await else {
                        break;
                    };
                    progress = next;
                }
                let path = details
                    .path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                let result = operation.result().await;
                let mut entry = if result.is_ok() {
                    format!("{} {path}", details.completed)
                } else {
                    format!("{} failed · {path}", details.action)
                };
                if let Some(source) = &details.source {
                    entry.push_str(&format!(" · from {}", source.display()));
                }
                let mut changed = AffectedPaths::default();
                let item_issues = match result {
                    Ok(outcome) => {
                        if let Some(path) = &details.destination {
                            arrivals.push(path.clone());
                        }
                        changed.record(&details);
                        affected.record(&details);
                        if total == 1 {
                            message = format!("{} {path}", details.completed);
                        }
                        [outcome.cleanup_warning, outcome.history_warning]
                    }
                    Err(error) => {
                        if details.recursive_delete
                            && let Some(path) = details.removed
                        {
                            affected.incomplete_deletes.insert(path);
                        }
                        let next = recovery_hint(&error);
                        hint = Some(match hint {
                            Some(previous) if previous != next => {
                                "Check the affected items before retrying."
                            }
                            _ => next,
                        });
                        failed += 1;
                        if total == 1 {
                            message = format!("{} failed", details.action);
                        }
                        [Some(error), None]
                    }
                };
                for issue in item_issues.into_iter().flatten() {
                    entry.push_str(&format!(" · {issue}"));
                    issue_count += 1;
                }
                let _ = this.update(cx, |this, cx| {
                    let ids: Vec<_> = this
                        .workspaces()
                        .filter(|workspace| {
                            workspace.id() == tab
                                || (!this.remote.contains(workspace.id())
                                    && (changed.affects(&workspace.explorer.path)
                                        || details.source.as_deref().and_then(Path::parent)
                                            == Some(workspace.explorer.path.as_path())))
                        })
                        .map(|workspace| workspace.id())
                        .collect();
                    this.operations.completed_items(key, index + 1);
                    for id in ids {
                        this.files.log_mut(id).push(entry.clone());
                    }
                    cx.notify();
                });
            }
            if total > 1 {
                let succeeded = total - failed;
                message = if succeeded == 0 {
                    format!("{action} failed for {total} items")
                } else {
                    let target = destination
                        .map(|folder| format!(" {}", folder.display()))
                        .unwrap_or_default();
                    let mut summary = format!("{completed}{target} · {succeeded} of {total} items");
                    if failed > 0 {
                        summary.push_str(&format!(" · {failed} failed"));
                    }
                    summary
                };
            }
            if let Some(hint) = hint {
                message.push_str(&format!(". {hint}"));
            }
            let warnings = issue_count - failed;
            if warnings > 0 {
                message.push_str(&format!(" · {warnings} warning(s)"));
            }
            if issue_count > 0 {
                message.push_str(" See Logs for details.");
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(entry) = &mut this.files.clipboard {
                    if entry.pending_move == Some(id) {
                        entry.pending_move = None;
                    }
                    entry.sources.retain(|path| !affected.was_removed(path));
                    if entry.sources.is_empty() {
                        this.files.clipboard = None;
                    }
                }
                let workspaces: Vec<_> = this
                    .workspaces()
                    .filter(|tab| affected.affects(&tab.explorer.path))
                    .map(|tab| tab.id())
                    .collect();
                for id in workspaces {
                    this.refresh_local_arrivals(id, &arrivals, cx);
                }
                this.operations.finish(key, message.clone());
                if let Some(session) = assistant {
                    this.finish_chat_batch(tab, session, message.clone());
                }
                for id in [Some(tab), report_to].into_iter().flatten() {
                    if let Some(status) = this.files.status.get_mut(&id) {
                        if total > 1 {
                            status.log.push(message.clone());
                        }
                        status.latest = Some(message.clone());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn drop_file(
        &mut self,
        id: TabId,
        folder: &Path,
        drag: &FileDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote.contains(id) || self.palette.is_some() || self.files.dialog_open() {
            return;
        }
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        if !matches!(tab.explorer.listing, Listing::Ready { .. })
            || !(tab.explorer.path.starts_with(folder)
                || tab
                    .explorer
                    .visible_entries()
                    .any(|entry| entry.is_dir && entry.path == folder))
        {
            return;
        }
        self.tabs.activate(id);
        self.files.dismiss_menu();
        self.focus.focus(window);
        let transfer = Transfer::from_modifier(window.modifiers().alt);
        match transfer_mutations(transfer, drag.sources.iter(), folder) {
            Ok(mutations) => self.submit_batch(id, mutations, BatchOrigin::Drop(drag.tab), cx),
            Err(error) => self.file_message(id, error, cx),
        }
    }
}

fn transfer_mutations<'a>(
    transfer: Transfer,
    sources: impl IntoIterator<Item = &'a PathBuf>,
    folder: &Path,
) -> Result<Vec<FileMutation>, String> {
    sources
        .into_iter()
        .map(|source| {
            transfer
                .mutation(source, folder)
                .map_err(|error| format!("{} · {error}", source.display()))
        })
        .collect()
}

fn batch_progress(
    details: &MutationDetails,
    progress: MutationProgress,
    item: usize,
    total: usize,
) -> String {
    let text = details.progress_text(progress);
    if total == 1 {
        text
    } else {
        format!("Item {item} of {total} · {text}")
    }
}

fn valid_name(name: &str) -> bool {
    !name.contains('\0') && Path::new(name).file_name() == Some(OsStr::new(name))
}
