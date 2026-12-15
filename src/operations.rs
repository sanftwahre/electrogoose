//! Workers outlive their tabs. Each workspace sees only its own operations.
mod actions;
mod arrivals;
mod command;
mod table;
pub(super) mod transfers;
pub(crate) use arrivals::Folder;

use super::*;
use gpui::{Animation, AnimationExt, PathBuilder, canvas};
use std::{collections::VecDeque, time::Duration};

fn unit(bytes: u64) -> (u64, &'static str) {
    let index = bytes.checked_ilog2().unwrap_or(0) / 10;
    (
        1 << (10 * index),
        ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"][index as usize],
    )
}

fn number(bytes: u64, scale: u64) -> String {
    let tenths = (bytes as u128 * 10 + scale as u128 / 2) / scale as u128;
    match tenths % 10 {
        0 if bytes > 0 && tenths == 0 => "<0.1".into(),
        0 => (tenths / 10).to_string(),
        digit => format!("{}.{digit}", tenths / 10),
    }
}

pub(super) fn amount(bytes: u64) -> String {
    let (scale, suffix) = unit(bytes);
    format!("{} {suffix}", number(bytes, scale))
}

pub(super) fn progress_text(done: u64, total: Option<u64>) -> String {
    let Some(total) = total.filter(|&n| n >= done) else {
        return amount(done);
    };
    let (scale, suffix) = unit(total);
    format!("{}/{} {suffix}", number(done, scale), number(total, scale))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Key {
    Remote(TabId),
    RemoteMutation(u64),
    Local(u64),
    Media,
}

enum Status {
    Message(String),
    Transfer {
        action: &'static str,
        progress: String,
        rate: Option<u64>,
    },
}

impl Status {
    fn text(&self) -> String {
        match self {
            Self::Message(text) => text.clone(),
            Self::Transfer {
                action,
                progress,
                rate,
            } => match rate {
                Some(rate) => format!("{action} · {progress} · {}/s", amount(*rate)),
                None => format!("{action} · {progress}"),
            },
        }
    }
}

struct Running {
    key: Key,
    detail: String,
    status: Status,
    fraction: Option<f32>,
    cancelling: bool,
    source_tabs: Vec<TabId>,
    tab: TabId,
    started: std::time::Instant,
    incoming: Option<arrivals::Incoming>,
}

impl Running {
    fn workspaces(&self) -> impl Iterator<Item = TabId> + '_ {
        std::iter::once(self.tab).chain(
            self.source_tabs
                .iter()
                .copied()
                .filter(|&id| id != self.tab),
        )
    }
}

