use super::*;
use gpui::{FontWeight, ScrollStrategy, uniform_list};

#[derive(Clone, Copy)]
enum Action {
    Pick(usize),
    Hash,
    Filter,
    Refresh,
    Copy(usize, bool),
    Merge,
    Exit,
    Move(bool),
}

impl ExplorerShell {
    fn diff_action(&mut self, a: Action, w: &mut Window, cx: &mut Context<Self>) {
        use Action::*;
        let Some(d) = &mut self.diff else { return };
        cx.notify();
        if d.pending {
            if matches!(a, Exit)
                && let Some(job) = &d.copying
            {
                d.stop.store(true, Ordering::Relaxed);
                job.cancel();
                d.message = "Stopping…".into();
            }
            return;
        }
        match a {
            Exit => {
                let old = d.previous.take();
                self.diff = None;
                old.as_ref().unwrap_or(&self.focus).focus(w);
            }
            Move(forward) => {
                d.selected = if forward {
                    (d.selected + 1).min(d.count().saturating_sub(1))
                } else {
                    d.selected.saturating_sub(1)
                };
                d.scroll.scroll_to_item(d.selected, ScrollStrategy::Center)
            }
            Pick(side) => self.pick_diff(side, cx),
            Filter => {
                d.filtered = !d.filtered;
                d.selected = 0;
                d.scroll = Default::default()
            }
            Hash | Refresh => {
                if matches!(a, Hash) {
                    d.hash = !d.hash
                }
                d.message.clear();
                self.scan_diff(cx)
            }
            Copy(side, one) => self.review_diff(Some(side), one, w, cx),
            Merge => self.review_diff(None, false, w, cx),
        }
    }

