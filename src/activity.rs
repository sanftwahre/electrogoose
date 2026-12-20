//! Session-only activity and controls for each explorer workspace.
use super::*;
use chrono::{Local, NaiveTime};
use gpui::SharedString;
use std::collections::VecDeque;

pub(super) const LIMIT: usize = 200;

pub(super) struct LogEntry {
    time: SharedString,
    pub message: SharedString,
}

#[derive(Default)]
pub(super) struct Log {
    pub open: bool,
    pub entries: VecDeque<LogEntry>,
}

impl Log {
    pub fn push(&mut self, message: String) {
        self.push_at(Local::now().time(), message);
    }

    fn push_at(&mut self, time: NaiveTime, message: String) {
        if self.entries.len() == LIMIT {
            self.entries.pop_back();
        }
        self.entries.push_front(LogEntry {
            time: time.format("%H:%M:%S").to_string().into(),
            message: message.into(),
        });
    }

    pub fn panel(&self, id: TabId, theme: Theme, height: Pixels) -> impl IntoElement {
        let row = || div().flex().items_start().gap_2().px_3().py_1();
        let time_column = || {
            explorer_view::numeric(div())
                .w(px(theme.font_size * 5.))
                .flex_shrink_0()
                .text_color(theme.muted)
        };
        div()
            .id(("activity", id.value()))
            .debug_selector(move || format!("activity-{}", id.value()))
            .h(height)
            .min_h_0()
            .overflow_hidden()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(theme.font_size - 1.))
            .text_color(theme.text)
            .flex()
            .flex_col()
            .child(
                row()
                    .bg(theme.background)
                    .text_color(theme.muted)
                    .child(time_column().child("Time"))
                    .child("Workspace logs"),
            )
            .child(
                div()
                    .id("entries")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.entries.is_empty(), |el| {
                        el.child(row().child(time_column()).child("No operations yet"))
                    })
                    .children(self.entries.iter().enumerate().map(|(index, entry)| {
                        row()
                            .border_b_1()
                            .border_color(theme.border)
                            .child(
                                time_column()
                                    .debug_selector(move || {
                                        format!("log-time-{}-{index}", id.value())
                                    })
                                    .child(entry.time.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .debug_selector(move || {
                                        format!("log-message-{}-{index}", id.value())
                                    })
                                    .child(entry.message.clone()),
                            )
                    })),
            )
    }
}

impl ExplorerShell {
    pub(super) fn log_listing(&mut self, id: TabId) {
        let Some(tab) = self.workspace(id) else {
            return;
        };
        let path = tab.explorer.path.display();
        let message = match &tab.explorer.listing {
            Listing::Ready {
                warning: Some(warning),
                ..
            } => format!("Loaded {path} · {warning}"),
            Listing::Ready { .. } => format!("Loaded {path}"),
            Listing::Error(error) => format!("Could not load {path} · {error}"),
            _ => return,
        };
        self.files.log_mut(id).push(message);
    }

    pub(super) fn toggle_log(&mut self, id: TabId, cx: &mut Context<Self>) {
        let log = self.files.log_mut(id);
        log.open = !log.open;
        cx.notify();
    }

    pub(super) fn status_controls(&self, id: TabId, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let open = self.files.log(id).is_some_and(|log| log.open);
        let chat_open = self.chats.get(&id).is_some_and(|chat| chat.open);
        let terminal_open = self.terminals.get(&id).is_some_and(|t| t.open);
        let button =
            move |key: &'static str, icon: &'static str, label: &'static str, active: bool| {
                div()
                    .id((key, id.value()))
                    .group(key)
                    .debug_selector(move || format!("{key}-{}", id.value()))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(active, |el| el.bg(theme.selected))
                    .hover(move |el| el.bg(theme.elevated))
                    .tooltip(move |_, cx| {
                        cx.new(|_| TextTooltip {
                            text: label.into(),
                            theme,
                        })
                        .into()
                    })
                    .child(status_icon(key, icon, active, theme))
            };
        div()
            .flex()
            .flex_shrink_0()
            .gap_1()
            .pl_2()
            .child(self.operations_button(id, cx))
            .child(
                button(
                    "ai-chat",
                    assets::AI_ICON,
                    if chat_open {
                        "Hide AI chat"
                    } else {
                        "Show AI chat"
                    },
                    chat_open,
                )
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_chat(id, window, cx))),
            )
            .child(
                button(
                    "logs",
                    assets::LOGS_ICON,
                    if open {
                        "Hide workspace logs"
                    } else {
                        "Show workspace logs"
                    },
                    open,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_log(id, cx))),
            )
            .child(
                button(
                    "terminal",
                    assets::TERMINAL_ICON,
                    if terminal_open {
                        "Hide terminal"
                    } else if self.terminals.contains_key(&id) {
                        "Show terminal"
                    } else {
                        match self.remote.state(id).map(|state| &state.listing) {
                            Some(RemoteListing::Disconnected) => "Reconnect to open a terminal",
                            Some(_) => "Open SSH terminal here",
                            None => "Open terminal here",
                        }
                    },
                    terminal_open,
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.toggle_terminal(id, window, cx)),
                ),
            )
    }
}

