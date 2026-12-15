//! Single-line filename entry backed by GPUI's native text input handler.

use crate::theme::Theme;
use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    FocusHandle, KeyDownEvent, MouseButton, Pixels, Point, ShapedLine, TextRun, UTF16Selection,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroize;

pub(super) struct NameInput {
    pub(super) focus: FocusHandle,
    text: String,
    edited: bool,
    anchor: usize,
    cursor: usize,
    marked: Option<Range<usize>>,
    layout: Option<(ShapedLine, Bounds<Pixels>)>,
    scroll: Pixels,
    theme: Theme,
    secure: bool,
    search: bool,
    pub(super) regex: bool,
    pub(super) placeholder: Option<&'static str>,
    id: &'static str,
}

impl NameInput {
    pub(super) fn new(text: String, theme: Theme, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            anchor: 0,
            cursor: text.len(),
            text,
            edited: false,
            marked: None,
            layout: None,
            scroll: px(0.),
            theme,
            secure: false,
            search: false,
            regex: false,
            placeholder: None,
            id: "filename",
        }
    }

    pub(super) fn search(theme: Theme, placeholder: &'static str, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new(String::new(), theme, cx).with_id("modal-palette-input");
        field.search = true;
        field.placeholder = Some(placeholder);
        field
    }

    /// An input whose contents are masked and cannot be copied out.
    pub(super) fn new_secure(theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(String::new(), theme, cx);
        input.secure = true;
        input
    }

    pub(super) fn theme(&self) -> Theme {
        self.theme
    }

    pub(super) fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub(super) fn with_id(mut self, id: &'static str) -> Self {
        self.id = id;
        self
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.anchor = 0;
        self.cursor = self.text.len();
        cx.notify();
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn take_text(&mut self) -> String {
        self.anchor = 0;
        self.cursor = 0;
        self.marked = None;
        std::mem::take(&mut self.text)
    }

    pub(super) fn was_edited(&self) -> bool {
        self.edited
    }

    pub(super) fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.anchor = text.len();
        self.cursor = text.len();
        self.marked = None;
        if self.secure {
            self.text.zeroize();
        }
        self.text = text;
        self.edited = false;
        cx.notify();
    }

    pub(super) fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    fn current_layout(&self) -> Option<&(ShapedLine, Bounds<Pixels>)> {
        self.layout.as_ref().filter(|(line, _)| {
            if self.secure {
                line.text.len() == self.text.len() && line.text.bytes().all(|byte| byte == b'*')
            } else {
                line.text.as_ref() == self.text
            }
        })
    }

    fn boundary_at_or_before(&self, mut index: usize) -> usize {
        index = index.min(self.text.len());
        while !self.text.is_char_boundary(index) {
            index -= 1;
        }
        index
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }

    fn move_to(&mut self, index: usize, extend: bool) {
        self.cursor = index;
        if !extend {
            self.anchor = index;
        }
    }

    fn adjacent(&self, forward: bool) -> usize {
        let boundaries = self.text.grapheme_indices(true);
        if forward {
            boundaries
                .map(|(index, _)| index)
                .find(|&index| index > self.cursor)
                .unwrap_or(self.text.len())
        } else {
            boundaries
                .rev()
                .map(|(index, _)| index)
                .find(|&index| index < self.cursor)
                .unwrap_or(0)
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        // Let the platform finish composition before editing the committed name.
        if self.marked.is_some() {
            return;
        }
        let selection = self.selection();
        match key.key.as_str() {
            "left" | "right" => {
                let forward = key.key == "right";
                let edge = if forward {
                    selection.end
                } else {
                    selection.start
                };
                let index = if modifiers.secondary() {
                    if forward { self.text.len() } else { 0 }
                } else if !modifiers.shift && !selection.is_empty() {
                    edge
                } else {
                    self.adjacent(forward)
                };
                self.move_to(index, modifiers.shift);
            }
            "home" => self.move_to(0, modifiers.shift),
            "end" => self.move_to(self.text.len(), modifiers.shift),
            "backspace" | "delete" => {
                if selection.is_empty() {
                    self.move_to(self.adjacent(key.key == "delete"), true);
                }
                self.replace_text_in_range(None, "", window, cx);
            }
            "a" if modifiers.secondary() => {
                self.anchor = 0;
                self.cursor = self.text.len();
            }
            "c" | "x" if modifiers.secondary() => {
                if !self.secure && !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.text[selection].into()));
                    if key.key == "x" {
                        self.replace_text_in_range(None, "", window, cx);
                    }
                }
            }
            "v" if modifiers.secondary() => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.replace_text_in_range(None, &text, window, cx);
                }
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn range_to_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.text[..range.start].encode_utf16().count()
            ..self.text[..range.end].encode_utf16().count()
    }

    fn range_from_utf16(text: &str, range: Range<usize>) -> Range<usize> {
        fn offset(text: &str, units: usize) -> usize {
            let mut count = 0;
            for (index, character) in text.char_indices() {
                if count >= units {
                    return index;
                }
                count += character.len_utf16();
            }
            text.len()
        }
        offset(text, range.start)..offset(text, range.end.max(range.start))
    }

    fn replace(&mut self, range: Option<Range<usize>>, text: &str) -> Range<usize> {
        let range = range
            .map(|range| Self::range_from_utf16(&self.text, range))
            .or_else(|| self.marked.take())
            .unwrap_or_else(|| self.selection());
        self.marked = None;
        let mut text = text.replace(['\r', '\n'], "");
        self.edited |= !range.is_empty() || !text.is_empty();
        if self.secure {
            let mut updated = String::with_capacity(self.text.len() - range.len() + text.len());
            updated.push_str(&self.text[..range.start]);
            updated.push_str(&text);
            updated.push_str(&self.text[range.end..]);
            self.text.zeroize();
            self.text = updated;
        } else {
            self.text.replace_range(range.clone(), &text);
        }
        let end = range.start + text.len();
        if self.secure {
            text.zeroize();
        }
        self.move_to(end, false);
        range.start..end
    }
}

