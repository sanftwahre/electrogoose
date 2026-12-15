use super::*;
use electro_goose::file_operations::{HistoryEntry, RecordedMutation as Mutation};
use electro_goose::remote_workspace::RemotePath;

pub(crate) enum Panel {
    Siblings(Vec<PathBuf>),
    RemoteSiblings(TabId, Vec<RemotePath>),
    Colors,
    Shelf,
    Compare(bool),
    Comparison {
        title: String,
        notice: Option<&'static str>,
        rows: Vec<String>,
    },
    Report(String, Vec<String>),
}
#[derive(Clone)]
pub(crate) enum Action {
    Profile(usize),
    Run(Command),
    Tab(TabId),
    File(TabId, usize, bool),
    Folder(PathBuf),
    RemoteFolder(TabId, RemotePath),
    Color(Option<Hsla>),
    Compare(TabId, bool),
    Remove(PathBuf),
    Info,
}
pub(crate) struct Choice {
    pub action: Action,
    pub label: String,
    pub hint: String,
    pub visual: gpui::Div,
}
impl Choice {
    fn new(label: impl Into<String>, hint: impl Into<String>, action: Action) -> Self {
        Self {
            label: label.into(),
            hint: hint.into(),
            action,
            visual: div(),
        }
    }
}
impl Ux {
    pub fn heading(&self) -> String {
        match &self.panel {
            Some(Panel::Siblings(_) | Panel::RemoteSiblings(..)) => "Sibling folders".into(),
            Some(Panel::Colors) => "Workspace color".into(),
            Some(Panel::Shelf) => format!("Shelf · {} paths · Select to remove", self.shelf.len()),
            Some(Panel::Compare(false)) => "Compare with…".into(),
            Some(Panel::Compare(true)) => {
                "Read matching files for SHA-256 · Includes remote data".into()
            }
            Some(Panel::Comparison { title, .. } | Panel::Report(title, _)) => title.clone(),
            None => "Go to".into(),
        }
    }
}
fn bounded(mut results: impl Iterator<Item = Choice>) -> Vec<Choice> {
    let mut rows: Vec<_> = results.by_ref().take(250).collect();
    if results.next().is_some() {
        rows.push(Choice::new(
            "Showing 250 matches. Type to narrow the results.",
            "",
            Action::Info,
        ));
    }
    rows
}
fn miniature(layout: &DockLayout, group: GroupId, t: Theme) -> gpui::Div {
    match layout {
        DockLayout::Group(id) => div()
            .when(*id == group, |el| {
                el.debug_selector(move || format!("overview-group-{}", group.value()))
            })
            .size_full()
            .border_1()
            .border_color(t.surface)
            .rounded(px(2.))
            .bg(if *id == group { t.accent } else { t.divider }),
        DockLayout::Split {
            horizontal,
            first,
            second,
            share,
        } => {
            let fraction = DockLayout::first_share(*horizontal, *share, first, second);
            let pane = |child, amount| {
                miniature(child, group, t)
                    .min_w_0()
                    .min_h_0()
                    .when(*horizontal, |el| el.w(relative(amount)))
                    .when(!horizontal, |el| el.h(relative(amount)))
            };
            div()
                .size_full()
                .flex()
                .when(!horizontal, |el| el.flex_col())
                .child(pane(first, fraction))
                .child(pane(second, 1. - fraction))
        }
    }
}
impl ExplorerShell {
    pub(crate) fn fetch_profiles(&mut self, cx: &mut Context<Self>) {
        if self.media.active()
            || self.ux.panel.is_some()
            || self.ux.profiles.is_some()
            || self.ux.job.is_some()
        {
            return;
        }
        let work = cx.background_executor().spawn(async move {
            user_data_directory()
                .and_then(|dir| electro_goose::remote::security::ProfileStore::new(dir).list())
                .map_err(|e| format!("Could not load saved connections · {e}"))
        });
        self.ux.job = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.ux.profiles = Some(result);
                cx.notify();
            });
        }));
    }
    pub(crate) fn siblings(
        &mut self,
        id: TabId,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parent) = path.parent() else { return };
        self.focus_workspace(id, window, cx);
        self.report(
            "Sibling folders",
            vec!["Reading folder…".into()],
            window,
            cx,
        );
        let show_hidden = self.tabs.get(id).is_some_and(|t| t.explorer.show_hidden);
        let request = self
            .file_operations
            .submit(FileOperation::ReadDirectory(parent.to_owned()));
        self.ux.job = Some(cx.spawn(async move |this, cx| {
            let result = match request {
                Ok(handle) => handle.result().await,
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |this, cx| {
                this.ux.panel = Some(match result {
                    Ok(dir) => Panel::Siblings(
                        dir.entries
                            .into_iter()
                            .filter(|e| e.is_dir && (show_hidden || !e.hidden))
                            .map(|e| e.path)
                            .collect(),
                    ),
                    Err(error) => {
                        this.files.log_mut(id).push(error.to_string());
                        Panel::Report(
                            "Sibling folders".into(),
                            vec![
                                "Couldn’t read the parent folder. Check access or see Logs.".into(),
                            ],
                        )
                    }
                });
                cx.notify();
            });
        }));
    }
    pub(crate) fn remote_siblings(
        &mut self,
        id: TabId,
        path: &RemotePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parent) = path
            .breadcrumbs()
            .map(|(_, p)| p)
            .take_while(|p| p != path)
            .last()
        else {
            return;
        };
        let Some(session) = self.remote.session(id) else {
            return;
        };
        let hidden = self.remote.state(id).is_some_and(|s| s.show_hidden);
        self.focus_workspace(id, window, cx);
        self.report(
            "Sibling folders",
            vec!["Reading folder…".into()],
            window,
            cx,
        );
        let (tx, mut cancelled) = tokio::sync::oneshot::channel::<()>();
        let task = self.runtime.spawn(async move {
            let files = tokio::select! {
                _ = &mut cancelled => return Ok(Vec::new()),
                result = session.list_directory(parent.as_bytes().to_vec(), 100_000) => result.map_err(|e| e.to_string())?,
            };
            let mut paths = files.into_iter()
                .filter(|f| f.attrs.is_dir() && (hidden || !f.filename.as_bytes().starts_with(b".")))
                .filter_map(|file| parent.child(file.filename.as_bytes()))
                .collect::<Vec<_>>();
            paths.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            Ok::<_,String>(paths)
        });
        self.ux.job = Some(cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|r| r);
            drop(tx);
            let _ = this.update(cx, |this, cx| {
                this.ux.panel = Some(match result {
                    Ok(paths) => Panel::RemoteSiblings(id, paths),
                    Err(error) => {
                        this.files.log_mut(id).push(error);
                        Panel::Report("Sibling folders".into(), vec!["Couldn’t read the parent folder. Check the connection or see Logs.".into()])
                    }
                });
                cx.notify();
            });
        }));
    }
    pub(crate) fn choices(&self, p: &Palette) -> Vec<Choice> {
        let q = p.search.query();
        let mut choices: Vec<Choice> = match &self.ux.panel {
            Some(Panel::Siblings(paths)) => {
                let query = q.to_lowercase();
                return bounded(paths.iter().filter_map(|path| {
                    let label = path.to_string_lossy();
                    (query.is_empty() || electro_goose::fuzzy(&label.to_lowercase(), &query))
                        .then(|| Choice::new(label, "Open", Action::Folder(path.clone())))
                }));
            }
            Some(Panel::RemoteSiblings(id, paths)) => {
                let query = q.to_lowercase();
                return bounded(paths.iter().filter_map(|path| {
                    let label = String::from_utf8_lossy(path.as_bytes());
                    (query.is_empty() || electro_goose::fuzzy(&label.to_lowercase(), &query)).then(
                        || Choice::new(label, "Open", Action::RemoteFolder(*id, path.clone())),
                    )
                }));
            }
            Some(Panel::Colors) => [
                ("No marker", None),
                ("Amber", Some(self.theme.amber)),
                ("Blue", Some(self.theme.accent)),
                ("Mint", Some(gpui::rgb(0x269974).into())),
                ("Violet", Some(gpui::rgb(0x995bdf).into())),
                ("Coral", Some(gpui::rgb(0xef6757).into())),
            ]
            .into_iter()
            .map(|(name, c)| {
                let mut row = Choice::new(name, "", Action::Color(c));
                row.visual = div()
                    .size(px(12.))
                    .rounded_full()
                    .bg(c.unwrap_or(self.theme.border));
                row
            })
            .collect(),
            Some(Panel::Shelf) => self
                .ux
                .shelf
                .keys()
                .map(|path| {
                    Choice::new(
                        path.display().to_string(),
                        "Remove",
                        Action::Remove(path.clone()),
                    )
                })
                .collect(),
            Some(Panel::Comparison { rows, .. } | Panel::Report(_, rows)) => {
                let filter = q.to_lowercase();
                return bounded(
                    rows.iter()
                        .filter(|s| {
                            filter.is_empty() || electro_goose::fuzzy(&s.to_lowercase(), &filter)
                        })
                        .map(|s| Choice::new(s, "", Action::Info)),
                );
            }
            Some(Panel::Compare(hash)) => self.workspace_choices(Some(*hash)).collect(),
            None => return self.search_choices(p),
        };
        let filter = q.to_lowercase();
        choices.retain(|r| electro_goose::fuzzy(&r.label.to_lowercase(), &filter));
        choices
    }

    fn workspace_choices(&self, compare: Option<bool>) -> impl Iterator<Item = Choice> {
        self.tabs
            .all()
            .iter()
            .filter(move |tab| compare.is_none() || Some(tab.id()) != self.tabs.active_id())
            .map(move |tab| {
                let id = tab.id();
                let label = if let Some(r) = self.remote.state(id) {
                    format!(
                        "{} · {}",
                        self.remote.title(id).unwrap_or("SFTP"),
                        String::from_utf8_lossy(r.path.as_bytes())
                    )
                } else {
                    format!("{} · {}", tab.title(), tab.explorer.path.display())
                };
                let mut row = Choice::new(
                    label,
                    if tab.is_minimized() {
                        "Restore"
                    } else if self.remote.contains(id) {
                        "SFTP"
                    } else {
                        "Local"
                    },
                    if let Some(hash) = compare {
                        Action::Compare(id, hash)
                    } else {
                        Action::Tab(id)
                    },
                );
                row.visual = div().w(px(42.)).h(px(26.)).flex_shrink_0().child(miniature(
                    self.tabs.layout(),
                    tab.group(),
                    self.theme,
                ));
                row
            })
    }

    fn search_choices(&self, p: &Palette) -> Vec<Choice> {
        let (scope, q) = p.scope();
        let mut rows = Vec::new();
        if matches!(scope, Scope::All | Scope::Commands) {
            let mut cmds = p
                .search
                .matches_with_hint(|command| self.shortcuts.label(command));
            cmds.retain(|&command| self.offers_command(command));
            let query = q.trim_start_matches('>').trim().to_lowercase();
            cmds.sort_by_key(|cmd| {
                let label = cmd.label().to_lowercase();
                let exact = !query.is_empty()
                    && (label == query || self.shortcuts.label(*cmd).to_lowercase() == query);
                (
                    !exact,
                    !label.starts_with(&query),
                    !label.contains(&query),
                    self.ux.history.iter().position(|x| x == cmd).unwrap_or(99),
                )
            });
            rows.extend(
                cmds.into_iter()
                    .map(|c| Choice::new(c.label(), self.shortcuts.label(c), Action::Run(c))),
            );
        }
        let filter = q.to_lowercase();
        let matches = |row: &Choice| {
            filter.is_empty() || electro_goose::fuzzy(&row.label.to_lowercase(), &filter)
        };
        if !self.media.active() && matches!(scope, Scope::All | Scope::Workspaces) {
            rows.extend(self.workspace_choices(None).filter(matches));
        }
        if let Some(id) = self.tabs.active_id() {
            if matches!(scope, Scope::All | Scope::Recent)
                && !self.media.active()
                && !self.remote.contains(id)
            {
                rows.extend(
                    self.ux
                        .recent
                        .iter()
                        .map(|path| {
                            Choice::new(
                                path.display().to_string(),
                                "Recent",
                                Action::Folder(path.clone()),
                            )
                        })
                        .filter(matches),
                );
            }
            if matches!(scope, Scope::All | Scope::Files) {
                rows.extend(bounded(self.find_files(id, q).map(|(i, name, folder)| {
                    Choice::new(
                        name,
                        if folder { "Folder" } else { "File" },
                        Action::File(id, i, folder),
                    )
                })));
            }
        }
        // A complete filename should beat a fuzzy command match, but keep exact shortcuts first.
        if scope == Scope::All && !filter.is_empty() {
            rows.sort_by_key(|row| {
                let exact = row.label.to_lowercase() == filter;
                match row.action {
                    Action::Run(_) if exact || row.hint.to_lowercase() == filter => 0,
                    Action::File(..) if exact => 1,
                    _ => 2,
                }
            });
        }
        // Append asynchronous results last so they cannot displace the highlighted row.
        if !self.media.active() && matches!(scope, Scope::All | Scope::Connections) {
            match &self.ux.profiles {
                Some(Ok(profiles)) => rows.extend(
                    profiles
                        .iter()
                        .enumerate()
                        .map(|(i, p)| {
                            Choice::new(
                                format!("{} · {}@{}:{}", p.label, p.username, p.host, p.port),
                                "Review",
                                Action::Profile(i),
                            )
                        })
                        .filter(matches),
                ),
                Some(Err(e)) => rows.push(Choice::new(e, "", Action::Info)),
                None if scope == Scope::Connections => {
                    rows.push(Choice::new("Reading saved connections…", "", Action::Info))
                }
                None => {}
            }
        }
        rows
    }
    pub(crate) fn step_choice(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(p) = self.palette.as_ref() else {
            return;
        };
        if p.input.read(cx).is_composing() {
            cx.propagate();
            return;
        }
        let rows = self.choices(p);
        if let Some(p) = &mut self.palette {
            // Skip notices in a picker, but still allow keyboard scrolling through a report.
            let actionable = rows.iter().any(|row| !matches!(row.action, Action::Info));
            for _ in 0..rows.len() {
                p.search.move_in(forward, rows.len());
                if !actionable || !matches!(rows[p.search.selected_index()].action, Action::Info) {
                    break;
                }
            }
            p.scroll.scroll_to_item(p.search.selected_index());
            cx.notify();
        }
    }
    pub(crate) fn choose(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if let Action::Remove(path) = action {
            self.ux.shelf.remove(&path);
            if let Some(p) = &mut self.palette {
                p.set_query(String::new(), cx)
            }
            cx.notify();
            return;
        }
        if matches!(action, Action::Info) {
            return;
        }
        let profile = if let Action::Profile(i) = action {
            self.ux
                .profiles
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .and_then(|v| v.get(i))
                .cloned()
        } else {
            None
        };
        self.dismiss_palette(window, cx);
        match (action, self.tabs.active_id()) {
            (Action::Profile(_), _) => {
                if let Some(profile) = profile {
                    self.show_profile(profile, window, cx)
                }
            }
            (Action::Run(c), _) => self.run_command(c, window, cx),
            (Action::Tab(id), _) => {
                self.tabs.activate(id);
                self.focus.focus(window);
            }
            (Action::File(tab, i, _), _) => {
                self.focus_workspace(tab, window, cx);
                self.pick_file(tab, i, cx);
            }
            (Action::Folder(path), Some(id)) => self.navigate(id, path, cx),
            (Action::RemoteFolder(tab, path), Some(id)) if tab == id => {
                self.load_remote(id, Some(path), cx)
            }
            (Action::Color(c), Some(id)) => {
                self.ux.colors.remove(&id);
                if let Some(color) = c {
                    self.ux.colors.insert(id, color);
                }
            }
            (Action::Compare(other, hash), Some(id)) => self.compare(id, other, hash, window, cx),
            _ => {}
        }
        cx.notify();
    }
    pub(super) fn panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(&OpenPalette, window, cx);
        if let Some(palette) = &self.palette {
            palette
                .input
                .update(cx, |input, _| input.placeholder = Some("Filter results…"));
            self.ux.panel = Some(panel);
        }
    }
    pub(crate) fn report(
        &mut self,
        title: &str,
        rows: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel(Panel::Report(title.into(), rows), window, cx)
    }
    pub(crate) fn ux_command(&mut self, c: Command, w: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let id = tab.id();
        match c {
            Command::Marker => self.panel(Panel::Colors, w, cx),
            Command::Saved => self.browse_saved(w, cx),
            Command::ShelfShow => self.panel(Panel::Shelf, w, cx),
            Command::ShelfClear => {
                self.ux.shelf.clear();
                self.file_message(id, "Shelf cleared. Files are unchanged.".into(), cx);
            }
            Command::ShelfPaste | Command::ShelfAdd
                if self.remote.contains(id)
                    || !matches!(tab.explorer.listing, Listing::Ready { .. }) =>
            {
                self.file_message(
                    id,
                    "Choose a loaded local folder to use the shelf.".into(),
                    cx,
                )
            }
            Command::ShelfAdd if tab.explorer.selection_count() == 0 => self.file_message(
                id,
                "Select one or more local items to add to the shelf.".into(),
                cx,
            ),
            Command::ShelfAdd => {
                self.ux.shelf.extend(
                    tab.explorer
                        .selected_entries()
                        .map(|e| (e.path.clone(), id)),
                );
                self.file_message(
                    id,
                    format!(
                        "Shelf · {} paths · Run Copy Shelf Here in the destination",
                        self.ux.shelf.len()
                    ),
                    cx,
                );
            }
            Command::ShelfPaste => {
                if self.ux.shelf.is_empty() {
                    self.file_message(
                        id,
                        "Select files and run Add Selection to Shelf first.".into(),
                        cx,
                    );
                    return;
                }
                let dest = tab.explorer.path.clone();
                let sources = self.ux.shelf.clone();
                let answer = w.prompt(
                    PromptLevel::Info,
                    &format!("Copy {} shelf items to {}?",sources.len(),dest.display()),
                    Some("Copies the current contents of the collected paths. Existing items will be left intact."),
                    &["Cancel","Copy"],cx,
                );
                cx.spawn_in(w, async move |this, cx| {
                    if matches!(answer.await, Ok(1)) {
                        let _ = this.update(cx, |this, cx| {
                            if this.tabs.get(id).is_some_and(|t| t.explorer.path == dest)
                                && !this.remote.contains(id)
                            {
                                this.copy_shelf(id, sources, dest, cx);
                            }else if let Some(active)=this.tabs.active_id(){
                                this.file_message(active,"Destination changed. Select the folder and run Copy Shelf Here again.".into(),cx);
                            }
                        });
                    }
                })
                .detach();
            }
            Command::Compare | Command::CompareHash => {
                self.panel(Panel::Compare(c == Command::CompareHash), w, cx)
            }
            Command::History => {
                let journal = self.journal.clone();
                let mut timeline = self.operations.remote_history();
                self.report("Operation history", vec!["Reading journal…".into()], w, cx);
                let task = cx.background_executor().spawn(async move {
                    let mut entries = Vec::new();
                    match journal.map(|j| j.entries()) {
                        Some(Ok(rows)) => timeline.extend(
                            rows.into_iter()
                                .rev()
                                .take(200)
                                .map(|entry| (entry.completed_at_ms, history_line(entry))),
                        ),
                        _ => entries.push(
                            "Local history unavailable. Check the data folder permissions.".into(),
                        ),
                    }
                    timeline.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
                    entries.extend(
                        timeline
                            .into_iter()
                            .take(200)
                            .map(|(time, text)| timed_event(time, text)),
                    );
                    entries
                });
                self.ux.job = Some(cx.spawn(async move |this, cx| {
                    let entries = task.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(Panel::Report(title, rows)) = &mut this.ux.panel
                            && title == "Operation history"
                        {
                            *rows = entries;
                            cx.notify();
                        }
                    });
                }));
            }
            Command::Look | Command::Cinema => self.toggle_look(cx),
            Command::Strip => self.ux.strip = !self.ux.strip,
            _ => {}
        }
    }
}
fn history_line(entry: HistoryEntry) -> String {
    match entry.operation {
        Mutation::Archive {
            destination,
            extract,
            ..
        } => format!(
            "{} {}",
            if extract {
                "Uncompressed to"
            } else {
                "Compressed to"
            },
            destination.0.display()
        ),
        Mutation::Copy {
            source,
            destination,
        }
        | Mutation::CopyMedia {
            source,
            destination,
            ..
        } => format!(
            "Copied {} → {}",
            source.0.display(),
            destination.0.display()
        ),
        Mutation::Move {
            source,
            destination,
        } => format!("Moved {} → {}", source.0.display(), destination.0.display()),
        Mutation::Rename {
            source,
            destination,
        } => format!(
            "Renamed {} → {}",
            source.0.display(),
            destination.0.display()
        ),
        Mutation::CreateDirectory { path } => format!("Created {}", path.0.display()),
        Mutation::Trash { original, .. } => format!("Trashed {}", original.0.display()),
        Mutation::Delete { path } => format!("Deleted {}", path.0.display()),
        Mutation::UndoMedia { media, .. } => format!("Undid copy of {}", media.0.display()),
    }
}

fn timed_event(completed_at_ms: u128, op: String) -> String {
    let age = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .saturating_sub(completed_at_ms)
        / 1000;
    let time = match age {
        0..60 => format!("{age}s"),
        60..3600 => format!("{}m", age / 60),
        3600..86400 => format!("{}h", age / 3600),
        _ => format!("{}d", age / 86400),
    };
    format!("{time} ago · {op}")
}
