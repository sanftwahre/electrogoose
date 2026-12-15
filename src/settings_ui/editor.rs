//! A shortcut draft is committed separately so editing it never saves appearance changes.
use super::*;
use crate::shortcuts::Shortcuts;
use gpui::Keystroke;

pub(super) struct Editor {
    draft: Shortcuts,
    pub(super) standalone: bool,
    selected: usize,
    query: String,
    visible: Vec<Command>,
    scroll: ScrollHandle,
    recording: bool,
    pub(super) error: Option<String>,
}

impl ExplorerShell {
    pub(crate) fn open_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let standalone = self.preferences.is_none();
        if standalone {
            self.open_settings(&OpenSettings, window, cx);
        }
        if let Some(page) = &mut self.preferences
            && !page.saving
            && page.editor.is_none()
        {
            page.editor = Some(Editor::new(self.shortcuts.clone(), standalone));
            cx.notify();
        }
    }

    pub(super) fn save_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences else {
            return;
        };
        let Some(editor) = &mut page.editor else {
            return;
        };
        if page.saving {
            return;
        }
        if editor.draft == self.shortcuts {
            self.close_settings(window, cx);
            return;
        }
        let Some(file) = self.shortcut_file.clone() else {
            editor.error = Some(
                "Could not load ~/.eg/shortcuts.json. Check the file and restart elgo.".into(),
            );
            cx.notify();
            return;
        };
        page.saving = true;
        editor.recording = false;
        editor.error = None;
        cx.notify();
        let draft = editor.draft.clone();
        let save = cx
            .background_executor()
            .spawn(async move { file.save(&draft) });
        cx.spawn_in(window, async move |this, cx| {
            let result = save.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(page) = &mut this.preferences else {
                    return;
                };
                let Some(editor) = &mut page.editor else {
                    return;
                };
                page.saving = false;
                match result {
                    Ok(file) => {
                        this.shortcut_file = Some(file);
                        this.shortcuts = editor.draft.clone();
                        crate::apply_shortcuts(&this.shortcuts, cx);
                        this.close_settings(window, cx);
                    }
                    Err(error) => {
                        editor.error =
                            Some(format!("Could not save ~/.eg/shortcuts.json · {error}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn edit_shortcut(&mut self, index: usize, edit: Edit, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.preferences
            && !page.saving
            && let Some(editor) = &mut page.editor
        {
            editor.selected = index;
            editor.edit(edit);
            cx.notify();
        }
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Record,
    Clear,
    Reset,
}

impl Editor {
    fn new(draft: Shortcuts, standalone: bool) -> Self {
        Self {
            draft,
            standalone,
            selected: 0,
            query: String::new(),
            visible: Shortcuts::commands().collect(),
            scroll: ScrollHandle::new(),
            recording: false,
            error: None,
        }
    }

    // Rebuild only when the query changes so reassigning the key used to find
    // a command keeps that row visible and selected for reset or further edits.
    fn refilter(&mut self) {
        self.visible = Shortcuts::commands()
            .filter(|&command| {
                let text =
                    format!("{} {}", command.label(), self.draft.label(command)).to_lowercase();
                self.query
                    .split_whitespace()
                    .all(|word| text.contains(word))
            })
            .collect();
        self.selected = 0;
        self.error = None;
        self.scroll.set_offset(Point::default());
    }

    fn current(&self) -> Option<Command> {
        self.visible.get(self.selected).copied()
    }

    fn edit(&mut self, edit: Edit) {
        let Some(command) = self.current() else {
            return;
        };
        self.recording = matches!(edit, Edit::Record);
        self.error = None;
        match edit {
            Edit::Record => self.scroll.scroll_to_item(self.selected),
            Edit::Clear => self.draft.clear(command),
            Edit::Reset => self.error = self.draft.reset(command).err(),
        }
    }

    pub(super) fn record(&mut self) {
        if !self.recording {
            self.edit(Edit::Record);
        }
    }

    pub(super) fn cancel_recording(&mut self) -> bool {
        if self.recording {
            self.recording = false;
            self.error = None;
            return true;
        }
        false
    }

    /// Returns true for the editor's save accelerator outside capture.
    pub(super) fn key(&mut self, key: &Keystroke, shifted_period: Option<char>) -> bool {
        if self.recording {
            if let Some(command) = self.current() {
                let key = self.draft.event_key(key, shifted_period);
                self.error = self.draft.assign(command, &key).err();
                self.recording = self.error.is_some();
            }
            return false;
        }
        let m = key.modifiers;
        match key.key.as_str() {
            "s" if m == gpui::Modifiers::secondary_key() => return true,
            "r" if m == gpui::Modifiers::secondary_key() => self.edit(Edit::Reset),
            "backspace" if m == gpui::Modifiers::secondary_key() => self.edit(Edit::Clear),
            _ if m.platform || m.control || m.alt => {}
            "delete" => self.edit(Edit::Clear),
            "space" if self.query.is_empty() => self.record(),
            "tab" | "up" | "down" => {
                let n = self.visible.len().max(1);
                let back = key.key == "up" || (key.key == "tab" && m.shift);
                self.selected = (self.selected + if back { n - 1 } else { 1 }) % n;
                self.scroll.scroll_to_item(self.selected);
                self.error = None;
            }
            _ => {
                match key.key.as_str() {
                    "backspace" => {
                        self.query.pop();
                    }
                    "space" => self.query.push(' '),
                    _ => {
                        let text = key.key_char.as_deref().unwrap_or(&key.key);
                        if text.chars().count() != 1 || text.chars().any(char::is_control) {
                            return false;
                        }
                        self.query.push_str(&text.to_lowercase());
                    }
                }
                self.refilter();
            }
        }
        false
    }

    pub(super) fn hint(&self) -> &'static str {
        if self.recording {
            "Press a shortcut or Esc to stop recording"
        } else if cfg!(target_os = "macos") {
            "Enter to record    ⌘⌫ to clear    ⌘R to reset    ⌘S to save"
        } else {
            "Enter to record    Delete to clear    Ctrl+R to reset    Ctrl+S to save"
        }
    }

    pub(super) fn body(&self, t: Theme, cx: &mut Context<ExplorerShell>) -> AnyElement {
        let mut rows = div()
            .id("shortcut-rows")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .px_4()
            .pb_4();
        let defaults = Shortcuts::default();
        for (index, &command) in self.visible.iter().enumerate() {
            let selected = index == self.selected;
            let capture = selected && self.recording;
            let label = self.draft.label(command);
            let action = |name: &'static str, edit: Edit| {
                div()
                    .id((name, index))
                    .cursor_pointer()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .text_size(px(t.font_size))
                    .text_color(t.muted)
                    .hover(move |el| el.bg(t.surface).text_color(t.text))
                    .child(name)
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.edit_shortcut(index, edit, cx);
                        cx.stop_propagation();
                    }))
            };
            let changed = self.draft.changed(command);
            rows = rows.child(
                div()
                    .id(("shortcut", index))
                    .debug_selector(move || format!("shortcut-{}", command.label()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .when(selected, |el| el.bg(t.selected).border_color(t.accent))
                    .when(!selected, |el| el.hover(move |el| el.bg(t.elevated)))
                    .child(div().flex_1().min_w_0().child(command.label()).when(
                        changed || selected,
                        |el| {
                            let mut detail =
                                match (command.in_mode(false), command.in_mode(true)) {
                                    (true, true) => "Browsing and Media Mode",
                                    (true, false) => "Browsing",
                                    _ => "Media Mode",
                                }
                                .to_owned();
                            if changed {
                                let default = defaults.label(command);
                                if default.is_empty() {
                                    detail.push_str(" · Custom shortcut");
                                } else {
                                    detail.push_str(&format!(" · Default {default}"));
                                }
                            }
                            el.child(div().text_size(px(12.)).text_color(t.muted).child(detail))
                        },
                    ))
                    .when(changed, |el| el.child(action("Reset", Edit::Reset)))
                    .when(selected && !label.is_empty(), |el| {
                        el.child(action("Clear", Edit::Clear))
                    })
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface)
                            .text_color(t.text)
                            .when(capture, |el| el.bg(t.accent).text_color(t.surface))
                            .child(if capture {
                                "Press keys…".into()
                            } else if label.is_empty() {
                                "Unassigned".into()
                            } else {
                                label
                            }),
                    )
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        shell.edit_shortcut(index, Edit::Record, cx)
                    })),
            );
        }
        if self.current().is_none() {
            rows = rows.child(
                div()
                    .px_2()
                    .py_4()
                    .text_color(t.muted)
                    .child("No matching commands. Press Backspace to edit the filter."),
            );
        }
        div()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_shrink_0()
                    .px_6()
                    .py_3()
                    .text_color(t.muted)
                    .truncate()
                    .child(if self.query.is_empty() {
                        "Type a command or key to filter, such as F8".into()
                    } else {
                        format!("Filter · {}", self.query)
                    }),
            )
            .child(rows)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(editor: &mut Editor, key: &str) -> bool {
        editor.key(&Keystroke::parse(key).unwrap(), None)
    }

    #[test]
    fn rejects_conflicts_without_applying_or_leaving_capture() {
        let mut editor = Editor::new(Shortcuts::default(), false);
        editor.query = "new workspace".into();
        editor.refilter();
        assert_eq!(editor.current(), Some(Command::NewTab));
        editor.record();
        press(&mut editor, "secondary-w");
        assert!(editor.error.is_some());
        assert_eq!(editor.draft, Shortcuts::default());
        assert!(editor.cancel_recording());
        assert!(editor.error.is_none());
        assert!(!editor.cancel_recording());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn recording_swiss_shift_period_detects_the_hidden_files_binding() {
        let mut editor = Editor::new(Shortcuts::default(), false);
        editor.record();
        editor.key(&Keystroke::parse("cmd-:").unwrap(), Some(':'));
        assert!(
            editor
                .error
                .unwrap()
                .contains(Command::ToggleHidden.label())
        );
        assert_eq!(editor.draft, Shortcuts::default());
    }

    #[test]
    fn finds_shared_keys_in_both_modes_and_keeps_the_edited_row_selected() {
        let mut editor = Editor::new(Shortcuts::default(), false);
        press(&mut editor, "f");
        press(&mut editor, "8");
        assert!(editor.visible.contains(&Command::CopyWorkspace));
        assert!(editor.visible.contains(&Command::CopyMedia));
        press(&mut editor, "up");
        assert_eq!(editor.current(), Some(Command::CopyMedia));
        press(&mut editor, "delete");
        assert_eq!(editor.current(), Some(Command::CopyMedia));
        assert!(editor.draft.label(Command::CopyMedia).is_empty());
    }

    #[test]
    fn filters_navigates_and_resets_the_selected_binding() {
        let mut editor = Editor::new(Shortcuts::default(), false);
        for key in ["s", "e", "l", "e", "c", "t", "space", "a", "l", "l"] {
            press(&mut editor, key);
        }
        assert_eq!(editor.current(), Some(Command::SelectAll));
        press(&mut editor, "z");
        press(&mut editor, "up");
        editor.record();
        assert!(!editor.recording);
        assert!(editor.current().is_none());
        press(&mut editor, "backspace");
        press(&mut editor, "delete");
        assert!(editor.draft.label(Command::SelectAll).is_empty());
        press(&mut editor, "secondary-r");
        assert_eq!(editor.draft, Shortcuts::default());
        assert!(press(&mut editor, "secondary-s"));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn failed_save_keeps_bindings_live_and_draft_editable(cx: &mut gpui::TestAppContext) {
        use crate::file_interaction_tests::{open_workspaces, wait_for};
        let runtime = build_runtime().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        let (file, _) = ShortcutFile::open(path).unwrap();
        let (view, cx, _, _) = open_workspaces(cx, &runtime, path, path, true);
        cx.update(|_, cx| view.update(cx, |shell, _| shell.shortcut_file = Some(file)));
        cx.simulate_keystrokes("cmd-alt-k f o c u s space r i g h t");
        cx.simulate_resize(size(px(480.), px(360.)));
        let row = cx.debug_bounds("shortcut-Focus Workspace Right").unwrap();
        let save = cx.debug_bounds("save-shortcuts").unwrap();
        assert!(row.bottom() <= save.top());
        assert!(save.bottom() <= px(360.));
        cx.simulate_click(row.center(), gpui::Modifiers::none());
        cx.simulate_keystrokes("cmd-shift-j");
        let external = path.join("shortcuts.json");
        std::fs::write(&external, "{}").unwrap();
        cx.simulate_keystrokes("cmd-s");
        wait_for(cx, &view, |shell| {
            shell
                .preferences
                .as_ref()
                .and_then(|page| page.editor.as_ref())
                .is_some_and(|editor| {
                    editor.error.is_some() && editor.draft.changed(Command::FocusRight)
                })
        });
        assert_eq!(std::fs::read_to_string(external).unwrap(), "{}");
        cx.simulate_keystrokes("escape");
        cx.cx.read(|cx| {
            let shell = view.read(cx);
            assert!(shell.preferences.is_none());
            assert_eq!(shell.shortcuts, Shortcuts::default());
        });
    }
}
