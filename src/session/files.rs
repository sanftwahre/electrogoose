//! User-selected workspace files are independent of automatic session storage.
use super::*;
use electro_goose::media::FileIdentity;
use gpui::{AppContext, AsyncWindowContext, PathPromptOptions, PromptLevel, WeakEntity};

fn destination(path: &Path) -> io::Result<Option<FileIdentity>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(FileIdentity::from_metadata(&meta))),
        Ok(_) => Err(io::Error::other(
            "Choose a regular file, not a folder or link.",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn save_file(session: Session, path: &Path, expected: Option<FileIdentity>) -> io::Result<()> {
    let file = stage(path, &session.encode()?)?;
    if let Some(expected) = expected {
        if destination(path)? != Some(expected) {
            return Err(io::Error::other(
                "The destination changed. Choose the file again.",
            ));
        }
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

fn read_file(path: &Path) -> io::Result<Session> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("Choose a regular workspace file."));
    }
    let file = fs::File::open(path)?;
    serde_json::from_reader(io::BufReader::new(file)).map_err(io::Error::from)
}

fn report(cx: &mut AsyncWindowContext, message: &str, detail: &str) {
    drop(cx.prompt(PromptLevel::Warning, message, Some(detail), &["OK"]));
}

async fn export(
    this: &WeakEntity<ExplorerShell>,
    session: Session,
    path: PathBuf,
    cx: &mut AsyncWindowContext,
) -> io::Result<()> {
    let target = path.clone();
    let expected = cx
        .background_spawn(async move { destination(&target) })
        .await?;
    if expected.is_some()
        && !matches!(
            cx.prompt(
                PromptLevel::Warning,
                "Replace the existing file?",
                Some(&format!(
                    "Saving workspaces will overwrite {}.",
                    path.display()
                )),
                &["Cancel", "Replace"],
            )
            .await,
            Ok(1)
        )
    {
        return Ok(());
    }
    let target = path.clone();
    cx.background_spawn(async move { save_file(session, &target, expected) })
        .await?;
    let _ = this.update(cx, |shell, cx| {
        let affected: Vec<_> = shell
            .workspaces()
            .filter(|tab| Some(tab.explorer.path.as_path()) == path.parent())
            .map(|tab| tab.id())
            .collect();
        for id in affected {
            shell.load_directory(id, None, cx);
        }
        if let Some(id) = shell.tabs.active_id() {
            shell.file_message(id, format!("Saved workspaces to {}", path.display()), cx);
        }
    });
    Ok(())
}

async fn import(
    this: &WeakEntity<ExplorerShell>,
    path: PathBuf,
    cx: &mut AsyncWindowContext,
) -> io::Result<()> {
    let source = path.clone();
    let session = cx
        .background_spawn(async move { read_file(&source) })
        .await?;
    let settings = this
        .read_with(cx, |shell, _| shell.tabs.settings())
        .map_err(io::Error::other)?;
    let mut setup = Restored::decode(session, settings)?;
    let detail = format!(
        "Opening {} will close the current workspaces, terminals and SSH connections. Saved SSH tabs will open disconnected.",
        path.display()
    );
    if !matches!(
        cx.prompt(
            PromptLevel::Warning,
            "Replace current workspaces?",
            Some(&detail),
            &["Cancel", "Open Workspaces"]
        )
        .await,
        Ok(1)
    ) {
        return Ok(());
    }
    this.update_in(cx, |shell, window, cx| {
        if shell.operations.busy()
            || shell.remote.busy()
            || shell.media.busy()
            || shell.files.dialog_open()
            || shell.remote.dialog_open()
            || shell.preferences.is_some()
            || cx.has_active_drag()
        {
            return Err(io::Error::other(
                "Finish the current operation or dialog and try again.",
            ));
        }
        shell.dismiss_palette(window, cx);
        shell.tab_menu = None;
        shell.new_workspace_menu = None;
        shell.reset_workspaces(window, cx);
        let ids = setup.tabs.rekey_after(&shell.tabs);
        setup.remote.rekey(&ids);
        if let Some((media, (source, destination))) = &mut setup.media {
            let ids = media.rekey_after(&setup.tabs);
            *source = ids[source];
            *destination = ids[destination];
            setup.tabs.reserve_ids_from(media);
        }
        setup.apply(shell, window, cx);
        cx.notify();
        Ok(())
    })
    .map_err(io::Error::other)?
}

impl ExplorerShell {
    pub(crate) fn save_workspaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_file_busy {
            return;
        }
        self.dismiss_palette(window, cx);
        self.workspace_file_busy = true;
        let session = Session::capture(self);
        let home = std::env::home_dir().unwrap_or_default();
        let choice = cx.prompt_for_new_path(&home, Some("Workspaces.elgo.json"));
        cx.spawn_in(window, async move |this, cx| {
            let result = match choice.await {
                Ok(Ok(Some(path))) => export(&this, session, path, cx).await,
                Ok(Ok(None)) => Ok(()),
                Ok(Err(error)) => Err(io::Error::other(error)),
                Err(error) => Err(io::Error::other(error)),
            };
            let _ = this.update(cx, |shell, _| shell.workspace_file_busy = false);
            if let Err(error) = result {
                report(cx, "Could not save workspaces", &error.to_string());
            }
        })
        .detach();
    }

    pub(crate) fn open_workspaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_file_busy {
            return;
        }
        self.dismiss_palette(window, cx);
        self.workspace_file_busy = true;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open Workspaces".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = match choice.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    import(&this, paths.remove(0), cx).await
                }
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(io::Error::other(error)),
                Err(error) => Err(io::Error::other(error)),
            };
            let _ = this.update(cx, |shell, _| shell.workspace_file_busy = false);
            if let Err(error) = result {
                report(cx, "Could not open workspaces", &error.to_string());
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, CommandPalette};

    fn example() -> Session {
        Session::V1 {
            tabs: Tabs::default().snapshot(),
            remote: Vec::new(),
            media: None,
            media_active: false,
        }
    }

    #[test]
    fn palette_offers_both_actions_in_each_mode() {
        let mut palette = CommandPalette::default();
        for active in [true, false] {
            palette.set_media_mode(active);
            for (query, command) in [
                ("save workspaces", Command::SaveWorkspaces),
                ("open workspaces", Command::OpenWorkspaces),
            ] {
                palette.set_query(query.into());
                assert_eq!(palette.selected_command(), Some(command));
            }
        }
    }

    #[test]
    fn overwrite_requires_unchanged_destination() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("setup.eg.json");
        fs::write(&path, "original").unwrap();
        assert!(save_file(example(), &path, None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        let old = destination(&path).unwrap();
        fs::write(&path, "changed after prompt").unwrap();
        assert!(save_file(example(), &path, old).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed after prompt");
        assert!(read_file(&path).is_err());
        save_file(example(), &path, destination(&path).unwrap()).unwrap();
        assert!(read_file(&path).is_ok());
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn menu_save_then_cancel_and_reopen_nested_layout(cx: &mut gpui::TestAppContext) {
        use crate::{
            DockEdge, SaveWorkspaces,
            file_interaction_tests::{open_workspaces, wait_for},
        };
        let runtime = crate::build_runtime().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let second = dir.path().join("second");
        fs::create_dir(&second).unwrap();
        let path = dir.path().join("My setup.elgo.json");
        let (view, cx, first, other) = open_workspaces(cx, &runtime, dir.path(), &second, true);
        let layout = view.update(cx, |shell, cx| {
            let group = shell.tabs.get(other).unwrap().group();
            let third = shell.tabs.open_docked(group, DockEdge::Bottom).unwrap();
            shell.tabs.get_mut(third).unwrap().explorer.path = second.clone();
            shell.tabs.resize_dock(&[], 0.63);
            shell.tabs.resize_dock(&[true], 0.4);
            shell.tabs.activate(other);
            cx.notify();
            shell.tabs.layout().clone()
        });
        cx.dispatch_action(SaveWorkspaces);
        cx.cx.simulate_new_path_selection(|_| Some(path.clone()));
        wait_for(cx, &view, |shell| !shell.workspace_file_busy);
        assert!(path.exists());
        view.update(cx, |shell, cx| {
            shell.close_tab(other);
            cx.notify();
        });
        for answer in ["Cancel", "Open Workspaces"] {
            let source = path.clone();
            cx.update(|window, cx| {
                view.update(cx, |_, cx| {
                    // GPUI's test platform has no open picker. Supply its selected file.
                    cx.spawn_in(window, async move |this, cx| {
                        import(&this, source, cx).await.unwrap();
                    })
                    .detach();
                })
            });
            cx.run_until_parked();
            cx.cx.simulate_prompt_answer(answer);
            cx.run_until_parked();
            cx.cx.read(|cx| {
                let tabs = &view.read(cx).tabs;
                if answer == "Cancel" {
                    assert_eq!(tabs.all().len(), 2);
                    assert!(tabs.get(first).is_some());
                } else {
                    assert_eq!(tabs.layout(), &layout);
                    assert_eq!(tabs.all().len(), 3);
                    assert!(tabs.get(first).is_none());
                    let active = tabs.active().unwrap();
                    assert_eq!(active.explorer.path, second);
                    assert_eq!(active.title(), "Workspace 2");
                    assert_eq!(
                        tabs.snapshot()
                            .restore(Settings::default())
                            .unwrap()
                            .active()
                            .unwrap()
                            .title(),
                        active.title()
                    );
                }
            });
        }
    }
}
