use crate::{ExplorerShell, TextTooltip, media_preview::PreviewKey, theme::Theme};
use gpui::{
    Bounds, Context, Div, MouseButton, Pixels, Render, Stateful, Window, canvas, div, prelude::*,
    px, relative,
};
use std::{cell::Cell, rc::Rc};

const HANDLE_WIDTH: Pixels = px(12.);
const TRACK_INSET: Pixels = px(14.);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Boundary {
    Start,
    End,
}

#[derive(Clone, Copy)]
pub(super) struct RangeTimes {
    pub(super) start: f64,
    pub(super) end: f64,
}

impl RangeTimes {
    pub(super) fn at(self, boundary: Boundary) -> f64 {
        match boundary {
            Boundary::Start => self.start,
            Boundary::End => self.end,
        }
    }

    fn clamped(self, duration: f64) -> Self {
        Self {
            start: if self.start.is_finite() {
                self.start.clamp(0., duration)
            } else {
                0.
            },
            end: if self.end.is_finite() {
                self.end.clamp(0., duration)
            } else {
                duration
            },
        }
    }

    pub(super) fn moved(self, boundary: Boundary, target: f64, duration: f64) -> Self {
        let current = self.clamped(duration);
        // Leave a tenth of a second between slider values where the clip is long enough.
        let gap = 0.1_f64.max(duration * f64::EPSILON).min(duration / 2.);
        match boundary {
            Boundary::Start => {
                let start = target.clamp(0., duration - gap);
                let end = current.end.max(start + gap).min(duration);
                Self { start, end }
            }
            Boundary::End => {
                let end = target.clamp(gap, duration);
                let start = current.start.min(end - gap);
                Self { start, end }
            }
        }
    }
}

#[derive(Clone)]
struct RangeDrag {
    key: PreviewKey,
    boundary: Boundary,
    grab_offset: Rc<Cell<Pixels>>,
}

impl Render for RangeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Clone)]
struct Track {
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    duration: f64,
}

impl Track {
    fn fraction(&self, seconds: f64) -> f32 {
        (seconds / self.duration) as f32
    }

    fn seconds_at(&self, x: Pixels) -> Option<f64> {
        let bounds = self.bounds.get()?;
        (bounds.size.width > px(0.)).then(|| {
            let fraction = (x - bounds.left()) / bounds.size.width;
            f64::from(fraction.clamp(0., 1.)) * self.duration
        })
    }

    fn move_drag(
        &self,
        drag: &RangeDrag,
        x: Pixels,
        shell: &mut ExplorerShell,
        cx: &mut Context<ExplorerShell>,
    ) {
        if let Some(seconds) = self.seconds_at(x - drag.grab_offset.get()) {
            move_and_seek(shell, &drag.key, drag.boundary, seconds, cx);
        }
    }
}

