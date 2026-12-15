//! Playback controls and editable Compy range drafts.

mod playback;
mod range_slider;

use super::MediaRole;
use crate::{ExplorerShell, media_preview::PreviewKey, name_input::NameInput, theme::Theme};
use electro_goose::{
    Tab,
    media::{FileIdentity, MediaKind, MergeSelection},
};
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, MouseButton, Pixels, Point, Render, Stateful,
    Window, canvas, div, prelude::*, px, relative,
};
use range_slider::{Boundary, RangeTimes};
use std::{cell::Cell, path::Path, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MergeMode {
    #[default]
    Default,
    Whole,
    Range,
}

struct RangeFields {
    start: RangeField,
    end: RangeField,
    grab_offset: Rc<Cell<Pixels>>,
}

impl RangeFields {
    fn read(&self, cx: &App) -> RangeTimes {
        RangeTimes {
            start: self.start.seconds(cx),
            end: self.end.seconds(cx),
        }
    }
}

struct RangeField {
    input: Entity<NameInput>,
    seconds: f64,
}

impl RangeField {
    fn new(seconds: f64, theme: Theme, cx: &mut App) -> Self {
        let input = cx.new(|cx| NameInput::new(format!("{seconds:.1}"), theme, cx));
        Self { input, seconds }
    }

    fn set_seconds(&mut self, seconds: f64, cx: &mut App) {
        self.seconds = seconds;
        self.input
            .update(cx, |input, cx| input.set_text(format!("{seconds:.1}"), cx));
    }

    fn seconds(&self, cx: &App) -> f64 {
        let input = self.input.read(cx);
        if input.was_edited() {
            input.text().trim().parse().unwrap_or(f64::NAN)
        } else {
            // A rounded display can exceed the exact duration at the end of the clip.
            self.seconds
        }
    }
}

pub(super) struct VideoDraft {
    pub(super) identity: FileIdentity,
    mode: MergeMode,
    range: Option<RangeFields>,
}

impl VideoDraft {
    pub(super) fn selection(&self, duration: Option<f64>, cx: &App) -> MergeSelection {
        match self.mode {
            MergeMode::Default => MergeSelection::Default,
            MergeMode::Whole => MergeSelection::Whole,
            MergeMode::Range => {
                // Keep invalid input in the draft. The worker validates it only when
                // an operation will publish bytes, after checking for a duplicate.
                let RangeTimes { start, end } = self.range.as_ref().map_or(
                    RangeTimes {
                        start: f64::NAN,
                        end: f64::NAN,
                    },
                    |range| range.read(cx),
                );
                MergeSelection::Range {
                    start,
                    end,
                    duration: duration.unwrap_or(f64::NAN),
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slider {
    Playhead,
    Volume,
}

#[derive(Clone)]
struct SliderDrag {
    control: Slider,
    key: PreviewKey,
}

impl Slider {
    fn id(self) -> &'static str {
        match self {
            Self::Playhead => "media-seek",
            Self::Volume => "media-volume",
        }
    }
}

impl Render for SliderDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl ExplorerShell {
    fn set_merge_mode(&mut self, key: &PreviewKey, mode: MergeMode, cx: &mut Context<Self>) {
        if self.media.preview_key.as_ref() != Some(key) {
            return;
        }
        let draft = self
            .media
            .drafts
            .entry(key.path.clone())
            .or_insert_with(|| VideoDraft {
                identity: key.identity.clone(),
                mode: MergeMode::Default,
                range: None,
            });
        if mode == MergeMode::Range {
            let Some(duration) = self.media.preview.read(cx).playback().merge_duration else {
                return;
            };
            if draft.range.is_none() {
                let theme = self.theme;
                let field = |value: f64, cx: &mut Context<Self>| {
                    let field = RangeField::new(value, theme, cx);
                    cx.observe(&field.input, |_, _, cx| cx.notify()).detach();
                    field
                };
                draft.range = Some(RangeFields {
                    start: field(0.0, cx),
                    end: field(duration, cx),
                    grab_offset: Rc::default(),
                });
            }
        }
        draft.mode = mode;
        cx.notify();
    }

    fn set_media_slider(
        &mut self,
        key: &PreviewKey,
        slider: Slider,
        value: f64,
        cx: &mut Context<Self>,
    ) {
        if self.media.preview_key.as_ref() != Some(key) {
            return;
        }
        match slider {
            Slider::Volume => self
                .media
                .preview
                .update(cx, |preview, cx| preview.set_volume(value as f32, cx)),
            Slider::Playhead => self
                .media
                .preview
                .update(cx, |preview, cx| preview.seek(value, cx)),
        }
    }

    fn set_range_boundary(
        &mut self,
        key: &PreviewKey,
        boundary: Boundary,
        value: f64,
        cx: &mut Context<Self>,
    ) -> Option<f64> {
        if self.media.preview_key.as_ref() != Some(key) || !value.is_finite() {
            return None;
        }
        let duration = self.media.preview.read(cx).playback().merge_duration?;
        let draft = self.media.drafts.get_mut(&key.path)?;
        let range = draft
            .range
            .as_mut()
            .filter(|_| draft.mode == MergeMode::Range)?;
        let current = range.read(cx);
        let updated = current.moved(boundary, value, duration);
        if boundary == Boundary::Start || updated.start != current.start {
            range.start.set_seconds(updated.start, cx);
        }
        if boundary == Boundary::End || updated.end != current.end {
            range.end.set_seconds(updated.end, cx);
        }
        cx.notify();
        Some(updated.at(boundary))
    }

    pub(crate) fn open_media_context(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.media_shortcuts_available(cx)
            && self.media.preview.read(cx).can_open_externally()
            && let Some(key) = self.media.preview_key.clone()
        {
            self.files.dismiss_menu();
            self.tab_menu = None;
            self.media.open_menu = Some((key, position));
            self.media.focus(MediaRole::Source).focus(window);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(crate) fn dismiss_media_context(&mut self) -> bool {
        self.media.open_menu.take().is_some()
    }

    pub(crate) fn activate_media_context(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((key, _)) = self.media.open_menu.take() else {
            return false;
        };
        if self.media.preview_key.as_ref() == Some(&key) {
            let path = key.path;
            let task = cx.background_spawn(async move { open_default(&path) });
            cx.spawn(async move |this, cx| {
                if let Err(error) = task.await {
                    let _ = this.update(cx, |this, cx| this.media_message(error, cx));
                }
            })
            .detach();
        }
        cx.notify();
        true
    }

    pub(crate) fn render_media_context(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (_, position) = self.media.open_menu.as_ref()?;
        let theme = self.theme;
        let viewport = window.viewport_size();
        let width = px(234.);
        Some(
            div()
                .id("media-menu-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.dismiss_media_context();
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.dismiss_media_context();
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("media-preview-context")
                        .absolute()
                        .left(
                            position
                                .x
                                .clamp(px(0.), (viewport.width - width).max(px(0.))),
                        )
                        .top(
                            position
                                .y
                                .clamp(px(0.), (viewport.height - px(44.)).max(px(0.))),
                        )
                        .w(width)
                        .p_1()
                        .rounded(px(8.))
                        .shadow_lg()
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("media-open-default")
                                .px_2()
                                .py_2()
                                .rounded(px(6.))
                                .cursor_pointer()
                                .bg(theme.selected)
                                .hover(move |style| style.bg(theme.elevated))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.activate_media_context(cx);
                                }))
                                .child("Open in Default Application"),
                        ),
                )
                .into_any_element(),
        )
    }
}

fn open_default(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let command = "/usr/bin/open";
    #[cfg(target_os = "linux")]
    let command = "xdg-open";
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let status = std::process::Command::new(command)
            .arg(path)
            .status()
            .map_err(|error| format!("Could not open {}. {error}", path.display()))?;
        if status.success() {
            return Ok(());
        }
    }
    Err(format!(
        "Could not open {} in the default application.",
        path.display()
    ))
}

pub(crate) fn render_preview(
    shell: &ExplorerShell,
    tab: &Tab,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> AnyElement {
    let preview = shell.media.preview.read(cx);
    let mut pane = div()
        .id("media-preview")
        .debug_selector(|| "media-preview".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(theme.surface);
    let Some(entry) = tab.explorer.selected_entries().next() else {
        return pane
            .child(message("Select a photo or video to preview it.", theme))
            .into_any_element();
    };
    let Some((kind, key)) = entry.media_kind().zip(shell.media.preview_key.as_ref()) else {
        return pane
            .child(message("This selection is not a photo or video.", theme))
            .into_any_element();
    };
    if preview.can_open_externally() {
        pane = pane.on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                this.open_media_context(event.position, window, cx);
            }),
        );
    }
    pane = pane.child(
        div()
            .id("media-preview-content")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(theme.elevated)
            .when(kind == MediaKind::Video, |el| {
                el.bg(gpui::black()).text_color(gpui::white())
            })
            .child(shell.media.preview_content(theme, cx))
            .children(shell.media.pass_notice(theme)),
    );

    if shell.ux.strip {
        pane = pane.child(shell.filmstrip(tab, cx));
    }
    if kind == MediaKind::Video {
        pane = pane.child(render_video_controls(shell, key, cx));
    }
    pane.into_any_element()
}

fn message(text: &'static str, theme: Theme) -> impl IntoElement {
    div().p_3().text_sm().text_color(theme.muted).child(text)
}

fn render_video_controls(
    shell: &ExplorerShell,
    key: &PreviewKey,
    cx: &mut Context<ExplorerShell>,
) -> impl IntoElement {
    let theme = shell.theme;
    let playback = shell.media.preview.read(cx).playback();
    let merge_duration = playback.merge_duration;
    let controls = div()
        .id("video-controls")
        .max_h(relative(0.72))
        .flex_shrink_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(theme.border)
        .text_size(px(theme.font_size - 1.))
        .child(playback::render(playback, key, theme, cx));
    if !shell.tabs.settings().video_json {
        return controls;
    }
    let draft = shell.media.drafts.get(&key.path);
    let mode = draft.map_or(MergeMode::Default, |draft| draft.mode);
    let mut merge = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap_2()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .text_color(theme.muted)
                .child("Include in Compy merge"),
        );
    let mut modes = div().flex().flex_wrap().gap_1();
    for (value, id, label) in [
        (MergeMode::Default, "media-merge-default", "Default"),
        (MergeMode::Whole, "media-merge-whole", "Whole video"),
        (MergeMode::Range, "media-merge-range", "Start–end"),
    ] {
        let target = key.clone();
        let enabled = value != MergeMode::Range || merge_duration.is_some();
        modes = modes.child(
            button(id, label, value == mode, enabled, theme).when(enabled, |el| {
                el.on_click(
                    cx.listener(move |this, _, _, cx| this.set_merge_mode(&target, value, cx)),
                )
            }),
        );
    }
    merge = merge.child(modes);
    if merge_duration.is_none() {
        merge = merge.child(
            div()
                .text_color(theme.muted)
                .child("Start–end needs a known video duration."),
        );
    }
    if let Some(draft) = draft.filter(|draft| draft.mode == MergeMode::Range)
        && let Some(range) = &draft.range
    {
        let times = range.read(cx);
        if let Some(duration) = merge_duration {
            if duration > 0.
                && times.start.is_finite()
                && times.end.is_finite()
                && times.start <= times.end
            {
                merge = merge.child(shell.ux.thumbs.timeline(
                    key,
                    (times.start / duration).clamp(0., 1.),
                    (times.end / duration).clamp(0., 1.),
                    cx,
                ));
            }
            merge = merge.child(range_slider::render(
                times,
                duration,
                range.grab_offset.clone(),
                key,
                theme,
                cx,
            ));
        }
        for (boundary, label, field) in [
            (Boundary::Start, "Start", &range.start),
            (Boundary::End, "End", &range.end),
        ] {
            if field.input.read(cx).theme() != theme {
                field.input.update(cx, |input, _| input.set_theme(theme));
            }
            let target = key.clone();
            merge = merge.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(44.)).child(format!("{label} (s)")))
                    .child(div().min_w(px(54.)).flex_1().child(field.input.clone()))
                    .child(
                        button(
                            match boundary {
                                Boundary::Start => "media-use-start",
                                Boundary::End => "media-use-end",
                            },
                            "Use playhead",
                            false,
                            merge_duration.is_some(),
                            theme,
                        )
                        .when(merge_duration.is_some(), |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                let elapsed = this.media.preview.read(cx).playback().elapsed;
                                this.set_range_boundary(&target, boundary, elapsed, cx);
                            }))
                        }),
                    ),
            );
        }
        if let Some(duration) = merge_duration {
            let RangeTimes { start, end } = times;
            let selection = MergeSelection::Range {
                start,
                end,
                duration,
            };
            merge = merge.child(match selection.validate() {
                Ok(()) => div().child(format!("Selected length {:.3} s", end - start)),
                Err(error) => div().text_color(theme.danger).child(error),
            });
        }
    }
    controls.child(merge)
}

