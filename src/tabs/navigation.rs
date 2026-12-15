//! Directional focus across the same split proportions as the workspace view.

use super::{DockEdge, DockLayout, GroupId, TabId, Tabs};
use std::ops::Range;

/// Normalized coordinates along and perpendicular to the direction of travel.
#[derive(Clone)]
struct Area {
    along: Range<f64>,
    across: Range<f64>,
}

impl Area {
    fn collect(self, layout: &DockLayout, horizontal: bool, groups: &mut Vec<(GroupId, Self)>) {
        match layout {
            DockLayout::Group(id) => groups.push((*id, self)),
            DockLayout::Split {
                horizontal: axis,
                share,
                first,
                second,
            } => {
                let fraction = DockLayout::first_share(*axis, *share, first, second);
                let mut a = self.clone();
                let mut b = self;
                let (left, right) = if *axis == horizontal {
                    (&mut a.along, &mut b.along)
                } else {
                    (&mut a.across, &mut b.across)
                };
                let boundary = left.start + (left.end - left.start) * f64::from(fraction);
                left.end = boundary;
                right.start = boundary;
                a.collect(first, horizontal, groups);
                b.collect(second, horizontal, groups);
            }
        }
    }

    fn distance(&self, other: &Self, forward: bool) -> Option<(f64, f64)> {
        let gap = if forward {
            other.along.start - self.along.end
        } else {
            self.along.start - other.along.end
        };
        let overlap =
            self.across.end.min(other.across.end) - self.across.start.max(other.across.start);
        // Ignore corners, including tiny rounding differences between nested splits.
        if gap < 0. || overlap <= f64::from(f32::EPSILON) {
            return None;
        }
        let center = |r: &Range<f64>| r.start.midpoint(r.end);
        Some((gap, (center(&self.across) - center(&other.across)).abs()))
    }
}

