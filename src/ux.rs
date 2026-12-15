//! Window-local browsing state. File actions still run through the operation queue.
mod comparison;
mod folder_sizes;
pub(crate) use folder_sizes::{FolderSize, SizeRequest};
pub(crate) mod find;
mod look;
mod marquee;
pub(crate) mod motion;
mod spring;
pub(crate) use spring::local_spring_target;
mod navigator;
use super::*;
use electro_goose::media::MediaKind;
use gpui::{Entity, Hsla};
use media_preview::{MediaPreview, PreviewKey};
mod palette;
mod selection;
use navigator::Panel;
pub(crate) use palette::Palette;
use palette::Scope;
use selection::{FileCursor, Source};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    time::{Duration, Instant},
};

pub(super) struct Ux {
    pub docking: Option<(GroupId, DockEdge)>,
    pub reorder: Option<(TabId, bool)>,
    pub tab_scrolls: HashMap<GroupId, ScrollHandle>,
    last_active_tab: Option<(GroupId, TabId, usize)>,
    pub panel_heights: HashMap<(TabId, resize::Panel), Pixels>,
    pub available: HashMap<TabId, u64>,
    pub remaining: usize,
    pub colors: HashMap<TabId, Hsla>,
    pub panel: Option<Panel>,
    pub look: Option<TabId>,
    pub look_path: Option<PathBuf>,
    folder_sizes: HashMap<TabId, folder_sizes::Scans>,
    pub searches: HashMap<TabId, find::Bar>,
    find_targets: HashMap<TabId, find::Target>,
    pub find: Option<(TabId, String, String)>,
    pub arrivals: HashMap<PathBuf, Instant>,
    pub strip: bool,
    pub recent: VecDeque<PathBuf>,
    pub positions: HashMap<(TabId, PathBuf), (Point<Pixels>, usize)>,
    slides: HashMap<TabId, motion::Slide>,
    pub reveal: HashMap<TabId, usize>,
    marquee: Option<marquee::Marquee>,
    cursors: HashMap<TabId, FileCursor>,
    spring: Option<(TabId, address_bar::Address, Task<()>)>,
    spring_origin: Option<(TabId, address_bar::Address)>,
    pub thumbs: crate::media_preview::thumbnails::Cache,
    pub reviewed: std::collections::HashSet<PathBuf>,
    pub copied: std::collections::HashSet<PathBuf>,
    history: VecDeque<Command>,
    shelf: BTreeMap<PathBuf, TabId>,
    previews: [Entity<MediaPreview>; 2],
    zoom: f32,
    pan: Point<f32>,
    find_timeout: Option<Task<()>>,
    pub about: bool,
    pub blink: bool,
    pub job: Option<Task<()>>,
    pub profiles: Option<Result<Vec<electro_goose::remote::security::ConnectionProfile>, String>>,
}
impl Ux {
    pub fn new(cx: &mut Context<ExplorerShell>) -> Self {
        let previews = std::array::from_fn(|_| {
            let e = cx.new(|_| MediaPreview::default());
            cx.observe(&e, |_, _, cx| cx.notify()).detach();
            e
        });
        Self {
            previews,
            docking: None,
            reorder: None,
            tab_scrolls: Default::default(),
            last_active_tab: None,
            panel_heights: Default::default(),
            available: Default::default(),
            remaining: 0,
            colors: Default::default(),
            panel: None,
            look: None,
            look_path: None,
            folder_sizes: Default::default(),
            searches: Default::default(),
            find_targets: Default::default(),
            find: None,
            arrivals: Default::default(),
            strip: false,
            recent: Default::default(),
            positions: Default::default(),
            slides: Default::default(),
            reveal: Default::default(),
            marquee: None,
            cursors: Default::default(),
            spring: None,
            spring_origin: None,
            thumbs: Default::default(),
            reviewed: Default::default(),
            copied: Default::default(),
            history: Default::default(),
            shelf: Default::default(),
            zoom: 1.,
            pan: point(0.5, 0.5),
            find_timeout: None,
            about: false,
            blink: false,
            job: None,
            profiles: None,
        }
    }
    pub fn query(&self, id: TabId) -> Option<String> {
        self.find
            .as_ref()
            .filter(|(tab, ..)| *tab == id)
            .map(|(_, q, _)| q.clone())
    }
    pub fn forget(&mut self, id: TabId) {
        self.folder_sizes.remove(&id);
        self.searches.remove(&id);
        self.find_targets.remove(&id);
        self.available.remove(&id);
        self.panel_heights.retain(|(tab, _), _| *tab != id);
        self.colors.remove(&id);
        self.positions.retain(|(tab, _), _| *tab != id);
        self.slides.remove(&id);
        self.reveal.remove(&id);
        self.cursors.remove(&id);
        if self.look == Some(id) {
            self.look = None;
        }
    }
    pub(super) fn clear_file_cursor(&mut self, id: TabId) {
        self.cursors.remove(&id);
    }
    pub fn record(&mut self, c: Command) {
        self.history.retain(|x| *x != c);
        self.history.push_front(c);
        self.history.truncate(5);
    }
    pub fn remember(&mut self, id: TabId, path: PathBuf, scroll: Point<Pixels>, n: usize) {
        if path.as_os_str().is_empty() {
            return;
        }
        self.recent.retain(|p| p != &path);
        self.recent.push_front(path.clone());
        self.recent.truncate(40);
        if self.positions.len() >= 128 {
            self.positions.clear();
        }
        self.positions.insert((id, path), (scroll, n));
    }
}
impl ExplorerShell {
    /// Reveal a newly focused or reordered tab once. Leave manual scrolling alone.
    pub(super) fn reveal_active_tab(&mut self) {
        let active = self.tabs.active().map(|tab| {
            let index = self
                .tabs
                .all()
                .iter()
                .take_while(|t| t.id() != tab.id())
                .filter(|t| t.group() == tab.group() && !t.is_minimized())
                .count();
            (tab.group(), tab.id(), index)
        });
        if active != self.ux.last_active_tab {
            self.ux.last_active_tab = active;
            self.ux
                .tab_scrolls
                .retain(|group, _| self.tabs.selected_in(*group).is_some());
            if let Some((group, _, index)) = active {
                self.ux
                    .tab_scrolls
                    .entry(group)
                    .or_default()
                    .scroll_to_item(index);
            }
        }
    }

