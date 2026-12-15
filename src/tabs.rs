//! Window-independent workspace tab state.

use crate::{SplitLayout, settings::Settings};
use serde::{Deserialize, Serialize};
mod columns;
mod folders;
pub use columns::{FileColumn, FileColumns};
mod navigation;
mod session;
pub use session::SavedTabs;
use std::collections::HashMap;

/// A stable identifier for a workspace within this session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct TabId(u64);

impl TabId {
    /// Session-unique value suitable for identifying UI elements.
    pub fn value(self) -> u64 {
        self.0
    }
}

/// A group of tabs occupying one region of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct GroupId(u64);
impl GroupId {
    pub fn value(self) -> u64 {
        self.0
    }
}

/// Edge used to dock a tab beside another group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockEdge {
    Left,
    Right,
    Top,
    Bottom,
}

/// Binary layout of docked tab groups.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub enum DockLayout {
    Group(GroupId),
    Split {
        horizontal: bool,
        share: Option<f32>,
        first: Box<DockLayout>,
        second: Box<DockLayout>,
    },
}
impl DockLayout {
    /// Fraction occupied by the first pane, shared by rendering and focus navigation.
    pub fn first_share(horizontal: bool, share: Option<f32>, first: &Self, second: &Self) -> f32 {
        share.unwrap_or_else(|| {
            let a = first.axis_regions(horizontal) as f32;
            a / (a + second.axis_regions(horizontal) as f32)
        })
    }

    /// Number of equally sized regions along an axis. A split on the other
    /// axis occupies one region on this axis.
    pub fn axis_regions(&self, horizontal: bool) -> usize {
        match self {
            Self::Split {
                horizontal: axis,
                first,
                second,
                ..
            } if *axis == horizontal => {
                first.axis_regions(horizontal) + second.axis_regions(horizontal)
            }
            _ => 1,
        }
    }

    fn contains(&self, target: GroupId) -> bool {
        match self {
            Self::Group(id) => *id == target,
            Self::Split { first, second, .. } => first.contains(target) || second.contains(target),
        }
    }
    fn split(&mut self, target: GroupId, new: GroupId, edge: DockEdge) -> bool {
        match self {
            Self::Group(id) if *id == target => {
                let old = Self::Group(target);
                let new = Self::Group(new);
                let (first, second) = match edge {
                    DockEdge::Left | DockEdge::Top => (new, old),
                    _ => (old, new),
                };
                *self = Self::Split {
                    horizontal: matches!(edge, DockEdge::Left | DockEdge::Right),
                    share: None,
                    first: Box::new(first),
                    second: Box::new(second),
                };
                true
            }
            Self::Group(_) => false,
            Self::Split { first, second, .. } => {
                first.split(target, new, edge) || second.split(target, new, edge)
            }
        }
    }
    fn remove(self, target: GroupId) -> Option<Self> {
        match self {
            Self::Group(id) => (id != target).then_some(Self::Group(id)),
            Self::Split {
                horizontal,
                share,
                first,
                second,
            } => match (first.remove(target), second.remove(target)) {
                (Some(first), Some(second)) => Some(Self::Split {
                    horizontal,
                    share,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(remaining), None) | (None, Some(remaining)) => Some(remaining),
                (None, None) => None,
            },
        }
    }
}

/// How files are presented in a workspace.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileView {
    Icons,
    #[default]
    List,
}

/// State owned by one workspace.
#[derive(Debug)]
pub struct Tab {
    id: TabId,
    number: u64,
    minimized: bool,
    group: GroupId,
    pub split: SplitLayout,
    pub preview_visible: bool,
    pub file_view: FileView,
    pub columns: FileColumns,
    folders: folders::FolderViews,
    pub explorer: crate::explorer::Explorer,
}

impl Tab {
    pub fn id(&self) -> TabId {
        self.id
    }
    pub fn title(&self) -> String {
        format!("Workspace {}", self.number)
    }
    pub fn group(&self) -> GroupId {
        self.group
    }
    pub fn is_minimized(&self) -> bool {
        self.minimized
    }
}

