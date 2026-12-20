use std::{cell::Cell, rc::Rc};

use electro_goose::TabId;
use gpui::{
    AvailableSpace, DispatchPhase, MouseButton, MouseMoveEvent, Pixels, ScrollHandle, Window,
    canvas, div, point, prelude::*, px, size,
};

use crate::theme::Theme;

const TRACK_WIDTH: Pixels = px(12.);
const TRACK_INSET: Pixels = px(2.);
const MIN_THUMB_HEIGHT: Pixels = px(24.);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollTarget {
    Files(TabId),
    Chat(TabId),
    Connections,
    Operations,
    History,
}

impl ScrollTarget {
    fn selector(self, part: &str) -> String {
        match self {
            Self::Files(id) => format!("file-scrollbar{part}-{}", id.value()),
            Self::Chat(id) => format!("chat-scrollbar{part}-{}", id.value()),
            Self::Connections => format!("connections-scrollbar{part}"),
            Self::History => format!("history-scrollbar{part}"),
            Self::Operations => format!("operations-scrollbar{part}"),
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct FileScrollbarDrag(Rc<Cell<Option<(ScrollTarget, Pixels)>>>);

impl FileScrollbarDrag {
    pub(super) fn end(&self) {
        self.0.set(None);
    }

    pub(super) fn render(&self, id: TabId, scroll: ScrollHandle, theme: Theme) -> impl IntoElement {
        self.render_target(ScrollTarget::Files(id), scroll, theme)
    }

    pub(super) fn chat(&self, id: TabId, scroll: ScrollHandle, theme: Theme) -> impl IntoElement {
        self.render_target(ScrollTarget::Chat(id), scroll, theme)
    }

    pub(super) fn connections(&self, scroll: ScrollHandle, theme: Theme) -> impl IntoElement {
        self.render_target(ScrollTarget::Connections, scroll, theme)
    }

    pub(super) fn operations(&self, scroll: ScrollHandle, theme: Theme) -> impl IntoElement {
        self.render_target(ScrollTarget::Operations, scroll, theme)
    }

    pub(super) fn history(&self, scroll: ScrollHandle, theme: Theme) -> impl IntoElement {
        self.render_target(ScrollTarget::History, scroll, theme)
    }

    fn render_target(
        &self,
        id: ScrollTarget,
        scroll: ScrollHandle,
        theme: Theme,
    ) -> impl IntoElement {
        let click_drag = self.clone();
        let move_drag = self.clone();
        canvas(
            move |_, window, cx| {
                // This sibling is laid out after the pane has measured and clamped its scroll.
                let viewport = scroll.bounds();
                let max_offset = scroll.max_offset().height;
                let track_width = viewport.size.width.min(TRACK_WIDTH);
                let track_height = viewport.size.height - TRACK_INSET * 2.;
                if max_offset <= px(0.) || track_height <= px(0.) || track_width <= px(0.) {
                    return None;
                }

                let thumb_height = (track_height
                    * (viewport.size.height / (viewport.size.height + max_offset)))
                    .max(MIN_THUMB_HEIGHT.min(track_height * 0.75));
                let track_top = viewport.top() + TRACK_INSET;
                let travel = track_height - thumb_height;
                let thumb_top = travel * (-scroll.offset().y / max_offset).clamp(0., 1.);
                let scroll_to = move |pointer_y: Pixels,
                                      grab_offset: Pixels,
                                      window: &mut Window| {
                    let fraction = ((pointer_y - track_top - grab_offset) / travel).clamp(0., 1.);
                    let mut offset = scroll.offset();
                    offset.y = -max_offset * fraction;
                    scroll.set_offset(offset);
                    window.refresh();
                };

                let thumb_inset = TRACK_INSET.min(track_width / 4.);
                let click_to = scroll_to.clone();
                let mut bar = div()
                    .debug_selector(move || id.selector(""))
                    .size_full()
                    .relative()
                    .rounded_full()
                    .bg(theme.elevated)
                    .when(!cx.has_active_drag(), |el| el.block_mouse_except_scroll())
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        let within_thumb = event.position.y - track_top - thumb_top;
                        let grab_offset = if within_thumb >= px(0.) && within_thumb <= thumb_height
                        {
                            within_thumb
                        } else {
                            click_to(event.position.y, thumb_height / 2., window);
                            thumb_height / 2.
                        };
                        click_drag.0.set(Some((id, grab_offset)));
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .debug_selector(move || id.selector("-thumb"))
                            .absolute()
                            .top(thumb_top)
                            .left(thumb_inset)
                            .right(thumb_inset)
                            .h(thumb_height)
                            .rounded_full()
                            .bg(theme.muted),
                    )
                    .into_any_element();
                bar.layout_as_root(
                    size(track_width, track_height).map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                bar.prepaint_at(point(viewport.right() - track_width, track_top), window, cx);
                Some((bar, scroll_to))
            },
            move |_, rendered, window, cx| {
                if let Some((mut bar, scroll_to)) = rendered {
                    bar.paint(window, cx);
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture
                            && let Some((drag_id, grab_offset)) = move_drag.0.get()
                            && id == drag_id
                        {
                            if event.pressed_button == Some(MouseButton::Left) {
                                scroll_to(event.position.y, grab_offset, window);
                                cx.stop_propagation();
                            } else {
                                move_drag.end();
                            }
                        }
                    });
                }
            },
        )
        .absolute()
        .inset_0()
    }
}
