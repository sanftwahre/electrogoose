//! A focused settings page. Only appearance previews use the unsaved draft.
mod editor;
mod json_file;
mod providers;
use editor::Editor;
pub(crate) use json_file::JsonFile;
pub(crate) type ShortcutFile = JsonFile;

use super::*;
use electro_goose::settings::{Appearance, Density, FontFamily, FontSize};
use gpui::{Div, Stateful};

pub(super) fn family(settings: Settings, plex_available: bool) -> Option<&'static str> {
    match settings.font_family {
        FontFamily::Plex if plex_available => Some("IBM Plex Sans"),
        FontFamily::Mono if cfg!(target_os = "macos") => Some("Menlo"),
        FontFamily::Mono if cfg!(windows) => Some("Consolas"),
        FontFamily::Mono => Some("monospace"),
        _ => None,
    }
}

pub(super) struct Preferences {
    pub draft: Settings,
    editor: Option<Editor>,
    providers: Option<providers::Providers>,
    selected: usize,
    scroll: ScrollHandle,
    saving: bool,
    error: Option<String>,
}

impl ExplorerShell {
    pub(super) fn open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files.dialog_open()
            || self.remote.dialog_open()
            || cx.has_active_drag()
            || self.preferences.is_some()
        {
            return;
        }
        self.dismiss_palette(window, cx);
        self.files.dismiss_menu();
        self.dismiss_media_context();
        self.tab_menu = None;
        self.new_workspace_menu = None;
        // A merge control can disappear when JSON output is disabled.
        self.previous_focus = self
            .tabs
            .active_id()
            .and_then(|id| self.media.role(id))
            .map(|role| self.media.focus(role).clone())
            .or_else(|| window.focused(cx));
        self.preferences = Some(Preferences {
            draft: self.tabs.settings(),
            editor: None,
            providers: None,
            selected: 2, // Theme, directly below the shortcut editor link.
            scroll: ScrollHandle::new(),
            saving: false,
            error: None,
        });
        self.settings_focus.focus(window);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences else {
            return;
        };
        if page.saving {
            return;
        }
        if page.providers.take().is_some() {
            self.settings_focus.focus(window);
            cx.notify();
            return;
        }
        if page.editor.take().is_some_and(|editor| !editor.standalone) {
            cx.notify();
            return;
        }
        self.preferences = None;
        self.previous_focus
            .take()
            .unwrap_or_else(|| self.focus.clone())
            .focus(window);
        cx.notify();
    }

    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences else {
            return;
        };
        if page.saving {
            return;
        }
        if page.providers.is_some() {
            self.save_providers(window, cx);
            return;
        }
        if page.editor.is_some() {
            self.save_shortcuts(window, cx);
            return;
        }
        let draft = page.draft;
        if draft == self.tabs.settings() {
            self.close_settings(window, cx);
            return;
        }
        let Some(file) = self.settings_file.clone() else {
            page.error =
                Some("Could not load ~/.eg/config.yml. Check the file and restart Elgo.".into());
            cx.notify();
            return;
        };
        page.saving = true;
        page.error = None;
        cx.notify();
        let save = cx
            .background_executor()
            .spawn(async move { file.save(draft) });
        cx.spawn_in(window, async move |this, cx| {
            let result = save.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(page) = &mut this.preferences else {
                    return;
                };
                page.saving = false;
                match result {
                    Ok(file) => {
                        this.settings_file = Some(file);
                        this.tabs.set_defaults(draft);
                        this.media.update_defaults(draft);
                        this.close_settings(window, cx);
                    }
                    Err(error) => {
                        page.error = Some(format!("Could not save ~/.eg/config.yml · {error}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn activate_setting(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences else {
            return;
        };
        if page.saving {
            return;
        }
        if let Some(editor) = &mut page.editor {
            editor.record();
            cx.notify();
        } else if page.providers.is_some() {
            self.save_providers(window, cx);
        } else if page.selected == 0 {
            self.open_providers(window, cx);
        } else if page.selected == 1 {
            self.open_shortcuts(window, cx);
        } else {
            self.save_settings(window, cx);
        }
    }

    fn cancel_setting(&mut self, _: &ClosePalette, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.preferences
            && let Some(editor) = &mut page.editor
            && editor.cancel_recording()
        {
            cx.notify();
            return;
        }
        self.close_settings(window, cx);
    }

    fn settings_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences else {
            return;
        };
        if page.saving {
            return;
        }
        let key = &event.keystroke;
        if let Some(editor) = &mut page.editor {
            if (!event.is_held || matches!(key.key.as_str(), "up" | "down" | "backspace"))
                && editor.key(key, crate::shortcuts::shifted_period(cx))
            {
                self.save_shortcuts(window, cx);
            }
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if page.providers.is_some() {
            match key.key.as_str() {
                "tab" if key.modifiers.shift => window.focus_prev(),
                "tab" => window.focus_next(),
                "s" if key.modifiers.secondary() => self.save_providers(window, cx),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        let rows = page.rows();
        match key.key.as_str() {
            "tab" | "up" | "down" => {
                let backwards = key.key == "up" || (key.key == "tab" && key.modifiers.shift);
                let count = rows.len() + 2;
                page.selected = (page.selected + if backwards { count - 1 } else { 1 }) % count;
                page.scroll.scroll_to_item(page.selected);
            }
            "right" | "space" if page.selected == 0 => self.open_providers(window, cx),
            "right" | "space" if page.selected == 1 => self.open_shortcuts(window, cx),
            "left" | "right" | "space" if page.selected > 1 => {
                let row = &rows[page.selected - 2];
                let count = row.labels.len().max(2);
                let index = (row.index + if key.key == "left" { count - 1 } else { 1 }) % count;
                (row.change)(&mut page.draft, index);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

struct Row {
    section: Option<&'static str>,
    title: &'static str,
    hint: &'static str,
    labels: &'static [&'static str],
    index: usize,
    change: fn(&mut Settings, usize),
}

impl Preferences {
    fn rows(&self) -> [Row; 11] {
        let s = self.draft;
        use Appearance::*;
        use FontSize::*;
        [
            Row {
                section: Some("Appearance"),
                title: "Theme",
                hint: "",
                labels: &[
                    "Paper",
                    "Midnight",
                    "System",
                    "Graphite",
                    "Arctic",
                    "Golden Hour",
                ],
                index: s.theme as usize,
                change: |s, i| s.theme = [Light, Dark, System, Graphite, Arctic, GoldenHour][i],
            },
            Row {
                section: None,
                title: "Font family",
                hint: "",
                labels: &["IBM Plex Sans", "System", "Mono"],
                index: s.font_family as usize,
                change: |s, i| {
                    s.font_family = [FontFamily::Plex, FontFamily::System, FontFamily::Mono][i]
                },
            },
            Row {
                section: None,
                title: "Text size",
                hint: "",
                labels: &["Small", "Medium", "Large"],
                index: s.font_size as usize,
                change: |s, i| s.font_size = [Small, Medium, Large][i],
            },
            Row {
                section: Some("New workspaces"),
                title: "File view",
                hint: "",
                labels: &["List", "Icons"],
                index: usize::from(s.file_view == FileView::Icons),
                change: |s, i| s.file_view = [FileView::List, FileView::Icons][i],
            },
            Row {
                section: None,
                title: "Show hidden files",
                hint: "",
                labels: &[],
                index: s.show_hidden_files.into(),
                change: |s, i| s.show_hidden_files = i == 1,
            },
            Row {
                section: None,
                title: "Open preview pane",
                hint: "",
                labels: &[],
                index: s.show_preview.into(),
                change: |s, i| s.show_preview = i == 1,
            },
            Row {
                section: Some("Media Mode"),
                title: "Create video JSON files",
                hint: "Write a .json file beside copied videos when you choose Whole video or Start–end. Default skips JSON.",
                labels: &[],
                index: s.video_json.into(),
                change: |s, i| s.video_json = i == 1,
            },
            Row {
                section: Some("Browsing"),
                title: "Row density",
                hint: "",
                labels: &["Compact", "Comfortable", "Spacious"],
                index: s.density as usize,
                change: |s, i| {
                    s.density = [Density::Compact, Density::Comfortable, Density::Spacious][i]
                },
            },
            Row {
                section: None,
                title: "Folder covers",
                hint: "In Icons view, look inside local folders for a photo to show on the folder.",
                labels: &[],
                index: s.folder_covers.into(),
                change: |s, i| s.folder_covers = i == 1,
            },
            Row {
                section: None,
                title: "Reduce motion",
                hint: "",
                labels: &[],
                index: s.reduce_motion.into(),
                change: |s, i| s.reduce_motion = i == 1,
            },
            Row {
                section: Some("Transfers"),
                title: "SFTP upload batch size",
                hint: "Files uploaded together, including inside folders. Choose 1 for sequential uploads.",
                labels: &["1", "2", "3", "4", "5", "6", "7", "8"],
                index: s.sftp_upload_batch_size - 1,
                change: |s, i| s.sftp_upload_batch_size = i + 1,
            },
        ]
    }

    fn body(&self, t: Theme, cx: &mut Context<ExplorerShell>) -> AnyElement {
        let mut body = div()
            .id("settings-body")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .px_4()
            .pb_4()
            .children(
                ["AI providers", "Keyboard shortcuts"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, title)| {
                        let id = if index == 0 {
                            "edit-providers"
                        } else {
                            "edit-shortcuts"
                        };
                        div()
                            .id(id)
                            .debug_selector(move || id.to_owned())
                            .mt_3()
                            .px_3()
                            .py_2()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .when(self.selected == index, |el| {
                                el.bg(t.selected).border_color(t.accent)
                            })
                            .hover(move |el| el.bg(t.elevated))
                            .child(title)
                            .child(div().text_color(t.active_dot).child(if index == 0 {
                                "Configure…"
                            } else {
                                "Customize…"
                            }))
                            .on_click(cx.listener(move |shell, _, w, cx| {
                                if index == 0 {
                                    shell.open_providers(w, cx)
                                } else {
                                    shell.open_shortcuts(w, cx)
                                }
                            }))
                    }),
            );
        for (number, row) in self.rows().into_iter().enumerate() {
            let number = number + 2;
            let selected = number == self.selected;
            let change = row.change;
            let title = row.title;
            let clickable = |index: usize| {
                div()
                    .id(("setting", number * 8 + index))
                    .debug_selector(move || format!("{title}-{index}"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        if let Some(page) = &mut shell.preferences
                            && !page.saving
                        {
                            page.selected = number;
                            change(&mut page.draft, index);
                            cx.notify();
                        }
                    }))
            };
            let mut controls = div().flex().items_center().gap_1().max_w_full().flex_wrap();
            if row.labels.is_empty() {
                let on = row.index == 1;
                controls = controls.child(
                    clickable(1 - row.index)
                        .flex()
                        .gap_2()
                        .items_center()
                        .py_1()
                        .child(
                            div()
                                .text_color(t.muted)
                                .child(if on { "On" } else { "Off" }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .w(px(38.))
                                .h(px(22.))
                                .p(px(3.))
                                .rounded_full()
                                .bg(if on { t.accent } else { t.muted })
                                .when(on, |el| el.justify_end())
                                .child(div().size(px(16.)).rounded_full().bg(t.surface)),
                        ),
                );
            } else {
                controls = controls.bg(t.elevated).rounded(px(8.)).p(px(3.));
                for (index, label) in row.labels.iter().copied().enumerate() {
                    controls = controls.child(
                        clickable(index)
                            .px_3()
                            .py_1()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .text_color(t.muted)
                            .hover(move |el| el.text_color(t.text))
                            .when(index == row.index, |el| {
                                el.bg(t.surface)
                                    .border_color(t.divider)
                                    .text_color(t.accent)
                            })
                            .child(label),
                    );
                }
            }
            body = body.child(
                div()
                    .when_some(row.section, |el, title| {
                        el.child(
                            div()
                                .mt_4()
                                .mb_1()
                                .mx_3()
                                .text_color(t.accent)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                    })
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if selected {
                                t.accent
                            } else {
                                gpui::transparent_black()
                            })
                            .when(selected, |el| el.bg(t.selected))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(row.title)
                                    .child(controls),
                            )
                            .when(!row.hint.is_empty(), |el| {
                                el.child(
                                    div()
                                        .mt_1()
                                        .text_size(px(t.font_size))
                                        .text_color(t.muted)
                                        .child(row.hint),
                                )
                            }),
                    ),
            );
        }
        body.into_any_element()
    }

    pub(super) fn render(
        &self,
        t: Theme,
        plex: bool,
        focus: &FocusHandle,
        cx: &mut Context<ExplorerShell>,
    ) -> impl IntoElement + use<> {
        let (title, path, hint, body, error, save_id) = if let Some(providers) = &self.providers {
            (
                "AI providers",
                "~/.eg/ai.json",
                "Tab to navigate · Enter to save",
                providers.body(t, cx),
                providers.error.clone(),
                "save-providers",
            )
        } else if let Some(editor) = &self.editor {
            (
                "Keyboard shortcuts",
                "~/.eg/shortcuts.json",
                editor.hint(),
                editor.body(t, cx),
                editor.error.clone(),
                "save-shortcuts",
            )
        } else {
            (
                "Settings",
                "~/.eg/config.yml",
                "↑ ↓ Navigate    ← → Change",
                self.body(t, cx),
                self.error.clone(),
                "save-settings",
            )
        };
        let button = |id: &'static str| -> Stateful<Div> {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .cursor_pointer()
                .rounded(px(8.))
                .px_4()
                .py_2()
                .border_1()
                .border_color(t.border)
        };
        div()
            .id("settings")
            .key_context("Settings")
            .track_focus(focus)
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_3()
            .bg(t.background)
            .text_color(t.text)
            .text_size(px(t.font_size + 1.))
            .when_some(family(self.draft, plex), |el, name| el.font_family(name))
            .on_key_down(cx.listener(ExplorerShell::settings_key))
            .on_action(cx.listener(ExplorerShell::cancel_setting))
            .on_action(cx.listener(ExplorerShell::activate_setting))
            .child(
                div()
                    .w_full()
                    .max_w(px(660.))
                    .max_h_full()
                    .flex()
                    .flex_col()
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.border)
                    .rounded(px(12.))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_6()
                            .py_4()
                            .border_b_1()
                            .border_color(t.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(21.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(div().text_color(t.muted).text_size(px(12.)).child(path)),
                    )
                    .child(body)
                    .when_some(error, |el, error| {
                        el.child(div().px_6().pb_2().text_color(t.danger).child(error))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .border_t_1()
                            .border_color(t.border)
                            .px_6()
                            .py_3()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(12.))
                                    .text_color(t.muted)
                                    .child(hint),
                            )
                            .child(
                                button("cancel-settings")
                                    .hover(move |el| el.bg(t.elevated))
                                    .child("Cancel")
                                    .on_click(
                                        cx.listener(|shell, _, w, cx| shell.close_settings(w, cx)),
                                    ),
                            )
                            .child(
                                button(save_id)
                                    .bg(t.accent)
                                    .text_color(t.surface)
                                    .hover(|el| el.opacity(0.85))
                                    .child(if self.saving { "Saving…" } else { "Save" })
                                    .on_click(
                                        cx.listener(|shell, _, w, cx| shell.save_settings(w, cx)),
                                    ),
                            ),
                    ),
            )
    }
}
