//! The transfer list scrolls independently of its headings, totals and history.
use super::*;
use transfers::{Item, Outcome, Transfer};

#[derive(Default)]
struct Totals {
    items: usize,
    published: usize,
    bytes: u128,
    known: u128,
    unknown: usize,
}

impl Totals {
    fn add(&mut self, transfer: &Transfer) {
        self.items += transfer.items.len();
        self.published += transfer.published;
        self.bytes += transfer.bytes;
        self.known += transfer.known;
        self.unknown += transfer.unknown;
    }

    fn progress(&self) -> String {
        let done = total_amount(self.bytes);
        if self.unknown > 0 {
            if self.known == 0 {
                return format!("{done} transferred · Total unknown");
            }
            return format!(
                "{done} transferred · {} known + {} unknown",
                total_amount(self.known),
                self.unknown
            );
        }
        let percent = (self.bytes * 100)
            .checked_div(self.known)
            .unwrap_or(if self.published == self.items { 100 } else { 0 });
        format!("{done} of {} · {percent}%", total_amount(self.known))
    }
}

fn total_amount(bytes: u128) -> String {
    match u64::try_from(bytes) {
        Ok(n) => amount(n),
        Err(_) => format!("{:.1} EiB", bytes as f64 / (1u64 << 60) as f64),
    }
}

fn status(item: &Item, active: bool, current: bool, syncing: bool) -> &'static str {
    match item.outcome {
        Some(Outcome::Completed) => "Completed",
        Some(Outcome::Conflict) => "Conflict",
        Some(Outcome::Skipped) => "Skipped",
        Some(Outcome::Failed) => "Failed",
        Some(Outcome::Cancelled) => "Cancelled",
        Some(Outcome::Unconfirmed) => "Unconfirmed",
        None if !active => "Unconfirmed",
        None if item.control.is_cancelled() && !current => "Cancelled",
        None if item.control.is_cancelled() => "Cancelling",
        None if item.control.is_paused() => "Paused",
        None if !current => "Queued",
        None if syncing => "Syncing",
        None => "Transferring",
    }
}

fn progress(item: &Item) -> String {
    match item.size {
        Some(size) if size > 0 => format!("{}%", u128::from(item.done) * 100 / u128::from(size)),
        Some(_) if item.outcome == Some(Outcome::Completed) => "100%".into(),
        Some(_) => "0%".into(),
        None => amount(item.done),
    }
}

fn line() -> gpui::Div {
    div().flex().items_center().gap_2().px_4()
}

fn column(index: usize, theme: Theme) -> gpui::Div {
    let cell = div().min_w_0().truncate();
    match index {
        1 => cell.flex_1().flex_grow().flex_basis(relative(0.12)),
        3 | 4 => cell.flex_1(),
        7 => cell.w(px(32.)).flex_shrink_0(),
        _ => {
            let width = match index {
                0 => 5.5,
                2 => 5.8,
                5 => 7.,
                _ => 6.,
            };
            let cell = cell.w(px(theme.font_size * width)).flex_shrink_0();
            if matches!(index, 2 | 6) {
                explorer_view::numeric(cell).text_right()
            } else {
                cell
            }
        }
    }
}

fn headings(theme: Theme) -> gpui::Div {
    line()
        .debug_selector(|| "transfer-headings".into())
        .flex_shrink_0()
        .py_2()
        .bg(theme.background)
        .text_color(theme.muted)
        .font_weight(gpui::FontWeight::MEDIUM)
        .children(
            [
                "Operation",
                "Filename",
                "Size",
                "Source",
                "Destination",
                "Status",
                "Progress",
                "",
            ]
            .into_iter()
            .enumerate()
            .map(|(i, title)| column(i, theme).child(title)),
        )
}

#[derive(Clone, Copy)]
struct Layout {
    theme: Theme,
    compact: bool,
    height: Pixels,
}