fn button(
    id: &'static str,
    label: &'static str,
    selected: bool,
    enabled: bool,
    theme: Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .px_2()
        .py_1()
        .rounded(px(6.))
        .border_1()
        .border_color(if selected { theme.accent } else { theme.border })
        .bg(if selected {
            theme.selected
        } else {
            theme.surface
        })
        .when(enabled, |el| {
            el.tab_index(0)
                .cursor_pointer()
                .hover(move |el| el.bg(theme.elevated))
                .focus(move |el| el.border_color(theme.accent).bg(theme.selected))
        })
        .when(!enabled, |el| el.text_color(theme.muted))
        .child(label)
}

fn slider(
    control: Slider,
    value: f64,
    maximum: Option<f64>,
    muted: bool,
    key: &PreviewKey,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> Stateful<Div> {
    let id = control.id();
    let maximum = maximum.filter(|value| value.is_finite() && *value > 0.);
    let playhead = control == Slider::Playhead;
    let track_height = if playhead { px(6.) } else { px(4.) };
    let thumb = if playhead { px(14.) } else { px(12.) };
    let fill = if muted { theme.muted } else { theme.accent };
    let slider = div()
        .id(id)
        .debug_selector(move || id.into())
        .group(id)
        .relative()
        .w_full()
        .h(px(24.))
        .rounded(px(6.))
        .border_1()
        .border_color(gpui::transparent_black());
    let track = div().absolute().inset_0().left(px(8.)).right(px(8.));
    let bar = div()
        .absolute()
        .left_0()
        .right_0()
        .top(relative(0.5))
        .mt(-track_height / 2.)
        .h(track_height)
        .rounded_full();
    let Some(max) = maximum else {
        return slider.child(track.child(bar.bg(theme.border)));
    };
    let value = if value.is_finite() {
        value.clamp(0., max)
    } else {
        0.
    };
    let ratio = (value / max) as f32;
    let bounds = Rc::new(Cell::<Option<Bounds<Pixels>>>::new(None));
    let hitbox = bounds.clone();
    let key_click = key.clone();
    let key_input = key.clone();
    let coordinate = move |x: Pixels| {
        hitbox.get().and_then(|bounds| {
            let width = f32::from(bounds.size.width);
            (width > 0.)
                .then(|| f64::from((f32::from(x - bounds.origin.x) / width).clamp(0., 1.)) * max)
        })
    };
    let start_coordinate = coordinate.clone();
    let on_drag_start = cx.listener(move |this, drag: &SliderDrag, window, cx| {
        if let Some(value) = start_coordinate(window.mouse_position().x) {
            this.set_media_slider(&drag.key, drag.control, value, cx);
        }
    });
    let drag_coordinate = coordinate.clone();
    let drag_key = key.clone();
    slider
        .tab_index(0)
        .cursor_pointer()
        .hover(move |el| el.bg(theme.elevated))
        .active(move |el| el.bg(theme.selected))
        .focus(move |el| el.border_color(theme.accent).bg(theme.selected))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                if let Some(value) = coordinate(event.position.x) {
                    this.set_media_slider(&key_click, control, value, cx);
                }
            }),
        )
        .on_drag(
            SliderDrag {
                control,
                key: key.clone(),
            },
            move |drag, _, window, cx| {
                on_drag_start(drag, window, cx);
                cx.new(|_| drag.clone())
            },
        )
        .on_drag_move::<SliderDrag>(cx.listener(
            move |this, event: &gpui::DragMoveEvent<SliderDrag>, _, cx| {
                let drag = event.drag(cx);
                if drag.control == control
                    && drag.key == drag_key
                    && let Some(value) = drag_coordinate(event.event.position.x)
                {
                    this.set_media_slider(&drag_key, control, value, cx);
                }
            },
        ))
        .on_key_down(
            cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let step = if control == Slider::Volume {
                    0.05
                } else {
                    (max / 100.).clamp(0.01, 1.)
                };
                let new = match event.keystroke.key.as_str() {
                    "left" => (value - step).max(0.),
                    "right" => (value + step).min(max),
                    "home" => 0.,
                    "end" => max,
                    _ => return,
                };
                cx.stop_propagation();
                window.prevent_default();
                this.set_media_slider(&key_input, control, new, cx);
            }),
        )
        .child(
            track
                .child(
                    canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .child(
                    bar.bg(theme.muted.opacity(0.75))
                        .child(div().h_full().w(relative(ratio)).rounded_full().bg(fill)),
                )
                .child(
                    div()
                        .absolute()
                        .left(relative(ratio))
                        .top(relative(0.5))
                        .ml(-thumb / 2.)
                        .mt(-thumb / 2.)
                        .size(thumb)
                        .rounded_full()
                        .border_2()
                        .border_color(fill)
                        .bg(theme.surface)
                        .group_hover(id, move |el| el.bg(theme.selected)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{EntityInputHandler, TestAppContext};

    #[gpui::test]
    fn video_range_displays_tenths_and_preserves_generated_and_typed_precision(
        cx: &mut TestAppContext,
    ) {
        cx.add_empty_window().update(|window, cx| {
            let duration = 12.36;
            let mut end = RangeField::new(duration, Theme::default(), cx);
            assert_eq!(end.input.read(cx).text(), "12.4");
            assert_eq!(end.seconds(cx), duration);

            let slider_value = 3.599999964237213;
            end.set_seconds(slider_value, cx);
            assert_eq!(end.input.read(cx).text(), "3.6");
            assert_eq!(end.seconds(cx), slider_value);

            end.input.update(cx, |input, cx| {
                input.replace_text_in_range(Some(0..3), "3.625", window, cx);
            });
            assert_eq!(end.seconds(cx), 3.625);

            end.set_seconds(duration, cx);
            assert_eq!(end.input.read(cx).text(), "12.4");
            assert_eq!(end.seconds(cx), duration);
        });
    }
}
