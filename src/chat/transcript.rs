use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Selection {
    items: BTreeSet<usize>,
    anchor: usize,
    cursor: usize,
    copied: bool,
}

impl Selection {
    fn select(&mut self, index: usize, extend: bool, toggle: bool) {
        self.copied = false;
        self.cursor = index;
        if extend && !self.items.is_empty() {
            self.items = (self.anchor.min(index)..=self.anchor.max(index)).collect();
        } else {
            self.anchor = index;
            if !toggle {
                self.items.clear();
            }
            if !self.items.insert(index) {
                self.items.remove(&index);
            }
        }
    }

    pub(super) fn status(&self) -> Option<String> {
        let count = self.items.len();
        let shortcut = if cfg!(target_os = "macos") {
            "⌘C"
        } else {
            "Ctrl+C"
        };
        match count {
            0 => None,
            _ if self.copied => Some(format!(
                "Copied {count} {}",
                if count == 1 { "message" } else { "messages" }
            )),
            _ => Some(format!(
                "{count} selected · {shortcut} or right-click to copy"
            )),
        }
    }
}

impl Chat {
    fn copy_selection(&mut self, cx: &mut Context<ExplorerShell>) {
        let items = &self.selection.items;
        if items.is_empty() {
            return;
        }
        let mut text = String::new();
        for &index in items {
            let (author, body) = &self.messages[index];
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            if items.len() > 1 {
                text.push_str(author);
                text.push_str(": ");
            }
            text.push_str(body);
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.selection.copied = true;
    }

    pub(super) fn resume_draft(&mut self, window: &mut Window, cx: &mut Context<ExplorerShell>) {
        self.selection = Selection::default();
        self.input.read(cx).focus.focus(window);
        cx.notify();
    }

    pub(super) fn transcript_key(
        &mut self,
        key: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<ExplorerShell>,
    ) -> bool {
        let focused = self.focus.is_focused(window);
        let input = self.input.read(cx);
        let m = key.modifiers;
        let from_draft = input.focus.is_focused(window)
            && !input.is_composing()
            && key.key == "up"
            && m == gpui::Modifiers::none();
        if self.messages.is_empty() || (!focused && !from_draft) {
            return false;
        }
        let last = self.messages.len() - 1;
        match key.key.as_str() {
            "c" if m.secondary() => self.copy_selection(cx),
            "a" if m.secondary() => {
                self.selection.select(0, false, false);
                self.selection.select(last, true, false);
            }
            "up" | "down" if !m.secondary() && !m.alt => {
                let index = if !focused {
                    last
                } else if key.key == "up" {
                    self.selection.cursor.saturating_sub(1)
                } else if self.selection.cursor == last && !m.shift {
                    self.resume_draft(window, cx);
                    return true;
                } else {
                    (self.selection.cursor + 1).min(last)
                };
                self.selection.select(index, m.shift, false);
                self.focus.focus(window);
                self.scroll.scroll_to_item(index);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn transcript(
        &self,
        tab: TabId,
        t: Theme,
        cx: &mut Context<ExplorerShell>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id("chat-transcript")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .flex_1()
            .px_3()
            .when(!self.messages.is_empty(), |el| el.py_1())
            .children(self.messages.iter().enumerate().map(|(i, (author, body))| {
                let mine = *author == "You";
                let folder = *author == "Folder";
                let selected = self.selection.items.contains(&i);
                let background = if mine {
                    t.selected
                } else if folder {
                    t.surface
                } else {
                    t.elevated
                };
                let handle = |copy: bool| {
                    cx.listener(move |shell, event: &MouseDownEvent, window, cx| {
                        if shell.tabs.active_id() != Some(tab) {
                            shell.tabs.activate(tab);
                        }
                        if let Some(chat) = shell.chats.get_mut(&tab) {
                            chat.focus.focus(window);
                            if !copy || !chat.selection.items.contains(&i) {
                                chat.selection.select(
                                    i,
                                    !copy && event.modifiers.shift,
                                    !copy && event.modifiers.secondary(),
                                );
                            }
                            if copy {
                                chat.copy_selection(cx);
                            } else if chat.selection.items.is_empty() {
                                chat.resume_draft(window, cx);
                            }
                            cx.notify();
                        }
                        cx.stop_propagation();
                    })
                };
                div()
                    .flex()
                    .py_1()
                    .when(mine, |el| el.justify_end())
                    .when(folder, |el| el.justify_center())
                    .child(
                        div()
                            .id(("chat-message", i))
                            .debug_selector(move || format!("chat-message-{i}"))
                            .max_w(relative(if folder { 1. } else { 0.86 }))
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .rounded_lg()
                            .bg(background)
                            .border_1()
                            .border_color(if selected { t.accent } else { background })
                            .when(!selected, |el| {
                                el.hover(|style| style.border_color(t.divider))
                            })
                            .cursor_pointer()
                            .tooltip(move |_, cx| {
                                cx.new(|_| TextTooltip {
                                    text: "Click to select · Shift-click for a range · Right-click to copy".into(),
                                    theme: t,
                                }).into()
                            })
                            .on_mouse_down(MouseButton::Left, handle(false))
                            .on_mouse_down(MouseButton::Right, handle(true))
                            .when(folder, |el| el.text_size(px(12.)).text_color(t.muted))
                            .when(!folder && !mine && *author != "Assistant", |el| {
                                el.child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(if author.ends_with("failed") {
                                            t.danger
                                        } else {
                                            t.muted
                                        })
                                        .child(*author),
                                )
                            })
                            .child(body.clone()),
                    )
            }))
    }
}