impl Layout {
    fn row(
        self,
        index: usize,
        transfer: &Transfer,
        position: usize,
        batch: &transfers::Batch,
        actions: impl IntoElement,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        let item = &transfer.items[position];
        let active = batch.active;
        let current = position == transfer.completed || position < transfer.batch_end;
        let state = status(item, active, current, item.syncing);
        let color = match item.outcome {
            Some(Outcome::Failed | Outcome::Conflict | Outcome::Unconfirmed) => theme.danger,
            None if !active => theme.danger,
            None if current => theme.accent,
            _ => theme.muted,
        };
        let size = item.size.map(amount).unwrap_or_else(|| "—".into());
        let progress = progress(item);
        let tooltip = format!(
            "{} · {} → {}\n{}",
            item.name, item.source, transfer.destination, batch.route
        );
        let row = div()
            .id(("transfer-row", index))
            .debug_selector(move || format!("transfer-row-{index}"))
            .w_full()
            .h(self.height)
            .border_b_1()
            .border_color(theme.border)
            .hover(move |el| el.bg(theme.background))
            .tooltip(move |_, cx| {
                cx.new(|_| TextTooltip {
                    text: tooltip.clone().into(),
                    theme,
                })
                .into()
            });
        if self.compact {
            return row
                .flex()
                .flex_col()
                .justify_center()
                .child(
                    line()
                        .child(transfer.operation())
                        .child(div().min_w_0().flex_1().truncate().child(item.name.clone()))
                        .child(size)
                        .child(actions),
                )
                .child(
                    line()
                        .text_color(theme.muted)
                        .child(div().flex_1().truncate().child(item.source.clone()))
                        .child("→")
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .child(transfer.destination.clone()),
                        ),
                )
                .child(
                    line()
                        .justify_between()
                        .text_color(color)
                        .child(state)
                        .child(progress),
                );
        }
        row.flex()
            .items_center()
            .gap_2()
            .px_4()
            .child(column(0, theme).child(transfer.operation()))
            .child(column(1, theme).child(item.name.clone()))
            .child(column(2, theme).child(size))
            .child(
                column(3, theme)
                    .text_color(theme.muted)
                    .child(item.source.clone()),
            )
            .child(
                column(4, theme)
                    .text_color(theme.muted)
                    .child(transfer.destination.clone()),
            )
            .child(column(5, theme).text_color(color).child(state))
            .child(column(6, theme).child(progress))
            .child(actions)
    }
}

