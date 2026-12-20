//! Command palette modal. A single native input owns editing across search scopes.
use super::navigator::Action;
use super::*;
use crate::name_input::NameInput;
use gpui::{Div, FontWeight};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Scope {
    All,
    Files,
    Recent,
    Connections,
    Commands,
    Workspaces,
}

impl Scope {
    const TABS: [Self; 4] = [Self::All, Self::Files, Self::Recent, Self::Connections];

    fn tab(self) -> Self {
        match self {
            Self::Commands | Self::Workspaces => Self::All,
            tab => tab,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Files => "Files",
            Self::Recent => "Recent",
            Self::Connections => "Connections",
            Self::Commands => "Commands",
            Self::Workspaces => "Workspaces",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Files => "Search loaded files and folders…",
            Self::Recent => "Search recent folders…",
            Self::Connections => "Search saved connections…",
            _ => "Search commands, files, workspaces and more…",
        }
    }
}

pub(crate) struct Palette {
    pub input: Entity<NameInput>,
    pub search: CommandPalette,
    pub scroll: ScrollHandle,
    tab: Scope,
}

impl Palette {
    pub(crate) fn new(
        shell: &ExplorerShell,
        window: &mut Window,
        cx: &mut Context<ExplorerShell>,
    ) -> Self {
        let input = cx.new(|cx| NameInput::search(shell.theme, Scope::All.placeholder(), cx));
        input.read(cx).focus.focus(window);
        cx.observe(&input, |shell, input, cx| {
            let Some(p) = &mut shell.palette else { return };
            if p.input != input || input.read(cx).text() == p.search.query() {
                return;
            }
            p.search.set_query(input.read(cx).text().to_owned());
            p.scroll.set_offset(Point::default());
            cx.notify();
        })
        .detach();
        let mut search = CommandPalette::default();
        search.set_media_mode(shell.media.active());
        Self {
            input,
            search,
            scroll: ScrollHandle::new(),
            tab: Scope::All,
        }
    }

    pub(crate) fn set_query(&mut self, text: String, cx: &mut Context<ExplorerShell>) {
        self.input
            .update(cx, |field, cx| field.set_text(text.clone(), cx));
        self.search.set_query(text);
        self.scroll.set_offset(Point::default());
    }

    pub(super) fn scope(&self) -> (Scope, &str) {
        let q = self.search.query();
        if self.tab != Scope::All {
            return (self.tab, q);
        }
        match q.as_bytes().first() {
            Some(b'/') => (Scope::Files, &q[1..]),
            Some(b'~') => (Scope::Recent, &q[1..]),
            Some(b'#') => (Scope::Connections, &q[1..]),
            Some(b'@') => (Scope::Workspaces, &q[1..]),
            Some(b'>') => (Scope::Commands, &q[1..]),
            _ => (Scope::All, q),
        }
    }
}

impl ExplorerShell {
    fn switch_scope(&mut self, tab: Scope, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.palette else { return };
        if self.ux.panel.is_some() || p.input.read(cx).is_composing() {
            return;
        }
        let query = p.scope().1.to_owned();
        p.tab = tab;
        p.input.update(cx, |input, cx| {
            input.placeholder = Some(tab.placeholder());
            if input.text() != query {
                input.set_text(query.clone(), cx);
            } else {
                cx.notify();
            }
        });
        p.search.set_query(query);
        p.scroll.set_offset(Point::default());
        p.input.read(cx).focus.focus(window);
        cx.notify();
    }

