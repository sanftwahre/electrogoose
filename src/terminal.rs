//! One persistent shell per workspace, independent of explorer navigation.
mod screen;
mod session;
mod ssh;

use super::*;
use gpui::{Keystroke, ScrollWheelEvent, Subscription, canvas};
use portable_pty::PtySize;
use session::Input;

enum InputSender {
    Local(std::sync::mpsc::SyncSender<Input>),
    Remote(tokio::sync::mpsc::Sender<Input>),
}

impl InputSender {
    fn try_send(&self, input: Input) -> Result<(), ()> {
        match self {
            Self::Local(tx) => tx.try_send(input).map_err(|_| ()),
            Self::Remote(tx) => tx.try_send(input).map_err(|_| ()),
        }
    }
}

pub(super) struct Terminal {
    pub open: bool,
    pub(super) focus: FocusHandle,
    parser: vt100::Parser,
    input: InputSender,
    scroll_remainder: f32,
    _events: Task<()>,
    _keys: Subscription,
}

impl ExplorerShell {
    pub(super) fn toggle_terminal(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.workspace(id) else {
            return;
        };
        let local_path = tab.explorer.path.clone();
        self.focus_workspace(id, window, cx);
        if let Some(term) = self.terminals.get_mut(&id) {
            term.open = !term.open;
            if term.open {
                term.focus.focus(window);
            }
            cx.notify();
            return;
        }
        let size = PtySize {
            rows: 12,
            cols: 80,
            ..Default::default()
        };
        let (input, output, context) = if let Some(state) = self.remote.state(id) {
            let Some(session) = self.remote.session(id) else {
                self.file_message(id, "Reconnect to open an SSH terminal".into(), cx);
                return;
            };
            let path = state.path.clone();
            let context = format!(
                "SSH terminal in {}",
                String::from_utf8_lossy(path.as_bytes())
            );
            let (input, output) = ssh::start(&self.runtime, session, path, size);
            (InputSender::Remote(input), output, context)
        } else {
            let context = format!("Could not open terminal in {}", local_path.display());
            match session::start(local_path, size) {
                Ok((input, output)) => (InputSender::Local(input), output, context),
                Err(error) => {
                    self.file_message(id, format!("{context} · {error}"), cx);
                    return;
                }
            }
        };
        let focus = cx.focus_handle();
        focus.focus(window);
        let keys = Terminal::bind_keys(id, focus.clone(), cx);
        let events = Terminal::read_output(id, context, output, window, cx);
        self.terminals.insert(
            id,
            Terminal {
                open: true,
                focus,
                input,
                parser: vt100::Parser::new(size.rows, size.cols, 3000),
                scroll_remainder: 0.,
                _events: events,
                _keys: keys,
            },
        );
        cx.notify();
    }
}