pub(super) fn render(
    times: RangeTimes,
    duration: f64,
    grab_offset: Rc<Cell<Pixels>>,
    key: &PreviewKey,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> impl IntoElement {
    let mut times = times.clamped(duration);
    times.end = times.end.max(times.start);
    let track = Track {
        bounds: Rc::default(),
        duration,
    };
    let start = track.fraction(times.start);
    let end = track.fraction(times.end);
    let bounds = track.bounds.clone();
    let click_track = track.clone();
    let drag_track = track.clone();
    let click_key = key.clone();
    let drag_key = key.clone();
    div()
        .id("media-range-slider")
        .debug_selector(|| "media-range-slider".into())
        .relative()
        .w_full()
        .h(px(24.))
        .on_drag_move::<RangeDrag>(cx.listener(
            move |shell, event: &gpui::DragMoveEvent<RangeDrag>, _, cx| {
                if let Some(drag) = event.dragged_item().downcast_ref::<RangeDrag>()
                    && drag.key == drag_key
                {
                    drag_track.move_drag(drag, event.event.position.x, shell, cx);
                }
            },
        ))
        .child(div().absolute().inset_0().cursor_pointer().on_mouse_down(
            MouseButton::Left,
            cx.listener(move |shell, event: &gpui::MouseDownEvent, _, cx| {
                if let Some(seconds) = click_track.seconds_at(event.position.x) {
                    let boundary = if seconds - times.start <= times.end - seconds {
                        Boundary::Start
                    } else {
                        Boundary::End
                    };
                    move_and_seek(shell, &click_key, boundary, seconds, cx);
                }
            }),
        ))
        .child(
            div()
                .absolute()
                .inset_0()
                .left(TRACK_INSET)
                .right(TRACK_INSET)
                .child(
                    canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative(0.5))
                        .mt(px(-2.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(theme.divider)
                        .child(
                            div()
                                .absolute()
                                .left(relative(start))
                                .w(relative(end - start))
                                .h_full()
                                .rounded_full()
                                .bg(theme.accent),
                        ),
                )
                .children([Boundary::Start, Boundary::End].map(|boundary| {
                    let drag = RangeDrag {
                        key: key.clone(),
                        boundary,
                        grab_offset: grab_offset.clone(),
                    };
                    handle(drag, &track, times.at(boundary), theme, cx)
                })),
        )
}

fn handle(
    drag: RangeDrag,
    track: &Track,
    seconds: f64,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> Stateful<Div> {
    // Extend outwards so even close timestamps leave both handles reachable.
    let (id, label, offset) = match drag.boundary {
        Boundary::Start => ("media-range-start-slider", "Start", -HANDLE_WIDTH - px(1.)),
        Boundary::End => ("media-range-end-slider", "End", px(1.)),
    };
    let fraction = track.fraction(seconds);
    let bounds = track.bounds.clone();
    let grab_offset = drag.grab_offset.clone();
    let drag_track = track.clone();
    let duration = track.duration;
    let boundary = drag.boundary;
    let key = drag.key.clone();
    let drag_start = cx.listener(move |shell, drag: &RangeDrag, window, cx| {
        drag_track.move_drag(drag, window.mouse_position().x, shell, cx);
    });
    div()
        .id(id)
        .debug_selector(move || id.into())
        .absolute()
        .left(relative(fraction))
        .ml(offset)
        .top(px(2.))
        .w(HANDLE_WIDTH)
        .h(px(20.))
        .rounded(px(4.))
        .border_2()
        .border_color(theme.accent)
        .bg(theme.surface)
        .cursor_pointer()
        .block_mouse_except_scroll()
        .tab_index(0)
        .hover(|el| el.bg(theme.selected))
        .focus(|el| el.bg(theme.accent))
        .tooltip(move |_, cx| {
            cx.new(|_| TextTooltip {
                text: label.into(),
                theme,
            })
            .into()
        })
        .on_mouse_down(MouseButton::Left, move |event, _, _| {
            if let Some(bounds) = bounds.get() {
                let timestamp_x = bounds.left() + bounds.size.width * fraction;
                grab_offset.set(event.position.x - timestamp_x);
            }
        })
        .on_drag(drag, move |drag, _, window, cx| {
            drag_start(drag, window, cx);
            cx.new(|_| drag.clone())
        })
        .on_key_down(
            cx.listener(move |shell, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let step = (duration / 100.).clamp(0.01, 1.);
                let target = match event.keystroke.key.as_str() {
                    "left" => seconds - step,
                    "right" => seconds + step,
                    "home" => 0.,
                    "end" => duration,
                    _ => return,
                };
                cx.stop_propagation();
                window.prevent_default();
                move_and_seek(shell, &key, boundary, target, cx);
            }),
        )
}

fn move_and_seek(
    shell: &mut ExplorerShell,
    key: &PreviewKey,
    boundary: Boundary,
    target: f64,
    cx: &mut Context<ExplorerShell>,
) {
    if let Some(seconds) = shell.set_range_boundary(key, boundary, target, cx) {
        shell
            .media
            .preview
            .update(cx, |preview, cx| preview.seek(seconds, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_a_handle_pushes_only_when_the_other_is_in_the_way() {
        let times = RangeTimes { start: 2., end: 6. };
        let within = times.moved(Boundary::Start, 4., 10.);
        assert_eq!((within.start, within.end), (4., 6.));

        let pushed_end = times.moved(Boundary::Start, 7., 10.);
        assert_eq!((pushed_end.start, pushed_end.end), (7., 7.1));
        let pushed_start = times.moved(Boundary::End, 1., 10.);
        assert_eq!((pushed_start.start, pushed_start.end), (0.9, 1.));

        let typed = RangeTimes { start: 8., end: 3. };
        let repaired = typed.moved(Boundary::Start, 1., 10.);
        assert_eq!((repaired.start, repaired.end), (1., 3.));

        let short_clip = RangeTimes {
            start: 0.,
            end: 0.0625,
        };
        let left = short_clip.moved(Boundary::End, -1., 0.0625);
        assert_eq!((left.start, left.end), (0., 0.03125));
        let right = short_clip.moved(Boundary::Start, 1., 0.0625);
        assert_eq!((right.start, right.end), (0.03125, 0.0625));
    }
}