impl Drop for NameInput {
    fn drop(&mut self) {
        if self.secure {
            self.text.zeroize();
        }
    }
}

impl EntityInputHandler for NameInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = Self::range_from_utf16(&self.text, range);
        *adjusted = Some(self.range_to_utf16(range.clone()));
        if self.secure {
            Some("*".repeat(self.text[range].encode_utf16().count()))
        } else {
            Some(self.text[range].into())
        }
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(self.selection()),
            reversed: self.cursor < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(range, text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inserted = self.replace(range, text);
        if let Some(selection) = selection {
            let selection = Self::range_from_utf16(&self.text[inserted.clone()], selection);
            self.anchor = inserted.start + selection.start;
            self.cursor = inserted.start + selection.end;
        }
        self.marked = (!inserted.is_empty()).then_some(inserted);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, bounds) = self.current_layout()?;
        let range = Self::range_from_utf16(&self.text, range);
        Some(text_bounds(line, *bounds, range))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (line, bounds) = self.current_layout()?;
        let index = self.boundary_at_or_before(line.index_for_x(position.x - bounds.left())?);
        Some(self.range_to_utf16(index..index).start)
    }
}

impl Render for NameInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let focus = self.focus.clone();
        let theme = self.theme;
        let search = self.search;
        div()
            .id(self.id)
            .debug_selector({
                let id = self.id;
                move || id.to_owned()
            })
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .border_1()
            .bg(theme.surface)
            .border_color(theme.divider)
            .when(!focus.is_focused(window), |el| {
                el.hover(move |s| s.border_color(theme.muted))
            })
            .focus(move |s| s.border_color(theme.accent))
            .rounded(px(6.))
            .line_height(px(22.))
            .px_2()
            .py_1()
            .overflow_hidden()
            .when(search, |el| {
                el.flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(42.))
                    .flex_none()
                    .text_size(px(theme.font_size + 3.))
                    .rounded(px(8.))
                    .border_2()
                    .focus(move |style| {
                        style
                            .border_color(theme.accent)
                            .shadow(vec![gpui::BoxShadow {
                                color: theme.accent.opacity(0.14),
                                offset: Point::default(),
                                blur_radius: px(0.),
                                spread_radius: px(3.),
                            }])
                    })
                    .child(
                        gpui::svg()
                            .path(crate::assets::SEARCH_ICON)
                            .size(px(18.))
                            .flex_none()
                            .text_color(theme.accent),
                    )
            })
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    if let Some((line, bounds)) = this.current_layout() {
                        let index = this.boundary_at_or_before(
                            line.closest_index_for_x(event.position.x - bounds.left()),
                        );
                        this.move_to(index, event.modifiers.shift);
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    {
                        let entity = entity.clone();
                        move |_, window, cx| {
                            let input = entity.read(cx);
                            let placeholder = input.text.is_empty() && input.placeholder.is_some();
                            let text = if placeholder {
                                input.placeholder.unwrap_or_default().to_owned()
                            } else if input.secure {
                                "*".repeat(input.text.len())
                            } else {
                                input.text.clone()
                            };
                            let style = window.text_style();
                            let run = TextRun {
                                len: text.len(),
                                font: style.font(),
                                color: if placeholder { theme.muted } else { theme.text },
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            let runs = if input.regex && !placeholder {
                                crate::ux::find::regex_runs(&text, run, theme)
                            } else {
                                vec![run]
                            };
                            window.text_system().shape_line(
                                text.into(),
                                style.font_size.to_pixels(window.rem_size()),
                                &runs,
                                None,
                            )
                        }
                    },
                    move |bounds, line, window, cx| {
                        let input = entity.read(cx);
                        let cursor = line.x_for_index(input.cursor);
                        let selection = input.selection();
                        let marked = input.marked.clone();
                        let span = (bounds.size.width - px(2.)).max(px(0.));
                        let scroll = input.scroll.clamp((cursor - span).max(px(0.)), cursor);
                        let mut text_area = bounds;
                        text_area.origin.x -= scroll;

                        // Clip scrolled text to the editor so it cannot paint over the search icon.
                        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                            if focus.is_focused(window) {
                                let selected = text_bounds(&line, text_area, selection.clone());
                                window.paint_quad(fill(selected, theme.selected));
                            }
                            let _ = line.paint(text_area.origin, bounds.size.height, window, cx);
                            if let Some(marked) = marked {
                                let mut underline = text_bounds(&line, text_area, marked);
                                underline.origin.y = underline.bottom() - px(2.);
                                underline.size.height = px(1.);
                                window.paint_quad(fill(underline, theme.accent));
                            }
                            if focus.is_focused(window) && selection.is_empty() {
                                let position = point(text_area.left() + cursor, bounds.top());
                                window.paint_quad(fill(
                                    Bounds::new(
                                        position,
                                        size(px(if search { 2. } else { 1. }), bounds.size.height),
                                    ),
                                    theme.accent,
                                ));
                            }
                        });
                        entity.update(cx, |input, _| {
                            input.scroll = scroll;
                            input.layout = Some((line, text_area));
                        });
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                    },
                )
                .h(px(22.))
                .w_full()
                .when(search, |canvas| canvas.flex_1().min_w_0()),
            )
    }
}

fn text_bounds(line: &ShapedLine, bounds: Bounds<Pixels>, range: Range<usize>) -> Bounds<Pixels> {
    let start = line.x_for_index(range.start);
    let end = line.x_for_index(range.end);
    Bounds::new(
        point(bounds.left() + start.min(end), bounds.top()),
        size((end - start).abs(), bounds.size.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn secure_input_masks_text_ranges_and_preserves_unicode_boundaries(cx: &mut TestAppContext) {
        let (input, cx) = cx.add_window_view(|_, cx| NameInput::new_secure(Theme::default(), cx));
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.set_text("a🔒b".into(), cx);
                let mut adjusted = None;
                assert_eq!(
                    input.text_for_range(0..4, &mut adjusted, window, cx),
                    Some("****".into())
                );
                assert_eq!(adjusted, Some(0..4));
                assert_eq!(input.boundary_at_or_before(3), 1);
                assert_eq!(input.take_text(), "a🔒b");
                assert_eq!(input.text(), "");
            });
        });
    }
}
