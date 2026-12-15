//! Window session lifecycle. No live tasks, directory contents or secrets are serialized.
mod files;
use crate::{
    ExplorerShell, Settings, TabId, Tabs,
    remote_ui::{RemoteUi, SavedRemote},
};
use electro_goose::SavedTabs;
use gpui::{App, Context, Window};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Serialize, Deserialize)]
enum Session {
    V1 {
        tabs: SavedTabs,
        remote: Vec<SavedRemote>,
        media: Option<SavedTabs>,
        media_active: bool,
    },
}

pub(super) struct Restored {
    tabs: Tabs,
    remote: RemoteUi,
    media: Option<(Tabs, (TabId, TabId))>,
    media_active: bool,
}

impl Restored {
    pub(super) fn load(path: &Path, settings: Settings) -> io::Result<Option<Self>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        Self::decode(serde_json::from_slice(&bytes)?, settings).map(Some)
    }

    fn decode(session: Session, settings: Settings) -> io::Result<Self> {
        let Session::V1 {
            tabs,
            remote,
            media,
            media_active,
        } = session;
        let mut tabs = tabs.restore(settings)?;
        let remote = RemoteUi::restore(remote, &tabs)?;
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid Media Mode layout");
        let media = if let Some(saved) = media {
            let layout = saved.restore(settings)?;
            let [source, destination] = layout.all() else {
                return Err(invalid());
            };
            if source.group() == destination.group()
                || layout
                    .all()
                    .iter()
                    .any(|tab| tab.is_minimized() || tabs.get(tab.id()).is_some())
            {
                return Err(invalid());
            }
            let ids = (source.id(), destination.id());
            tabs.reserve_ids_from(&layout);
            Some((layout, ids))
        } else if media_active {
            return Err(invalid());
        } else {
            None
        };
        Ok(Self {
            tabs,
            remote,
            media,
            media_active,
        })
    }

    pub(super) fn apply(
        self,
        shell: &mut ExplorerShell,
        window: &mut Window,
        cx: &mut Context<ExplorerShell>,
    ) {
        shell.ux = crate::ux::Ux::new(cx);
        shell.tabs = self.tabs;
        shell.remote = self.remote;
        if let Some((layout, ids)) = self.media {
            shell.media.restore_layout(layout, ids);
            if self.media_active {
                shell.toggle_media_mode(window, cx);
            }
        }
    }
}

impl Session {
    fn capture(shell: &ExplorerShell) -> Self {
        let (normal, media) = shell.media.layouts(&shell.tabs);
        Self::V1 {
            tabs: normal.snapshot(),
            remote: shell.remote.snapshot(),
            media: media.map(Tabs::snapshot),
            media_active: shell.media.active(),
        }
    }

    fn encode(self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(&self)?;
        // Never replace a readable session with a layout too deep for the JSON reader.
        serde_json::from_slice::<Self>(&bytes)?;
        Ok(bytes)
    }

    fn save(self, path: &Path) -> io::Result<()> {
        write_atomic(path, &self.encode()?)
    }
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    stage(path, bytes)?.persist(path)?;
    Ok(())
}

fn stage(path: &Path, bytes: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    file.write_all(bytes)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub(super) fn remember(path: PathBuf, cx: &Context<ExplorerShell>) {
    // The last window can be released before GPUI calls the app quit hooks.
    let closed = Rc::new(RefCell::new(None));
    let released = closed.clone();
    cx.on_release(move |shell, _| {
        released.replace(Some(Session::capture(shell)));
    })
    .detach();
    let shell = cx.weak_entity();
    App::on_app_quit(cx, move |cx| {
        let session = closed.take().or_else(|| {
            shell
                .upgrade()
                .map(|shell| Session::capture(shell.read(cx)))
        });
        let path = path.clone();
        cx.background_executor().spawn(async move {
            if let Some(session) = session
                && let Err(error) = session.save(&path)
            {
                eprintln!("Could not save workspaces to {} · {error}", path.display());
            }
        })
    })
    .detach();
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::{Command, file_interaction_tests::open_workspaces};
    use gpui::TestAppContext;

    #[gpui::test]
    fn closing_last_window_saves_session(cx: &mut TestAppContext) {
        let runtime = crate::build_runtime().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let second = dir.path().join("second");
        fs::create_dir(&second).unwrap();
        let path = dir.path().join("session.json");
        let (view, cx, first, other) = open_workspaces(cx, &runtime, dir.path(), &second, true);
        view.update(cx, |shell, cx| {
            remember(path.clone(), cx);
            shell.tabs.activate(other);
        });
        drop(view);
        cx.update(|window, _| window.remove_window());
        cx.cx.update(App::shutdown);
        let restored = Restored::load(&path, Settings::default()).unwrap().unwrap();
        assert_eq!(restored.tabs.active_id(), Some(other));
        assert_eq!(restored.tabs.get(first).unwrap().explorer.path, dir.path());
        assert_eq!(restored.tabs.get(other).unwrap().explorer.path, second);
    }

    #[gpui::test]
    fn quit_in_media_mode_restores_both_layouts(cx: &mut TestAppContext) {
        let runtime = crate::build_runtime().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let (view, cx, first, _) = open_workspaces(cx, &runtime, dir.path(), dir.path(), true);
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                remember(path.clone(), cx);
                shell.toggle_media_mode(window, cx);
            })
        });
        cx.cx.update(App::shutdown);
        let mut restored = Restored::load(&path, Settings::default()).unwrap().unwrap();
        assert!(restored.media_active);
        assert_eq!(restored.tabs.active_id(), Some(first));
        let (media, _) = restored.media.unwrap();
        assert!(media.get(restored.tabs.open()).is_none());
    }

    #[gpui::test]
    fn reset_requires_confirmation_and_opens_home(cx: &mut TestAppContext) {
        let runtime = crate::build_runtime().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (view, cx, _, second) = open_workspaces(cx, &runtime, dir.path(), dir.path(), true);
        for (answer, count) in [("Cancel", 2), ("Reset Workspaces", 1)] {
            cx.update(|window, cx| {
                view.update(cx, |shell, cx| {
                    shell.run_command(Command::ResetWorkspaces, window, cx);
                })
            });
            cx.cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
            cx.cx
                .read(|cx| assert_eq!(view.read(cx).tabs.all().len(), count));
        }
        cx.cx.read(|cx| {
            let tab = view.read(cx).tabs.active().unwrap();
            assert!(tab.id().value() > second.value());
            assert_eq!(tab.explorer.path, std::env::home_dir().unwrap());
        });
    }
}