/// Ordered workspaces. Minimized tabs retain their position in this order.
#[derive(Debug)]
pub struct Tabs {
    tabs: Vec<Tab>,
    settings: Settings,
    active: Option<TabId>,
    next_id: u64,
    next_group: u64,
    layout: DockLayout,
    selected: HashMap<GroupId, TabId>,
}

impl Default for Tabs {
    fn default() -> Self {
        Self::with_settings(Settings::default())
    }
}

impl Tabs {
    pub fn settings(&self) -> Settings {
        self.settings
    }

    pub fn set_defaults(&mut self, settings: Settings) {
        self.settings = settings;
    }

    pub fn with_settings(settings: Settings) -> Self {
        let mut tabs = Self {
            tabs: Vec::new(),
            settings,
            active: None,
            next_id: 1,
            next_group: 2,
            layout: DockLayout::Group(GroupId(1)),
            selected: HashMap::new(),
        };
        tabs.open();
        tabs
    }

    /// Reserve two workspaces for a separate, window-local Media Mode layout.
    pub fn media_workspaces(&mut self) -> (Self, TabId, TabId) {
        let mut tabs = Self {
            tabs: Vec::new(),
            settings: self.settings,
            active: None,
            next_id: self.next_id,
            next_group: self.next_group + 1,
            layout: DockLayout::Group(GroupId(self.next_group)),
            selected: HashMap::new(),
        };
        let source = tabs.open();
        let destination = tabs
            .open_docked(GroupId(self.next_group), DockEdge::Right)
            .expect("new destination workspace");
        self.next_id = tabs.next_id;
        self.next_group = tabs.next_group;
        let tab = tabs.get_mut(source).expect("new source workspace");
        tab.preview_visible = true;
        tab.split.set_share(0.42);
        if let Some(active) = self.active() {
            tab.explorer.path = active.explorer.path.clone();
            tab.explorer.show_hidden = active.explorer.show_hidden;
            tab.file_view = active.file_view;
        }
        let source_path = tab.explorer.path.clone();
        let tab = tabs
            .get_mut(destination)
            .expect("new destination workspace");
        tab.explorer.path = source_path;
        tab.preview_visible = false;
        tabs.activate(source);
        tabs.resize_dock(&[], 0.64);
        (tabs, source, destination)
    }

