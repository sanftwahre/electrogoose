//! In-memory chat panels, one per workspace. Only Close ends a conversation.
mod panel;
mod transcript;

use super::*;
use crate::name_input::NameInput;
use electro_goose::assistant::{Config, Folder, Plan, Report, Request};
use gpui::{Entity, SharedString};

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Planning,
    Review(Request),
    Scanning,
    Confirm(Report),
    Running,
}

pub(super) struct Chat {
    pub(super) open: bool,
    session: u64,
    folder: Option<Folder>,
    selection_generation: u64,
    provider: Config,
    focus: FocusHandle,
    input: Entity<NameInput>,
    messages: Vec<(&'static str, SharedString)>,
    selection: transcript::Selection,
    scroll: ScrollHandle,
    previous: Option<Request>,
    phase: Phase,
    pending: Option<tokio::task::AbortHandle>,
    auto: bool,
}

impl Drop for Chat {
    fn drop(&mut self) {
        if let Some(task) = self.pending.take() {
            task.abort();
        }
    }
}

impl ExplorerShell {
    pub(super) fn chat_focused(&self, window: &Window, cx: &App) -> bool {
        self.chats
            .values()
            .any(|chat| chat.open && chat.focus.contains_focused(window, cx))
    }

    pub(super) fn toggle_chat(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.dialog_open()
            || self.remote.dialog_open()
            || self.operations.open()
            || cx.has_active_drag()
            || self.tabs.get(tab).is_none()
        {
            return;
        }
        self.dismiss_palette(window, cx);
        self.files.dismiss_menu();
        self.dismiss_media_context();
        self.tab_menu = None;
        self.new_workspace_menu = None;
        self.column_menu = None;
        self.focus_workspace(tab, window, cx);
        let chat = self.chats.entry(tab).or_insert_with(|| {
            self.chat_session += 1;
            let input = cx.new(|cx| {
                let mut field = NameInput::new(String::new(), self.theme, cx).with_id("chat-input");
                field.placeholder = Some("Ask about this folder…");
                field
            });
            let mut chat = Chat {
                open: false,
                session: self.chat_session,
                folder: None,
                selection_generation: 0,
                provider: self.ai_config.clone(),
                focus: cx.focus_handle(),
                input,
                messages: Vec::new(),
                selection: Default::default(),
                scroll: ScrollHandle::new(),
                previous: None,
                phase: Phase::Idle,
                pending: None,
                auto: false,
            };
            chat.say("Assistant", if self.remote.contains(tab) {
                "Hi! I can help with local files. Open a folder on this computer to get started."
            } else {
                "Hi! What would you like to find or organize? Try asking “Which PDFs are in this folder?”"
            });
            chat
        });
        chat.open = !chat.open;
        chat.selection = Default::default();
        if chat.open {
            chat.input.read(cx).focus.focus(window);
        }
        cx.notify();
    }

    pub(super) fn sync_chats(&mut self, cx: &mut Context<Self>) {
        for (&id, chat) in &mut self.chats {
            let Some(tab) = self.tabs.get(id) else {
                continue;
            };
            if chat.input.read(cx).theme() != self.theme {
                chat.input
                    .update(cx, |input, _| input.set_theme(self.theme));
            }
            if matches!(chat.phase, Phase::Running) {
                continue;
            }
            let explorer = &tab.explorer;
            let identity = explorer
                .directory_identity()
                .filter(|_| !self.remote.contains(id));
            let changed = chat.folder.as_ref().is_some_and(|folder| {
                folder.path != explorer.path
                    || folder.show_hidden != explorer.show_hidden
                    || identity.is_some_and(|current| current != &folder.identity)
            });
            if changed || chat.provider != self.ai_config {
                if !matches!(chat.phase, Phase::Idle) {
                    if let Some(task) = chat.pending.take() {
                        task.abort();
                    }
                    self.chat_session += 1;
                    chat.session = self.chat_session;
                    chat.phase = Phase::Idle;
                    chat.say(
                        "Cancelled",
                        "The folder or provider changed. Send a new request.",
                    );
                }
                chat.previous = None;
                chat.auto = false;
            }
            if chat.provider != self.ai_config {
                chat.provider = self.ai_config.clone();
                chat.say(
                    "Provider changed",
                    "Review is on. Earlier requests will stay private.",
                );
            }
            if changed {
                chat.folder = None;
            }
            if !chat.open || chat.folder.is_some() {
                continue;
            }
            let Some(identity) = identity else { continue };
            chat.folder = Some(Folder {
                path: explorer.path.clone(),
                identity: identity.clone(),
                show_hidden: explorer.show_hidden,
                selection: Default::default(),
            });
            let visibility = if explorer.show_hidden {
                "Hidden files included"
            } else {
                "Visible files only"
            };
            chat.say(
                "Folder",
                format!("Looking in {} · {visibility}", explorer.path.display()),
            );
        }
    }

    fn close_chat(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        self.chats.remove(&tab);
        self.focus_workspace(tab, window, cx);
        cx.notify();
    }