impl Tabs {
    /// Find the nearest aligned visible workspace without changing selection.
    /// With a single visible group, traverse its tabs in order. Never wrap.
    pub fn neighbor(&self, edge: DockEdge) -> Option<TabId> {
        let active = self.active()?;
        let forward = matches!(edge, DockEdge::Right | DockEdge::Bottom);
        if self.selected.len() == 1 {
            let index = self.tabs.iter().position(|tab| tab.id == active.id)?;
            let next = if forward {
                self.tabs[index + 1..].iter().find(|tab| !tab.minimized)
            } else {
                self.tabs[..index].iter().rev().find(|tab| !tab.minimized)
            };
            return next.map(|tab| tab.id);
        }

        let horizontal = matches!(edge, DockEdge::Left | DockEdge::Right);
        let mut groups = Vec::new();
        Area {
            along: 0.0..1.0,
            across: 0.0..1.0,
        }
        .collect(&self.layout, horizontal, &mut groups);
        let (_, source) = groups.iter().find(|(group, _)| *group == active.group)?;
        groups
            .iter()
            .filter_map(|(group, area)| {
                let id = *self.selected.get(group)?;
                let (gap, offset) = source.distance(area, forward)?;
                Some((id, gap, offset))
            })
            // Prefer adjacent edges, then aligned centers, then layout order.
            .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)))
            .map(|(id, ..)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::{DockEdge::*, Tabs};

    #[test]
    fn group_cycle_follows_header_order_and_never_changes_another_group() {
        let mut tabs = Tabs::default();
        let a = tabs.active_id().unwrap();
        let left = tabs.active().unwrap().group();
        let b = tabs.open_docked(left, Right).unwrap();
        let right = tabs.active().unwrap().group();
        let hidden = tabs.open_in(left).unwrap();
        let c = tabs.open_in(left).unwrap();
        let d = tabs.open_in(left).unwrap();
        tabs.minimize(hidden);
        tabs.move_active(false);
        tabs.activate(a);
        for (forward, expected) in [(true, d), (true, c), (true, a), (false, c)] {
            tabs.cycle_group(forward);
            assert_eq!(tabs.active_id(), Some(expected));
            assert_eq!(tabs.selected_in(right).unwrap().id(), b);
        }
        tabs.activate(b);
        tabs.cycle_group(true);
        assert_eq!(tabs.active_id(), Some(b));
        assert_eq!(tabs.neighbor(Left), Some(c));
        tabs.cycle(false);
        assert_eq!(tabs.active_id(), Some(a));
        tabs.close(a);
        assert_eq!(tabs.active_id(), Some(d));
        tabs.minimize(d);
        assert_eq!(tabs.active_id(), Some(c));
        tabs.minimize(c);
        assert_eq!(tabs.active_id(), Some(b));
        tabs.minimize(b);
        tabs.cycle_group(false);
        assert_eq!(tabs.active_id(), None);
    }

    #[test]
    fn stacked_tabs_skip_minimized_tabs_and_stop_at_edges() {
        let mut tabs = Tabs::default();
        let a = tabs.active_id().unwrap();
        let b = tabs.open();
        let c = tabs.open();
        tabs.minimize(b);
        assert_eq!(tabs.neighbor(Right), None);
        assert_eq!(tabs.neighbor(Bottom), None);
        assert_eq!(tabs.neighbor(Left), Some(a));
        assert_eq!(tabs.neighbor(Top), Some(a));
        assert_eq!(tabs.active_id(), Some(c));
        tabs.activate(a);
        assert_eq!(tabs.neighbor(Left), None);
        assert_eq!(tabs.neighbor(Right), Some(c));
        assert_eq!(tabs.neighbor(Bottom), Some(c));
        tabs.minimize(c);
        assert_eq!(tabs.neighbor(Right), None);
        tabs.minimize(a);
        assert_eq!(tabs.neighbor(Left), None);
    }

    #[test]
    fn splits_respect_the_selected_tab_and_resizing() {
        let mut tabs = Tabs::default();
        let left = tabs.active_id().unwrap();
        let top = tabs
            .open_docked(tabs.active().unwrap().group(), Right)
            .unwrap();
        let right = tabs.active().unwrap().group();
        let bottom = tabs.open_docked(right, Bottom).unwrap();
        let selected = tabs.open();
        tabs.activate(left);
        assert_eq!(tabs.neighbor(Right), Some(top));
        tabs.resize_dock(&[true], 0.25);
        assert_eq!(tabs.neighbor(Right), Some(selected));
        assert_eq!(tabs.neighbor(Top), None);
        assert_eq!(tabs.neighbor(Bottom), None);
        assert_eq!(tabs.active_id(), Some(left));
        tabs.minimize(selected);
        assert_eq!(tabs.neighbor(Right), Some(bottom));
        tabs.activate(top);
        assert_eq!(tabs.neighbor(Bottom), Some(bottom));
        assert_eq!(tabs.neighbor(Left), Some(left));
        assert_eq!(tabs.neighbor(Right), None);
    }

    #[test]
    fn skip_empty_panes_without_jumping_diagonally() {
        let mut tabs = Tabs::default();
        let left = tabs.active_id().unwrap();
        let group = tabs.active().unwrap().group();
        let right = tabs.open_docked(group, Right).unwrap();
        let right_group = tabs.active().unwrap().group();
        let mid = tabs.open_docked(group, Right).unwrap();
        let below = tabs.open_docked(group, Bottom).unwrap();
        let diagonal = tabs.open_docked(right_group, Bottom).unwrap();
        tabs.activate(left);
        assert_eq!(tabs.neighbor(Right), Some(mid));
        tabs.minimize(mid);
        assert_eq!(tabs.neighbor(Right), Some(right));
        tabs.minimize(right);
        assert_eq!(tabs.neighbor(Right), None);
        tabs.activate(below);
        assert_eq!(tabs.neighbor(Top), Some(left));
        assert_eq!(tabs.neighbor(Right), Some(diagonal));
    }
}