pub(super) fn panel_close(
    id: &'static str,
    label: &'static str,
    theme: Theme,
) -> gpui::Stateful<gpui::Div> {
    modal::control(id, theme)
        .debug_selector(move || id.into())
        .flex_none()
        .size(px(26.))
        .tooltip(move |_, cx| {
            cx.new(|_| TextTooltip {
                text: label.into(),
                theme,
            })
            .into()
        })
        .child(
            svg()
                .path(assets::CLOSE_TAB_ICON)
                .size(px(17.))
                .text_color(theme.text),
        )
}

fn status_icon(key: &'static str, icon: &'static str, active: bool, theme: Theme) -> gpui::Svg {
    // GPUI only paints an SVG when the element itself has a color.
    svg()
        .path(icon)
        .debug_selector(move || format!("{key}-icon"))
        .size(px(16.))
        .text_color(if active { theme.accent } else { theme.muted })
        .group_hover(key, move |style| style.text_color(theme.text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn idle_status_icons_match_and_stay_centered(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (_view, cx, _, _) = crate::file_interaction_tests::open_workspaces(
            cx,
            &runtime,
            dir.path(),
            dir.path(),
            false,
        );
        for (key, control) in [
            ("operations-icon", "operations-1"),
            ("ai-chat-icon", "ai-chat-1"),
            ("logs-icon", "logs-1"),
            ("terminal-icon", "terminal-1"),
        ] {
            let icon = cx.debug_bounds(key).unwrap();
            let button = cx.debug_bounds(control).unwrap();
            assert_eq!(icon.size, size(px(16.), px(16.)), "{key}");
            assert_eq!(icon.center(), button.center());
            assert_eq!(button.size, size(px(24.), px(24.)));
        }
    }

    #[test]
    fn status_icons_have_a_visible_color_before_hover() {
        let theme = Theme::default();
        for (key, path, active) in [
            ("ai-chat", assets::AI_ICON, false),
            ("ai-chat", assets::AI_ICON, true),
            ("logs", assets::LOGS_ICON, false),
            ("logs", assets::LOGS_ICON, true),
            ("terminal", assets::TERMINAL_ICON, false),
        ] {
            let mut icon = status_icon(key, path, active, theme);
            let color = icon
                .style()
                .text
                .as_ref()
                .and_then(|text| text.color)
                .expect("SVG requires an explicit color");
            assert!(color.a > 0.);
            assert_ne!(
                color,
                if active {
                    theme.selected
                } else {
                    theme.background
                }
            );
        }
    }

    #[test]
    fn log_preserves_message_times_across_midnight() {
        let mut log = Log::default();
        log.push_at(NaiveTime::from_hms_opt(23, 59, 59).unwrap(), "First".into());
        log.push_at(NaiveTime::from_hms_opt(0, 1, 2).unwrap(), "Second".into());

        assert_eq!(log.entries[0].time.as_ref(), "00:01:02");
        assert_eq!(log.entries[0].message.as_ref(), "Second");
        assert_eq!(log.entries[1].time.as_ref(), "23:59:59");
        assert_eq!(log.entries[1].message.as_ref(), "First");
    }

    #[test]
    fn log_keeps_recent_operations_in_reverse_order() {
        let mut log = Log::default();
        for i in 0..=LIMIT {
            log.push(i.to_string());
        }
        assert_eq!(log.entries.len(), LIMIT);
        assert_eq!(log.entries[0].message.as_ref(), LIMIT.to_string());
        assert_eq!(log.entries[LIMIT - 1].message.as_ref(), "1");
    }
}
