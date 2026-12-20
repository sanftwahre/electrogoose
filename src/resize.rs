use std::{cell::RefCell, rc::Rc};

use electro_goose::{TabId, Tabs};
use gpui::{
    Bounds, Context, CursorStyle, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, canvas, fill, point, prelude::*, px, size,
};

use crate::{ExplorerShell, Theme, ux::Ux};

const HALF_WIDTH: Pixels = px(3.);
const REACH: Pixels = px(10.);

const EXPLORER_SHARE: f32 = 0.25;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Panel {
    Terminal,
    Logs,
    Chat,
    Operations,
}

impl Panel {
    fn min_height(self) -> Pixels {
        match self {
            Self::Terminal => px(90.),
            Self::Logs => px(72.),
            Self::Chat => px(156.),
            Self::Operations => px(120.),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) enum ResizeTarget {
    Dock(Vec<bool>),
    Preview(TabId),
    Panel {
        key: (TabId, Panel),
        available: Pixels,
        above: Vec<(Panel, Pixels)>,
        below: Vec<(Panel, Pixels)>,
    },
}

#[derive(Clone)]
struct Handle {
    target: ResizeTarget,
    horizontal: bool,
    share: f32,
    bounds: Bounds<Pixels>,
}

impl Handle {
    fn same_target(&self, other: &Self) -> bool {
        match (&self.target, &other.target) {
            (ResizeTarget::Panel { key: a, .. }, ResizeTarget::Panel { key: b, .. }) => a == b,
            (a, b) => a == b,
        }
    }

    fn strip(&self, radius: Pixels, extension: Pixels) -> Bounds<Pixels> {
        let mut strip = self.bounds.dilate(extension);
        if self.horizontal {
            strip.origin.x = self.bounds.left() + self.bounds.size.width * self.share - radius;
            strip.size.width = radius * 2.;
        } else {
            strip.origin.y = self.bounds.top() + self.bounds.size.height * self.share - radius;
            strip.size.height = radius * 2.;
        }
        strip
    }

    fn line(&self) -> Bounds<Pixels> {
        self.strip(HALF_WIDTH, px(0.))
    }

    // Extend past the endpoints too, so both halves of a crossing participate.
    fn reach(&self) -> Bounds<Pixels> {
        if matches!(self.target, ResizeTarget::Panel { .. }) {
            return self.line();
        }
        self.strip(REACH, REACH)
    }

    fn cursor(&self) -> CursorStyle {
        if self.horizontal {
            CursorStyle::ResizeColumn
        } else {
            CursorStyle::ResizeRow
        }
    }

    fn split_share(&self, delta: Point<Pixels>) -> f32 {
        let (distance, span) = if self.horizontal {
            (delta.x, self.bounds.size.width)
        } else {
            (delta.y, self.bounds.size.height)
        };
        if span <= px(0.) {
            return self.share;
        }
        let raw = self.share + distance / span;
        [0.3, 0.5, 0.7]
            .into_iter()
            .find(|s| (raw - s).abs() < 0.012)
            .unwrap_or(raw)
    }

    fn resize(&self, delta: Point<Pixels>, tabs: &mut Tabs, ux: &mut Ux) {
        match &self.target {
            ResizeTarget::Dock(path) => tabs.resize_dock(path, self.split_share(delta)),
            ResizeTarget::Preview(id) => {
                if let Some(tab) = tabs.get_mut(*id) {
                    tab.split.set_share(self.split_share(delta));
                }
            }
            ResizeTarget::Panel {
                key,
                available,
                above,
                below,
            } => {
                // A centered dialog grows equally in both directions.
                let (id, panel) = *key;
                let scale = if panel == Panel::Operations { 2. } else { 1. };
                let desired = self.bounds.size.height - delta.y * scale;
                // Keep panels below the divider anchored. Grow into the explorer
                // first, then shrink panels above, starting with the nearest.
                let mut space = *available;
                for &(other, height) in below {
                    ux.panel_heights.insert((id, other), height);
                    space -= height;
                }
                let share = space / (above.len() + 1) as f32;
                let mut reserve = px(0.);
                for &(other, _) in above {
                    reserve += other.min_height().min(share);
                }
                let height = desired
                    .max(panel.min_height())
                    .min((space - reserve).max(px(0.)));
                ux.panel_heights.insert(*key, height);
                space -= height;
                for &(other, original) in above {
                    reserve -= other.min_height().min(share);
                    let keep = original.min(space - reserve).max(px(0.));
                    ux.panel_heights.insert((id, other), keep);
                    space -= keep;
                }
            }
        }
    }
}

struct Grab {
    start: Point<Pixels>,
    handles: Vec<Handle>,
}

#[derive(Clone, Default)]
pub(super) struct ResizeDrag(Rc<RefCell<Option<Grab>>>);

impl ResizeDrag {
    fn paint(&self, handles: &[Handle], hovered: bool, theme: Theme, window: &mut gpui::Window) {
        let active = self.0.borrow();
        if let Some(grab) = active.as_ref()
            && let Some(first) = grab.handles.first()
        {
            window.set_window_cursor_style(
                if grab
                    .handles
                    .iter()
                    .any(|h| h.horizontal != first.horizontal)
                {
                    CursorStyle::Crosshair
                } else {
                    first.cursor()
                },
            );
        }
        let pointer = window.mouse_position();
        for h in handles {
            let highlight = active.as_ref().map_or_else(
                || hovered && h.reach().contains(&pointer),
                |grab| grab.handles.iter().any(|g| g.same_target(h)),
            );
            let line = h.line();
            // Keep the terminal's focus border visible under the wider hit area.
            if matches!(h.target, ResizeTarget::Panel { .. }) {
                if highlight {
                    window.paint_quad(fill(h.strip(px(1.), px(0.)), theme.accent));
                }
            } else {
                window.paint_quad(fill(
                    line,
                    if highlight {
                        theme.accent
                    } else {
                        theme.divider
                    },
                ));
            }
            let grip = if h.horizontal {
                point(px(1.), px(5.))
            } else {
                point(px(5.), px(1.))
            };
            window.paint_quad(
                fill(
                    Bounds::new(line.center() - grip, size(grip.x * 2., grip.y * 2.)),
                    theme.muted,
                )
                .corner_radii(px(1.)),
            );
        }
    }

    pub(super) fn end(&self) -> bool {
        self.0.borrow_mut().take().is_some()
    }
}

// Each frame measures the split containers before the shared overlay is prepainted.
#[derive(Default)]
pub(super) struct ResizeHandles(Rc<RefCell<Vec<Handle>>>);

impl ResizeHandles {
    pub(super) fn workspace(
        &self,
        shell: &ExplorerShell,
        selected: Option<TabId>,
        content: gpui::Stateful<gpui::Div>,
        theme: Theme,
        cx: &mut Context<ExplorerShell>,
    ) -> impl IntoElement {
        let mut body = gpui::div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(content.min_h(gpui::relative(EXPLORER_SHARE)));
        let Some(id) = selected else { return body };
        let height = |panel, default| {
            shell
                .ux
                .panel_heights
                .get(&(id, panel))
                .copied()
                .unwrap_or(px(default))
        };
        let mut panels = Vec::new();
        if let Some(terminal) = shell.terminals.get(&id).filter(|t| t.open) {
            panels.push(Panel::Terminal);
            body = body.child(terminal.panel(id, theme, height(Panel::Terminal, 268.), cx));
        }
        if let Some(log) = shell.files.log(id).filter(|log| log.open) {
            panels.push(Panel::Logs);
            body = body.child(log.panel(id, theme, height(Panel::Logs, 170.)));
        }
        if let Some(chat) = shell.chats.get(&id).filter(|chat| chat.open)
            && let Some(tab) = shell.tabs.get(id)
        {
            panels.push(Panel::Chat);
            body = body.child(chat.panel(
                tab,
                theme,
                height(Panel::Chat, 300.),
                &shell.scrollbar_drag,
                cx,
            ));
        }
        if panels.is_empty() {
            return body;
        }
        let handles = self.0.clone();
        body.on_children_prepainted(move |bounds, _, _| {
            let Some((explorer, rows)) = bounds.split_first() else {
                return;
            };
            let total = rows
                .last()
                .map_or(px(0.), |row| row.bottom() - explorer.top());
            let available = (total * (1. - EXPLORER_SHARE)).floor();
            // Start from the actual sizes, including any flex shrink in a short group.
            let visible: Vec<_> = panels
                .iter()
                .copied()
                .zip(rows)
                .map(|(panel, row)| (panel, row.size.height))
                .collect();
            for (index, (&panel, row)) in panels.iter().zip(rows).enumerate() {
                handles.borrow_mut().push(Handle {
                    target: ResizeTarget::Panel {
                        key: (id, panel),
                        available,
                        above: visible[..index].to_vec(),
                        below: visible[index + 1..].to_vec(),
                    },
                    bounds: *row,
                    horizontal: false,
                    share: 0.,
                });
            }
        })
    }

    pub(super) fn operations(&self, id: TabId) -> impl IntoElement {
        let handles = self.0.clone();
        canvas(
            move |bounds, window, _| {
                handles.borrow_mut().push(Handle {
                    target: ResizeTarget::Panel {
                        key: (id, Panel::Operations),
                        available: (window.viewport_size().height - px(32.)).max(px(0.)),
                        above: Vec::new(),
                        below: Vec::new(),
                    },
                    bounds: bounds.dilate(px(1.)),
                    horizontal: false,
                    share: 0.,
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn measure(
        &self,
        target: ResizeTarget,
        horizontal: bool,
        share: f32,
    ) -> impl IntoElement {
        let handles = self.0.clone();
        canvas(
            move |bounds, _, _| {
                handles.borrow_mut().push(Handle {
                    target,
                    horizontal,
                    share,
                    bounds,
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn overlay(
        self,
        drag: ResizeDrag,
        theme: Theme,
        cx: &Context<ExplorerShell>,
    ) -> impl IntoElement {
        let resize = cx.listener(|shell, event: &MouseMoveEvent, _, cx| {
            let active = shell.resize_drag.0.borrow();
            if let Some(grab) = active.as_ref() {
                for handle in &grab.handles {
                    handle.resize(event.position - grab.start, &mut shell.tabs, &mut shell.ux);
                }
                cx.stop_propagation();
                cx.notify();
            }
        });
        canvas(
            move |_, window, _| {
                let handles = self.0.take();
                let mut boxes = Vec::new();
                let mut add = |bounds, cursor| {
                    let hit = window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll);
                    boxes.push((hit, cursor));
                };
                for h in &handles {
                    add(h.line(), h.cursor());
                }
                // Only widen the hit area where dividers meet, leaving adjacent controls usable.
                for (i, h) in handles.iter().enumerate() {
                    for other in &handles[..i] {
                        let area = h.reach().intersect(&other.reach());
                        if !area.is_empty() {
                            add(
                                area,
                                if h.horizontal == other.horizontal {
                                    h.cursor()
                                } else {
                                    CursorStyle::Crosshair
                                },
                            );
                        }
                    }
                }
                (handles, boxes)
            },
            move |_, (handles, boxes), window, _| {
                for (hit, cursor) in &boxes {
                    window.set_cursor_style(*cursor, hit);
                }
                let hovered = boxes.iter().any(|(hit, _)| hit.is_hovered(window));
                drag.paint(&handles, hovered, theme, window);
                let boxes = Rc::new(boxes);
                let down_boxes = boxes.clone();
                let down_drag = drag.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && down_boxes.iter().any(|(hit, _)| hit.is_hovered(window))
                    {
                        let handles = handles
                            .iter()
                            .filter(|h| h.reach().contains(&event.position))
                            .cloned()
                            .collect();
                        down_drag.0.replace(Some(Grab {
                            start: event.position,
                            handles,
                        }));
                        cx.stop_propagation();
                        window.refresh();
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if drag.0.borrow().is_some() {
                        if event.pressed_button == Some(MouseButton::Left) {
                            resize(event, window, cx);
                        } else {
                            drag.end();
                            window.refresh();
                        }
                    } else if hovered || boxes.iter().any(|(hit, _)| hit.is_hovered(window)) {
                        window.refresh();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }
}