    pub(super) fn highlight_arrivals(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let now = Instant::now();
        for path in paths {
            self.ux.arrivals.insert(path, now);
        }
        let timer = cx.background_executor().timer(Duration::from_secs(3));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.ux.arrivals.retain(|_, t| *t > now);
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn browse_ready(&self, window: &Window, cx: &App) -> bool {
        self.address.is_none()
            && self.palette.is_none()
            && !self.files.dialog_open()
            && !self.files.menu_open()
            && !self.media_menu_open()
            && self.column_menu.is_none()
            && !self.remote.dialog_open()
            && !self.operations.open()
            && self.tab_menu.is_none()
            && self.new_workspace_menu.is_none()
            && !cx.has_active_drag()
            && !self.ux.about
            && (self.focus.is_focused(window)
                || [MediaRole::Source, MediaRole::Destination]
                    .iter()
                    .any(|r| self.media.focus(*r).is_focused(window)))
    }
    pub(super) fn browse_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.browse_ready(window, cx) {
            return false;
        }
        let k = &event.keystroke;
        let Some(id) = self.tabs.active_id() else {
            return false;
        };
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return false;
        }
        if self.ux.look.is_some() && matches!(k.key.as_str(), "left" | "right") {
            self.step_file(k.key == "right", window, cx);
            return true;
        }
        if self.ux.look.is_some() || self.media.active() {
            return false;
        }
        if matches!(k.key.as_str(), "home" | "end")
            || (k.modifiers.shift && matches!(k.key.as_str(), "up" | "down"))
        {
            let Some(tab) = self.tabs.get(id) else {
                return false;
            };
            let source = Source::new(tab, &self.remote);
            if let Some(last) = source.count().checked_sub(1) {
                let tip = self.file_cursor(tab).or_else(|| source.range_tip());
                let index = match k.key.as_str() {
                    "home" => 0,
                    "end" => last,
                    "up" => tip.unwrap_or(0).saturating_sub(1),
                    _ => tip.map_or(0, |i| (i + 1).min(last)),
                };
                self.ux.find = None;
                self.select_file_index(
                    id,
                    index,
                    if k.modifiers.shift {
                        SelectionMode::Range
                    } else {
                        SelectionMode::Replace
                    },
                    cx,
                );
            }
            return true;
        }
        if self.ux.searches.contains_key(&id) {
            return false;
        }
        let mut q = self
            .ux
            .find
            .as_ref()
            .filter(|(tab, ..)| *tab == id)
            .map(|(_, q, _)| q.clone())
            .unwrap_or_default();
        if k.key == "backspace" {
            q.pop();
        } else if let Some(ch) = k
            .key_char
            .as_deref()
            .or_else(|| (k.key.chars().count() == 1).then_some(&k.key))
            .filter(|s| !s.chars().any(char::is_control))
        {
            q.push_str(ch);
        } else {
            return false;
        }
        if q.is_empty() {
            self.ux.find = None;
            cx.notify();
            return true;
        }
        let matches: Vec<_> = self.find_files(id, &q).collect();
        if let Some((i, ..)) = matches.first() {
            self.pick_file(id, *i, cx);
        }
        self.show_find_status(id, q, usize::from(!matches.is_empty()), matches.len(), cx);
        true
    }

    fn show_find_status(
        &mut self,
        id: TabId,
        q: String,
        current: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) {
        let status = format!("Find “{q}” · {current}/{total} in loaded items");
        self.ux.find = Some((id, q, status));
        let timer = cx.background_executor().timer(Duration::from_millis(1500));
        self.ux.find_timeout = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.ux.find = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn find_files(&self, id: TabId, q: &str) -> impl Iterator<Item = (usize, String, bool)> {
        let q = q.to_lowercase();
        let remote = self.remote.state(id);
        let local = self.tabs.get(id).filter(|_| remote.is_none());
        remote
            .into_iter()
            .flat_map(|s| s.visible_entries())
            .map(|e| {
                (
                    String::from_utf8_lossy(&e.name),
                    e.kind == electro_goose::remote_workspace::EntryKind::Directory,
                )
            })
            .chain(
                local
                    .into_iter()
                    .flat_map(|t| t.explorer.visible_entries())
                    .map(|e| (e.name.to_string_lossy(), e.is_dir)),
            )
            .enumerate()
            .filter(move |(_, (name, _))| q.is_empty() || name.to_lowercase().contains(&q))
            .map(|(index, (name, folder))| (index, name.into_owned(), folder))
    }
    fn pick_file(&mut self, id: TabId, index: usize, cx: &mut Context<Self>) {
        self.select_file_index(id, index, SelectionMode::Replace, cx);
    }

    fn select_file_index(
        &mut self,
        id: TabId,
        index: usize,
        mode: SelectionMode,
        cx: &mut Context<Self>,
    ) {
        self.ux.cursors.remove(&id);
        if self.remote.contains(id) {
            self.remote.select_index(id, index, mode);
        } else if let Some(tab) = self.tabs.get_mut(id)
            && let Some(e) = tab.explorer.visible_entry(index)
        {
            let path = e.path.clone();
            tab.explorer.select(&path, mode);
        }
        if let Some(role) = self.media.role(id) {
            self.media.scroll(role).reveal(index);
            self.sync_media_preview(cx);
        } else {
            self.ux.reveal.insert(id, index);
        }
        cx.notify();
    }
    pub(super) fn step_file(&mut self, forward: bool, window: &Window, cx: &mut Context<Self>) {
        if !self.browse_ready(window, cx) {
            return;
        }
        if self.ux.look.is_some() || self.media.active() {
            if let Some(id) = self.ux.look
                && let Some(tab) = self.tabs.get(id)
            {
                let state = &tab.explorer;
                let at = state.visible_entries().position(|e| {
                    self.ux
                        .look_path
                        .as_ref()
                        .map_or_else(|| state.is_selected(&e.path), |path| &e.path == path)
                });
                let next = {
                    let mut indices = state
                        .visible_entries()
                        .enumerate()
                        .filter(|(_, e)| e.media_kind().is_some())
                        .map(|(i, _)| i);
                    if forward {
                        indices.find(|i| at.is_none_or(|at| *i > at))
                    } else {
                        indices.take_while(|i| at.is_none_or(|at| *i < at)).last()
                    }
                };
                if let Some(index) = next {
                    if self.media.active() {
                        self.pick_file(id, index, cx);
                    } else {
                        // Quick Look has its own cursor. The list keeps its selection and offset.
                        self.ux.look_path = state.visible_entry(index).map(|e| e.path.clone());
                        cx.notify();
                    }
                }
            } else {
                self.media_list_move(forward, window, cx);
            }
            return;
        }
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let id = tab.id();
        let source = Source::new(tab, &self.remote);
        let n = source.count();
        if n == 0 {
            return;
        }
        let at = self.file_cursor(tab).or_else(|| source.range_tip());
        if let Some((tab, q, _)) = &self.ux.find
            && *tab == id
            && self.ux.look.is_none()
        {
            let matches: Vec<_> = self.find_files(id, q).collect();
            if !matches.is_empty() {
                let current = matches.iter().position(|(i, ..)| Some(*i) == at);
                let next = if forward {
                    current.map_or(0, |i| (i + 1) % matches.len())
                } else {
                    current
                        .unwrap_or(0)
                        .checked_sub(1)
                        .unwrap_or(matches.len() - 1)
                };
                let q = q.clone();
                self.pick_file(id, matches[next].0, cx);
                self.show_find_status(id, q, next + 1, matches.len(), cx);
            }
            return;
        }
        let next = at.map_or(0, |i| {
            if forward {
                (i + 1).min(n - 1)
            } else {
                i.saturating_sub(1)
            }
        });
        self.pick_file(id, next, cx);
    }
}

pub(crate) fn empty(t: Theme, message: &'static str, icon: &'static str) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .text_color(t.muted)
        .child(
            svg()
                .path(icon)
                .w(px(96.))
                .max_w_full()
                .h(px(80.))
                .text_color(t.muted),
        )
        .child(message)
}