    pub fn all(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }
    pub fn active(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }
    pub fn active_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| Some(tab.id) == self.active)
    }
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }
    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn layout(&self) -> &DockLayout {
        &self.layout
    }
    /// Set the first child's share of a split, identified by its path in the layout tree.
    pub fn resize_dock(&mut self, path: &[bool], share: f32) {
        if !share.is_finite() {
            return;
        }
        let mut layout = &mut self.layout;
        for &second_child in path {
            match layout {
                DockLayout::Split { first, second, .. } => {
                    layout = if second_child { second } else { first };
                }
                DockLayout::Group(_) => return,
            }
        }
        if let DockLayout::Split { share: current, .. } = layout {
            *current = Some(share.clamp(0.1, 0.9));
        }
    }
    pub fn selected_in(&self, group: GroupId) -> Option<&Tab> {
        self.selected
            .get(&group)
            .and_then(|id| self.tabs.iter().find(|tab| tab.id == *id && !tab.minimized))
    }
    fn default_group(&self) -> GroupId {
        self.active().map(|tab| tab.group).unwrap_or_else(|| {
            fn first(layout: &DockLayout) -> GroupId {
                match layout {
                    DockLayout::Group(id) => *id,
                    DockLayout::Split { first: child, .. } => first(child),
                }
            }
            first(&self.layout)
        })
    }
    fn refresh_group(&mut self, group: GroupId) {
        if let Some(id) = self
            .tabs
            .iter()
            .find(|tab| tab.group == group && !tab.minimized)
            .map(|tab| tab.id)
        {
            self.selected.insert(group, id);
        } else {
            self.selected.remove(&group);
        }
    }
    fn remove_empty_group(&mut self, group: GroupId) {
        if !self.tabs.is_empty() && !self.tabs.iter().any(|tab| tab.group == group) {
            if let Some(layout) = self.layout.clone().remove(group) {
                self.layout = layout;
            }
            self.selected.remove(&group);
        }
    }

    /// Move a visible tab to a target tab's position and group.
    pub fn move_to(&mut self, source: TabId, target: TabId) {
        if source == target {
            return;
        }
        let Some(from) = self
            .tabs
            .iter()
            .position(|tab| tab.id == source && !tab.minimized)
        else {
            return;
        };
        let Some(to) = self
            .tabs
            .iter()
            .position(|tab| tab.id == target && !tab.minimized)
        else {
            return;
        };
        let old_group = self.tabs[from].group;
        let new_group = self.tabs[to].group;
        let mut tab = self.tabs.remove(from);
        tab.group = new_group;
        let target_index = if from < to { to - 1 } else { to };
        let insert = if old_group == new_group && from < to {
            target_index + 1
        } else {
            target_index
        };
        self.tabs.insert(insert, tab);
        if self.selected.get(&old_group) == Some(&source) {
            self.refresh_group(old_group);
        }
        self.remove_empty_group(old_group);
        self.activate(source);
    }

    /// Split a group and move a visible tab into the new region.
    pub fn dock(&mut self, source: TabId, target: GroupId, edge: DockEdge) {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.id == source && !tab.minimized)
        else {
            return;
        };
        let old = self.tabs[index].group;
        // Do not split a group with its only tab into an empty region.
        if old == target && self.tabs.iter().filter(|tab| tab.group == old).count() == 1 {
            return;
        }
        let new = GroupId(self.next_group);
        if !self.layout.split(target, new, edge) {
            return;
        }
        self.next_group = self
            .next_group
            .checked_add(1)
            .expect("group ID space exhausted");
        self.tabs[index].group = new;
        if self.selected.get(&old) == Some(&source) {
            self.refresh_group(old);
        }
        self.remove_empty_group(old);
        self.activate(source);
    }

    /// Open a fresh, independent workspace and select it.
    pub fn open(&mut self) -> TabId {
        self.open_in_existing_group(self.default_group())
    }

    /// Open a workspace in a particular docked group, if it still exists.
    pub fn open_in(&mut self, group: GroupId) -> Option<TabId> {
        self.layout
            .contains(group)
            .then(|| self.open_in_existing_group(group))
    }

    /// Create a workspace in a new region beside an existing group.
    pub fn open_docked(&mut self, group: GroupId, edge: DockEdge) -> Option<TabId> {
        let new_group = GroupId(self.next_group);
        if !self.layout.split(group, new_group, edge) {
            return None;
        }
        self.next_group = self
            .next_group
            .checked_add(1)
            .expect("group ID space exhausted");
        Some(self.open_in_existing_group(new_group))
    }

    fn open_in_existing_group(&mut self, group: GroupId) -> TabId {
        let id = TabId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("workspace ID space exhausted");
        let mut explorer = crate::explorer::Explorer::default();
        explorer.show_hidden = self.settings.show_hidden_files;
        self.tabs.push(Tab {
            id,
            number: id.0,
            minimized: false,
            group,
            split: SplitLayout::default(),
            preview_visible: self.settings.show_preview,
            file_view: self.settings.file_view,
            columns: FileColumns::default(),
            folders: Default::default(),
            explorer,
        });
        self.active = Some(id);
        self.selected.insert(group, id);
        id
    }

    /// Select a tab, restoring it if it was minimized.
    pub fn activate(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.minimized = false;
            self.active = Some(id);
            self.selected.insert(tab.group, id);
        }
    }

    fn select_near(&mut self, index: usize, group: GroupId) {
        // A different group's tabs can be interleaved in window order.
        let nearby = || {
            self.tabs[index..]
                .iter()
                .chain(self.tabs[..index].iter().rev())
                .filter(|tab| !tab.minimized)
        };
        let next = nearby()
            .find(|tab| tab.group == group)
            .map(|tab| tab.id)
            .or_else(|| nearby().find_map(|tab| self.selected.get(&tab.group).copied()));
        self.active = None;
        if let Some(id) = next {
            self.activate(id);
        }
    }

    /// Close a tab; closing the final tab creates a fresh workspace.
    pub fn close(&mut self, id: TabId) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let group = self.tabs[index].group;
        self.tabs.remove(index);
        if self.selected.get(&group) == Some(&id) {
            self.refresh_group(group);
        }
        self.remove_empty_group(group);
        if self.tabs.is_empty() {
            self.open();
        } else if self.active == Some(id) {
            self.select_near(index, group);
        }
    }

    /// Hide a workspace without losing its state or position.
    pub fn minimize(&mut self, id: TabId) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.tabs[index].minimized = true;
        let group = self.tabs[index].group;
        if self.selected.get(&group) == Some(&id) {
            self.refresh_group(group);
        }
        if self.active == Some(id) {
            self.select_near(index, group);
        }
    }

    /// Restore the first minimized workspace in tab order.
    pub fn restore_next(&mut self) {
        if let Some(id) = self.tabs.iter().find(|tab| tab.minimized).map(|tab| tab.id) {
            self.activate(id);
        }
    }

    /// Move the active tab one visible position in either direction.
    pub fn move_active(&mut self, right: bool) {
        let Some(index) = self.tabs.iter().position(|tab| Some(tab.id) == self.active) else {
            return;
        };
        let group = self.tabs[index].group;
        let other = if right {
            (index + 1..self.tabs.len())
                .find(|&i| !self.tabs[i].minimized && self.tabs[i].group == group)
        } else {
            (0..index)
                .rev()
                .find(|&i| !self.tabs[i].minimized && self.tabs[i].group == group)
        };
        if let Some(other) = other {
            let tab = self.tabs.remove(index);
            self.tabs.insert(other, tab);
        }
    }

    /// Cycle the visible tabs of the focused group in header order.
    pub fn cycle_group(&mut self, forward: bool) {
        if let Some(tab) = self.active() {
            self.cycle_visible(forward, Some(tab.group));
        }
    }

    /// Cycle visible workspaces across the entire window.
    pub fn cycle(&mut self, forward: bool) {
        self.cycle_visible(forward, None);
    }

    fn cycle_visible(&mut self, forward: bool, group: Option<GroupId>) {
        let Some(index) = self.tabs.iter().position(|tab| Some(tab.id) == self.active) else {
            return;
        };
        let mut others = self.tabs[index + 1..]
            .iter()
            .chain(&self.tabs[..index])
            .filter(|tab| !tab.minimized && group.is_none_or(|g| tab.group == g));
        let next = if forward {
            others.next()
        } else {
            others.next_back()
        };
        if let Some(tab) = next {
            self.activate(tab.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_view_settings_are_independent_and_survive_tab_changes() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        assert!(!tabs.active().unwrap().preview_visible);
        assert_eq!(tabs.active().unwrap().file_view, FileView::List);
        let tab = tabs.active_mut().unwrap();
        tab.preview_visible = true;
        tab.file_view = FileView::Icons;
        let second = tabs.open();
        assert!(!tabs.active().unwrap().preview_visible);
        assert_eq!(tabs.active().unwrap().file_view, FileView::List);
        tabs.get_mut(first).unwrap().preview_visible = false;
        assert_eq!(tabs.active_id(), Some(second));
        assert!(!tabs.get_mut(first).unwrap().preview_visible);
        tabs.get_mut(first).unwrap().preview_visible = true;
        tabs.activate(first);
        tabs.minimize(first);
        tabs.activate(first);
        assert!(tabs.active().unwrap().preview_visible);
        assert_eq!(tabs.active().unwrap().file_view, FileView::Icons);
        tabs.activate(second);
        assert!(!tabs.active().unwrap().preview_visible);
    }

    #[test]
    fn tabs_keep_independent_state_and_stable_identity() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        tabs.active_mut().unwrap().split.resize(-2);
        let second = tabs.open();
        assert_eq!(tabs.active().unwrap().split.list_percent(), 60);
        tabs.activate(first);
        assert_eq!(tabs.active().unwrap().split.list_percent(), 50);
        tabs.move_active(true);
        assert_eq!(
            tabs.all().iter().map(Tab::id).collect::<Vec<_>>(),
            vec![second, first]
        );
        tabs.close(second);
        assert_eq!(tabs.active_id(), Some(first));
    }

    #[test]
    fn minimize_restore_cycle_and_close_have_consistent_selection() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        let second = tabs.open();
        let third = tabs.open();
        tabs.minimize(second);
        tabs.cycle(true);
        assert_eq!(tabs.active_id(), Some(first));
        tabs.minimize(first);
        assert_eq!(tabs.active_id(), Some(third));
        tabs.minimize(third);
        assert_eq!(tabs.active_id(), None);
        tabs.restore_next();
        assert_eq!(tabs.active_id(), Some(first));
        tabs.minimize(first);
        tabs.activate(second);
        assert_eq!(tabs.active_id(), Some(second));
        assert_eq!(
            tabs.all().iter().map(Tab::id).collect::<Vec<_>>(),
            vec![first, second, third]
        );
        tabs.close(second);
        assert_eq!(tabs.active_id(), None);
        tabs.close(first);
        tabs.close(third);
        assert!(tabs.active().is_some());
        assert_eq!(tabs.all().len(), 1);
        assert_ne!(tabs.active_id(), Some(first));
    }

    #[test]
    fn docking_preserves_each_groups_selection_and_collapses_empty_groups() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        tabs.active_mut().unwrap().split.resize(-2);
        let second = tabs.open();
        let original = tabs.active().unwrap().group();
        tabs.dock(second, original, DockEdge::Right);
        let new_group = tabs.active().unwrap().group();
        assert_ne!(original, new_group);
        assert!(
            matches!(tabs.layout(), DockLayout::Split { horizontal: true, first, second, .. } if matches!(**first, DockLayout::Group(id) if id == original) && matches!(**second, DockLayout::Group(id) if id == new_group))
        );
        assert_eq!(tabs.selected_in(original).unwrap().id(), first);
        assert_eq!(tabs.selected_in(new_group).unwrap().id(), second);
        assert_eq!(tabs.selected_in(original).unwrap().split.list_percent(), 50);
        tabs.move_to(second, first);
        assert!(matches!(tabs.layout(), DockLayout::Group(id) if *id == original));
        assert_eq!(tabs.active_id(), Some(second));
        assert_eq!(
            tabs.all().iter().map(Tab::id).collect::<Vec<_>>(),
            vec![second, first]
        );
    }

    #[test]
    fn nested_docks_and_minimized_tabs_keep_their_group() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        let original = tabs.active().unwrap().group();
        let second = tabs.open();
        let third = tabs.open();
        tabs.dock(second, original, DockEdge::Top);
        let top = tabs.active().unwrap().group();
        assert!(
            matches!(tabs.layout(), DockLayout::Split { horizontal: false, first, .. } if matches!(**first, DockLayout::Group(id) if id == top))
        );
        tabs.dock(third, top, DockEdge::Left);
        let left = tabs.active().unwrap().group();
        assert_ne!(left, top);
        tabs.minimize(second);
        assert!(tabs.selected_in(top).is_none());
        tabs.activate(second);
        assert_eq!(tabs.selected_in(top).unwrap().id(), second);
        tabs.close(third);
        assert!(tabs.selected_in(left).is_none());
        assert_eq!(tabs.selected_in(original).unwrap().id(), first);
        assert!(matches!(
            tabs.layout(),
            DockLayout::Split {
                horizontal: false,
                ..
            }
        ));
    }

    #[test]
    fn opening_in_a_group_selects_it_even_if_another_group_is_active() {
        let mut tabs = Tabs::default();
        let original = tabs.active().unwrap().group();
        let second = tabs.open();
        tabs.dock(second, original, DockEdge::Right);
        let other = tabs.active().unwrap().group();
        let new = tabs.open_in(original).unwrap();
        assert_eq!(tabs.active_id(), Some(new));
        assert_eq!(tabs.selected_in(original).unwrap().id(), new);
        assert_eq!(tabs.selected_in(other).unwrap().id(), second);
        assert_eq!(tabs.open_in(GroupId(999)), None);
        assert_eq!(tabs.active_id(), Some(new));
    }

    #[test]
    fn opening_docked_workspaces_preserves_existing_selections() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        let original = tabs.active().unwrap().group();
        let right = tabs.open_docked(original, DockEdge::Right).unwrap();
        let right_group = tabs.active().unwrap().group();
        assert!(
            matches!(tabs.layout(), DockLayout::Split { horizontal: true, first, second, .. } if matches!(**first, DockLayout::Group(id) if id == original) && matches!(**second, DockLayout::Group(id) if id == right_group))
        );
        assert_eq!(tabs.selected_in(original).unwrap().id(), first);
        let bottom = tabs.open_docked(original, DockEdge::Bottom).unwrap();
        let bottom_group = tabs.active().unwrap().group();
        assert!(
            matches!(tabs.layout(), DockLayout::Split { first, .. } if matches!(**first, DockLayout::Split { horizontal: false, .. }))
        );
        assert_eq!(tabs.selected_in(original).unwrap().id(), first);
        assert_eq!(tabs.selected_in(right_group).unwrap().id(), right);
        assert_eq!(tabs.selected_in(bottom_group).unwrap().id(), bottom);
        assert_eq!(tabs.open_docked(GroupId(999), DockEdge::Right), None);
        assert_eq!(tabs.active_id(), Some(bottom));
        tabs.close(bottom);
        assert!(
            matches!(tabs.layout(), DockLayout::Split { horizontal: true, first, .. } if matches!(**first, DockLayout::Group(id) if id == original))
        );
    }

    #[test]
    fn repeated_splits_share_their_axis_and_other_axes_remain_independent() {
        let mut tabs = Tabs::default();
        let original = tabs.active().unwrap().group();
        tabs.open_docked(original, DockEdge::Right).unwrap();
        tabs.open_docked(original, DockEdge::Right).unwrap();
        let DockLayout::Split { first, second, .. } = tabs.layout() else {
            panic!("expected horizontal split");
        };
        assert_eq!(first.axis_regions(true), 2);
        assert_eq!(second.axis_regions(true), 1);
        assert_eq!(tabs.layout().axis_regions(true), 3);

        tabs.open_docked(original, DockEdge::Bottom).unwrap();
        assert_eq!(tabs.layout().axis_regions(true), 3);
        let DockLayout::Split { first, .. } = tabs.layout() else {
            panic!("expected horizontal split");
        };
        let DockLayout::Split { first, .. } = &**first else {
            panic!("expected nested horizontal split");
        };
        assert_eq!(first.axis_regions(true), 1);
        assert_eq!(first.axis_regions(false), 2);
    }

    #[test]
    fn dock_resizing_is_bounded_and_survives_nested_changes() {
        let mut tabs = Tabs::default();
        let original = tabs.active().unwrap().group();
        let right = tabs.open_docked(original, DockEdge::Right).unwrap();
        tabs.resize_dock(&[], 0.7);
        tabs.open_docked(original, DockEdge::Bottom).unwrap();
        tabs.resize_dock(&[false], 2.0);
        tabs.resize_dock(&[], f32::NAN);
        tabs.resize_dock(&[true, true], 0.2);
        assert!(
            matches!(tabs.layout(), DockLayout::Split { share: Some(value), first, .. }
            if *value == 0.7 && matches!(**first, DockLayout::Split { share: Some(value), .. } if value == 0.9))
        );
        tabs.close(right);
        assert!(
            matches!(tabs.layout(), DockLayout::Split { share: Some(value), .. } if *value == 0.9)
        );
    }

    #[test]
    fn invalid_drops_do_not_change_the_layout() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        let group = tabs.active().unwrap().group();
        tabs.dock(first, group, DockEdge::Left);
        tabs.dock(first, GroupId(999), DockEdge::Bottom);
        tabs.move_to(first, TabId(999));
        assert!(matches!(tabs.layout(), DockLayout::Group(id) if *id == group));
        assert_eq!(tabs.active_id(), Some(first));
    }

    #[test]
    fn unknown_ids_and_edges_are_safe() {
        let mut tabs = Tabs::default();
        let id = tabs.active_id().unwrap();
        tabs.close(TabId(999));
        tabs.minimize(TabId(999));
        tabs.activate(TabId(999));
        tabs.move_active(false);
        tabs.move_active(true);
        assert_eq!(tabs.active_id(), Some(id));
        assert_eq!(tabs.all().len(), 1);
    }
}
