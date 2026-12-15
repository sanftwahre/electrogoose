//! Keep the tab underline in strip coordinates so it can span several tabs.
use super::*;
use gpui::{Animation, AnimationExt, Bounds, Div, Stateful, canvas, fill};
use std::cell::Cell;

#[derive(Clone, Default)]
pub(crate) struct Underline(Rc<Cell<Option<Bounds<Pixels>>>>);

struct Glide {
    tab: TabId,
    from: Bounds<Pixels>,
    current: Bounds<Pixels>,
    started: Instant,
}

impl Glide {
    fn sample(&mut self, tab: TabId, target: Bounds<Pixels>, now: Instant, motion: bool) -> bool {
        if self.tab != tab {
            self.tab = tab;
            self.from = self.current;
            self.started = now;
        }
        let progress = now.duration_since(self.started).as_secs_f32() / 0.135;
        if !motion || progress >= 1. || self.from == target {
            self.from = target;
            self.current = target;
            return false;
        }
        // Retarget from the last painted position on rapid keyboard switches.
        let t = 1. - (1. - progress).powi(3);
        self.current = target;
        self.current.origin.x = self.from.left() + (target.left() - self.from.left()) * t;
        self.current.size.width =
            self.from.size.width + (target.size.width - self.from.size.width) * t;
        true
    }
}

impl Underline {
    pub fn measure(&self) -> impl IntoElement {
        let target = self.0.clone();
        canvas(
            move |bounds, _, _| target.set(Some(bounds)),
            |_, _, _, _| {},
        )
        .absolute()
        .left(px(6.))
        .right(px(6.))
        .bottom_0()
        .h(px(3.))
    }

    pub fn draw(self, tab: TabId, theme: Theme) -> impl IntoElement {
        // Paint last in the strip, above every sibling background. The strip's
        // element ID scopes the previous frame to a single docked group.
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let Some(mut target) = self.0.get() else {
                    return;
                };
                target.origin -= bounds.origin;
                window.with_global_id("tab-glide".into(), |id, window| {
                    window.with_element_state(id, |previous: Option<Glide>, window| {
                        let now = Instant::now();
                        let mut state = previous.unwrap_or(Glide {
                            tab,
                            from: target,
                            current: target,
                            started: now,
                        });
                        if state.sample(tab, target, now, theme.motion) {
                            window.request_animation_frame();
                        }
                        let mut line = state.current;
                        line.origin += bounds.origin;
                        window.paint_quad(fill(line, theme.accent).corner_radii(px(1.5)));
                        ((), state)
                    });
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

pub(crate) fn insertion_gap(id: TabId, after: bool, theme: Theme) -> AnyElement {
    let gap = div()
        .w(px(16.))
        .h_full()
        .flex_shrink_0()
        .border_color(theme.accent)
        .bg(theme.selected)
        .when(after, |el| el.border_r_2())
        .when(!after, |el| el.border_l_2());
    if theme.motion {
        gap.with_animation(
            ("insert", id.value()),
            Animation::new(Duration::from_millis(115)),
            |gap, t| gap.w(px(16. * t)),
        )
        .into_any_element()
    } else {
        gap.into_any_element()
    }
}

pub(super) struct Slide {
    backward: bool,
    started: Option<Instant>,
    offset: Pixels,
}

impl Ux {
    pub(crate) fn begin_slide(&mut self, id: TabId, backward: bool) {
        self.slides.insert(
            id,
            Slide {
                backward,
                started: None,
                offset: px(0.),
            },
        );
    }

    pub(crate) fn folder_transition(&self, id: TabId, body: Stateful<Div>) -> Stateful<Div> {
        body.when_some(self.slides.get(&id), |body, slide| {
            body.relative().left(slide.offset)
        })
    }
}

impl ExplorerShell {
    // Only animate the first ready frame of an intentional navigation. Hidden
    // tabs, refreshes and drag targets must never replay a previous transition.
    pub(crate) fn advance_slides(&mut self, window: &mut Window, cx: &App) {
        let now = Instant::now();
        self.ux.slides.retain(|&id, slide| {
            if !self.theme.motion || cx.has_active_drag() {
                return false;
            }
            let Some(tab) = self.tabs.get(id) else {
                return false;
            };
            if self.tabs.selected_in(tab.group()).map(Tab::id) != Some(id) {
                return false;
            }
            let ready = if let Some(state) = self.remote.state(id) {
                match state.listing {
                    RemoteListing::Loading => false,
                    RemoteListing::Ready(_) => true,
                    _ => return false,
                }
            } else {
                match tab.explorer.listing {
                    Listing::Loading(_) => false,
                    Listing::Ready { .. } => true,
                    _ => return false,
                }
            };
            if !ready {
                return slide.started.is_none();
            }
            let start = *slide.started.get_or_insert(now);
            let t = now.duration_since(start).as_secs_f32() / 0.130;
            if t >= 1. {
                return false;
            }
            let sign = if slide.backward { -1. } else { 1. };
            slide.offset = px((sign * 9. * (1. - t).powi(2)).round());
            window.request_animation_frame();
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underline_glides_between_measured_tabs_and_can_reverse_immediately() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        let second = tabs.open();
        let a = Bounds::new(point(px(3.), px(20.)), size(px(86.), px(3.)));
        let b = Bounds::new(point(px(300.), px(20.)), size(px(180.), px(3.)));
        let now = Instant::now();
        let mut glide = Glide {
            tab: first,
            from: a,
            current: a,
            started: now,
        };
        assert!(glide.sample(second, b, now, true));
        assert_eq!(glide.current, a);
        let halfway = now + Duration::from_millis(65);
        assert!(glide.sample(second, b, halfway, true));
        let mid = glide.current;
        assert!(mid.left() > a.left() && mid.left() < b.left());
        assert!(mid.size.width > a.size.width && mid.size.width < b.size.width);
        assert!(glide.sample(first, a, halfway, true));
        assert_eq!(glide.current, mid);
        assert!(!glide.sample(first, a, halfway + Duration::from_millis(136), true));
        assert_eq!(glide.current, a);
        assert!(!glide.sample(second, b, halfway + Duration::from_millis(137), false));
        assert_eq!(glide.current, b);
    }
}
