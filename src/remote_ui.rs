//! Connection prompts and remote workspace presentation.

mod edit;
mod folder;
mod saved;
#[cfg(all(test, target_os = "macos"))]
mod terminal_tests;
mod transfer;

use crate::{
    ExplorerShell, FileDrag, TextTooltip, assets,
    connection_dialog::{ConnectionAuthentication, ConnectionDialog},
    explorer_view::{
        FileItem, breadcrumb_bar, empty_folder_message, explorer_message, explorer_path_bar,
        file_list_header,
    },
    file_actions::FileMenuPath,
    modal::{self, button, control, dialog_panel, form_actions, form_fields},
    operations::{
        Folder, Key, amount,
        transfers::{Endpoints, Progress, Row, Server, Source, Transfer},
    },
    theme::Theme,
};
use electro_goose::{
    FileView, GroupId, Tab, TabId,
    explorer::SelectionMode,
    remote::{
        listing::Browser,
        security::{
            Authentication, ConnectionProfile, HostTrust, ProfileStore, check_host_key,
            save_host_key,
        },
        transport::{HostKeyRequest, RemoteSession, TransportError, VerifiedConnection},
    },
    remote_workspace::{
        EntryKind, ListingRequest, RemoteEntry, RemoteListing, RemotePath, RemoteWorkspace,
    },
};
use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, Div, Entity, MouseButton,
    MouseDownEvent, Point, Stateful, Window, div, prelude::*, px, svg,
};
use std::{collections::HashMap, rc::Rc, sync::Arc, time::Duration};
use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// Keep the address with the selection even if the source tab closes before paste.
#[derive(Clone)]
pub(super) struct RemoteCopy {
    session: Arc<RemoteSession>,
    server: Server,
    entries: Vec<RemoteEntry>,
}

/// Captured remote entries and the connection that owns them for a drag.
#[derive(Clone)]
pub(crate) struct RemoteFileDrag {
    session: Arc<RemoteSession>,
    entries: Rc<[RemoteEntry]>,
}

impl Render for RemoteFileDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let label = if self.entries.len() == 1 {
            String::from_utf8_lossy(&self.entries[0].name).into_owned()
        } else {
            format!("{} items", self.entries.len())
        };
        div()
            .px_3()
            .py_2()
            .rounded(px(6.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.accent)
            .child(format!("Copy {label}"))
    }
}

struct ChallengeRequest {
    name: String,
    instructions: String,
    prompts: Vec<russh::client::Prompt>,
    reply: tokio::sync::oneshot::Sender<Vec<String>>,
}

struct ChallengeDialog {
    name: String,
    instructions: String,
    fields: Vec<(String, Entity<crate::name_input::NameInput>)>,
    reply: tokio::sync::oneshot::Sender<Vec<String>>,
}

struct RemoteFolderDialog {
    tab: TabId,
    parent: RemotePath,
    session: Arc<RemoteSession>,
    destination: gpui::SharedString,
    input: Entity<crate::name_input::NameInput>,
    error: Option<&'static str>,
}

pub(super) struct RemoteDeletion {
    pub label: String,
    pub entries: Vec<RemoteEntry>,
    parent: RemotePath,
    session: Arc<RemoteSession>,
}

async fn answer_interactive(
    connection: &mut VerifiedConnection,
    username: &str,
    sender: &tokio::sync::mpsc::Sender<ChallengeRequest>,
) -> Result<bool, String> {
    use russh::client::KeyboardInteractiveAuthResponse;
    let mut response = connection
        .keyboard_start(username)
        .await
        .map_err(|error| error.to_string())?;
    for _ in 0..16 {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                if prompts.len() > 16 {
                    return Err("Too many authentication prompts".into());
                }
                let (reply, received) = tokio::sync::oneshot::channel();
                sender
                    .send(ChallengeRequest {
                        name,
                        instructions,
                        prompts,
                        reply,
                    })
                    .await
                    .map_err(|_| "Authentication cancelled".to_string())?;
                let answers = tokio::time::timeout(Duration::from_secs(120), received)
                    .await
                    .map_err(|_| "Authentication timed out".to_string())?
                    .map_err(|_| "Authentication cancelled".to_string())?;
                response = connection
                    .keyboard_respond(answers)
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
    }
    Err("Too many authentication rounds".into())
}

async fn request_password(
    sender: &tokio::sync::mpsc::Sender<ChallengeRequest>,
    instructions: String,
) -> Result<String, String> {
    let (reply, received) = tokio::sync::oneshot::channel();
    sender
        .send(ChallengeRequest {
            name: "Password".into(),
            instructions,
            prompts: vec![russh::client::Prompt {
                prompt: "Password".into(),
                echo: false,
            }],
            reply,
        })
        .await
        .map_err(|_| "Authentication cancelled".to_owned())?;
    let mut answers = tokio::time::timeout(Duration::from_secs(120), received)
        .await
        .map_err(|_| "Authentication timed out".to_owned())?
        .map_err(|_| "Authentication cancelled".to_owned())?;
    answers
        .pop()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "Enter a password to connect".to_owned())
}

struct Browse {
    worker: Browser,
    request: ListingRequest,
    pending: bool,
}

pub(super) struct Workspace {
    browse: Option<Browse>,
    drag: Option<(u64, RemoteFileDrag)>,
    label: String,
    fingerprint: String,
    state: RemoteWorkspace,
    session: Option<Arc<RemoteSession>>,
    deleting: bool,
    host: String,
    port: u16,
    username: String,
    authentication: ConnectionAuthentication,
    key_path: String,
}

impl Workspace {
    fn server(&self, tab: TabId) -> Server {
        Server {
            tab,
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            fingerprint: self.fingerprint.clone(),
            key: (self.authentication == ConnectionAuthentication::KeyFile)
                .then(|| self.key_path.clone()),
        }
    }
}

#[derive(Default)]
pub(super) struct RemoteUi {
    dialog: Option<Entity<ConnectionDialog>>,
    pending: Option<HostKeyRequest>,
    challenge: Option<ChallengeDialog>,
    folder_dialog: Option<RemoteFolderDialog>,
    endpoint: String,
    host: String,
    port: u16,
    trust_error: Option<String>,
    fingerprint: String,
    connecting: bool,
    connection_status: &'static str,
    generation: u64,
    connection_task: Option<tokio::task::AbortHandle>,
    saved: saved::SavedConnections,
    profiles: Vec<ConnectionProfile>,
    selected_profile: Option<ConnectionProfile>,
    workspaces: HashMap<TabId, Workspace>,
    transfers: HashMap<TabId, Arc<AtomicBool>>,
    edits: HashMap<(TabId, RemotePath), edit::Watch>,
    new_workspace_group: Option<GroupId>,
    reconnect: Option<TabId>,
}

impl RemoteUi {
    pub fn contains(&self, id: TabId) -> bool {
        self.workspaces.contains_key(&id)
    }
    pub fn transferring_into(&self, id: TabId) -> bool {
        self.transfers.contains_key(&id)
    }
    pub fn show_hidden(&self, id: TabId) -> Option<bool> {
        self.workspaces
            .get(&id)
            .map(|workspace| workspace.state.show_hidden)
    }
    pub fn sort_page(&mut self, id: TabId, sort: electro_goose::FileSort) -> bool {
        let Some(workspace) = self.workspaces.get_mut(&id) else {
            return false;
        };
        workspace.drag = None;
        workspace.state.sort_page(sort)
    }

    pub fn toggle_hidden(&mut self, id: TabId) -> bool {
        let Some(workspace) = self.workspaces.get_mut(&id) else {
            return false;
        };
        workspace.state.toggle_hidden();
        true
    }
    pub fn title(&self, id: TabId) -> Option<&str> {
        self.workspaces
            .get(&id)
            .map(|workspace| workspace.label.as_str())
    }
    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
            || self.pending.is_some()
            || self.connecting
            || self.folder_dialog.is_some()
    }
    pub fn close(&mut self, id: TabId) {
        self.edits.retain(|(tab, _), _| *tab != id);
        self.workspaces.remove(&id);
    }
    pub fn destination(&self, id: TabId) -> Option<(Arc<RemoteSession>, Vec<u8>, String, String)> {
        let workspace = self.workspaces.get(&id)?;
        Some((
            workspace.session.clone()?,
            workspace.state.path.as_bytes().to_vec(),
            workspace.label.clone(),
            workspace.fingerprint.clone(),
        ))
    }
    pub fn session(&self, id: TabId) -> Option<Arc<RemoteSession>> {
        self.workspaces.get(&id)?.session.clone()
    }
    pub fn clear_selection(&mut self, id: TabId) {
        if let Some(workspace) = self.workspaces.get_mut(&id) {
            workspace.state.select(None);
        }
    }
    pub fn select_indices(&mut self, id: TabId, indices: impl IntoIterator<Item = usize>) {
        if let Some(work) = self.workspaces.get_mut(&id) {
            work.state.select_indices(indices);
        }
    }
    pub fn select_index(&mut self, id: TabId, index: usize, mode: SelectionMode) {
        if let Some(work) = self.workspaces.get_mut(&id)
            && let Some(entry) = work.state.visible_entry(index)
        {
            let path = entry.path.clone();
            work.state.select_mode(&path, mode);
        }
    }
    pub fn state(&self, id: TabId) -> Option<&RemoteWorkspace> {
        Some(&self.workspaces.get(&id)?.state)
    }

    pub(super) fn copy_selection(&self, id: TabId) -> Option<RemoteCopy> {
        let (session, entries) = self.selection(id)?;
        let workspace = self.workspaces.get(&id)?;
        (!entries.is_empty()).then(|| RemoteCopy {
            session,
            entries,
            server: workspace.server(id),
        })
    }

    pub fn selection(&self, id: TabId) -> Option<(Arc<RemoteSession>, Vec<RemoteEntry>)> {
        let workspace = self.workspaces.get(&id)?;
        Some((
            workspace.session.clone()?,
            workspace.state.selected_entries().cloned().collect(),
        ))
    }

    pub(super) fn deletion(&self, id: TabId) -> Option<RemoteDeletion> {
        let workspace = self.workspaces.get(&id)?;
        if workspace.deleting || !matches!(workspace.state.listing, RemoteListing::Ready(_)) {
            return None;
        }
        let (session, entries) = self.selection(id)?;
        (!entries.is_empty()).then(|| RemoteDeletion {
            label: workspace.label.clone(),
            entries,
            parent: workspace.state.path.clone(),
            session,
        })
    }

    pub fn select_for_menu(&mut self, id: TabId, item: Option<&RemotePath>) -> Option<usize> {
        let workspace = self.workspaces.get_mut(&id)?;
        if workspace.session.is_none()
            || !matches!(workspace.state.listing, RemoteListing::Ready(_))
        {
            return None;
        }
        if item.is_none_or(|path| !workspace.state.is_selected(path))
            && !workspace.state.select(item)
        {
            return None;
        }
        Some(workspace.state.selection_count())
    }
}

