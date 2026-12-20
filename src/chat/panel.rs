use super::*;
use electro_goose::assistant::Action;

impl Chat {
    pub(crate) fn panel(
        &self,
        workspace: &Tab,
        t: Theme,
        height: Pixels,
        scrollbar: &FileScrollbarDrag,
        cx: &mut Context<ExplorerShell>,
    ) -> impl IntoElement {
        let tab = workspace.id();
        let idle = matches!(self.phase, Phase::Idle);
        let ready = self.ready(&workspace.explorer);
        let provider = if self.provider.remote {
            "Remote"
        } else {
            "Local"
        };
        let model = self
            .selection
            .status()
            .unwrap_or_else(|| format!("AI chat · {provider} · {}", self.provider.model()));
        let mut header = div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .flex_none()
            .bg(t.background)
            .child(
                svg()
                    .path(assets::AI_ICON)
                    .size(px(16.))
                    .flex_none()
                    .text_color(t.accent),
            )
            .child(
                div()
                    .id("chat-model")
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .truncate()
                    .child(model.clone())
                    .tooltip(move |_, cx| {
                        cx.new(|_| TextTooltip {
                            text: model.clone().into(),
                            theme: t,
                        })
                        .into()
                    }),
            );
        if idle && ready {
            let label = if self.auto {
                "Auto-accept on"
            } else {
                "Auto-accept off"
            };
            let toggle = modal::action_button("chat-auto", label, t, self.auto.then_some(t.danger))
                .px_1()
                .h(px(26.))
                .text_size(px(12.));
            header = header.child(toggle.on_click(cx.listener(move |shell, _, window, cx| {
                if let Some(chat) = shell.chats.get_mut(&tab) && matches!(chat.phase, Phase::Idle) {
                    chat.auto = !chat.auto;
                    let notice = if chat.auto {
                        "Auto-accept is on for this chat. Scans share counts and byte totals with the provider. Direct deletions run without confirmation. Sharing filenames, renames and changes from intermediate lists still require review."
                    } else {
                        "Review each scan and file change before execution."
                    };
                    chat.say("Approvals", notice);
                    chat.input.read(cx).focus.focus(window);
                    cx.notify();
                }
            })));
        }
        if idle {
            header = header.child(
                modal::button("chat-clear", "Clear", t, false)
                    .px_1()
                    .h(px(26.))
                    .text_size(px(12.))
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if let Some(chat) = shell.chats.get_mut(&tab)
                            && matches!(chat.phase, Phase::Idle)
                        {
                            chat.messages.clear();
                            chat.previous = None;
                            chat.scroll = ScrollHandle::new();
                            chat.resume_draft(window, cx);
                        }
                    })),
            );
        }
        header = header.child(
            activity::panel_close("chat-close", "Close AI chat and discard conversation", t)
                .on_click(
                    cx.listener(move |shell, _, window, cx| shell.close_chat(tab, window, cx)),
                ),
        );
        let transcript = self.transcript(tab, t, cx);
        let mut panel = div()
            .id(("chat-panel", tab.value()))
            .debug_selector(move || format!("chat-panel-{}", tab.value()))
            .track_focus(&self.focus)
            .key_context("Chat")
            .h(height)
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(t.border)
            .bg(t.surface)
            .text_color(t.text)
            .text_size(px(t.font_size))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, _, window, cx| {
                    if let Some(chat) = shell.chats.get_mut(&tab) {
                        chat.selection = Default::default();
                        cx.notify();
                        chat.input.read(cx).focus.focus(window);
                    }
                    if shell.tabs.active_id() != Some(tab) {
                        shell.tabs.activate(tab);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            );
        let mut history = div()
            .id("chat-history")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(header)
            .child(transcript.min_h(px(48.)))
            .child(scrollbar.chat(tab, self.scroll.clone(), t));
        let actions = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_end()
                .gap_1()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(t.border)
                .bg(t.background)
        };
        let decision = match &self.phase {
            Phase::ShareNames(_) => Some(("Share filenames", false)),
            Phase::Review(_) => Some(("Approve scan", false)),
            Phase::Confirm(report) => {
                if report.request.action == Action::Delete {
                    Some(("Move to Trash", true))
                } else {
                    Some(("Rename files", false))
                }
            }
            _ => None,
        };
        if let Some((label, danger)) = decision {
            let count = match &self.phase {
                Phase::Confirm(report) => Some(if report.changes.len() == 1 {
                    "1 file".into()
                } else {
                    format!("{} files", report.changes.len())
                }),
                _ => None,
            };
            history = history.child(
                actions()
                    .when_some(count, |el, count| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(t.muted)
                                .child(count),
                        )
                    })
                    .child(
                        modal::button("chat-reject", "Reject", t, false)
                            .px_2()
                            .h(px(30.))
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                if let Some(chat) = shell.chats.get_mut(&tab) {
                                    chat.phase = Phase::Idle;
                                    chat.turn = None;
                                    chat.say("Cancelled", "No files changed.");
                                    chat.input.read(cx).focus.focus(window);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        modal::action_button(
                            "chat-approve",
                            label,
                            t,
                            Some(if danger { t.danger } else { t.accent }),
                        )
                        .px_2()
                        .h(px(30.))
                        .on_click(cx.listener(
                            move |shell, event: &gpui::ClickEvent, window, cx| {
                                // A double click on the scan must not approve its results.
                                if event.click_count() > 1 {
                                    return;
                                }
                                if let Some(chat) = shell.chats.get(&tab) {
                                    chat.input.read(cx).focus.focus(window);
                                }
                                shell.approve_chat(tab, cx);
                            },
                        )),
                    ),
            );
        }
        let status = match self.phase {
            Phase::Planning => Some("Choosing the next tool…"),
            Phase::Scanning => Some("Running the approved scan…"),
            Phase::Running => Some("Applying approved changes…"),
            Phase::Idle if !ready => Some("Open a loaded local folder to send a request."),
            _ => None,
        };
        if let Some(status) = status {
            history = history.child(
                div()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_color(t.muted)
                    .child(status),
            );
        }
        let send = modal::button("chat-send", "Send", t, true);
        panel = panel.child(history).child(
            actions()
                .child(div().flex_1().min_w_0().child(self.input.clone()))
                .child(if idle && ready {
                    send.on_click(
                        cx.listener(move |shell, _, window, cx| shell.send_chat(tab, window, cx)),
                    )
                } else {
                    send.opacity(0.45).cursor_default().tab_stop(false)
                }),
        );
        panel
            .on_action(cx.listener(move |shell, _: &ClosePalette, window, cx| {
                shell.toggle_chat(tab, window, cx)
            }))
            .on_action(cx.listener(move |shell, _: &Activate, window, cx| {
                if let Some(chat) = shell.chats.get_mut(&tab)
                    && chat.focus.is_focused(window)
                {
                    chat.resume_draft(window, cx);
                } else {
                    shell.send_chat(tab, window, cx)
                }
            }))
            .on_key_down(cx.listener(move |shell, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if let Some(chat) = shell.chats.get_mut(&tab)
                    && chat.transcript_key(key, window, cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if let Some(command) = shell.shortcuts.resolve(
                    key,
                    shell.media.active(),
                    shortcuts::shifted_period(cx),
                ) && matches!(
                    command,
                    Command::AiChat
                        | Command::NextTab
                        | Command::PreviousTab
                        | Command::NextWorkspace
                        | Command::PreviousWorkspace
                        | Command::OpenSettings
                        | Command::Palette
                        | Command::Terminal
                        | Command::Logs
                        | Command::Operations
                ) {
                    if !event.is_held {
                        shell.run_command(command, window, cx);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                match key.key.as_str() {
                    "tab" => {
                        if let Some(chat) = shell.chats.get_mut(&tab)
                            && chat.focus.is_focused(window)
                        {
                            chat.resume_draft(window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        if event.keystroke.modifiers.shift {
                            window.focus_prev();
                        } else {
                            window.focus_next();
                        }
                        if let Some(chat) = shell.chats.get(&tab)
                            && !chat.focus.contains_focused(window, cx)
                        {
                            shell.focus_workspace(tab, window, cx);
                        }
                    }
                    "pageup" | "pagedown" => {
                        if let Some(chat) = shell.chats.get(&tab) {
                            let mut offset = chat.scroll.offset();
                            offset.y += if event.keystroke.key == "pageup" {
                                px(120.)
                            } else {
                                px(-120.)
                            };
                            chat.scroll.set_offset(offset);
                            cx.notify();
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
    }
}