struct Overlay {
    tab: TabId,
    scroll: ScrollHandle,
    transfers: gpui::UniformListScrollHandle,
    menu: Option<Point<Pixels>>,
    actions: Option<(transfers::Row, Point<Pixels>)>,
    notice: Option<&'static str>,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

#[derive(Default)]
pub(super) struct Operations {
    next_mutation: u64,
    active: Vec<Running>,
    batches: Vec<transfers::Batch>,
    history: HashMap<TabId, VecDeque<gpui::SharedString>>,
    arrivals: arrivals::Arrivals,
    remote_history: VecDeque<(u128, String)>,
    overlay: Option<Overlay>,
}

impl Operations {
    pub fn busy(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn remote_mutation(&mut self, tab: TabId, text: String) -> Key {
        let key = Key::RemoteMutation(self.next_mutation);
        self.next_mutation = self.next_mutation.wrapping_add(1);
        self.start(key, tab, vec![], String::new());
        self.update(key, text, None);
        key
    }

    pub fn open(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn start(&mut self, key: Key, tab: TabId, source_tabs: Vec<TabId>, detail: String) {
        let op = Running {
            key,
            detail,
            status: Status::Message(String::new()),
            fraction: None,
            cancelling: false,
            source_tabs,
            tab,
            started: std::time::Instant::now(),
            incoming: None,
        };
        for id in op.workspaces() {
            self.history.entry(id).or_default();
        }
        self.active.push(op);
    }

    fn active_in(&self, tab: TabId) -> impl Iterator<Item = &Running> + Clone {
        self.active
            .iter()
            .filter(move |op| op.workspaces().any(|id| id == tab))
    }

    fn clear_history(&mut self, tab: TabId) {
        if let Some(results) = self.history.get_mut(&tab) {
            results.clear();
        }
        self.remove_finished_batches(tab);
        if let Some(overlay) = &mut self.overlay {
            overlay.actions = None;
            overlay.notice = None;
        }
    }

    pub fn close_tab(&mut self, tab: TabId) {
        self.forget_arrivals(tab);
        self.history.remove(&tab);
        self.batches.retain_mut(|batch| {
            batch.visible_in.retain(|&id| id != tab);
            !batch.visible_in.is_empty()
        });
    }

    pub fn indicator(&self, id: TabId) -> Option<String> {
        let indicators: Vec<_> = self
            .active
            .iter()
            .filter_map(|op| {
                let role = if op.tab == id && (op.incoming.is_some() || !op.source_tabs.is_empty())
                {
                    "↓ Receiving"
                } else if op.source_tabs.contains(&id) {
                    "↑ Sending"
                } else {
                    return None;
                };
                Some(
                    op.fraction
                        .map_or_else(|| role.to_owned(), |n| format!("{role} {:.0}%", n * 100.)),
                )
            })
            .collect();
        (!indicators.is_empty()).then(|| indicators.join(" · "))
    }

    pub fn remote_history(&self) -> Vec<(u128, String)> {
        self.remote_history.iter().cloned().collect()
    }

    pub fn update(&mut self, key: Key, text: String, fraction: Option<f32>) {
        if let Some(item) = self.active.iter_mut().find(|item| item.key == key) {
            item.status = Status::Message(text);
            item.fraction = fraction;
        }
    }

    pub fn cancelling(&mut self, id: TabId) {
        if let Some(op) = self.active.iter_mut().find(|op| op.key == Key::Remote(id)) {
            op.cancelling = true;
            op.status = Status::Message("Cancelling transfer…".into());
        }
    }

    pub fn transfer(&mut self, id: TabId, action: &'static str, done: u64, total: Option<u64>) {
        let Some(op) = self.active.iter_mut().find(|op| op.key == Key::Remote(id)) else {
            return;
        };
        op.fraction = total
            .filter(|&n| n > 0 && n >= done)
            .map(|n| done as f32 / n as f32);
        let seconds = op.started.elapsed().as_secs_f64();
        op.status = Status::Transfer {
            action,
            progress: progress_text(done, total),
            rate: (action != "Paused" && seconds >= 0.5 && done > 0)
                .then(|| (done as f64 / seconds) as u64),
        };
    }

    pub fn finish(&mut self, key: Key, result: String) {
        if let Some(index) = self.active.iter().position(|item| item.key == key) {
            let op = self.active.remove(index);
            if let Key::Remote(id) = key
                && let Some(batch) = self
                    .batches
                    .iter_mut()
                    .find(|batch| batch.active && batch.endpoints.target == id)
            {
                batch.active = false;
                // The table keeps the sender for row actions. Wake the observer
                // once more so it exits when the worker is no longer registered.
                batch.updates.send_modify(|_| {});
            }
            if matches!(key, Key::Remote(_) | Key::RemoteMutation(_)) {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis();
                let route = if op.detail.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", op.detail)
                };
                self.remote_history
                    .push_front((now, format!("SFTP · {result}{route}")));
                self.remote_history.truncate(activity::LIMIT);
            }
            let result = gpui::SharedString::from(result);
            for id in op.workspaces() {
                // A workspace may have closed while the worker was running.
                if let Some(history) = self.history.get_mut(&id) {
                    history.push_front(result.clone());
                    history.truncate(activity::LIMIT);
                }
            }
        }
    }

    pub fn status(
        &self,
        tab: Option<TabId>,
        idle: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let Some(tab) = tab else { return idle() };
        let mut active = self.active_in(tab);
        match (active.next(), active.next()) {
            (None, _) => idle(),
            (Some(op), None) if op.key == Key::Remote(tab) && !op.cancelling => {
                Some(format!("{} · Esc to cancel", op.status.text()))
            }
            (Some(op), None) => Some(op.status.text()),
            _ => None,
        }
    }

    fn progress(&self, tab: TabId) -> (usize, Option<f32>) {
        let mut count = 0;
        let mut sum = Some(0.);
        for op in self.active_in(tab) {
            count += 1;
            sum = sum.zip(op.fraction).map(|(sum, fraction)| sum + fraction);
        }
        (
            count,
            sum.filter(|_| count > 0).map(|sum| sum / count as f32),
        )
    }
}

fn ring(theme: Theme, count: usize, fraction: Option<f32>) -> AnyElement {
    let draw = move |phase: f32| {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let center = bounds.center();
                let mut path = PathBuilder::stroke(px(1.7));
                let sweep = fraction.unwrap_or(0.28);
                if sweep <= 0. {
                    return;
                }
                for i in 0..=64 {
                    let angle = (phase - 0.25 + sweep * i as f32 / 64.) * std::f32::consts::TAU;
                    let p = center + point(px(angle.cos() * 9.), px(angle.sin() * 9.));
                    if i == 0 {
                        path.move_to(p)
                    } else {
                        path.line_to(p)
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, theme.accent);
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    };
    let base = div()
        .debug_selector(|| "operations-icon".into())
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded_full()
                .border_1()
                .border_color(theme.divider),
        );
    if count == 0 {
        return base
            .size(px(16.))
            .opacity(0.7)
            .child(
                div()
                    .absolute()
                    .left(px(7.))
                    .top(px(3.))
                    .w(px(4.))
                    .h(px(6.))
                    .border_l_2()
                    .border_b_2()
                    .border_color(theme.muted),
            )
            .into_any_element();
    }
    let base = base
        .size(px(20.))
        .text_size(px(10.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.accent)
        .child(if count > 99 {
            "99+".into()
        } else {
            count.to_string()
        });
    if fraction.is_some() || !theme.motion {
        base.child(draw(0.)).into_any_element()
    } else {
        base.with_animation(
            "spin",
            Animation::new(Duration::from_millis(1300)).repeat(),
            move |el, t| el.child(draw(t)),
        )
        .into_any_element()
    }
}

impl ExplorerShell {
    pub(super) fn show_operations(
        &mut self,
        tab: TabId,
        menu: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        focus.focus(window);
        self.operations.overlay = Some(Overlay {
            tab,
            scroll: ScrollHandle::new(),
            transfers: gpui::UniformListScrollHandle::new(),
            menu,
            actions: None,
            notice: None,
            focus,
            previous,
        });
        cx.notify();
    }

    fn hide_operations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(overlay) = self.operations.overlay.take() {
            self.scrollbar_drag.end();
            overlay
                .previous
                .unwrap_or_else(|| self.focus.clone())
                .focus(window);
            cx.notify();
        }
    }

    pub(super) fn operations_button(&self, id: TabId, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let (count, fraction) = self.operations.progress(id);
        div()
            .id(("operations", id.value()))
            .debug_selector(move || format!("operations-{}", id.value()))
            .size(px(24.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |el| el.bg(theme.elevated))
            .tooltip(move |_, cx| {
                cx.new(|_| TextTooltip {
                    text: if count == 0 {
                        "Operation history".into()
                    } else {
                        format!("Operations · {count} active").into()
                    },
                    theme,
                })
                .into()
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.show_operations(id, None, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_operations(id, Some(event.position), window, cx)
                }),
            )
            .child(ring(theme, count, fraction))
    }

    pub(super) fn operations_overlay(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ops = &self.operations;
        let overlay = ops.overlay.as_ref()?;
        let theme = self.theme;
        let tab = overlay.tab;
        let history = ops.history.get(&tab);
        let has_history = history.is_some_and(|entries| !entries.is_empty());
        let clear = div()
            .id("clear-history")
            .debug_selector(|| "clear-history".into())
            .px_2()
            .py_1()
            .rounded_md()
            .text_color(theme.muted)
            .child("Clear history")
            .when(!has_history, |el| el.opacity(0.5))
            .when(has_history, |el| {
                el.cursor_pointer()
                    .hover(move |el| el.bg(theme.elevated).text_color(theme.text))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.operations.clear_history(tab);
                        if this
                            .operations
                            .overlay
                            .as_ref()
                            .is_some_and(|o| o.menu.is_some())
                        {
                            this.hide_operations(window, cx);
                        }
                        cx.notify();
                    }))
            });
        let backdrop = if overlay.menu.is_some() {
            div().occlude().absolute().inset_0()
        } else {
            modal::overlay("modal-operations", theme)
        }
        .id("operations-overlay")
        .capture_any_mouse_up(cx.listener(|this, event: &gpui::MouseUpEvent, _, _| {
            if event.button == MouseButton::Left {
                this.scrollbar_drag.end();
            }
        }))
        .track_focus(&overlay.focus)
        .text_color(theme.text)
        .text_size(px(theme.font_size))
        .on_action(cx.listener(|this, _: &ClosePalette, window, cx| {
            if !this.dismiss_transfer_menu(cx) {
                this.hide_operations(window, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| this.hide_operations(window, cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, _, window, cx| this.hide_operations(window, cx)),
        );
        let panel = if overlay.menu.is_some() {
            div()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .rounded_lg()
                .shadow_lg()
        } else {
            modal::surface(theme)
        }
        .id("operations-panel")
        .debug_selector(|| "operations-panel".into())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        if let Some(position) = overlay.menu {
            return Some(
                backdrop
                    .child(
                        anchored()
                            .anchor(gpui::Corner::BottomRight)
                            .position(position)
                            .snap_to_window()
                            .child(panel.p_1().child(clear)),
                    )
                    .into_any_element(),
            );
        }
        let header = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_size(px(18.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Operations"),
            )
            .child(
                div().flex().items_center().gap_2().child(clear).child(
                    div()
                        .id("close-operations")
                        .cursor_pointer()
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .hover(move |el| el.bg(theme.elevated))
                        .child("Close")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.hide_operations(window, cx)),
                        ),
                ),
            );
        let handles = ResizeHandles::default();
        let height = self
            .ux
            .panel_heights
            .get(&(tab, resize::Panel::Operations))
            .copied();
        let table = self.transfer_table(overlay, window, cx);
        let has_table = table.is_some();
        let others = ops
            .active_in(tab)
            .filter(|op| !matches!(op.key, Key::Remote(_)));
        let has_others = others.clone().next().is_some();
        let show_list = !has_table || has_others || has_history;
        let list = div()
            .id("operations-list")
            .track_scroll(&overlay.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .when(has_table, |el| {
                el.max_h(window.viewport_size().height * 0.20)
            })
            .when(!has_table && !has_others, |el| {
                el.child(
                    div()
                        .p_4()
                        .text_color(theme.muted)
                        .child("No active operations"),
                )
            })
            .children(others.map(|item| {
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(div().text_color(theme.accent).child(item.status.text()))
                    .when(!item.detail.is_empty(), |el| {
                        el.child(div().text_color(theme.muted).child(item.detail.clone()))
                    })
                    .when_some(item.fraction, |el, n| {
                        el.child(
                            div()
                                .mt_1()
                                .h(px(4.))
                                .rounded_full()
                                .bg(theme.elevated)
                                .child(
                                    div()
                                        .rounded_full()
                                        .h_full()
                                        .w(relative(n))
                                        .bg(theme.accent),
                                ),
                        )
                    })
            }))
            .when(has_history, |el| {
                el.child(
                    div()
                        .px_4()
                        .py_2()
                        .bg(theme.background)
                        .text_color(theme.muted)
                        .child("History"),
                )
            })
            .children(history.into_iter().flatten().map(|result| {
                div()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(result.clone())
            }));
        Some(
            backdrop
                .child(
                    panel
                        .w(px(if has_table { 1000. } else { 540. }))
                        .max_w(relative(0.92))
                        .when_none(&height, |el| el.max_h(relative(0.75)))
                        .when_some(height, |el, h| {
                            el.h(if has_table { h.max(px(260.)) } else { h })
                        })
                        .relative()
                        .child(handles.operations(tab))
                        .flex()
                        .flex_col()
                        .child(header)
                        .when_some(overlay.notice, |el, message| {
                            el.child(
                                div()
                                    .px_4()
                                    .py_1()
                                    .flex_shrink_0()
                                    .bg(theme.background)
                                    .child(message),
                            )
                        })
                        .children(table)
                        .when(show_list, |panel| {
                            let scrollbar = if has_table {
                                self.scrollbar_drag
                                    .history(overlay.scroll.clone(), theme)
                                    .into_any_element()
                            } else {
                                self.scrollbar_drag
                                    .operations(overlay.scroll.clone(), theme)
                                    .into_any_element()
                            };
                            panel.child(list).child(scrollbar)
                        }),
                )
                .child(handles.overlay(self.resize_drag.clone(), theme, cx))
                .children(self.transfer_menu(overlay, cx))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_follow_total_and_handle_missing_or_stale_metadata() {
        let mib = 1024 * 1024;
        assert_eq!(progress_text(10 * mib, Some(177 * mib)), "10/177 MiB");
        assert_eq!(progress_text(0, Some(0)), "0/0 B");
        assert_eq!(progress_text(512, Some(1024)), "0.5/1 KiB");
        assert_eq!(progress_text(1, Some(mib)), "<0.1/1 MiB");
        assert_eq!(progress_text(2048, Some(512)), "2 KiB");
        assert_eq!(progress_text(3 << 30, None), "3 GiB");
        assert_eq!(amount(u64::MAX), "16 EiB");
    }

    #[test]
    fn single_status_returns_when_other_operation_finishes() {
        let mut ops = Operations::default();
        let tab = Tabs::default().active_id().unwrap();
        let first = Key::Local(1);
        let second = Key::Local(2);
        ops.start(first, tab, vec![], String::new());
        ops.update(first, "Copy".into(), Some(0.25));
        ops.start(second, tab, vec![], String::new());
        assert_eq!(ops.status(Some(tab), || Some("old".into())), None);
        assert_eq!(ops.progress(tab), (2, None));
        ops.update(second, "Move".into(), Some(0.75));
        assert_eq!(ops.progress(tab), (2, Some(0.5)));
        ops.finish(second, "Failed".into());
        ops.update(second, "stale".into(), None);
        assert_eq!(ops.status(Some(tab), || None).as_deref(), Some("Copy"));
        ops.finish(first, "Done".into());
        assert_eq!(ops.history[&tab][0].as_ref(), "Done");
        assert_eq!(ops.history[&tab][1].as_ref(), "Failed");
        assert_eq!(
            ops.status(Some(tab), || Some("idle".into())).as_deref(),
            Some("idle")
        );
    }

    #[test]
    fn progress_status_and_results_follow_the_participating_workspaces() {
        let mut tabs = Tabs::default();
        let source = tabs.active_id().unwrap();
        let target = tabs.open();
        let other = tabs.open();
        let mut ops = Operations::default();
        let copy = Key::Local(1);
        ops.start(copy, target, vec![source], String::new());
        ops.update(copy, "Copying".into(), Some(0.5));
        assert_eq!(ops.progress(other), (0, None));
        assert_eq!(
            ops.status(Some(other), || Some("Ready".into())).as_deref(),
            Some("Ready")
        );
        let rename = ops.remote_mutation(other, "Renaming".into());
        assert_eq!(ops.progress(other), (1, None));
        for id in [source, target] {
            assert_eq!(ops.progress(id), (1, Some(0.5)));
            assert_eq!(ops.status(Some(id), || None).as_deref(), Some("Copying"));
        }
        ops.finish(copy, "Copied".into());
        ops.finish(rename, "Renamed".into());
        assert_eq!(ops.history[&source], ops.history[&target]);
        assert_eq!(ops.history[&other].len(), 1);
        assert_eq!(ops.history[&other][0].as_ref(), "Renamed");
        ops.clear_history(source);
        assert!(ops.history[&source].is_empty());
        assert_eq!(ops.history[&target].len(), 1);
        assert_eq!(ops.history[&target][0].as_ref(), "Copied");
        ops.start(copy, source, vec![source], String::new());
        ops.finish(copy, "Moved".into());
        assert_eq!(ops.history[&source].len(), 1);
        ops.start(copy, target, vec![source], String::new());
        ops.close_tab(target);
        ops.finish(copy, "Done".into());
        assert!(!ops.history.contains_key(&target));
        assert_eq!(ops.history[&source].len(), 2);
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn upload_columns_stay_put_as_progress_and_rate_change(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (view, cx, id, sender) = crate::file_interaction_tests::open_workspaces(
            cx,
            &runtime,
            dir.path(),
            dir.path(),
            false,
        );
        let position = cx.debug_bounds("operations-1").unwrap().center();
        cx.simulate_click(position, gpui::Modifiers::none());
        let mib = 1024 * 1024;
        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        file.as_file().set_len(900 * mib).unwrap();
        let source = electro_goose::explorer::UploadSource {
            path: file.path().to_owned(),
            identity: Some(electro_goose::explorer::UploadIdentity::File(
                electro_goose::media::FileIdentity::from_metadata(
                    &file.as_file().metadata().unwrap(),
                ),
            )),
        };
        let progress = view.update(cx, |shell, cx| {
            let ops = &mut shell.operations;
            let (progress, _) = ops.start_transfer(
                transfers::Endpoints {
                    source: sender,
                    target: id,
                },
                "file → server".into(),
                transfers::Transfer::upload(&[source], b"/server"),
            );
            ops.active[0].started -= Duration::from_secs(1);
            cx.notify();
            progress
        });
        let bounds = |cx: &mut gpui::VisualTestContext, done| {
            progress.send_modify(|t| t.advance(done));
            view.update(cx, |shell, cx| {
                shell
                    .operations
                    .transfer(id, "Uploading", done, Some(900 * mib));
                cx.notify();
            });
            cx.run_until_parked();
            ["operations-panel", "transfer-progress", "transfer-rate"]
                .map(|name| cx.debug_bounds(name).unwrap())
        };
        let initial = bounds(cx, 0);
        assert!(initial[1].right() <= initial[2].left());
        assert_eq!(initial[1].top(), initial[2].top());
        assert_eq!(bounds(cx, mib / 2), initial);
        assert_eq!(bounds(cx, 123 * mib + mib / 2), initial);
        assert_eq!(bounds(cx, 124 * mib), initial);

        cx.simulate_resize(size(px(340.), px(480.)));
        assert_eq!(bounds(cx, 0), bounds(cx, 124 * mib));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn paste_history_follows_the_sender_even_when_another_tab_shows_the_same_folder(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::file_interaction_tests::{open_workspaces, wait_for};

        let runtime = build_runtime().unwrap();
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("item"), b"test").unwrap();
        let (view, cx, sender, other) = open_workspaces(cx, &runtime, src.path(), src.path(), true);
        cx.simulate_keystrokes("cmd-a cmd-c");
        let target = view.update(cx, |shell, cx| {
            let target = shell.tabs.open();
            shell.tabs.get_mut(target).unwrap().explorer.path = dest.path().to_owned();
            cx.notify();
            target
        });
        wait_for(cx, &view, |shell| {
            matches!(
                shell.tabs.get(target).unwrap().explorer.listing,
                Listing::Ready { .. }
            )
        });
        cx.simulate_keystrokes("cmd-v");
        wait_for(cx, &view, |shell| {
            !shell.operations.busy() && dest.path().join("item").exists()
        });
        cx.simulate_keystrokes("cmd-j");
        cx.cx.read(|cx| {
            let ops = &view.read(cx).operations;
            assert_eq!(ops.overlay.as_ref().unwrap().tab, target);
            assert_eq!(ops.history[&sender].len(), 1);
            assert_eq!(ops.history[&sender], ops.history[&target]);
            assert!(!ops.history.contains_key(&other));
        });
        cx.simulate_keystrokes("escape");
        let button = cx.debug_bounds("operations-2").unwrap().center();
        cx.simulate_click(button, gpui::Modifiers::none());
        cx.cx.read(|cx| {
            assert_eq!(
                view.read(cx).operations.overlay.as_ref().unwrap().tab,
                other
            );
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn operations_history_controls(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (view, cx, tab, other) = crate::file_interaction_tests::open_workspaces(
            cx,
            &runtime,
            dir.path(),
            dir.path(),
            true,
        );
        let click = |cx: &mut gpui::VisualTestContext, name: &'static str| {
            let position = cx.debug_bounds(name).unwrap().center();
            cx.simulate_click(position, gpui::Modifiers::none());
        };
        click(cx, "operations-1");
        assert!(cx.debug_bounds("operations-panel").is_some());
        assert!(cx.debug_bounds("operations-scrollbar").is_none());
        cx.simulate_resize(size(px(900.), px(480.)));
        view.update(cx, |shell, cx| {
            let key = shell
                .operations
                .remote_mutation(other, "Creating folder".into());
            shell.operations.finish(key, "Created".into());
            for id in 0..40 {
                shell
                    .operations
                    .start(Key::Local(id), tab, vec![], String::new());
                shell
                    .operations
                    .finish(Key::Local(id), format!("Copied file {id}"));
            }
            cx.notify();
        });
        cx.run_until_parked();
        let panel = cx.debug_bounds("operations-panel").unwrap();
        assert!(panel.size.height <= px(360.));
        let clear = cx.debug_bounds("clear-history").unwrap();
        let track = cx.debug_bounds("operations-scrollbar").unwrap();
        assert!(track.top() >= clear.bottom());
        let thumb = cx.debug_bounds("operations-scrollbar-thumb").unwrap();
        let bottom = point(track.center().x, track.bottom());
        cx.simulate_mouse_down(thumb.center(), MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_move(bottom, MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(bottom, MouseButton::Left, gpui::Modifiers::none());
        let thumb = cx.debug_bounds("operations-scrollbar-thumb").unwrap();
        assert!((thumb.bottom() - track.bottom()).abs() <= px(1.));
        assert_eq!(cx.debug_bounds("clear-history").unwrap(), clear);
        click(cx, "clear-history");
        cx.run_until_parked();
        cx.cx.read(|cx| {
            let ops = &view.read(cx).operations;
            assert!(ops.history[&tab].is_empty());
            assert_eq!(ops.history[&other].len(), 1);
            let scroll = &ops.overlay.as_ref().unwrap().scroll;
            assert_eq!(scroll.max_offset().height, px(0.));
            assert_eq!(scroll.offset().y, px(0.));
        });
        assert!(cx.debug_bounds("operations-panel").unwrap().size.height < panel.size.height);
        cx.simulate_keystrokes("escape");
        assert!(!cx.cx.read(|cx| view.read(cx).operations.open()));
        for menu in [true, false] {
            view.update(cx, |shell, cx| {
                let ops = &mut shell.operations;
                ops.start(Key::Local(1), tab, vec![], String::new());
                ops.finish(Key::Local(1), "Done".into());
                if ops.active.is_empty() {
                    ops.start(Key::Local(2), tab, vec![], String::new());
                    ops.update(Key::Local(2), "Copy".into(), Some(0.5));
                }
                cx.notify();
            });
            cx.run_until_parked();
            if menu {
                let position = cx.debug_bounds("operations-1").unwrap().center();
                cx.simulate_mouse_down(position, MouseButton::Right, gpui::Modifiers::none());
                cx.simulate_mouse_up(position, MouseButton::Right, gpui::Modifiers::none());
            } else {
                click(cx, "operations-1");
            }
            click(cx, "clear-history");
            cx.cx.read(|cx| {
                let ops = &view.read(cx).operations;
                assert!(ops.history[&tab].is_empty());
                assert_eq!(ops.history[&other].len(), 1);
                assert_eq!(ops.active.len(), 1);
                assert_eq!(ops.open(), !menu);
            });
        }
    }
}