impl ExplorerShell {
    fn start_remote_transfer(
        &mut self,
        endpoints: Endpoints,
        detail: String,
        transfer: Transfer,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<AtomicBool>, Progress)> {
        let id = endpoints.target;
        if self.remote.transfers.contains_key(&id) {
            self.file_message(
                id,
                "A transfer is already running in this workspace".into(),
                cx,
            );
            return None;
        }
        let cancel = transfer.cancel.clone();
        self.remote.transfers.insert(id, cancel.clone());
        let (progress, mut updates) = self.operations.start_transfer(endpoints, detail, transfer);
        // The original sender may have closed before a paste or retry.
        if self.workspace(endpoints.source).is_none() {
            self.operations.close_tab(endpoints.source);
        }
        let marker = cancel.clone();
        cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let (action, completed, bytes, total) = updates.borrow_and_update().status();
                let running = this.update(cx, |this, cx| {
                    if !this
                        .remote
                        .transfers
                        .get(&id)
                        .is_some_and(|current| Arc::ptr_eq(current, &marker))
                    {
                        return false;
                    }
                    if !marker.load(Ordering::Relaxed) {
                        this.operations.completed_items(Key::Remote(id), completed);
                        this.operations.transfer(id, action, bytes, total);
                        cx.notify();
                    }
                    true
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        Some((cancel, progress))
    }

    pub(super) fn cancel_remote_transfer(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.tabs.active_id() else {
            return false;
        };
        let Some(cancel) = self.remote.transfers.get(&id) else {
            return false;
        };
        cancel.store(true, Ordering::Relaxed);
        self.operations.cancelling(id);
        self.file_message(id, "Cancelling transfer…".into(), cx);
        true
    }

    pub(super) fn cancel_remote_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.remote.dialog_open() {
            return false;
        }
        self.remote.generation = self.remote.generation.wrapping_add(1);
        self.remote.dialog = None;
        self.remote.saved = Default::default();
        self.remote.folder_dialog = None;
        self.remote.pending.take();
        self.remote.challenge.take();
        self.remote.new_workspace_group = None;
        self.remote.reconnect = None;
        self.remote.connecting = false;
        if let Some(task) = self.remote.connection_task.take() {
            task.abort();
        }
        self.focus.focus(window);
        cx.notify();
        true
    }

    pub(super) fn confirm_remote_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.remote.folder_dialog.is_some() {
            self.create_remote_folder(window, cx);
            return true;
        }
        if let Some(challenge) = self.remote.challenge.take() {
            let answers = challenge
                .fields
                .into_iter()
                .map(|(_, field)| field.update(cx, |input, _| input.take_text()))
                .collect();
            let _ = challenge.reply.send(answers);
            cx.notify();
            return true;
        }
        if self.remote.dialog.is_some() {
            self.connect_remote(window, cx);
            return true;
        }
        self.remote.dialog_open()
    }

    pub(super) fn open_remote_folder_dialog(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.remote.workspaces.get(&id) else {
            return;
        };
        if !matches!(workspace.state.listing, RemoteListing::Ready(_)) {
            return;
        }
        let Some(session) = workspace.session.clone() else {
            return;
        };
        let input = cx.new(|cx| {
            crate::name_input::NameInput::new(String::new(), self.theme, cx)
                .with_id("remote-folder-name")
        });
        cx.observe(&input, |this, input, cx| {
            if let Some(dialog) = &mut this.remote.folder_dialog
                && dialog.input == input
                && dialog.error.is_some()
            {
                dialog.error = folder::child_path(&dialog.parent, input.read(cx).text()).err();
                cx.notify();
            }
        })
        .detach();
        input.read(cx).focus.focus(window);
        let parent = workspace.state.path.clone();
        self.remote.folder_dialog = Some(RemoteFolderDialog {
            tab: id,
            destination: format!(
                "{} · {}",
                workspace.label,
                String::from_utf8_lossy(parent.as_bytes())
            )
            .into(),
            parent,
            session,
            input,
            error: None,
        });
        cx.notify();
    }