    fn diff_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        use Action::*;
        let k = &event.keystroke;
        let m = k.modifiers;
        let a = if self
            .shortcuts
            .resolve(k, false, shortcuts::shifted_period(cx))
            == Some(Command::Diff)
        {
            Exit
        } else if m.platform || m.control || m.alt {
            return;
        } else {
            match k.key.as_str() {
                "escape" => Exit,
                "up" => Move(false),
                "down" => Move(true),
                "h" => Hash,
                "f" => Filter,
                "r" => Refresh,
                "1" => Pick(0),
                "2" => Pick(1),
                "left" => Copy(1, !m.shift),
                "right" => Copy(0, !m.shift),
                "m" => Merge,
                _ => return,
            }
        };
        if !event.is_held || matches!(a, Move(_)) {
            self.diff_action(a, w, cx)
        }
    }

    pub(crate) fn render_diff(&self, cx: &mut Context<Self>) -> AnyElement {
        use Action::*;
        let d = self.diff.as_ref().unwrap();
        let t = self.theme;
        let count = d.count();
        let current = d
            .index(d.selected)
            .and_then(|i| d.result.as_ref()?.rows.get(i));
        let button = |id: &'static str, label: &str, a: Action, enabled: bool, active: bool| {
            let enabled = enabled && (!d.pending || (matches!(a, Exit) && d.copying.is_some()));
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_shrink_0()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if active { t.accent } else { t.border })
                .bg(if active { t.selected } else { t.surface })
                .text_color(if enabled { t.text } else { t.muted })
                .child(label.to_owned())
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(t.selected).border_color(t.accent))
                        .on_click(cx.listener(move |s, _, w, cx| s.diff_action(a, w, cx)))
                })
        };
        let root = |side: usize| {
            let p = &d.roots[side];
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(button(
                    ["diff-left", "diff-right"][side],
                    ["1   Choose left…", "2   Choose right…"][side],
                    Pick(side),
                    true,
                    false,
                ))
                .child(div().text_color(t.muted).child(p.display().to_string()))
        };
        let ready = d.result.is_some();
        let all = |side: usize| {
            d.result
                .as_ref()
                .is_some_and(|r| r.missing[1 - side] + r.changed > 0)
        };
        let can = |side| {
            current.is_some_and(|r| r.status == Status::Only(side) || r.status == Status::Different)
        };
        let controls = div()
            .flex()
            .flex_col()
            .gap_1()
            .items_center()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(button(
                        "diff-one-left",
                        "← Copy",
                        Copy(1, true),
                        can(1),
                        false,
                    ))
                    .child(button(
                        "diff-one-right",
                        "Copy →",
                        Copy(0, true),
                        can(0),
                        false,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(button(
                        "diff-all-left",
                        "⇧ ← All",
                        Copy(1, false),
                        all(1),
                        false,
                    ))
                    .child(button(
                        "diff-all-right",
                        "All ⇧ →",
                        Copy(0, false),
                        all(0),
                        false,
                    )),
            )
            .child(button(
                "diff-merge",
                "M   Add missing ↔",
                Merge,
                d.result.as_ref().is_some_and(|r| r.missing != [0, 0]),
                false,
            ));
        let weak = cx.weak_entity();
        let list = uniform_list("diff-files", count, move |range, _, cx| {
            weak.update(cx, |s, cx| {
                let Some(d) = &s.diff else { return vec![] };
                range
                    .filter_map(|i| {
                        let row = d.result.as_ref()?.rows.get(d.index(i)?)?;
                        let selected = d.selected == i;
                        let cell = |side: usize| {
                            let missing = !row.present[side];
                            let color = match row.status {
                                Status::Different | Status::Blocked => t.danger,
                                Status::Only(_) if missing => t.muted,
                                _ => t.text,
                            };
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .items_center()
                                .px_2()
                                .gap_2()
                                .bg(if selected {
                                    t.selected
                                } else {
                                    match row.status {
                                        Status::Different | Status::Blocked => {
                                            t.danger.opacity(0.09)
                                        }
                                        Status::Only(_) if !missing => t.amber.opacity(0.18),
                                        _ => t.surface,
                                    }
                                })
                                .child(div().flex_1().truncate().text_color(color).child(
                                    if missing {
                                        "— Missing".into()
                                    } else {
                                        row.path.display().to_string()
                                    },
                                ))
                                .when_some(row.sizes[side], |el, n| {
                                    el.child(div().text_color(t.muted).child(format_size(n.into())))
                                })
                        };
                        Some(
                            div()
                                .id(("diff-row", i))
                                .debug_selector(move || format!("diff-row-{i}"))
                                .flex()
                                .items_center()
                                .h(px(t.row_height + 4.))
                                .border_1()
                                .border_color(if selected { t.accent } else { t.border })
                                .cursor_pointer()
                                .child(cell(0))
                                .child(
                                    div()
                                        .w(px(158.))
                                        .px_1()
                                        .truncate()
                                        .text_center()
                                        .text_color(
                                            if matches!(
                                                row.status,
                                                Status::Blocked | Status::Different
                                            ) {
                                                t.danger
                                            } else {
                                                t.text
                                            },
                                        )
                                        .child(row.detail.clone()),
                                )
                                .child(cell(1))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(d) = &mut s.diff {
                                        d.selected = i;
                                        cx.notify()
                                    }
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
        })
        .track_scroll(d.scroll.clone())
        .flex_1()
        .min_h_0();
        let summary = if d.scanning {
            if d.hash {
                "Checking SHA-256…"
            } else {
                "Comparing folders…"
            }
            .to_owned()
        } else if let Some(r) = &d.result {
            format!(
                "{} entries · {} left only · {} right only · {} different · {} blocked · {}",
                r.rows.len(),
                r.missing[1],
                r.missing[0],
                r.changed,
                r.differences.len() - r.missing[0] - r.missing[1] - r.changed,
                if d.hash {
                    "SHA-256"
                } else {
                    "Name + size only · contents unchecked"
                }
            )
        } else {
            String::new()
        };
        div()
            .id("diff-mode")
            .debug_selector(|| "diff-mode".into())
            .key_context("DiffMode")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::diff_key))
            .on_action(cx.listener(|s, _: &ClosePalette, w, cx| s.diff_action(Exit, w, cx)))
            .on_action(cx.listener(|s, _: &NextCommand, w, cx| s.diff_action(Move(true), w, cx)))
            .on_action(
                cx.listener(|s, _: &PreviousCommand, w, cx| s.diff_action(Move(false), w, cx)),
            )
            .on_action(|_: &CloseWindow, w, _| w.remove_window())
            .flex()
            .flex_col()
            .size_full()
            .bg(t.background)
            .text_color(t.text)
            .text_size(px(t.font_size))
            .when_some(
                settings_ui::family(self.tabs.settings(), self.plex_available),
                |el, family| el.font_family(family),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Diff Mode"))
                    .child(button("diff-hash", "H   SHA-256", Hash, true, d.hash))
                    .child(button(
                        "diff-filter",
                        "F   Differences only",
                        Filter,
                        true,
                        d.filtered,
                    ))
                    .child(button("diff-refresh", "R   Rescan", Refresh, true, false))
                    .child(button(
                        "diff-exit",
                        if d.copying.is_some() {
                            "Esc   Stop"
                        } else {
                            "Esc   Done"
                        },
                        Exit,
                        true,
                        false,
                    )),
            )
            .child(
                div()
                    .id("diff-folders")
                    .max_h(relative(0.38))
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .gap_3()
                    .bg(t.surface)
                    .child(root(0))
                    .child(controls)
                    .child(root(1)),
            )
            .child(div().px_2().py_1().text_color(t.muted).child(summary))
            .when(!d.message.is_empty(), |el| {
                el.child(
                    div()
                        .id("diff-message")
                        .max_h(px(65.))
                        .overflow_y_scroll()
                        .px_2()
                        .child(d.message.clone()),
                )
            })
            .when(ready && count == 0, |el| {
                el.child(div().p_3().child(if d.filtered {
                    "No differences to show."
                } else {
                    "No files in either folder."
                }))
            })
            .child(list)
            .when_some(current, |el, row| {
                el.child(
                    div()
                        .id("diff-detail")
                        .max_h(px(80.))
                        .overflow_y_scroll()
                        .p_2()
                        .child(format!("{} · {}", row.path.display(), row.detail)),
                )
            })
            .into_any_element()
    }
}
