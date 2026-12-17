//! Neither /usr/bin/open nor xdg-open reports when a particular document
//! closes. Monitor saves until the user finishes or leaves the connection.
use super::*;
use electro_goose::remote::sftp_transfer::{TransferControl, edit::RemoteEdit};
use gpui::PromptLevel;

enum Action {
    Reopen,
    Finish,
}

pub(super) struct Watch {
    control: TransferControl,
    actions: async_channel::Sender<Action>,
    pub(super) local: Option<PathBuf>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

impl Watch {
    fn prompt(&self, destination: &str, window: &mut Window, cx: &mut Context<ExplorerShell>) {
        let Some(local) = &self.local else { return };
        let answer = window.prompt(
            PromptLevel::Info,
            "Already editing this file",
            Some(&format!("Saves sync to {destination}. After closing the document, finish editing to sync any last save and remove {}.", local.display())),
            &["Cancel", "Reopen", "Finish Editing"], cx,
        );
        let actions = self.actions.clone();
        cx.spawn(async move |_, _| {
            let action = match answer.await {
                Ok(1) => Action::Reopen,
                Ok(2) => Action::Finish,
                _ => return,
            };
            let _ = actions.send(action).await;
        })
        .detach();
    }
}

impl ExplorerShell {
    pub(crate) fn open_remote_item(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.remote.workspaces.get(&id) else {
            return;
        };
        if ws.state.selection_count() != 1 {
            return;
        }
        let Some(entry) = ws.state.selected_entries().next().cloned() else {
            return;
        };
        let Some(session) = ws.session.clone() else {
            self.file_message(id, "Reconnect to open this file.".into(), cx);
            return;
        };
        match entry.kind {
            EntryKind::Directory => return self.load_remote(id, Some(entry.path), cx),
            EntryKind::File => {}
            _ => {
                return self.file_message(
                    id,
                    "Only regular remote files can be opened.".into(),
                    cx,
                );
            }
        }
        let destination = format!(
            "{}{}",
            ws.label,
            String::from_utf8_lossy(entry.path.as_bytes())
        );
        if let Some(watch) = self.remote.edits.get(&(id, entry.path.clone())) {
            return watch.prompt(&destination, window, cx);
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Open and sync changes?",
            Some(&format!("Open a private temporary copy with the default app. Each save replaces {destination} while this workspace stays connected. Only open files you trust. Open the item again after closing it to finish editing.")),
            &["Cancel", "Open and Sync"], cx,
        );
        cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(1)) {
                let _ = this.update(cx, |shell, cx| {
                    shell.start_remote_edit(id, session, entry, destination, cx)
                });
            }
        })
        .detach();
    }

    fn start_remote_edit(
        &mut self,
        id: TabId,
        session: Arc<RemoteSession>,
        entry: RemoteEntry,
        destination: String,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.remote.workspaces.get(&id) else {
            return;
        };
        let key = (id, entry.path.clone());
        if !ws
            .session
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, &session))
            || ws.state.path.child(&entry.name).as_ref() != Some(&entry.path)
            || self.remote.edits.contains_key(&key)
        {
            return;
        }
        let endpoint = ws.label.clone();
        let fingerprint = ws.fingerprint.clone();
        let parent = ws.state.path.clone();
        let control = TransferControl::default();
        let (actions, commands) = async_channel::bounded(1);
        let (events, updates) = async_channel::bounded(4);
        self.remote.edits.insert(
            key.clone(),
            Watch {
                control: control.clone(),
                actions,
                local: None,
            },
        );
        let worker_session = session.clone();
        let task = self.runtime.spawn(async move {
            let edit = RemoteEdit::download(
                worker_session,
                entry,
                endpoint,
                fingerprint,
                control.clone(),
            )
            .await?;
            #[cfg(not(test))]
            let recovery = transfer::recovery_directory()
                .await
                .map_err(|e| e.to_string())?;
            #[cfg(test)]
            let fixture = tempfile::tempdir().map_err(|e| e.to_string())?;
            #[cfg(test)]
            let recovery = fixture.path().to_owned();
            monitor(edit, control, commands, events, recovery).await
        });
        self.file_progress(id, format!("Downloading {destination}…"), cx);
        cx.spawn(async move |this, cx| {
            let connected = |shell: &ExplorerShell| {
                shell
                    .remote
                    .session(id)
                    .is_some_and(|s| Arc::ptr_eq(&s, &session))
            };
            while let Ok(event) = updates.recv().await {
                let _ = this.update(cx, |shell, cx| {
                    if !connected(shell) {
                        return;
                    }
                    let Some(watch) = shell.remote.edits.get_mut(&key) else {
                        return;
                    };
                    match event {
                        Event::Opened(path) => {
                            let message =
                                format!("Syncing saves to {destination} from {}", path.display());
                            watch.local = Some(path);
                            shell.file_message(id, message, cx);
                        }
                        Event::Saved => {
                            if shell.remote.state(id).is_some_and(|s| {
                                s.path == parent && matches!(s.listing, RemoteListing::Ready(_))
                            }) {
                                shell.load_remote(id, None, cx);
                            }
                            shell.file_message(id, format!("Saved {destination}"), cx);
                        }
                        Event::ReopenFailed(error) => shell.file_message(
                            id,
                            format!("Could not reopen {destination}. {error}"),
                            cx,
                        ),
                    }
                });
            }
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            let _ = this.update(cx, |shell, cx| {
                if !connected(shell) {
                    return;
                }
                let Some(watch) = shell.remote.edits.remove(&key) else {
                    return;
                };
                let message = match result {
                    Ok(()) => format!("Finished editing {destination}"),
                    Err(error) => match &watch.local {
                        Some(path) => format!(
                            "Sync stopped for {destination}. {error} · Local copy {}",
                            path.display()
                        ),
                        None => format!("Could not open {destination}. {error}"),
                    },
                };
                shell.file_message(id, message, cx);
            });
        })
        .detach();
    }
}