impl Terminal {
    fn bind_keys(id: TabId, target: FocusHandle, cx: &mut Context<ExplorerShell>) -> Subscription {
        // GPUI resolves actions (including Enter and Delete) before on_key_down.
        let handle = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            if !target.is_focused(window)
                || !event.context_stack.iter().any(|k| k.contains("Terminal"))
            {
                return;
            }
            let key = &event.keystroke;
            let m = key.modifiers;
            let paste = key.key == "v" && (m.platform || (m.control && m.shift));
            // Leave Ctrl editing keys (including Ctrl+W) with the shell. Only
            // explicit app shortcuts may cross out of a focused terminal.
            if m.platform && key.key == "q" && !m.shift && !m.alt && !m.control {
                cx.quit();
                return;
            }
            if m.secondary() && m.shift && key.key == "w" {
                return;
            }
            cx.stop_propagation();
            let _ = handle.update(cx, |shell, cx| {
                if let Some(command) =
                    shell
                        .shortcuts
                        .resolve(key, false, crate::shortcuts::shifted_period(cx))
                    && (command == Command::Terminal
                        || (m.control && key.key == "tab" || m.platform)
                            && matches!(
                                command,
                                Command::NewTab
                                    | Command::CloseTab
                                    | Command::RestoreTab
                                    | Command::NextTab
                                    | Command::PreviousTab
                                    | Command::NextWorkspace
                                    | Command::PreviousWorkspace
                                    | Command::OpenSettings
                                    | Command::Palette
                                    | Command::Shortcuts
                            ))
                {
                    shell.run_command(command, window, cx);
                    return;
                }
                if m.platform && !paste {
                    return;
                }
                let Some(term) = shell.terminals.get_mut(&id) else {
                    return;
                };
                let screen = term.parser.screen();
                let bytes = if paste {
                    cx.read_from_clipboard()
                        .and_then(|item| item.text())
                        .map(|text| {
                            if screen.bracketed_paste() {
                                format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
                            } else {
                                text
                            }
                        })
                } else {
                    encode(key, screen.application_cursor())
                };
                if let Some(bytes) = bytes {
                    term.parser.screen_mut().set_scrollback(0);
                    if term.input.try_send(Input::Bytes(bytes)).is_err() {
                        shell.file_message(id, "Terminal input unavailable".into(), cx);
                    }
                    cx.notify();
                }
            });
        })
    }

    fn read_output(
        id: TabId,
        context: String,
        output: async_channel::Receiver<session::Output>,
        window: &Window,
        cx: &mut Context<ExplorerShell>,
    ) -> Task<()> {
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let mut failure = None;
            let mut processed = 0;
            while let Ok(chunk) = output.recv().await {
                let bytes = match chunk {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        failure = Some(error);
                        break;
                    }
                };
                if this
                    .update(cx, |shell, cx| {
                        if let Some(term) = shell.terminals.get_mut(&id) {
                            term.parser.process(&bytes);
                            if term.open {
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    return;
                }
                // A continuously readable PTY must yield to paint and keyboard events.
                processed += bytes.len();
                if processed >= 32768 {
                    processed = 0;
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(4))
                        .await;
                }
            }
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |shell, cx| {
                    if let Some(term) = shell.terminals.remove(&id)
                        && term.focus.is_focused(window)
                    {
                        shell.focus_workspace(id, window, cx);
                    }
                    let message = match failure {
                        Some(error) => format!("{context} · {error}"),
                        None => "Terminal session ended".into(),
                    };
                    shell.file_message(id, message, cx);
                });
            });
        })
    }

    pub fn panel(
        &self,
        id: TabId,
        theme: Theme,
        height: Pixels,
        cx: &mut Context<ExplorerShell>,
    ) -> impl IntoElement {
        let view = cx.weak_entity();
        let screen = self.parser.screen();
        let current = screen.size();
        let focus = self.focus.clone();
        let measure = canvas(
            move |bounds, _, cx| {
                // vt100 0.16 can underflow when wrapping text in a one-row grid.
                let rows = (bounds.size.height / px(18.)).floor().max(2.) as u16;
                let cols = (bounds.size.width / px(8.)).floor().max(2.) as u16;
                if current != (rows, cols) {
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |shell, cx| {
                            if let Some(term) = shell.terminals.get_mut(&id) {
                                let size = PtySize {
                                    rows,
                                    cols,
                                    ..Default::default()
                                };
                                if term.input.try_send(Input::Resize(size)).is_ok() {
                                    term.parser.screen_mut().set_size(rows, cols);
                                    cx.notify();
                                }
                            }
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id(("terminal-panel", id.value()))
            .debug_selector(move || format!("terminal-panel-{}", id.value()))
            .track_focus(&self.focus)
            .key_context("Terminal")
            .h(height)
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme.border)
            .focus(move |style| style.border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, _, window, cx| {
                    shell.focus_workspace(id, window, cx);
                    focus.focus(window);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .bg(theme.background)
                    .text_color(theme.muted)
                    .child(match self.input {
                        InputSender::Remote(_) => "SSH terminal",
                        InputSender::Local(_) => "Terminal",
                    })
                    .child(
                        div()
                            .id("close")
                            .cursor_pointer()
                            .hover(move |el| el.text_color(theme.danger))
                            .debug_selector(move || format!("close-terminal-{}", id.value()))
                            .child("Close")
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.terminals.remove(&id);
                                shell.focus_workspace(id, window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(gpui::rgb(0x161b22))
                    .px_2()
                    .py_1()
                    .on_scroll_wheel(cx.listener(move |shell, event: &ScrollWheelEvent, _, cx| {
                        if let Some(term) = shell.terminals.get_mut(&id) {
                            let screen = term.parser.screen_mut();
                            term.scroll_remainder += event.delta.pixel_delta(px(18.)).y / px(18.);
                            let delta = term.scroll_remainder.trunc();
                            term.scroll_remainder -= delta;
                            screen.set_scrollback(
                                screen.scrollback().saturating_add_signed(delta as isize),
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .overflow_hidden()
                            .child(measure)
                            .child(screen::render(screen)),
                    ),
            )
    }
}

fn encode(key: &Keystroke, application: bool) -> Option<String> {
    let m = key.modifiers;
    let name = key.key.as_str();
    let bytes = match name {
        "enter" => "\r",
        "tab" if m.shift => "\x1b[Z",
        "tab" => "\t",
        "backspace" => "\x7f",
        "escape" => "\x1b",
        "delete" => "\x1b[3~",
        "pageup" => "\x1b[5~",
        "pagedown" => "\x1b[6~",
        "up" | "down" | "right" | "left" | "home" | "end" => {
            let code = match name {
                "up" => "A",
                "down" => "B",
                "right" => "C",
                "left" => "D",
                "home" => "H",
                _ => "F",
            };
            return Some(format!("\x1b{}{code}", if application { "O" } else { "[" }));
        }
        "space" if m.control => "\0",
        "space" => " ",
        _ if m.control => {
            let byte = name.as_bytes().first()?.to_ascii_uppercase();
            return (name.len() == 1 && (b'@'..=b'_').contains(&byte))
                .then(|| char::from(byte & 31).to_string());
        }
        _ => key
            .key_char
            .as_deref()
            .or_else(|| (name.chars().count() == 1).then_some(name))?,
    };
    Some(if m.alt {
        format!("\x1b{bytes}")
    } else {
        bytes.into()
    })
}

#[cfg(all(test, target_os = "macos"))]
impl Terminal {
    pub(super) fn contents(&self) -> String {
        self.parser.screen().contents()
    }

    pub(super) fn size(&self) -> (u16, u16) {
        self.parser.screen().size()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_control_and_cursor_sequences() {
        for (key, application, expected) in [
            ("ctrl-c", false, "\x03"),
            ("ctrl-d", false, "\x04"),
            ("up", false, "\x1b[A"),
            ("left", true, "\x1bOD"),
            ("enter", false, "\r"),
            ("backspace", false, "\x7f"),
        ] {
            assert_eq!(
                encode(&Keystroke::parse(key).unwrap(), application).as_deref(),
                Some(expected)
            );
        }
    }
}