    fn create_remote_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.remote.folder_dialog else {
            return;
        };
        let input = dialog.input.read(cx);
        if input.is_composing() {
            cx.propagate();
            return;
        }
        let name = input.text();
        let path = match folder::child_path(&dialog.parent, name) {
            Ok(path) => path,
            Err(message) => {
                dialog.error = Some(message);
                input.focus.focus(window);
                cx.notify();
                return;
            }
        };
        let created_name = name.as_bytes().to_vec();
        let tab = dialog.tab;
        let parent = dialog.parent.clone();
        let session = dialog.session.clone();
        self.remote.folder_dialog = None;
        self.focus.focus(window);
        let target = String::from_utf8_lossy(path.as_bytes()).into_owned();
        let original = session.clone();
        let message = format!("Creating folder {target}");
        let key = self.operations.remote_mutation(tab, message.clone());
        self.file_message(tab, message, cx);
        let handle = self.runtime.spawn(async move {
            tokio::time::timeout(
                Duration::from_secs(30),
                electro_goose::remote::sftp_transfer::create_remote_folder(
                    &session,
                    path.as_bytes().to_vec(),
                ),
            )
            .await
            .map_err(|_| "Folder creation timed out; check the destination".to_owned())?
            .map_err(|error| format!("Could not create folder: {error}"))
        });
        cx.spawn(async move |this, cx| {
            let result = handle
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            let _ = this.update(cx, |this, cx| {
                let message = if result.is_ok() {
                    "Folder created"
                } else {
                    "Couldn’t confirm folder creation. Check the destination and Logs before retrying."
                };
                this.operations.finish(key, format!("{message} · {target}"));
                cx.notify();
                let Some(workspace) = this.remote.workspaces.get(&tab)
                    .filter(|w| w.session.as_ref().is_some_and(|s| Arc::ptr_eq(s, &original))) else {
                    return;
                };
                let refresh = workspace.state.path == parent;
                match result {
                    Ok(()) if refresh => this.operations.expect_arrivals(tab, [created_name]),
                    Err(error) => this.files.log_mut(tab).push(format!("{target} · {error}")),
                    _ => {}
                }
                this.file_message(tab, message.into(), cx);
                if refresh {
                    this.load_remote(tab, None, cx);
                }
            });
        })
        .detach();
    }
    pub(super) fn delete_remote_entries(
        &mut self,
        tab: TabId,
        deletion: RemoteDeletion,
        cx: &mut Context<Self>,
    ) {
        let RemoteDeletion {
            entries,
            parent,
            session,
            ..
        } = deletion;
        let Some(workspace) = self.remote.workspaces.get_mut(&tab) else {
            return;
        };
        if workspace.deleting
            || !matches!(workspace.state.listing, RemoteListing::Ready(_))
            || workspace.state.path != parent
            || !workspace
                .session
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &session))
        {
            self.file_message(
                tab,
                "The remote workspace changed. Select the items again.".into(),
                cx,
            );
            return;
        }
        workspace.deleting = true;
        let total = entries.len();
        let message = format!("Deleting remote items · {total} selected");
        let key = self.operations.remote_mutation(tab, message.clone());
        self.file_message(tab, message, cx);
        let (progress, mut updates) = tokio::sync::watch::channel(0usize);
        let folders: Vec<_> = entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::Directory)
            .map(|entry| entry.path.clone())
            .collect();
        let worker = session.clone();
        let directory = parent.clone();
        let handle = self.runtime.spawn(async move {
            let mut deleted = 0;
            let mut failed = 0;
            let mut errors = Vec::new();
            let mut activity = std::collections::VecDeque::new();
            for entry in entries {
                if activity.len() == crate::activity::LIMIT { activity.pop_front(); }
                let path = String::from_utf8_lossy(entry.path.as_bytes());
                match worker.delete_entry(&directory, &entry).await {
                    Ok(()) => {
                        deleted += 1;
                        activity.push_back(format!("Deleted {path}"));
                    },
                    Err(TransportError::Timeout) => {
                        let unattempted = total - deleted - failed - 1;
                        errors.push(format!("Deletion timed out for {path}. Check the server for the result. {unattempted} items were skipped."));
                        break;
                    }
                    Err(error) => {
                        failed += 1;
                        activity.push_back(format!("Could not delete {path} · {error}"));
                        if failed <= 5 {
                            let detail = if entry.kind == EntryKind::Directory {
                                " · Some contents may already have been deleted"
                            } else {
                                ""
                            };
                            errors.push(format!("{path} · {error}{detail}"));
                        }
                    }
                }
                progress.send_replace(deleted + failed);
            }
            (deleted, failed, errors, activity)
        });
        cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let count = *updates.borrow_and_update();
                let _ = this.update(cx, |this, cx| {
                    this.operations.update(
                        key,
                        format!("Deleting remote items · {count}/{total}"),
                        Some(count as f32 / total as f32),
                    );
                    cx.notify();
                });
            }
            let (message, activity) = match handle.await {
                Ok((deleted, failed, errors, mut activity)) => {
                    let mut message = format!("Deleted {deleted} of {total} remote items");
                    if failed > 0 {
                        message.push_str(&format!(" · {failed} failed"));
                    }
                    if deleted != total {
                        message.push_str(". Some contents may have changed. Check the server and Logs before retrying.");
                    }
                    activity.extend(errors);
                    (message, activity)
                }
                Err(error) => (
                    "Remote deletion interrupted. Check the server and Logs before retrying.".into(),
                    std::collections::VecDeque::from([error.to_string()]),
                ),
            };
            let _ = this.update(cx, |this, cx| {
                this.operations.finish(
                    key,
                    format!("{message} · {}", String::from_utf8_lossy(parent.as_bytes())),
                );
                cx.notify();
                if let Some(workspace) = this.remote.workspaces.get_mut(&tab)
                    && workspace
                        .session
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &session))
                {
                    workspace.deleting = false;
                    let refresh = workspace.state.path == parent
                        || folders
                            .iter()
                            .any(|folder| workspace.state.path.starts_with(folder));
                    for entry in activity {
                        this.files.log_mut(tab).push(entry);
                    }
                    this.file_message(tab, message, cx);
                    if refresh {
                        this.load_remote(tab, None, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn report_transfer(
        &mut self,
        endpoints: Endpoints,
        report: &transfer::Report,
        action: &str,
        route: String,
        cx: &mut Context<Self>,
    ) {
        let destination = endpoints.target;
        let result = report.summary(action);
        self.operations
            .finish(Key::Remote(destination), result.clone());
        let details = format!("{route}\n{}", report.details.join("\n"));
        for id in [endpoints.source, destination] {
            if self.workspace(id).is_some() {
                self.files.log_mut(id).push(details.clone());
                // Copy to Workspace leaves focus on the sending tab. Keep the
                // outcome visible even if the destination is minimized.
                if id != destination && self.tabs.active_id() == Some(id) {
                    self.file_progress(id, result.clone(), cx);
                }
            }
        }
        if self.workspace(destination).is_some() {
            self.file_message(destination, result, cx);
        } else if self.workspace(endpoints.source).is_some() {
            self.file_progress(
                endpoints.source,
                format!("Transfer from closed workspace · {result}"),
                cx,
            );
        }
        cx.notify();
    }

    pub(crate) fn retry_transfer(
        &mut self,
        row: Row,
        endpoints: Endpoints,
        server: &Server,
        source: Source,
        folder: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let target = endpoints.target;
        if self.remote.transfers.contains_key(&target) {
            return Err("Wait for the current transfer in this workspace to finish.");
        }
        let session = self
            .remote
            .workspaces
            .get(&server.tab)
            .filter(|ws| ws.server(server.tab) == *server)
            .and_then(|ws| ws.session.clone())
            .ok_or("Reconnect the original SSH workspace before retrying.")?;
        match source {
            Source::Local(source) => {
                let destination = RemotePath::new(folder.as_os_str().as_bytes().to_vec())
                    .ok_or("The original remote folder is invalid.")?;
                self.begin_upload(endpoints, vec![source], Some(destination), Some(row), cx);
            }
            Source::Remote(entry) => {
                if self.workspace(target).is_none() || self.remote.contains(target) {
                    return Err("The original local workspace is closed.");
                }
                let copy = RemoteCopy {
                    session,
                    server: server.clone(),
                    entries: vec![entry],
                };
                self.download_remote_files(target, folder, copy, Some(row), cx);
            }
        }
        Ok(())
    }

    pub(super) fn upload_remote_files_into(
        &mut self,
        target: TabId,
        source: TabId,
        sources: Vec<electro_goose::explorer::UploadSource>,
        folder: Option<RemotePath>,
        cx: &mut Context<Self>,
    ) {
        self.begin_upload(Endpoints { source, target }, sources, folder, None, cx);
    }

    fn begin_upload(
        &mut self,
        endpoints: Endpoints,
        sources: Vec<electro_goose::explorer::UploadSource>,
        folder: Option<RemotePath>,
        retry: Option<Row>,
        cx: &mut Context<Self>,
    ) {
        let id = endpoints.target;
        let Some((session, destination, endpoint, fingerprint)) = self.remote.destination(id)
        else {
            return;
        };
        let destination = if let Some(folder) = folder {
            let Some(workspace) = self.remote.workspaces.get(&id) else {
                return;
            };
            let valid = workspace.state.path.starts_with(&folder)
                || workspace
                    .state
                    .visible_entries()
                    .any(|entry| entry.path == folder && entry.kind == EntryKind::Directory);
            if retry.is_none() && !valid {
                self.file_message(id, "The remote destination changed".into(), cx);
                return;
            }
            folder.as_bytes().to_vec()
        } else {
            destination
        };
        let mut transfer = Transfer::upload(&sources, &destination);
        transfer.server = self.remote.workspaces.get(&id).map(|ws| ws.server(id));
        transfer.retry_of = retry;
        let label = match sources.as_slice() {
            [source] => source.path.display().to_string(),
            _ => format!("{} items", sources.len()),
        };
        let detail = format!(
            "{label} → {endpoint} {}",
            String::from_utf8_lossy(&destination)
        );
        let Some((marker, progress)) =
            self.start_remote_transfer(endpoints, detail.clone(), transfer, cx)
        else {
            return;
        };
        self.accept_spring(id);
        if let Some(folder) = RemotePath::new(destination.clone()) {
            self.operations.incoming(
                Key::Remote(id),
                Folder::Remote(folder),
                sources
                    .iter()
                    .filter_map(|s| s.path.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .collect(),
            );
        }
        self.file_message(
            id,
            format!("Copying {} item(s) to {endpoint}", sources.len()),
            cx,
        );
        let handle = transfer::run(
            &self.runtime,
            "Uploaded",
            &detail,
            transfer::upload(
                session.clone(),
                destination.clone(),
                endpoint,
                fingerprint,
                sources,
                self.tabs.settings().sftp_upload_batch_size,
                progress,
            ),
        );
        cx.spawn(async move |this, cx| {
            let report = handle.await.unwrap_or_else(transfer::Report::interrupted);
            let _ = this.update(cx, |this, cx| {
                if !this
                    .remote
                    .transfers
                    .get(&id)
                    .is_some_and(|current| Arc::ptr_eq(current, &marker))
                {
                    return;
                }
                this.remote.transfers.remove(&id);
                this.report_transfer(endpoints, &report, "Uploaded", detail, cx);
                if this.remote.workspaces.get(&id).is_some_and(|workspace| {
                    workspace.state.path.as_bytes() == destination
                        && workspace
                            .session
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &session))
                }) {
                    this.operations.expect_arrivals(id, report.published);
                    this.load_remote(id, None, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn drop_local_on_remote(
        &mut self,
        id: TabId,
        drag: &crate::FileDrag,
        folder: Option<RemotePath>,
        cx: &mut Context<Self>,
    ) {
        if self.remote.dialog_open() || self.files.dialog_open() || self.palette.is_some() {
            return;
        }
        self.tabs.activate(id);
        self.files.dismiss_menu();
        self.upload_remote_files_into(
            id,
            drag.tab,
            drag.upload_sources.iter().cloned().collect(),
            folder,
            cx,
        );
    }

    pub(super) fn drop_remote_on_local(
        &mut self,
        id: TabId,
        folder: &Path,
        drag: &RemoteFileDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote.dialog_open() || self.remote.contains(id) || self.files.dialog_open() {
            return;
        }
        let Some(tab) = self.tabs.get(id) else {
            return;
        };
        if !matches!(
            tab.explorer.listing,
            electro_goose::explorer::Listing::Ready { .. }
        ) || !(tab.explorer.path.starts_with(folder)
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
        let Some(server) = self.remote.workspaces.iter().find_map(|(&tab, ws)| {
            ws.session
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &drag.session))
                .then(|| ws.server(tab))
        }) else {
            self.file_message(
                id,
                "The original SSH connection is no longer available.".into(),
                cx,
            );
            return;
        };
        let copy = RemoteCopy {
            session: drag.session.clone(),
            server,
            entries: drag.entries.to_vec(),
        };
        self.download_remote_files(id, folder.to_owned(), copy, None, cx);
    }

    pub(super) fn download_remote_files(
        &mut self,
        destination_tab: TabId,
        destination: PathBuf,
        copy: RemoteCopy,
        retry: Option<Row>,
        cx: &mut Context<Self>,
    ) {
        let RemoteCopy {
            entries,
            session,
            server,
        } = copy;
        let endpoints = Endpoints {
            source: server.tab,
            target: destination_tab,
        };
        let mut transfer = Transfer::download(&entries, &destination);
        transfer.server = Some(server);
        transfer.retry_of = retry;
        let label = match entries.as_slice() {
            [entry] => String::from_utf8_lossy(entry.path.as_bytes()).into_owned(),
            _ => format!("{} items", entries.len()),
        };
        let detail = format!("{label} → {}", destination.display());
        let Some((marker, progress)) =
            self.start_remote_transfer(endpoints, detail.clone(), transfer, cx)
        else {
            return;
        };
        self.accept_spring(destination_tab);
        self.file_message(
            destination_tab,
            format!("Downloading {} item(s)", entries.len()),
            cx,
        );
        self.operations.incoming(
            Key::Remote(destination_tab),
            Folder::Local(destination.clone()),
            entries
                .iter()
                .map(|e| String::from_utf8_lossy(&e.name).into_owned())
                .collect(),
        );
        let handle = transfer::run(
            &self.runtime,
            "Downloaded",
            &detail,
            transfer::download(session, destination.clone(), entries, progress),
        );
        cx.spawn(async move |this, cx| {
            let report = handle.await.unwrap_or_else(transfer::Report::interrupted);
            let _ = this.update(cx, |this, cx| {
                if !this
                    .remote
                    .transfers
                    .get(&destination_tab)
                    .is_some_and(|current| Arc::ptr_eq(current, &marker))
                {
                    return;
                }
                this.remote.transfers.remove(&destination_tab);
                this.report_transfer(endpoints, &report, "Downloaded", detail, cx);
                let matches: Vec<_> = this
                    .workspaces()
                    .filter(|tab| {
                        !this.remote.contains(tab.id()) && tab.explorer.path == destination
                    })
                    .map(Tab::id)
                    .collect();
                for id in matches {
                    this.operations
                        .expect_arrivals(id, report.published.iter().cloned());
                    this.load_directory(id, None, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn show_profile(
        &mut self,
        profile: ConnectionProfile,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_connection(None, w, cx);
        self.remote.profiles.push(profile);
        self.use_saved_connection(0, false, w, cx);
    }
    pub(super) fn browse_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_connection(None, window, cx);
        self.switch_connection_tab(true, window, cx);
    }
    pub(super) fn open_connection(
        &mut self,
        group: Option<GroupId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote.dialog_open() {
            return;
        }
        let dialog = cx.new(|cx| ConnectionDialog::new(self.theme, cx));
        dialog.read(cx).host.read(cx).focus.focus(window);
        self.remote.generation = self.remote.generation.wrapping_add(1);
        let generation = self.remote.generation;
        self.remote.dialog = Some(dialog);
        self.remote.saved = Default::default();
        self.remote.profiles.clear();
        self.remote.new_workspace_group = group;
        self.remote.reconnect = None;
        self.remote.selected_profile = None;
        let task = self.runtime.spawn_blocking(|| {
            let directory = electro_goose::settings::user_data_directory()?;
            ProfileStore::new(directory).list()
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.remote.generation != generation || this.remote.dialog.is_none() {
                    return;
                }
                match result {
                    Ok(Ok(profiles)) => {
                        if let Some(id) = this.remote.reconnect
                            && let Some(workspace) = this.remote.workspaces.get(&id)
                        {
                            this.remote.selected_profile = profiles
                                .iter()
                                .find(|profile| {
                                    profile.host == workspace.host
                                        && profile.port == workspace.port
                                        && profile.username == workspace.username
                                        && match (&profile.authentication, workspace.authentication)
                                        {
                                            (
                                                Authentication::Password,
                                                ConnectionAuthentication::Password,
                                            )
                                            | (
                                                Authentication::KeyboardInteractive,
                                                ConnectionAuthentication::Interactive,
                                            )
                                            | (
                                                Authentication::Agent { .. },
                                                ConnectionAuthentication::Agent,
                                            ) => true,
                                            (
                                                Authentication::KeyFile { path },
                                                ConnectionAuthentication::KeyFile,
                                            ) => path == Path::new(&workspace.key_path),
                                            _ => false,
                                        }
                                })
                                .cloned();
                        }
                        this.remote.profiles = profiles;
                    }
                    Ok(Err(error)) => {
                        this.remote.saved.error =
                            Some(format!("Could not load saved connections: {error}"))
                    }
                    Err(error) => {
                        this.remote.saved.error =
                            Some(format!("Could not load saved connections: {error}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn disconnect_remote(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(workspace) = self.remote.workspaces.get_mut(&id) else {
            return;
        };
        let Some(session) = workspace.session.take() else {
            return;
        };
        workspace.browse = None;
        workspace.drag = None;
        workspace.state.disconnect();
        let mut message = String::from("Disconnected");
        self.remote.edits.retain(|(tab, _), watch| {
            if *tab == id
                && let Some(path) = &watch.local
            {
                message.push_str(&format!(" · Sync stopped. Local copy {}", path.display()));
            }
            *tab != id
        });
        self.ux.available.remove(&id);
        self.terminals.remove(&id);
        self.files.close_info(id);
        self.operations.forget_arrivals(id);
        self.ux.reveal.remove(&id);
        if let Some(cancel) = self.remote.transfers.get(&id) {
            cancel.store(true, Ordering::Relaxed);
        }
        self.runtime.spawn(async move {
            let _ = session.disconnect().await;
        });
        self.file_message(id, message, cx);
    }

    pub(super) fn reconnect_remote(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.remote.workspaces.get(&id) else {
            return;
        };
        if workspace.session.is_some() || self.remote.dialog_open() {
            return;
        }
        let host = workspace.host.clone();
        let port = workspace.port;
        let username = workspace.username.clone();
        let authentication = workspace.authentication;
        let key_path = workspace.key_path.clone();
        self.open_connection(None, window, cx);
        self.remote.reconnect = Some(id);
        if let Some(dialog) = &self.remote.dialog {
            dialog.update(cx, |dialog, cx| {
                dialog.host.update(cx, |input, cx| input.set_text(host, cx));
                dialog
                    .port
                    .update(cx, |input, cx| input.set_text(port.to_string(), cx));
                dialog
                    .username
                    .update(cx, |input, cx| input.set_text(username, cx));
                dialog.authentication = authentication;
                dialog
                    .key_file
                    .update(cx, |input, cx| input.set_text(key_path, cx));
                cx.notify();
            });
        }
    }

    fn connect_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.saved.visible {
            return;
        }
        let Some(dialog) = self.remote.dialog.clone() else {
            return;
        };
        let (host, port, username, save_connection, remember_password, authentication, key_path) =
            dialog.update(cx, |dialog, cx| {
                (
                    dialog.host.read(cx).text().trim().to_string(),
                    dialog
                        .port
                        .read(cx)
                        .text()
                        .trim()
                        .parse::<u16>()
                        .unwrap_or(0),
                    dialog.username.read(cx).text().trim().to_string(),
                    dialog.save_connection,
                    dialog.remember_password,
                    dialog.authentication,
                    dialog.key_file.read(cx).text().to_owned(),
                )
            });
        let invalid = if host.is_empty() {
            Some((&dialog.read(cx).host, "Enter a host name or IP address."))
        } else if port == 0 {
            Some((&dialog.read(cx).port, "Enter a port from 1 to 65535."))
        } else if username.is_empty() {
            Some((&dialog.read(cx).username, "Enter a username."))
        } else if authentication == ConnectionAuthentication::KeyFile && key_path.is_empty() {
            Some((
                &dialog.read(cx).key_file,
                "Enter a private key path or choose Browse.",
            ))
        } else {
            None
        };
        if let Some((field, message)) = invalid {
            field.read(cx).focus.focus(window);
            dialog.update(cx, |d, cx| {
                d.error = Some(message.into());
                cx.notify();
            });
            return;
        }
        let password = dialog.update(cx, |dialog, cx| dialog.take_password(cx));
        let password_entered = !password.is_empty();
        let auth = match authentication {
            ConnectionAuthentication::Password => Authentication::Password,
            ConnectionAuthentication::Agent => Authentication::Agent { identity: None },
            ConnectionAuthentication::KeyFile => Authentication::KeyFile {
                path: PathBuf::from(&key_path),
            },
            ConnectionAuthentication::Interactive => Authentication::KeyboardInteractive,
        };
        let profile = self.remote.selected_profile.clone().filter(|profile| {
            profile.host == host
                && profile.port == port
                && profile.username == username
                && profile.authentication == auth
        });
        let edited = if self.editing_connection() && profile.is_none() {
            self.remote.selected_profile.clone()
        } else {
            None
        };
        self.remote.dialog = None;
        self.remote.connecting = true;
        self.remote.connection_status = "Connecting to server and checking its identity…";
        self.remote.generation = self.remote.generation.wrapping_add(1);
        let generation = self.remote.generation;
        self.remote.endpoint = format!("{username}@{host}:{port}");
        self.remote.host = host.clone();
        self.remote.port = port;
        self.remote.trust_error = None;
        let trust_host = host.clone();
        let failed_host = host.clone();
        let failed_username = username.clone();
        let failed_key_path = key_path.clone();
        let connected_host = host.clone();
        let connected_username = username.clone();
        let connected_key_path = key_path.clone();
        let reconnect = self.remote.reconnect;
        let runtime = self.runtime.clone();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        let (challenge_sender, mut challenge_receiver) =
            tokio::sync::mpsc::channel::<ChallengeRequest>(1);
        let window_handle = window.window_handle();
        let (progress_sender, mut progress_receiver) = tokio::sync::mpsc::unbounded_channel();
        let verified_key = Arc::new(std::sync::Mutex::new(None::<(String, String, String)>));
        let verified_for_task = verified_key.clone();
        let unavailable_trust = Arc::new(AtomicBool::new(false));
        let unavailable_for_task = unavailable_trust.clone();
        let handle = self.runtime.spawn(async move {
            let mut connection =
                VerifiedConnection::connect_prompt(&host, port, sender, Duration::from_secs(60))
                    .await
                    .map_err(|e| e.to_string())?;
            let (algorithm, host_key, fingerprint) = verified_for_task.lock().map_err(|_| "Could not inspect server identity".to_string())?.clone().ok_or("Server identity unavailable")?;
            #[cfg(not(target_os = "macos"))]
            drop(fingerprint); // Only Keychain needs the fingerprint after verification.
            let host_check = host.clone();
            let algorithm_check = algorithm.clone();
            let host_key_check = host_key.clone();
            let trust_result = tokio::task::spawn_blocking(move || {
                let directory = electro_goose::settings::user_data_directory()?;
                check_host_key(&directory.join("known_hosts"), &host_check, port, &algorithm_check, &host_key_check)
            }).await.map_err(|e| e.to_string())?;
            let trust = match trust_result {
                Ok(trust) => trust,
                Err(_) if unavailable_for_task.load(Ordering::Relaxed) => HostTrust::Unknown,
                Err(error) => return Err(error.to_string()),
            };
            if trust == HostTrust::Changed { return Err("The server host key has changed".to_string()); }
            let trusted = trust == HostTrust::Trusted;
            let _ = progress_sender.send("Preparing authentication…");
            let mut secret = zeroize::Zeroizing::new(password);
            #[cfg(target_os = "macos")]
            if authentication == ConnectionAuthentication::Password && secret.is_empty() && trusted && let Some(profile) = profile.clone() {
                let verified_fingerprint = fingerprint.clone();
                let saved = tokio::task::spawn_blocking(move || {
                    let directory = electro_goose::settings::user_data_directory()?;
                    ProfileStore::new(directory).load_credential(&profile, &verified_fingerprint, &electro_goose::remote::security::MacKeychain)
                }).await;
                match saved {
                    Ok(Ok(Some(bytes))) => *secret = String::from_utf8(bytes).map_err(|_| "Saved password is invalid UTF-8".to_string())?,
                    Ok(Ok(None)) => {},
                    Ok(Err(error)) => *secret = request_password(&challenge_sender, format!("Could not read saved password: {error}. Enter it manually.")).await?,
                    Err(error) => *secret = request_password(&challenge_sender, format!("Could not read saved password: {error}. Enter it manually.")).await?,
                }
            }
            if authentication == ConnectionAuthentication::Password && secret.is_empty() {
                *secret = request_password(&challenge_sender, "Enter the password for this connection.".into()).await?;
            }
            let _ = progress_sender.send("Authenticating with server…");
            let result = match authentication {
                ConnectionAuthentication::Password => {
                    if secret.is_empty() { return Err("Enter a password to connect".to_string()); }
                    Some(connection.authenticate_password(&username, secret.to_string()).await.map_err(|e| e.to_string())?)
                }
                ConnectionAuthentication::KeyFile => {
                    let key_path = PathBuf::from(key_path);
                    let passphrase = zeroize::Zeroizing::new(secret.to_string());
                    let key = tokio::task::spawn_blocking(move || {
                        russh::keys::load_secret_key(key_path, (!passphrase.is_empty()).then_some(passphrase.as_str()))
                    }).await.map_err(|e| e.to_string())?.map_err(|e| format!("Could not open private key: {e}"))?;
                    Some(connection.authenticate_key(&username, Arc::new(key)).await.map_err(|e| e.to_string())?)
                }
                ConnectionAuthentication::Agent => {
                    let mut agent = russh::keys::agent::client::AgentClient::connect_env().await.map_err(|e| format!("Could not connect to SSH agent: {e}"))?;
                    let identities = agent.request_identities().await.map_err(|e| format!("Could not list agent identities: {e}"))?;
                    let mut accepted = None;
                    for identity in identities.into_iter().take(3) {
                        if let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = identity {
                            let result = connection.authenticate_agent(&username, key, &mut agent).await.map_err(|e| e.to_string())?;
                            if result.success() || matches!(result, russh::client::AuthResult::Failure { partial_success: true, .. }) { accepted = Some(result); break; }
                        }
                    }
                    accepted
                }
                ConnectionAuthentication::Interactive => None,
            };
            let authenticated = if authentication == ConnectionAuthentication::Interactive
                || matches!(result, Some(russh::client::AuthResult::Failure { partial_success: true, .. })) {
                answer_interactive(&mut connection, &username, &challenge_sender).await?
            } else { result.is_some_and(|result| result.success()) };
            if !authenticated {
                return Err("Authentication failed".to_string());
            }
            let _ = progress_sender.send("Preparing remote session…");
            let mut warning = None;
            if save_connection {
                let profile = profile.clone();
                let host = host.clone();
                let username = username.clone();
                let outcome = tokio::task::spawn_blocking(move || {
                    use std::io::Read;
                    let directory = electro_goose::settings::user_data_directory()?;
                    let store = ProfileStore::new(directory);
                    let mut cleanup_warning = None;
                    let profile = if let Some(profile) = profile { profile }
                    else if let Some(original) = edited {
                        let updated = store.edit_endpoint(&original, host, port, username, auth)?;
                        if let Some(reference) = original.credential_reference {
                            #[cfg(target_os = "macos")]
                            {
                                use electro_goose::remote::security::{CredentialStore, MacKeychain};
                                if MacKeychain.delete(&reference).is_err() || store.acknowledge_pending_credential(&reference).is_err() {
                                    cleanup_warning = Some("Connection updated, but the previous password needs Keychain cleanup.".into());
                                }
                            }
                            #[cfg(not(target_os = "macos"))]
                            { cleanup_warning = Some(format!("Connection updated, but credential {reference} needs cleanup.")); }
                        }
                        updated
                    } else {
                        let mut random = [0u8; 32];
                        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
                        let id = random.iter().map(|byte| format!("{byte:02x}")).collect();
                        let profile = ConnectionProfile { id, revision: 1, label: host.clone(), host, port, username, authentication: auth, initial_directory: None, credential_reference: None, credential_host_key: None };
                        store.put(profile.clone())?;
                        profile
                    };
                    if remember_password && authentication == ConnectionAuthentication::Password && (profile.credential_reference.is_none() || password_entered) {
                        if !trusted { return Err(std::io::Error::other("Save the server identity before remembering its password")); }
                        #[cfg(target_os = "macos")]
                        {
                            if profile.credential_reference.is_some() {
                                if let Some(reference) = store.replace_credential(&profile, fingerprint, secret.as_bytes(), &electro_goose::remote::security::MacKeychain)? {
                                    return Ok(Some(format!("Password saved. Cleanup of previous Keychain item {reference} needs attention.")));
                                }
                            } else {
                                store.save_credential(&profile, fingerprint, secret.as_bytes(), &electro_goose::remote::security::MacKeychain)?;
                            }
                        }
                        #[cfg(not(target_os = "macos"))]
                        return Err(std::io::Error::other("Password storage is unavailable on this platform"));
                    }
                    Ok::<Option<String>, std::io::Error>(cleanup_warning)
                }).await.map_err(|e| e.to_string()).and_then(|result| result.map_err(|e| e.to_string()));
                match outcome {
                    Ok(Some(message)) => warning = Some(message),
                    Ok(None) => {},
                    Err(error) => warning = Some(format!("Connection succeeded, but settings were not saved: {error}")),
                }
            }
            let _ = progress_sender.send("Opening SFTP and remote folder…");
            let session = connection.open_sftp().await.map_err(|e| e.to_string())?;
            let path =
                tokio::time::timeout(Duration::from_secs(30), session.sftp().canonicalize("."))
                    .await
                    .map_err(|_| "Opening the remote folder timed out".to_string())?
                    .map_err(|e| e.to_string())?
                    .into_bytes();
            let path = RemotePath::new(path)
                .ok_or_else(|| "Server returned an invalid starting folder".to_string())?;
            Ok::<_, String>((Arc::new(session), path, warning))
        });
        self.remote.connection_task = Some(handle.abort_handle());
        cx.spawn(async move |this, cx| {
            while let Some(status) = progress_receiver.recv().await {
                let _ = this.update(cx, |this, cx| {
                    if this.remote.generation == generation && this.remote.connecting {
                        this.remote.connection_status = status;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Some(request) = challenge_receiver.recv().await {
                let focus = this.update(cx, |this, cx| {
                    if this.remote.generation != generation {
                        return None;
                    }
                    let fields = request
                        .prompts
                        .into_iter()
                        .map(|prompt| {
                            let field = cx.new(|cx| {
                                if prompt.echo {
                                    crate::name_input::NameInput::new(String::new(), this.theme, cx)
                                } else {
                                    crate::name_input::NameInput::new_secure(this.theme, cx)
                                }
                            });
                            (prompt.prompt, field)
                        })
                        .collect();
                    this.remote.challenge = Some(ChallengeDialog {
                        name: request.name,
                        instructions: request.instructions,
                        fields,
                        reply: request.reply,
                    });
                    cx.notify();
                    this.remote
                        .challenge
                        .as_ref()
                        .and_then(|dialog| dialog.fields.first())
                        .map(|(_, field)| field.read(cx).focus.clone())
                });
                if let Ok(Some(focus)) = focus {
                    let _ = window_handle.update(cx, |_, window, _| focus.focus(window));
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            if let Some(request) = receiver.recv().await {
                let fingerprint = request
                    .key
                    .fingerprint(russh::keys::ssh_key::HashAlg::Sha256)
                    .to_string();
                if let Ok(key) = request.key.to_openssh() {
                    let mut fields = key.split_whitespace();
                    if let (Some(algorithm), Some(value)) = (fields.next(), fields.next())
                        && let Ok(mut verified) = verified_key.lock()
                    {
                        *verified =
                            Some((algorithm.to_owned(), value.to_owned(), fingerprint.clone()));
                    }
                }
                let valid = this
                    .update(cx, |this, cx| {
                        if this.remote.generation != generation {
                            return false;
                        }
                        this.remote.fingerprint = fingerprint;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !valid {
                    return;
                }
                let key = request.key.to_openssh();
                let checked = runtime
                    .spawn_blocking(move || {
                        let key = key.map_err(|e| (false, e.to_string()))?;
                        let mut fields = key.split_whitespace();
                        let algorithm = fields.next().ok_or((false, "Invalid server key".to_owned()))?;
                        let value = fields.next().ok_or((false, "Invalid server key".to_owned()))?;
                        let directory = electro_goose::settings::user_data_directory()
                            .map_err(|e| (true, e.to_string()))?;
                        check_host_key(
                            &directory.join("known_hosts"),
                            &trust_host,
                            port,
                            algorithm,
                            value,
                        )
                        .map_err(|e| (matches!(e.kind(), std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound), e.to_string()))
                    })
                    .await;
                match checked {
                    Ok(Ok(HostTrust::Trusted)) => {
                        let _ = request.reply.send(true);
                    }
                    Ok(Ok(HostTrust::Unknown)) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.remote.generation == generation {
                                this.remote.pending = Some(request);
                                cx.notify();
                            }
                        });
                    }
                    Ok(Ok(HostTrust::Changed)) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.remote.generation == generation {
                                this.remote.trust_error = Some(
                                    "The server host key has changed. Verify it before connecting."
                                        .into(),
                                );
                                cx.notify();
                            }
                        });
                        let _ = request.reply.send(false);
                    }
                    Ok(Err((true, error))) => {
                        unavailable_trust.store(true, Ordering::Relaxed);
                        let _ = this.update(cx, |this, cx| {
                            if this.remote.generation == generation {
                                this.remote.trust_error = Some(format!("Could not read saved server identities: {error}. Verify this fingerprint to connect once."));
                                this.remote.pending = Some(request);
                                cx.notify();
                            }
                        });
                    }
                    Ok(Err((false, error))) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.remote.generation == generation {
                                this.remote.trust_error =
                                    Some(format!("Could not check server identity: {error}"));
                                cx.notify();
                            }
                        });
                        let _ = request.reply.send(false);
                    }
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.remote.generation == generation {
                                this.remote.trust_error =
                                    Some(format!("Could not check server identity: {error}"));
                                cx.notify();
                            }
                        });
                        let _ = request.reply.send(false);
                    }
                }
            }
            let result = handle.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                if this.remote.generation != generation {
                    return;
                }
                this.remote.connection_task = None;
                this.remote.pending = None;
                this.remote.challenge = None;
                this.remote.connecting = false;
                match result {
                    Ok((session, path, warning)) => {
                        let can_resume = reconnect.and_then(|id| this.remote.workspaces.get(&id).map(|workspace| (id, workspace))).filter(|(_, workspace)| workspace.session.is_none() && workspace.host == connected_host && workspace.port == port && workspace.username == connected_username && workspace.authentication == authentication && workspace.key_path == connected_key_path).map(|(id, _)| id);
                        let group = this.remote.new_workspace_group.take();
                        let id = can_resume
                            .or_else(|| group.and_then(|group| this.tabs.open_in(group)))
                            .unwrap_or_else(|| this.tabs.open());
                        let label = this.remote.endpoint.clone();
                        let fingerprint = this.remote.fingerprint.clone();
                        if let Some(workspace) = this.remote.workspaces.get_mut(&id) {
                            workspace.session = Some(session);
                            workspace.fingerprint = fingerprint;
                            workspace.state.reconnect(id.value());
                        } else {
                            let mut state = RemoteWorkspace::new(path, id.value());
                            state.show_hidden = this.tabs.get(id).is_some_and(|tab| tab.explorer.show_hidden);
                            this.remote.workspaces.insert(id, Workspace { browse: None, drag: None, label, fingerprint, state, session: Some(session), deleting: false, host: connected_host, port, username: connected_username, authentication, key_path: connected_key_path });
                        }
                        this.remote.saved = Default::default();
                        this.remote.reconnect = None;
                        this.remote_connected(id, warning, cx);
                    }
                    Err(error) => {
                        let dialog = cx.new(|cx| ConnectionDialog::new(this.theme, cx));
                        let message = this.remote.trust_error.take().unwrap_or(error);
                        dialog.update(cx, |dialog, cx| {
                            dialog
                                .host
                                .update(cx, |input, cx| input.set_text(failed_host, cx));
                            dialog
                                .port
                                .update(cx, |input, cx| input.set_text(port.to_string(), cx));
                            dialog
                                .username
                                .update(cx, |input, cx| input.set_text(failed_username, cx));
                            dialog.save_connection = save_connection;
                            dialog.remember_password = remember_password;
                            dialog.authentication = authentication;
                            dialog
                                .key_file
                                .update(cx, |input, cx| input.set_text(failed_key_path, cx));
                            dialog.error = Some(message);
                            cx.notify();
                        });
                        this.remote.dialog = Some(dialog);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remote_connected(&mut self, id: TabId, warning: Option<String>, cx: &mut Context<Self>) {
        self.files.clear_status(id);
        self.files
            .log_mut(id)
            .push(format!("Connected to {}", self.remote.endpoint));
        self.load_remote(id, None, cx);
        if let Some(warning) = warning {
            self.file_message(id, warning, cx);
        }
    }

    fn trust_and_save(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.remote.pending.take() else {
            return;
        };
        let host = self.remote.host.clone();
        let port = self.remote.port;
        let generation = self.remote.generation;
        let public_key = request.key.to_openssh();
        let task = self.runtime.spawn_blocking(move || {
            let key = public_key.map_err(|e| e.to_string())?;
            let mut fields = key.split_whitespace();
            let algorithm = fields.next().ok_or("Invalid server key")?;
            let key = fields.next().ok_or("Invalid server key")?;
            let directory =
                electro_goose::settings::user_data_directory().map_err(|e| e.to_string())?;
            save_host_key(&directory, &host, port, algorithm, key).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| match task.await {
            Ok(Ok(())) => {
                let _ = request.reply.send(true);
            }
            result => {
                let message = match result {
                    Ok(Err(error)) => error,
                    Err(error) => error.to_string(),
                    Ok(Ok(())) => unreachable!(),
                };
                let _ = this.update(cx, |this, cx| {
                    if this.remote.generation == generation && this.remote.connecting {
                        this.remote.trust_error = Some(message);
                        this.remote.pending = Some(request);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn remove_saved_connection(&mut self, id: String, cx: &mut Context<Self>) {
        let generation = self.remote.generation;
        self.remote.saved.error = None;
        let task = self.runtime.spawn_blocking(move || {
            let directory = electro_goose::settings::user_data_directory()?;
            let store = ProfileStore::new(directory);
            #[cfg(target_os = "macos")]
            store.forget_credential(&id, &electro_goose::remote::security::MacKeychain)?;
            store.remove(&id).map(|_| id)
        });
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .map_err(|error| error.to_string())
                .and_then(|r| r.map_err(|error| error.to_string()));
            let _ = this.update(cx, |this, cx| {
                if this.remote.generation != generation {
                    return;
                }
                match result {
                    Ok(id) => this.remote.profiles.retain(|profile| profile.id != id),
                    Err(error) => {
                        this.remote.saved.error =
                            Some(format!("Could not remove connection: {error}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn select_all_remote(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(ws) = self.remote.workspaces.get_mut(&id) else {
            return;
        };
        if ws.state.partial() {
            self.start_remote(id, None, true, cx);
        } else {
            ws.state.select_all();
        }
    }

    pub(super) fn load_remote(
        &mut self,
        id: TabId,
        path: Option<RemotePath>,
        cx: &mut Context<Self>,
    ) {
        self.start_remote(id, path, false, cx);
    }

    fn start_remote(
        &mut self,
        id: TabId,
        path: Option<RemotePath>,
        select_all: bool,
        cx: &mut Context<Self>,
    ) {
        // A remote refresh can finish while Media Mode owns the visible tabs.
        let mut sort = self.workspace(id).and_then(Tab::folder_sort);
        let Some(ws) = self.remote.workspaces.get_mut(&id) else {
            return;
        };
        let Some(session) = ws.session.clone() else {
            return;
        };
        self.ux.available.remove(&id);
        let limit = if select_all {
            usize::MAX
        } else if path.is_some() {
            0
        } else {
            ws.state.loaded_count()
        };
        let request = match path {
            Some(path) => {
                let previous = ws.state.path.clone();
                self.ux.searches.remove(&id);
                self.operations.forget_arrivals(id);
                self.ux.reveal.remove(&id);
                if let Some(scroll) = self.file_scrolls.get(&id) {
                    scroll.set_offset(Point::default());
                }
                if ws.state.path != path {
                    self.ux.begin_slide(id, ws.state.path.starts_with(&path));
                }
                let request = ws.state.navigate(path);
                if let Some(tab) = self.tabs.get_mut(id) {
                    tab.enter_remote_folder(&previous, &mut ws.state);
                    sort = tab.folder_sort();
                }
                request
            }
            None => ws.state.reload(),
        };
        ws.drag = None;
        ws.browse = Some(Browse {
            worker: Browser::with_sort(&self.runtime, session, ws.state.path.clone(), sort),
            request,
            pending: false,
        });
        self.files.log_mut(id).push(format!(
            "Browsing {}",
            String::from_utf8_lossy(ws.state.path.as_bytes())
        ));
        self.request_remote_page(id, limit, select_all, cx);
        cx.notify();
    }

    pub(super) fn load_more_remote(&mut self, id: TabId, cx: &mut Context<Self>) {
        self.request_remote_page(id, electro_goose::file_operations::PAGE_SIZE, false, cx);
    }

    fn request_remote_page(
        &mut self,
        id: TabId,
        limit: usize,
        select_all: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(browse) = self
            .remote
            .workspaces
            .get_mut(&id)
            .and_then(|ws| ws.browse.as_mut())
        else {
            return;
        };
        if browse.pending {
            return;
        }
        browse.pending = true;
        let request = browse.request;
        let reply = browse.worker.request(limit);
        cx.spawn(async move |this, cx| {
            let result = reply
                .await
                .map_err(|_| "Remote listing stopped".to_owned())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update(cx, |this, cx| {
                if let Some(ws) = this.remote.workspaces.get_mut(&id) {
                    let first_page = matches!(ws.state.listing, RemoteListing::Loading);
                    if !ws.state.finish_page(request, result) {
                        return;
                    }
                    if let RemoteListing::Error(error) = &ws.state.listing {
                        this.ux.available.remove(&id);
                        this.files.log_mut(id).push(error.clone());
                    }
                    if ws.state.partial() {
                        if let Some(browse) = ws.browse.as_mut() {
                            browse.pending = false;
                        }
                    } else {
                        ws.browse = None;
                        if select_all {
                            ws.state.select_all();
                        }
                    }
                    if first_page && matches!(ws.state.listing, RemoteListing::Ready(_)) {
                        this.refresh_remote_space(id, request, cx);
                    }
                    this.reveal_arrivals(id, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // Only the first page triggers a query. Browsing can continue while it runs.
    fn refresh_remote_space(&self, id: TabId, request: ListingRequest, cx: &mut Context<Self>) {
        let Some(ws) = self.remote.workspaces.get(&id) else {
            return;
        };
        let Some(session) = ws.session.clone() else {
            return;
        };
        let path = ws.state.path.clone();
        let task = self.runtime.spawn(async move {
            let result = session.available_bytes(&path).await;
            (session, result)
        });
        cx.spawn(async move |this, cx| {
            let Ok((session, result)) = task.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(ws) = this.remote.workspaces.get(&id) else {
                    return;
                };
                if !ws
                    .session
                    .as_ref()
                    .is_some_and(|s| Arc::ptr_eq(s, &session))
                    || !ws.state.is_current(request)
                    || !matches!(ws.state.listing, RemoteListing::Ready(_))
                {
                    return;
                }
                match result {
                    Ok(Some(bytes)) => {
                        this.ux.available.insert(id, bytes);
                    }
                    Ok(None) => return,
                    Err(error) => this
                        .files
                        .log_mut(id)
                        .push(format!("Could not read free space: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn navigate_remote_history(
        &mut self,
        id: TabId,
        back: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.remote.workspaces.get_mut(&id) else {
            return;
        };
        if workspace.session.is_none() {
            return;
        }
        let previous = workspace.state.path.clone();
        let changed = if back {
            workspace.state.back()
        } else {
            workspace.state.forward()
        };
        if changed.is_some() {
            if let Some(tab) = self.tabs.get_mut(id) {
                tab.enter_remote_folder(&previous, &mut workspace.state);
            }
            self.ux.searches.remove(&id);
            self.ux.begin_slide(id, back);
            self.operations.forget_arrivals(id);
            self.ux.reveal.remove(&id);
            if let Some(scroll) = self.file_scrolls.get(&id) {
                scroll.set_offset(Point::default());
            }
            self.load_remote(id, None, cx);
        }
    }

    pub(super) fn render_remote(
        &self,
        tab: &Tab,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id();
        let Some(workspace) = self.remote.workspaces.get(&id) else {
            return div().into_any_element();
        };
        let state = &workspace.state;
        let connected = workspace.session.is_some();
        let ready = connected && matches!(state.listing, RemoteListing::Ready(_));
        let components = state.path.breadcrumbs().map(|(name, destination)| {
            (
                String::from_utf8_lossy(name).into_owned(),
                String::from_utf8_lossy(destination.as_bytes()).into_owned(),
                destination,
            )
        });
        let breadcrumbs = breadcrumb_bar(id, theme, components, |el, destination, current| {
            el.when(connected, |el| {
                let path = destination.clone();
                let text = String::from_utf8_lossy(path.as_bytes()).into_owned();
                let sibling = path.clone();
                el.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if event.modifiers.alt {
                            this.remote_siblings(id, &sibling, window, cx);
                        } else {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                            this.file_message(id, "Path copied".into(), cx);
                        }
                        cx.stop_propagation();
                    }),
                )
                .when(!current, |el| {
                    el.on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.focus_workspace(id, window, cx);
                        this.load_remote(id, Some(path.clone()), cx);
                    }))
                })
                .when(ready, |el| {
                    remote_drop_target(el, id, Some(destination), theme, cx)
                })
            })
        });
        let breadcrumbs = if connected {
            self.address_bar(
                id,
                breadcrumbs,
                crate::address_bar::Address::Remote(state.path.clone()),
                cx,
            )
        } else {
            breadcrumbs
        };
        let (action_id, label, icon) = if connected {
            ("remote-disconnect", "Disconnect", assets::DISCONNECT_ICON)
        } else {
            ("remote-reconnect", "Reconnect", assets::RECONNECT_ICON)
        };
        let connection_action = div()
            .id((action_id, id.value()))
            .size(px(32.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .hover(move |style| style.bg(theme.elevated))
            .tooltip(move |_, cx| {
                cx.new(|_| TextTooltip {
                    text: label.into(),
                    theme,
                })
                .into()
            })
            .child(svg().path(icon).size(px(18.)).text_color(theme.text))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_workspace(id, window, cx);
                if connected {
                    this.disconnect_remote(id, cx);
                } else {
                    this.reconnect_remote(id, window, cx);
                }
            }));

        let scroll = self.file_scrolls.get(&id);
        let mut body = div()
            .id(("files", id.value()))
            .debug_selector(|| format!("files-{}", id.value()))
            .flex_1()
            .min_h_0()
            .bg(theme.surface)
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(ready, |el| {
                remote_drop_target(el, id, None, theme, cx)
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        if event.standard_click()
                            && let Some(workspace) = this.remote.workspaces.get_mut(&id)
                        {
                            workspace.state.select(None);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.open_file_menu(id, None, false, event.position, window, cx);
                        }),
                    )
            });

        if connected {
            body = body.children(self.operations.incoming_rows(
                id,
                Folder::Remote(state.path.clone()),
                theme,
            ));
        }
        let (folders, files) = state.counts();
        let count = folders + files;
        if connected {
            match &state.listing {
                RemoteListing::Ready(_) if count > 0 => {
                    if tab.file_view == FileView::List {
                        body = body.child(file_list_header(tab, theme, cx));
                    }
                    let handle = crate::file_list::FileListScroll::from_base(
                        scroll.cloned().unwrap_or_default(),
                    );
                    body = body.child(crate::file_list::render_file_list(
                        tab, count, &handle, theme, cx,
                    ));
                }
                RemoteListing::Ready(_) if state.partial() => {
                    let shell = cx.weak_entity();
                    cx.defer(move |cx| {
                        let _ = shell.update(cx, |shell, cx| shell.load_more_remote(id, cx));
                    });
                    body = body.child(explorer_message("Loading folder…", false, theme));
                }
                RemoteListing::Ready(_) => {
                    body = body.child(crate::ux::empty(
                        theme,
                        empty_folder_message(state.show_hidden),
                        assets::GOOSE_BOX,
                    ));
                }
                RemoteListing::Error(error) => {
                    body = body.child(explorer_message(error.clone(), true, theme));
                }
                RemoteListing::Unloaded | RemoteListing::Loading => {
                    body = body.child(explorer_message("Loading folder…", false, theme));
                }
                RemoteListing::Disconnected => {
                    body = body.child(crate::ux::empty(
                        theme,
                        "Disconnected · Use Reconnect to resume.",
                        assets::GOOSE_CABLE,
                    ));
                }
            }
        } else {
            body = body.child(crate::ux::empty(
                theme,
                "Disconnected · Use Reconnect to resume.",
                assets::GOOSE_CABLE,
            ));
        }
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .child(explorer_path_bar(
                breadcrumbs,
                Some(connection_action.into_any_element()),
                theme,
            ))
            .children(self.find_bar(id, theme, cx))
            .children(self.subfolder_results(id, theme, cx))
            .overflow_hidden()
            .child(self.ux.folder_transition(id, body))
            .when_some(scroll.filter(|_| count > 0).cloned(), |el, scroll| {
                el.child(self.scrollbar_drag.render(id, scroll, theme))
            })
            .into_any_element()
    }

    pub(super) fn render_connection_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme: Theme = self.theme;
        let id;
        let panel = if let Some(request) = &self.remote.pending {
            let fingerprint = request
                .key
                .fingerprint(russh::keys::ssh_key::HashAlg::Sha256)
                .to_string();
            id = "modal-server-identity";
            dialog_panel(
                "Verify server identity",
                assets::RECONNECT_ICON,
                "SFTP",
                theme,
            )
            .w(px(560.))
            .child(
                form_fields("trust-fields")
                    .child(self.remote.endpoint.clone())
                    .child("Compare this fingerprint with the server administrator.")
                    .child(
                        div()
                            .id("host-fingerprint")
                            .overflow_x_scroll()
                            .whitespace_nowrap()
                            .flex_none()
                            .p_2()
                            .rounded_md()
                            .bg(theme.background)
                            .child(fingerprint),
                    )
                    .when_some(self.remote.trust_error.clone(), |el, error| {
                        el.child(div().text_color(theme.danger).child(error))
                    }),
            )
            .child(
                form_actions(theme)
                    .child(
                        button("reject-host", "Cancel", theme, false).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.cancel_remote_dialog(window, cx);
                            },
                        )),
                    )
                    .child(
                        button("trust-once", "Trust Once", theme, false).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(request) = this.remote.pending.take() {
                                    let _ = request.reply.send(true);
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("trust-save", "Trust and Save", theme, true)
                            .on_click(cx.listener(|this, _, _, cx| this.trust_and_save(cx))),
                    ),
            )
        } else if let Some(challenge) = &self.remote.challenge {
            id = "modal-authentication";
            dialog_panel("Sign in to server", assets::RECONNECT_ICON, "SFTP", theme)
                .child(
                    form_fields("authentication-fields")
                        .child(self.remote.endpoint.clone())
                        .when(!challenge.name.is_empty(), |el| {
                            el.child(challenge.name.clone())
                        })
                        .when(!challenge.instructions.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_color(theme.muted)
                                    .child(challenge.instructions.clone()),
                            )
                        })
                        .children(challenge.fields.iter().enumerate().map(
                            |(index, (label, input))| {
                                div()
                                    .id(("authentication-prompt", index))
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .gap_1()
                                    .child(label.clone())
                                    .child(input.clone())
                            },
                        )),
                )
                .child(
                    form_actions(theme)
                        .child(
                            button("authentication-cancel", "Cancel", theme, false).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.cancel_remote_dialog(window, cx);
                                }),
                            ),
                        )
                        .child(
                            button("authentication-submit", "Continue", theme, true).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.confirm_remote_dialog(window, cx);
                                }),
                            ),
                        ),
                )
        } else if let Some(dialog) = &self.remote.folder_dialog {
            id = "modal-remote-folder";
            folder::panel(
                theme,
                dialog.destination.clone(),
                dialog.input.clone(),
                dialog.error,
                cx.listener(|this, _, window, cx| {
                    this.cancel_remote_dialog(window, cx);
                }),
                cx.listener(|this, _, window, cx| this.create_remote_folder(window, cx)),
            )
        } else if let Some(dialog) = &self.remote.dialog {
            let editing = self.editing_connection();
            let show_list = self.remote.saved.visible;
            let saving = editing && dialog.read(cx).save_connection;
            id = "modal-connection";
            dialog_panel("Connect to server", assets::RECONNECT_ICON, "SFTP", theme)
                .when(self.remote.reconnect.is_none(), |el| {
                    el.child(self.connection_tabs(cx))
                })
                .when(show_list, |el| el.child(self.saved_connections(cx)))
                .when(!show_list, |el| {
                    el.child(
                        form_fields("connection-fields")
                            .when(editing, |el| {
                                el.child(
                                    control("back-to-connections", theme)
                                        .flex_none()
                                        .justify_start()
                                        .h(px(28.))
                                        .text_color(theme.accent)
                                        .child("‹  Saved connections")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.switch_connection_tab(true, window, cx);
                                        })),
                                )
                            })
                            .when(saving && self.remote.selected_profile.as_ref().is_some_and(|p| p.credential_reference.is_some()), |el| {
                                el.child(div().text_size(px(12.)).text_color(theme.muted)
                                    .child("Saving a different host, port, username or sign-in method removes the previous saved password."))
                            })
                            .child(dialog.clone()),
                    )
                })
                .child(
                    form_actions(theme)
                        .child(
                            button("connect-server-cancel", "Cancel", theme, false).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.cancel_remote_dialog(window, cx);
                                }),
                            ),
                        )
                        .when(!show_list, |el| {
                            el.child(
                                button(
                                    "connect-server-submit",
                                    if saving {
                                        "Connect and save"
                                    } else {
                                        "Connect"
                                    },
                                    theme,
                                    true,
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.connect_remote(window, cx),
                                )),
                            )
                        }),
                )
        } else if self.remote.connecting {
            id = "modal-connecting";
            dialog_panel(
                "Connecting to server",
                assets::RECONNECT_ICON,
                "SFTP",
                theme,
            )
            .child(
                form_fields("connecting-fields")
                    .child(self.remote.endpoint.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(12.))
                                    .rounded_full()
                                    .bg(theme.accent)
                                    .map(|dot| {
                                        if theme.motion {
                                            dot.with_animation(
                                                "connection-progress",
                                                Animation::new(Duration::from_millis(1200))
                                                    .repeat(),
                                                |dot, delta| {
                                                    dot.opacity(
                                                        0.35 + 0.65
                                                            * (delta * std::f32::consts::PI).sin(),
                                                    )
                                                },
                                            )
                                            .into_any_element()
                                        } else {
                                            dot.into_any_element()
                                        }
                                    }),
                            )
                            .child(
                                div()
                                    .text_color(theme.muted)
                                    .child(self.remote.connection_status),
                            ),
                    ),
            )
            .child(form_actions(theme).child(
                button("cancel-remote-connect", "Cancel", theme, false).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.cancel_remote_dialog(window, cx);
                    },
                )),
            ))
        } else {
            return None;
        };
        Some(modal::overlay(id, theme).child(panel).into_any_element())
    }
}

impl RemoteUi {
    pub(super) fn render_item(
        &mut self,
        tab: &Tab,
        index: usize,
        theme: Theme,
        ux: &crate::ux::Ux,
        cx: &mut Context<ExplorerShell>,
    ) -> Option<Stateful<Div>> {
        let id = tab.id();
        let workspace = self.workspaces.get_mut(&id)?;
        let session = workspace.session.as_ref()?;
        let state = &workspace.state;
        let entry = state.visible_entry(index)?;
        let is_dir = entry.kind == EntryKind::Directory;
        let selected = state.is_selected(&entry.path);
        let generation = state.selection_generation();
        if workspace
            .drag
            .as_ref()
            .is_some_and(|(cached, _)| *cached != generation)
        {
            workspace.drag = None;
        }
        let drag = if selected && state.selection_count() > 1 {
            workspace
                .drag
                .get_or_insert_with(|| {
                    (
                        generation,
                        RemoteFileDrag {
                            session: session.clone(),
                            entries: state.selected_entries().cloned().collect(),
                        },
                    )
                })
                .1
                .clone()
        } else {
            RemoteFileDrag {
                session: session.clone(),
                entries: Rc::from([entry.clone()]),
            }
        };
        let name = String::from_utf8_lossy(&entry.name).into_owned();
        Some(render_remote_entry(
            FileItem {
                id,
                index,
                view: tab.file_view,
                columns: tab.columns,
                access: entry.access,
                highlights: ux.highlights(id, index, &name),
                name,
                size: entry.size.filter(|_| !is_dir),
                folder_size: ux.folder_size(id, index),
                modified: entry
                    .modified
                    .map(|s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s.into())),
                icon: assets::file_icon(&entry.name, is_dir),
                is_dir,
                hidden: entry.is_hidden(),
                joins: (
                    index
                        .checked_sub(1)
                        .and_then(|i| state.visible_entry(i))
                        .is_some_and(|e| state.is_selected(&e.path)),
                    state
                        .visible_entry(index + 1)
                        .is_some_and(|e| state.is_selected(&e.path)),
                ),
                thumbnail: None,
                selected,
            },
            &entry.path,
            drag,
            theme,
            cx,
        ))
    }
}

fn render_remote_entry(
    item: FileItem,
    path: &RemotePath,
    drag: RemoteFileDrag,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> Stateful<Div> {
    let id = item.id;
    let is_dir = item.is_dir;
    let path = path.clone();
    let menu_path = path.clone();
    item.render(theme, |target| {
        target
            .on_drag(drag, |drag: &RemoteFileDrag, _, _, cx| {
                cx.new(|_| drag.clone())
            })
            .when(is_dir, |el| {
                remote_drop_target(el, id, Some(path.clone()), theme, cx)
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.open_file_menu(
                        id,
                        Some(FileMenuPath::Remote(menu_path.clone())),
                        is_dir,
                        event.position,
                        window,
                        cx,
                    );
                }),
            )
    })
    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
        if !event.standard_click() {
            return;
        }
        cx.stop_propagation();
        this.focus_workspace(id, window, cx);
        let modifiers = event.modifiers();
        if let Some(workspace) = this.remote.workspaces.get_mut(&id) {
            let mode = if modifiers.shift {
                SelectionMode::Range
            } else if modifiers.secondary() {
                SelectionMode::Toggle
            } else {
                SelectionMode::Replace
            };
            workspace.state.select_mode(&path, mode);
            if event.click_count() == 2
                && !modifiers.modified()
                && workspace.state.is_selected(&path)
            {
                this.open_selected_item(id, window, cx);
            }
            cx.notify();
        }
    }))
}

fn remote_drop_target(
    element: Stateful<Div>,
    id: TabId,
    folder: Option<RemotePath>,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> Stateful<Div> {
    element
        .when_some(folder.clone(), |el, path| {
            let target = crate::address_bar::Address::Remote(path);
            el.on_drag_move::<FileDrag>(cx.listener(move |this, event, _, cx| {
                this.spring_hover(id, &target, event, cx);
            }))
        })
        .on_drag_move::<FileDrag>(|e, w, cx| {
            if e.bounds.contains(&e.event.position) {
                cx.set_active_drag_cursor_style(gpui::CursorStyle::DragCopy, w);
            }
        })
        .drag_over::<FileDrag>(move |style, _, _, _| {
            style.bg(theme.selected).border_color(theme.accent)
        })
        .on_drop(cx.listener(move |this, drag: &FileDrag, _, cx| {
            cx.stop_propagation();
            this.drop_local_on_remote(id, drag, folder.clone(), cx);
        }))
}

// Only reconnect metadata belongs on disk. Session handles and credentials stay in memory.
#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct SavedRemote {
    id: TabId,
    label: String,
    host: String,
    port: u16,
    username: String,
    authentication: ConnectionAuthentication,
    key_path: String,
    path: Vec<u8>,
    show_hidden: bool,
}

impl RemoteUi {
    pub(super) fn rekey(&mut self, ids: &HashMap<TabId, TabId>) {
        self.workspaces = self
            .workspaces
            .drain()
            .map(|(old, workspace)| (ids[&old], workspace))
            .collect();
    }

    pub(super) fn busy(&self) -> bool {
        !self.transfers.is_empty() || self.workspaces.values().any(|workspace| workspace.deleting)
    }

    pub(super) fn snapshot(&self) -> Vec<SavedRemote> {
        self.workspaces
            .iter()
            .map(|(&id, workspace)| SavedRemote {
                id,
                label: workspace.label.clone(),
                host: workspace.host.clone(),
                port: workspace.port,
                username: workspace.username.clone(),
                authentication: workspace.authentication,
                key_path: workspace.key_path.clone(),
                path: workspace.state.path.as_bytes().to_vec(),
                show_hidden: workspace.state.show_hidden,
            })
            .collect()
    }

    pub(super) fn restore(saved: Vec<SavedRemote>, tabs: &crate::Tabs) -> std::io::Result<Self> {
        let mut remote = Self::default();
        for entry in saved {
            let invalid =
                || std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid SSH workspace");
            if tabs.get(entry.id).is_none() || remote.contains(entry.id) {
                return Err(invalid());
            }
            let path = RemotePath::new(entry.path).ok_or_else(invalid)?;
            let mut state = RemoteWorkspace::new(path, entry.id.value());
            state.show_hidden = entry.show_hidden;
            state.disconnect();
            remote.workspaces.insert(
                entry.id,
                Workspace {
                    state,
                    browse: None,
                    drag: None,
                    session: None,
                    deleting: false,
                    fingerprint: String::new(),
                    label: entry.label,
                    host: entry.host,
                    port: entry.port,
                    username: entry.username,
                    authentication: entry.authentication,
                    key_path: entry.key_path,
                },
            );
        }
        Ok(remote)
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn ssh_workspace_restores_disconnected_with_original_path_bytes() {
        let tabs = crate::Tabs::default();
        let id = tabs.active_id().unwrap();
        let saved = SavedRemote {
            id,
            label: "test@example.test:22".into(),
            host: "example.test".into(),
            username: "test".into(),
            port: 22,
            authentication: ConnectionAuthentication::Password,
            key_path: String::new(),
            path: b"/album/\xff".to_vec(),
            show_hidden: true,
        };
        let remote = RemoteUi::restore(vec![saved], &tabs).unwrap();
        let bytes = serde_json::to_vec(&remote.snapshot()).unwrap();
        let restored = RemoteUi::restore(serde_json::from_slice(&bytes).unwrap(), &tabs).unwrap();
        let state = restored.state(id).unwrap();
        assert!(matches!(state.listing, RemoteListing::Disconnected));
        assert_eq!(state.path.as_bytes(), b"/album/\xff");
        assert!(state.show_hidden);
        assert!(restored.destination(id).is_none());
    }
}