enum Event {
    Opened(PathBuf),
    Saved,
    ReopenFailed(String),
}

async fn launch(
    edit: &RemoteEdit,
    control: TransferControl,
) -> Result<tokio::process::Child, String> {
    let path = edit.path().to_owned();
    let identity = edit.identity().clone();
    tokio::task::spawn_blocking(move || {
        let command = crate::open::default_command(&path, Some(&identity))?;
        if control.is_cancelled() {
            return Err(std::io::Error::other("Cancelled"));
        }
        // Exercise path validation and launcher exit without starting a GUI in tests.
        #[cfg(test)]
        let command = {
            let mut stub = std::process::Command::new("/usr/bin/true");
            stub.args(command.get_args());
            stub
        };
        tokio::process::Command::from(command).spawn()
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

async fn monitor(
    mut edit: RemoteEdit,
    control: TransferControl,
    commands: async_channel::Receiver<Action>,
    events: async_channel::Sender<Event>,
    recovery: PathBuf,
) -> Result<(), String> {
    let mut launcher = Some(launch(&edit, control.clone()).await?);
    edit.retain_on_drop();
    events
        .send(Event::Opened(edit.path().to_owned()))
        .await
        .map_err(|e| e.to_string())?;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Some(child) = &mut launcher
            && let Some(status) = child.try_wait().map_err(|e| e.to_string())?
        {
            if !status.success() {
                return Err("Default application could not open the file.".into());
            }
            launcher = None;
        }
        if control.is_cancelled() {
            return Err("Cancelled".into());
        }
        let action = commands.try_recv().ok();
        if edit.sync(&recovery).await? {
            events.send(Event::Saved).await.map_err(|e| e.to_string())?;
        }
        match action {
            Some(Action::Finish) => return edit.finish().await,
            Some(Action::Reopen) => match launch(&edit, control.clone()).await {
                Ok(child) => launcher = Some(child),
                Err(error) => events
                    .send(Event::ReopenFailed(error))
                    .await
                    .map_err(|e| e.to_string())?,
            },
            None => {}
        }
    }
}