    fn send_chat(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.tabs.get(tab) else {
            return;
        };
        let explorer = &workspace.explorer;
        let Some(chat) = self.chats.get_mut(&tab) else {
            return;
        };
        if !matches!(chat.phase, Phase::Idle)
            || chat.input.read(cx).is_composing()
            || !chat.ready(explorer)
            || chat.provider != self.ai_config
        {
            return;
        }
        let question = chat.input.read(cx).text().trim().to_string();
        if question.is_empty() {
            return;
        }
        if question.len() > 4096 {
            chat.say(
                "Assistant",
                "Please shorten the request to 4,096 bytes or less.",
            );
            cx.notify();
            return;
        }
        if let Some(folder) = &mut chat.folder {
            folder.selection.clear();
            if explorer.selection_count() > 0 {
                folder
                    .selection
                    .extend(explorer.selected_entries().map(|e| e.path.clone()));
            }
            if chat.selection_generation != explorer.selection_generation()
                && chat.previous.as_ref().is_some_and(Request::uses_selection)
            {
                chat.previous = None;
            }
            chat.selection_generation = explorer.selection_generation();
        }
        chat.input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        chat.input.read(cx).focus.focus(window);
        chat.say("You", question.clone());
        chat.phase = Phase::Planning;
        let session = chat.session;
        let config = self.ai_config.clone();
        let previous = chat.previous.take();
        let task = self.runtime.spawn(async move {
            config
                .ask(&question, previous.as_ref())
                .await?
                .prepare(&question)
        });
        chat.pending = Some(task.abort_handle());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |shell, cx| {
                let Some(chat) = shell.chats.get_mut(&tab).filter(|c| c.session == session) else {
                    return;
                };
                chat.pending = None;
                chat.phase = Phase::Idle;
                match result {
                    Err(error) => chat.say("Request failed", error),
                    Ok(Plan::Answer(answer)) => chat.say("Assistant", answer),
                    Ok(Plan::Scan(request)) => {
                        chat.say("Proposed scan", request.description());
                        chat.phase = Phase::Review(request);
                        if chat.auto {
                            shell.approve_chat(tab, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn approve_chat(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.get_mut(&tab) else {
            return;
        };
        let request = match &chat.phase {
            Phase::Review(request) => Some(request),
            Phase::Confirm(report) => Some(&report.request),
            _ => return,
        };
        let valid = self.tabs.get(tab).is_some_and(|workspace| {
            let explorer = &workspace.explorer;
            chat.ready(explorer)
                && (!request.is_some_and(Request::uses_selection)
                    || chat.selection_generation == explorer.selection_generation())
        }) && !self.remote.contains(tab)
            && chat.provider == self.ai_config;
        if !valid {
            chat.phase = Phase::Idle;
            chat.say(
                "Cancelled",
                "The folder, selection or provider changed. Send a new request.",
            );
            cx.notify();
            return;
        }
        let session = chat.session;
        match std::mem::take(&mut chat.phase) {
            Phase::Review(request) => {
                let Some(folder) = chat.folder.clone() else {
                    return;
                };
                chat.phase = Phase::Scanning;
                let task = self.runtime.spawn_blocking(move || request.scan(&folder));
                cx.spawn(async move |this, cx| {
                    let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
                    let _ = this.update(cx, |shell, cx| {
                        let Some(chat) = shell.chats.get_mut(&tab).filter(|c| c.session == session)
                        else {
                            return;
                        };
                        chat.phase = Phase::Idle;
                        match result {
                            Err(error) => chat.say("Scan failed", error),
                            Ok(mut report) => {
                                let preview = !report.changes.is_empty();
                                chat.say(
                                    if preview { "Review changes" } else { "Summary" },
                                    std::mem::take(&mut report.summary),
                                );
                                if !report.request.changes_files() {
                                    chat.previous = Some(report.request.clone());
                                }
                                if preview {
                                    chat.phase = Phase::Confirm(report);
                                    if chat.auto {
                                        shell.approve_chat(tab, cx);
                                    }
                                }
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Phase::Confirm(report) => {
                chat.phase = Phase::Running;
                self.submit_assistant_batch(tab, session, report.changes, cx);
            }
            phase => chat.phase = phase,
        }
        cx.notify();
    }

    pub(super) fn finish_chat_batch(&mut self, tab: TabId, session: u64, message: String) {
        if let Some(chat) = self.chats.get_mut(&tab).filter(|c| c.session == session) {
            chat.phase = Phase::Idle;
            chat.say("Summary", message);
        }
    }
}

impl Chat {
    fn ready(&self, explorer: &electro_goose::explorer::Explorer) -> bool {
        matches!(explorer.listing, Listing::Ready { .. })
            && self.folder.as_ref().is_some_and(|folder| {
                folder.path == explorer.path
                    && folder.show_hidden == explorer.show_hidden
                    && Some(&folder.identity) == explorer.directory_identity()
            })
    }

    fn say(&mut self, author: &'static str, message: impl Into<SharedString>) {
        self.messages.push((author, message.into()));
        self.scroll.scroll_to_bottom();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