impl ExplorerShell {
    pub(super) fn transfer_table(
        &self,
        overlay: &Overlay,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<gpui::Div> {
        let theme = self.theme;
        let viewport = window.viewport_size();
        let compact = viewport.width * 0.92 < px(theme.font_size * 57.);
        let height = px(if compact {
            theme.font_size * 5.
        } else {
            theme.row_height.max(32.)
        });
        let layout = Layout {
            theme,
            compact,
            height,
        };
        let mut totals = Totals::default();
        let mut rate = 0u128;
        let tab = overlay.tab;
        for (_, batch) in self.operations.batches_in(tab) {
            totals.add(&batch.updates.borrow());
            if batch.active
                && let Some(op) = self
                    .operations
                    .active
                    .iter()
                    .find(|op| op.key == Key::Remote(batch.endpoints.target))
                && let Status::Transfer { rate: sample, .. } = &op.status
            {
                rate += u128::from(sample.unwrap_or_default());
            }
        }
        if totals.items == 0 {
            return None;
        }
        let shell = cx.entity();
        let list = gpui::uniform_list("transfer-items", totals.items, move |range, _, cx| {
            let ops = &shell.read(cx).operations;
            let mut rows = Vec::with_capacity(range.len());
            let mut start = 0;
            for (batch_index, batch) in ops.batches_in(tab) {
                let transfer = batch.updates.borrow();
                let end = start + transfer.items.len();
                for index in range.start.max(start)..range.end.min(end) {
                    let row = transfers::Row {
                        batch: batch_index,
                        position: index - start,
                    };
                    let actions = actions::button(row, index, shell.clone(), theme);
                    rows.push(layout.row(index, &transfer, row.position, batch, actions));
                }
                start = end;
            }
            rows
        })
        .track_scroll(overlay.transfers.clone())
        .min_h_0()
        .h((height * totals.items).min(viewport.height * 0.52))
        .flex_grow();
        let rate = explorer_view::numeric(div())
            .debug_selector(|| "transfer-rate".into())
            .w(px(theme.font_size * 8.))
            .text_right()
            .text_color(theme.muted)
            .child(if rate > 0 {
                format!("{}/s", total_amount(rate))
            } else {
                "—".into()
            });
        let progress = explorer_view::numeric(div())
            .debug_selector(|| "transfer-progress".into())
            .when(compact, |el| el.w_full())
            .when(!compact, |el| el.flex_1().text_right())
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(totals.progress());
        let footer = line()
            .debug_selector(|| "transfer-totals".into())
            .flex_shrink_0()
            .flex_wrap()
            .justify_between()
            .py_2()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.background)
            .child(div().text_color(theme.muted).child(format!(
                "{} of {} completed",
                totals.published, totals.items
            )))
            .children(if compact {
                [rate, progress]
            } else {
                [progress, rate]
            });
        Some(
            div()
                .flex()
                .flex_col()
                .min_h_0()
                .flex_grow()
                .when(!compact, |el| el.child(headings(theme)))
                .child(list)
                .when(totals.unknown == 0 && totals.known > 0, |table| {
                    let fraction = totals.bytes as f32 / totals.known as f32;
                    table.child(
                        div()
                            .flex_shrink_0()
                            .h(px(3.))
                            .bg(theme.elevated)
                            .child(div().h_full().w(relative(fraction)).bg(theme.accent)),
                    )
                })
                .child(footer)
                .child(
                    self.scrollbar_drag
                        .operations(overlay.transfers.0.borrow().base_handle.clone(), theme),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use electro_goose::remote_workspace::{EntryKind, RemoteEntry, RemotePath};

    fn download(sizes: &[Option<u64>]) -> Transfer {
        let folder = RemotePath::new(b"/home/samples".to_vec()).unwrap();
        let entries: Vec<_> = sizes
            .iter()
            .enumerate()
            .map(|(i, &size)| {
                let name = format!("file-{i}").into_bytes();
                RemoteEntry {
                    path: folder.child(&name).unwrap(),
                    name,
                    kind: EntryKind::File,
                    size,
                    modified: None,
                    access: Default::default(),
                }
            })
            .collect();
        Transfer::download(&entries, Path::new("/local/downloads"))
    }

    #[test]
    fn upload_labels_preserve_root_and_keep_control_characters_out_of_rows() {
        use electro_goose::explorer::UploadSource;
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let source = UploadSource {
            path: OsStr::from_bytes(b"/local/inbox/bad\xff\nname").into(),
            identity: None,
        };
        let transfer = Transfer::upload(&[source], b"/");
        assert_eq!(transfer.operation(), "Upload");
        assert_eq!(transfer.items[0].name, "bad� name");
        assert_eq!(transfer.items[0].source, "inbox");
        assert_eq!(transfer.destination, "/");
        assert_eq!(transfer.items[0].size, None);
    }

    #[test]
    fn progress_is_weighted_by_bytes_and_preserves_individual_outcomes() {
        let mut transfer = download(&[Some(1024), Some(3072), Some(0)]);
        let item = &transfer.items[0];
        assert_eq!(item.name, "file-0");
        assert_eq!(item.source, "samples");
        assert_eq!(transfer.destination, "downloads");
        transfer.advance(1024);
        transfer.finish_item(Outcome::Completed);
        transfer.advance(512);
        transfer.advance(1024);
        let mut totals = Totals::default();
        totals.add(&transfer);
        assert_eq!(totals.progress(), "2 KiB of 4 KiB · 50%");
        assert_eq!(progress(&transfer.items[0]), "100%");
        assert_eq!(progress(&transfer.items[1]), "33%");
        assert_eq!(status(&transfer.items[2], true, false, false), "Queued");
        transfer.finish_item(Outcome::Failed);
        transfer.finish_remaining(Outcome::Cancelled);
        assert_eq!(transfer.items[1].outcome, Some(Outcome::Failed));
        assert_eq!(transfer.items[2].outcome, Some(Outcome::Cancelled));
        assert_eq!(transfer.published, 1);
        assert_eq!(transfer.bytes, 2048);
    }

    #[test]
    fn out_of_order_completion_keeps_progress_and_controls_on_their_rows() {
        let mut transfer = download(&[Some(100), Some(20), Some(80)]);
        transfer.start_batch(2);
        transfer.control(0).pause();
        transfer.advance_at(0, 40);
        transfer.advance_at(1, 20);
        transfer.syncing(1, true);
        assert_eq!(
            transfer.status(),
            ("Syncing to disk on server", 0, 60, Some(200))
        );
        transfer.finish_at(1, Outcome::Completed);
        assert_eq!(transfer.status(), ("Paused", 0, 60, Some(200)));
        transfer.control(0).resume();
        transfer.advance_at(0, 55);
        assert_eq!(transfer.items[1].done, 20);
        transfer.finish_at(0, Outcome::Failed);
        assert_eq!(transfer.completed, 2);
        transfer.finish_remaining(Outcome::Cancelled);
        assert_eq!(transfer.items[2].outcome, Some(Outcome::Cancelled));
        assert_eq!(transfer.published, 1);
        assert_eq!(transfer.bytes, 75);
    }

    #[test]
    fn missing_stale_and_zero_sizes_do_not_imply_success() {
        let mut first = download(&[None, Some(0)]);
        let mut second = download(&[Some(1024)]);
        let summary = |a: &Transfer, b: &Transfer| {
            let mut totals = Totals::default();
            totals.add(a);
            totals.add(b);
            totals.progress()
        };
        first.advance(2048);
        assert_eq!(
            summary(&first, &second),
            "2 KiB transferred · 1 KiB known + 1 unknown"
        );
        second.advance(2048);
        assert_eq!(
            summary(&first, &second),
            "4 KiB transferred · Total unknown"
        );
        first.finish_item(Outcome::Completed);
        second.finish_item(Outcome::Completed);
        assert_eq!(summary(&first, &second), "4 KiB of 4 KiB · 100%");
        assert_eq!(progress(&first.items[1]), "0%");
        first.finish_item(Outcome::Completed);
        assert_eq!(progress(&first.items[1]), "100%");
    }

    #[test]
    fn unrelated_batches_keep_their_rows_and_original_action_indices() {
        let mut tabs = Tabs::default();
        let a = tabs.active_id().unwrap();
        let b = tabs.open();
        let c = tabs.open();
        let d = tabs.open();
        let mut ops = Operations::default();
        let first = transfers::Endpoints {
            source: a,
            target: b,
        };
        let second = transfers::Endpoints {
            source: c,
            target: d,
        };
        ops.start_transfer(first, "first".into(), download(&[Some(10)]));
        ops.finish(Key::Remote(b), "Copied".into());
        ops.start_transfer(second, "second".into(), download(&[Some(20)]));
        assert_eq!(ops.batches_in(a).count(), 1);
        assert_eq!(ops.batches_in(c).next().unwrap().0, 1);
        ops.clear_history(a);
        assert_eq!(ops.batches_in(a).count(), 0);
        assert_eq!(ops.batches_in(b).count(), 1);
        ops.clear_history(c);
        assert_eq!(ops.batches_in(c).count(), 1);
        ops.finish(Key::Remote(d), "Copied".into());
        ops.start_transfer(first, "third".into(), download(&[Some(30)]));
        assert_eq!(ops.batches_in(b).count(), 1);
        assert_eq!(ops.batches_in(b).next().unwrap().1.route, "third");
        assert_eq!(ops.batches_in(d).next().unwrap().1.route, "second");
    }

    #[test]
    fn retry_replaces_only_the_failed_attempt_in_totals() {
        let mut tabs = Tabs::default();
        let sender = tabs.active_id().unwrap();
        let id = tabs.open();
        let mut ops = Operations::default();
        let endpoints = transfers::Endpoints {
            source: sender,
            target: id,
        };
        let (progress, _) = ops.start_transfer(
            endpoints,
            "download".into(),
            download(&[Some(10), Some(12)]),
        );
        progress.send_modify(|t| {
            t.advance(10);
            t.finish_item(Outcome::Completed);
            t.advance(8);
            t.finish_item(Outcome::Failed);
        });
        ops.finish(Key::Remote(id), "partial".into());
        let mut retry = download(&[Some(12)]);
        retry.retry_of = Some(transfers::Row {
            batch: 0,
            position: 1,
        });
        let (progress, _) = ops.start_transfer(endpoints, "retry".into(), retry);
        progress.send_modify(|t| t.advance(1));
        let mut totals = Totals::default();
        for batch in &ops.batches {
            totals.add(&batch.updates.borrow());
        }
        assert_eq!(totals.items, 2);
        assert_eq!(totals.published, 1);
        assert_eq!(totals.progress(), "11 B of 22 B · 50%");
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn row_actions_control_only_the_selected_item(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (view, cx, id, sender) = crate::file_interaction_tests::open_workspaces(
            cx,
            &runtime,
            dir.path(),
            dir.path(),
            false,
        );
        let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        };
        click(cx, "operations-1");
        let progress = view.update(cx, |shell, cx| {
            let mut t = download(&[Some(100), Some(200)]);
            t.server = Some(transfers::Server {
                tab: id,
                host: "example.org".into(),
                port: 22,
                username: "alice".into(),
                key: None,
                fingerprint: "fingerprint".into(),
            });
            let (progress, _) = shell.operations.start_transfer(
                transfers::Endpoints {
                    source: sender,
                    target: id,
                },
                "download".into(),
                t,
            );
            cx.notify();
            progress
        });
        cx.run_until_parked();
        click(cx, "transfer-actions-0");
        click(cx, "transfer-Pause");
        assert!(progress.borrow().items[0].control.is_paused());
        assert!(!progress.borrow().items[1].control.is_paused());
        click(cx, "transfer-actions-0");
        click(cx, "transfer-Resume");
        assert!(!progress.borrow().items[0].control.is_paused());
        cx.simulate_resize(size(px(340.), px(450.)));
        cx.run_until_parked();
        click(cx, "transfer-actions-1");
        click(cx, "transfer-Cancel");
        assert!(progress.borrow().items[1].control.is_cancelled());
        assert!(!progress.borrow().items[0].control.is_cancelled());
        click(cx, "transfer-actions-1");
        click(cx, "transfer-Copy command");
        let text = cx
            .cx
            .read(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(
            text.as_deref(),
            Some("scp -P 22 -- 'alice@example.org:/home/samples/file-1' '/local/downloads/'")
        );
        click(cx, "transfer-actions-1");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.cx.read(|cx| {
            view.read(cx)
                .operations
                .overlay
                .as_ref()
                .unwrap()
                .actions
                .is_none()
        }));
        assert!(cx.debug_bounds("operations-panel").is_some());
        progress.send_modify(|t| t.finish_remaining(Outcome::Cancelled));
        view.update(cx, |shell, cx| {
            shell.operations.finish(Key::Remote(id), "Cancelled".into());
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "transfer-actions-1");
        click(cx, "transfer-Retry");
        assert!(cx.cx.read(|cx| {
            view.read(cx)
                .operations
                .overlay
                .as_ref()
                .unwrap()
                .notice
                .unwrap()
                .contains("Reconnect")
        }));
        assert_eq!(progress.borrow().items.len(), 2);
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn large_transfer_scrolls_between_pinned_headings_and_totals(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (view, cx, id, sender) = crate::file_interaction_tests::open_workspaces(
            cx,
            &runtime,
            dir.path(),
            dir.path(),
            false,
        );
        cx.simulate_resize(size(px(900.), px(480.)));
        let position = cx.debug_bounds("operations-1").unwrap().center();
        cx.simulate_click(position, gpui::Modifiers::none());
        let progress = view.update(cx, |shell, cx| {
            let (progress, _) = shell.operations.start_transfer(
                transfers::Endpoints {
                    source: sender,
                    target: id,
                },
                "download".into(),
                download(&[Some(512); 1000]),
            );
            cx.notify();
            progress
        });
        cx.run_until_parked();
        let panel = cx.debug_bounds("operations-panel").unwrap();
        assert!(panel.size.height <= px(360.));
        let header = cx.debug_bounds("transfer-headings").unwrap();
        let footer = cx.debug_bounds("transfer-totals").unwrap();
        let track = cx.debug_bounds("operations-scrollbar").unwrap();
        assert!(track.top() >= header.bottom() && track.bottom() <= footer.top());
        assert!(footer.bottom() <= panel.bottom());
        assert!(cx.debug_bounds("transfer-row-0").is_some());
        assert!(cx.debug_bounds("transfer-row-999").is_none());
        let thumb = cx.debug_bounds("operations-scrollbar-thumb").unwrap();
        let bottom = point(track.center().x, track.bottom());
        cx.simulate_mouse_down(thumb.center(), MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_move(bottom, MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(bottom, MouseButton::Left, gpui::Modifiers::none());
        assert!(cx.debug_bounds("transfer-row-999").is_some());
        assert_eq!(cx.debug_bounds("transfer-headings").unwrap(), header);
        assert_eq!(cx.debug_bounds("transfer-totals").unwrap(), footer);
        progress.send_modify(|t| t.finish_remaining(Outcome::Cancelled));
        view.update(cx, |shell, cx| {
            shell.operations.finish(Key::Remote(id), "Cancelled".into());
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_resize(size(px(340.), px(400.)));
        cx.run_until_parked();
        let compact = cx.debug_bounds("operations-panel").unwrap();
        let footer = cx.debug_bounds("transfer-totals").unwrap();
        assert!(compact.size.height <= px(300.));
        assert!(footer.bottom() <= compact.bottom());
        assert!(cx.debug_bounds("operations-scrollbar").unwrap().bottom() <= footer.top());
        let clear = cx.debug_bounds("clear-history").unwrap().center();
        cx.simulate_click(clear, gpui::Modifiers::none());
        cx.run_until_parked();
        cx.cx.read(|cx| {
            let ops = &view.read(cx).operations;
            assert_eq!(ops.batches_in(id).count(), 0);
            assert_eq!(ops.batches_in(sender).count(), 1);
        });
        assert!(cx.debug_bounds("operations-panel").unwrap().size.height < panel.size.height);
    }
}
