//! A background press stays a normal click until the pointer starts dragging.
use super::*;
use crate::{explorer_view::TILE_INSET, file_list::tile_columns};
use gpui::{Bounds, DispatchPhase, Modifiers, MouseMoveEvent, MouseUpEvent, canvas, fill};
use std::ops::Range;

pub(super) struct Marquee {
    id: TabId,
    view: FileView,
    revision: (u64, bool),
    scroll: ScrollHandle,
    // Keep the origin in content coordinates so it can scroll off screen.
    origin: Point<Pixels>,
    pointer: Point<Pixels>,
    modifiers: Modifiers,
    original: BTreeSet<usize>,
    hits: Option<Hits>,
    cancelled: bool,
}

#[derive(PartialEq)]
struct Hits {
    rows: Range<usize>,
    columns: Range<usize>,
    stride: usize,
    count: usize,
}

impl Hits {
    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .clone()
            .flat_map(move |row| self.columns.clone().map(move |col| row * self.stride + col))
            .take_while(move |&i| i < self.count)
    }
}

impl Marquee {
    fn content_origin(&self) -> Point<Pixels> {
        self.scroll.bounds().origin + self.scroll.offset()
    }

    fn rect(&self) -> Bounds<Pixels> {
        let viewport = self.scroll.bounds();
        let end = self
            .pointer
            .clamp(&viewport.origin, &viewport.bottom_right())
            - self.content_origin();
        Bounds::from_corners(self.origin.min(&end), self.origin.max(&end))
    }

    fn hits(&self, count: usize, row_height: Pixels, margin: Pixels) -> Hits {
        let rect = self.rect();
        // Only include cells whose item (inside the gutter) intersects the box.
        let span = |start: Pixels, end: Pixels, step: Pixels, inset: Pixels| {
            let first = ((start + inset) / step).floor() as usize;
            let last = ((end - inset) / step).ceil() as usize;
            first..last
        };
        let (stride, columns, rows) = match self.view {
            FileView::Icons => {
                let stride = tile_columns(self.scroll.bounds().size.width);
                let mut cols = span(rect.left(), rect.right(), FILE_TILE_WIDTH, TILE_INSET);
                cols.end = cols.end.min(stride);
                (
                    stride,
                    cols,
                    span(rect.top(), rect.bottom(), FILE_TILE_HEIGHT, TILE_INSET),
                )
            }
            FileView::List => {
                let inside =
                    rect.right() > margin && rect.left() < self.scroll.bounds().size.width - margin;
                (
                    1,
                    0..usize::from(inside),
                    span(rect.top(), rect.bottom(), row_height, px(0.)),
                )
            }
        };
        Hits {
            rows,
            columns,
            stride,
            count,
        }
    }

    fn current(&self, shell: &ExplorerShell) -> bool {
        shell.tabs.active().is_some_and(|tab| {
            tab.id() == self.id
                && tab.file_view == self.view
                && Source::new(tab, &shell.remote).revision() == self.revision
        })
    }

    fn active(&self, shell: &ExplorerShell) -> bool {
        !self.cancelled && self.hits.is_some() && self.current(shell)
    }

    fn overlay_bounds(&self) -> Bounds<Pixels> {
        let mut bounds = self.rect() + self.content_origin();
        // A strictly vertical or horizontal drag should still draw a line.
        bounds.size = bounds.size.max(&size(px(1.), px(1.)));
        bounds.intersect(&self.scroll.bounds())
    }

    fn scroll_step(&self) -> Pixels {
        let bounds = self.scroll.bounds();
        let edge = px(20.).min(bounds.size.height / 2.);
        let delta = (bounds.top() + edge - self.pointer.y).max(px(0.))
            - (self.pointer.y - bounds.bottom() + edge).max(px(0.));
        let y = self.scroll.offset().y;
        (y + delta.clamp(px(-24.), px(24.)) * 0.5).clamp(-self.scroll.max_offset().height, px(0.))
            - y
    }
}

impl Source<'_> {
    fn selected_indices(&self) -> BTreeSet<usize> {
        match self {
            Source::Local(s) if s.selection_count() > 0 => s
                .visible_entries()
                .enumerate()
                .filter_map(|(i, e)| s.is_selected(&e.path).then_some(i))
                .collect(),
            Source::Remote(s) if s.selection_count() > 0 => s
                .visible_entries()
                .enumerate()
                .filter_map(|(i, e)| s.is_selected(&e.path).then_some(i))
                .collect(),
            _ => BTreeSet::new(),
        }
    }
}