    pub(crate) fn palette_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let m = key.modifiers;
        if key.key != "tab" || m.platform || m.alt || self.ux.panel.is_some() {
            return;
        }
        if let Some(p) = &self.palette {
            let tab = p.scope().0.tab();
            let tabs = Scope::TABS;
            let current = tabs.iter().position(|t| *t == tab).unwrap_or_default();
            let delta = if m.shift { tabs.len() - 1 } else { 1 };
            self.switch_scope(tabs[(current + delta) % tabs.len()], window, cx);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn palette_header(&self, scope: Scope, compact: bool, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let header = div()
            .debug_selector(|| "modal-palette-header".into())
            .flex()
            .items_center()
            .flex_none()
            .px_4()
            .pt_1();
        if self.ux.panel.is_some() {
            return header
                .pt_3()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.ux.heading());
        }
        header
            .flex_wrap()
            .when(compact, |el| el.px_2())
            .children(Scope::TABS.map(|tab| {
                let selected = scope.tab() == tab;
                let id = match tab {
                    Scope::Files => "modal-palette-tab-files",
                    Scope::Recent => "modal-palette-tab-recent",
                    Scope::Connections => "modal-palette-tab-connections",
                    _ => "modal-palette-tab-all",
                };
                modal::tab(id, tab.label(), selected, theme)
                    .when(compact, |el| el.px(px(6.)).text_size(px(12.)))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.switch_scope(tab, window, cx)),
                    )
            }))
            .when(!compact, |el| {
                el.child(div().flex_1()).child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(match scope {
                            Scope::Commands | Scope::Workspaces => scope.label(),
                            _ => "Command palette",
                        }),
                )
            })
    }

    fn palette_empty(&self, scope: Scope, empty_query: bool) -> &'static str {
        if self.ux.panel.is_some() {
            return "No matching results";
        }
        match scope {
            Scope::Recent | Scope::Connections if self.media.active() => {
                "Available outside media mode"
            }
            Scope::Recent
                if !self
                    .tabs
                    .active_id()
                    .is_some_and(|id| !self.remote.contains(id)) =>
            {
                "Choose a local workspace to open recent folders"
            }
            Scope::Recent if self.ux.recent.is_empty() => "No recent folders yet",
            Scope::Recent => "No matching recent folders",
            Scope::Files if empty_query => "No files or folders loaded",
            Scope::Files => "No matching files or folders here",
            Scope::Connections
                if self
                    .ux
                    .profiles
                    .as_ref()
                    .is_some_and(|r| r.as_ref().is_ok_and(Vec::is_empty)) =>
            {
                "No saved connections yet"
            }
            Scope::Connections => "No matching connections",
            Scope::Commands => "No matching commands",
            Scope::Workspaces => "No matching workspaces",
            Scope::All => "No matching results",
        }
    }

    pub(crate) fn palette_modal(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if matches!(
            self.palette.as_ref()?.scope().0,
            Scope::All | Scope::Connections
        ) {
            self.fetch_profiles(cx);
        }
        let palette = self.palette.as_ref()?;
        let theme = self.theme;
        if palette.input.read(cx).theme() != theme {
            palette.input.update(cx, |input, _| input.set_theme(theme));
        }
        let (scope, query) = palette.scope();
        let compact = window.viewport_size().width < px(540.);
        let commands = self.choices(palette);
        let selected = palette.search.selected_index();
        let verb = commands.get(selected).and_then(|row| match row.action {
            Action::Info => None,
            Action::Run(_) => Some("Run"),
            Action::Profile(_) => Some("Review"),
            Action::File(..) | Action::Color(_) => Some("Select"),
            Action::Remove(_) => Some("Remove"),
            _ => Some("Open"),
        });
        let mut list = div()
            .id("modal-palette-results")
            .debug_selector(|| "modal-palette-results".into())
            .track_scroll(&palette.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .p_2();
        if commands.is_empty() {
            let message = self.palette_empty(scope, query.is_empty());
            list = list.child(
                div()
                    .debug_selector(|| "modal-palette-empty".into())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted)
                    .size_full()
                    .map(|el| {
                        if window.viewport_size().height < px(340.) {
                            el.child(message)
                        } else {
                            el.child(empty(theme, message, assets::GOOSE_SEARCH))
                        }
                    }),
            );
        }
        for (index, command) in commands.into_iter().enumerate() {
            let info = matches!(command.action, Action::Info);
            let shortcut = matches!(command.action, Action::Run(_));
            let active = selected == index && !info;
            let icon = match command.action {
                Action::File(_, _, folder) => {
                    Some(assets::file_icon(command.label.as_bytes(), folder))
                }
                Action::Folder(_) | Action::RemoteFolder(..) => Some(assets::FOLDER_ICON),
                Action::Profile(_) => Some(assets::RECONNECT_ICON),
                Action::Run(cmd) => Some(command_icon(cmd)),
                Action::Remove(_) => Some(assets::FILE_ICON),
                _ => None,
            };
            let label: gpui::SharedString = command.label.into();
            list = list.child(
                div()
                    .id(("modal-palette-result", index))
                    .debug_selector(move || format!("modal-palette-result-{index}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .min_h(px(36.))
                    .rounded(px(6.))
                    .when(active, |el| {
                        el.bg(theme.selected).font_weight(FontWeight::MEDIUM)
                    })
                    .when(!active && !info, |el| {
                        el.hover(move |s| s.bg(theme.elevated))
                    })
                    .when_some(
                        if let Action::Tab(id) = &command.action {
                            Some(*id)
                        } else {
                            None
                        },
                        |el, id| {
                            el.on_drag(
                                TabDrag {
                                    id,
                                    title: label.to_string(),
                                },
                                |drag, _, _, cx| cx.new(|_| drag.clone()),
                            )
                            .drag_over::<TabDrag>(move |s, _, _, _| {
                                s.bg(theme.selected).border_t_2().border_color(theme.accent)
                            })
                            .on_drop(cx.listener(
                                move |this, d: &TabDrag, _, cx| {
                                    this.tabs.activate(d.id);
                                    this.tabs.activate(id);
                                    this.tabs.move_to(d.id, id);
                                    cx.notify();
                                },
                            ))
                        },
                    )
                    .when(!info && !shortcut, |el| {
                        let text = label.clone();
                        el.tooltip(move |_, cx| {
                            cx.new(|_| TextTooltip {
                                text: text.clone(),
                                theme,
                            })
                            .into()
                        })
                    })
                    .when(!info, |el| {
                        el.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose(command.action.clone(), window, cx);
                            }))
                    })
                    .when(!info, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .w(px(3.))
                                .h(px(18.))
                                .rounded_full()
                                .when(active, |el| el.bg(theme.accent)),
                        )
                    })
                    .child(if let Some(icon) = icon {
                        div().flex_none().child(
                            svg().path(icon).size(px(16.)).text_color(if active {
                                theme.accent
                            } else {
                                theme.muted
                            }),
                        )
                    } else {
                        command.visual
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(!info, |el| el.truncate())
                            .child(label),
                    )
                    .when(!command.hint.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .when(shortcut, |el| keycap(el, theme))
                                .child(command.hint),
                        )
                    }),
            );
        }
        let footer = modal::form_actions(theme)
            .debug_selector(|| "modal-palette-help".into())
            .px_4()
            .py_2()
            .justify_start()
            .text_size(px(12.))
            .text_color(theme.muted)
            .when(self.ux.panel.is_none(), |el| {
                el.child(hint("Tab", "Scope", theme))
            })
            .when(!compact, |el| el.child(hint("↑ ↓", "Navigate", theme)))
            .when_some(verb, |el, verb| el.child(hint("↵", verb, theme)))
            .child(div().flex_1())
            .child(hint("Esc", "Close", theme));
        Some(
            modal::overlay("modal-palette", theme)
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .child(
                    modal::surface(theme)
                        .id("modal-palette-panel")
                        .debug_selector(|| "modal-palette-panel".into())
                        .w(px(656.))
                        .h(px(488.))
                        .child(self.palette_header(scope, compact, cx))
                        .child(
                            div()
                                .flex_none()
                                .px_4()
                                .py_3()
                                .border_b_1()
                                .border_color(theme.border)
                                .child(palette.input.clone())
                                .when_some(self.ux.comparison_notice(), |el, notice| {
                                    el.child(
                                        div()
                                            .debug_selector(|| "comparison-incomplete".into())
                                            .pt_2()
                                            .text_color(theme.danger)
                                            .text_sm()
                                            .child(notice),
                                    )
                                }),
                        )
                        .child(list)
                        .child(footer),
                ),
        )
    }
}

fn keycap(el: Div, theme: Theme) -> Div {
    el.rounded(px(4.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .px(px(5.))
        .line_height(px(18.))
        .font_weight(FontWeight::NORMAL)
}

fn hint(key: &'static str, label: &'static str, theme: Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .mr_1()
        .child(keycap(div(), theme).child(key))
        .child(label)
}

fn command_icon(command: Command) -> &'static str {
    use Command::*;
    match command {
        Copy | CopyMedia | CopyWorkspace | ChooseWorkspace | ShelfAdd => assets::COPY_ICON,
        Cut => assets::CUT_ICON,
        Paste | ShelfPaste => assets::PASTE_ICON,
        Delete => assets::TRASH_ICON,
        Rename | Address => assets::RENAME_ICON,
        NewFolder => assets::NEW_FOLDER_ICON,
        OpenFolder | ChooseDestination | Parent => assets::FOLDER_ICON,
        Find | FindNext | FindPrevious | Look => assets::SEARCH_ICON,
        Terminal => assets::TERMINAL_ICON,
        ConnectServer | Saved => assets::RECONNECT_ICON,
        AiChat => assets::AI_ICON,
        History | Logs | Operations => assets::LOGS_ICON,
        SplitBelow => assets::SQUARE_HALF_BOTTOM_ICON,
        SplitRight | NarrowList | WidenList | TogglePreview => assets::SQUARE_HALF_ICON,
        _ => assets::CARET_RIGHT_ICON,
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