impl ExplorerShell {
    pub(crate) fn end_marquee(&mut self, cx: &mut Context<Self>) {
        if self.ux.marquee.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn start_marquee(
        &mut self,
        id: TabId,
        scroll: &ScrollHandle,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.default_prevented() || self.media.role(id) == Some(MediaRole::Source) {
            return;
        }
        let Some(tab) = self.tabs.get(id) else { return };
        self.ux.marquee = Some(Marquee {
            id,
            view: tab.file_view,
            revision: Source::new(tab, &self.remote).revision(),
            scroll: scroll.clone(),
            origin: event.position - scroll.bounds().origin - scroll.offset(),
            pointer: event.position,
            modifiers: event.modifiers,
            original: BTreeSet::new(),
            hits: None,
            cancelled: false,
        });
        cx.notify();
    }

    fn apply_marquee(&mut self, id: TabId, indices: impl IntoIterator<Item = usize>) {
        self.ux.clear_file_cursor(id);
        if self.remote.contains(id) {
            self.remote.select_indices(id, indices);
        } else if let Some(tab) = self.tabs.get_mut(id) {
            tab.explorer.select_indices(indices);
        }
    }

    fn update_marquee(&mut self, pointer: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.ux.marquee.take() else {
            return;
        };
        if drag.cancelled || !drag.current(self) {
            drag.cancelled = true;
        } else if let Some(tab) = self.tabs.get(drag.id) {
            if drag.hits.is_none() {
                if (pointer - drag.pointer).magnitude() <= 3. {
                    self.ux.marquee = Some(drag);
                    return;
                }
                drag.original = Source::new(tab, &self.remote).selected_indices();
            }
            drag.pointer = pointer;
            let count = Source::new(tab, &self.remote).count();
            let hits = drag.hits(count, px(self.theme.row_height), window.rem_size() * 0.5);
            if drag.hits.as_ref() != Some(&hits) {
                if drag.modifiers.shift || drag.modifiers.secondary() {
                    let mut indices = drag.original.clone();
                    for i in hits.indices() {
                        if !indices.insert(i) && !drag.modifiers.shift {
                            indices.remove(&i);
                        }
                    }
                    self.apply_marquee(drag.id, indices);
                } else {
                    self.apply_marquee(drag.id, hits.indices());
                }
                drag.hits = Some(hits);
            }
        }
        self.ux.marquee = Some(drag);
        cx.notify();
    }

    pub(crate) fn cancel_marquee(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mut drag) = self.ux.marquee.take() else {
            return false;
        };
        if drag.active(self) {
            self.apply_marquee(drag.id, std::mem::take(&mut drag.original));
        }
        // Consume the eventual release so it cannot clear the restored selection.
        drag.cancelled = true;
        self.ux.marquee = Some(drag);
        cx.notify();
        true
    }

    pub(crate) fn scroll_marquee(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = &self.ux.marquee
            && drag.active(self)
        {
            let mut offset = drag.scroll.offset();
            offset.y += drag.scroll_step();
            drag.scroll.set_offset(offset);
            self.update_marquee(drag.pointer, window, cx);
        }
    }

    pub(crate) fn marquee_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.ux.marquee.as_ref().filter(|drag| drag.active(self));
        let rect = active.map(Marquee::overlay_bounds);
        let accent = self.theme.accent;
        if active.is_some_and(|drag| drag.scroll_step() != px(0.)) {
            cx.on_next_frame(window, Self::scroll_marquee);
        }
        // Register even before a press. A short gesture can finish between frames.
        let moved = cx.listener(|shell, event: &MouseMoveEvent, window, cx| {
            if event.pressed_button == Some(MouseButton::Left) {
                shell.update_marquee(event.position, window, cx);
            } else {
                shell.end_marquee(cx);
            }
        });
        let released = cx.listener(|shell, event: &MouseUpEvent, window, cx| {
            shell.update_marquee(event.position, window, cx);
            if let Some(drag) = shell.ux.marquee.take() {
                if drag.cancelled || drag.hits.is_some() {
                    cx.stop_propagation();
                }
                cx.notify();
            }
        });
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                if let Some(bounds) = rect {
                    window.paint_quad(
                        fill(bounds, accent.opacity(0.15))
                            .border_widths(px(1.))
                            .border_color(accent),
                    );
                }
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        moved(event, window, cx);
                    }
                });
                // Let GPUI clear pending clicks in capture before consuming the release.
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        released(event, window, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}
