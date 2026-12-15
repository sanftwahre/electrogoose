use std::{cell::Cell, rc::Rc};

use electro_goose::{FileView, Tab};
use gpui::{
    AvailableSpace, Context, Pixels, ScrollHandle, ScrollStrategy, UniformListScrollHandle, canvas,
    div, point, prelude::*, px, uniform_list,
};

use crate::{ExplorerShell, FILE_TILE_HEIGHT, FILE_TILE_WIDTH, render_file_entry, theme::Theme};

#[derive(Clone, Default)]
pub(crate) struct FileListScroll {
    handle: UniformListScrollHandle,
    pending_entry: Rc<Cell<Option<usize>>>,
}

impl FileListScroll {
    pub(crate) fn from_base(base: ScrollHandle) -> Self {
        let scroll = Self::default();
        scroll.handle.0.borrow_mut().base_handle = base;
        scroll
    }

    pub(crate) fn scroll_handle(&self) -> ScrollHandle {
        self.handle.0.borrow().base_handle.clone()
    }

    pub(super) fn reset(&self) {
        self.pending_entry.set(None);
        self.handle
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
    }

    pub(super) fn reveal(&self, entry: usize) {
        self.pending_entry.set(Some(entry));
    }

    pub(super) fn vertical_offset(&self) -> Pixels {
        self.handle.0.borrow().base_handle.offset().y
    }
}

pub(crate) fn tile_columns(width: Pixels) -> usize {
    ((width / FILE_TILE_WIDTH).floor() as usize).max(1)
}

pub(crate) fn render_file_list(
    tab: &Tab,
    entry_count: usize,
    scroll: &FileListScroll,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> impl IntoElement {
    let id = tab.id();
    let icons = tab.file_view == FileView::Icons;
    let shell = cx.entity().downgrade();
    let scroll = scroll.clone();
    let handle = scroll.scroll_handle();
    let start = cx.listener(move |shell, event, window, cx| {
        shell.start_marquee(id, &handle, event, window, cx);
    });

    // Measure tile columns from the laid-out pane so a resize reflows the grid
    // and resolves pending keyboard scrolling against the same column count.
    canvas(
        move |bounds, window, cx| {
            let (columns, row_height) = if icons {
                (tile_columns(bounds.size.width), FILE_TILE_HEIGHT)
            } else {
                (1, px(theme.row_height))
            };
            if let Ok(Some(index)) = shell.update(cx, |s, _| s.ux.reveal.remove(&id)) {
                scroll.reveal(index);
            }
            if let Some(entry) = scroll
                .pending_entry
                .take()
                .filter(|entry| *entry < entry_count)
            {
                let row = entry / columns;
                let strategy = if row_height * row < -scroll.vertical_offset() {
                    ScrollStrategy::Top
                } else {
                    ScrollStrategy::Bottom
                };
                scroll.handle.scroll_to_item(row, strategy);
            }
            let mut list = uniform_list(
                ("file-list", id.value()),
                entry_count.div_ceil(columns),
                move |rows, window, cx| {
                    shell
                        .update(cx, |shell, cx| {
                            let start = rows.start * columns;
                            let end = (rows.end * columns).min(entry_count);
                            let remote = shell.remote.contains(id);
                            // Allow extra lead time for SFTP round trips.
                            let viewport = end.saturating_sub(start);
                            let ahead = if remote {
                                (viewport * 2).clamp(32, 96)
                            } else {
                                viewport.clamp(16, 64)
                            };
                            if entry_count - end <= ahead {
                                if remote {
                                    shell.load_more_remote(id, cx);
                                } else {
                                    shell.load_more(id, cx);
                                }
                            }
                            let Some(tab) = shell.tabs.get(id) else {
                                return Vec::new();
                            };
                            let cursor = shell.visible_file_cursor(tab, window, cx);
                            let focus = |row: gpui::Stateful<gpui::Div>, index| {
                                row.when(cursor == Some(index), |row| {
                                    row.child(
                                        div()
                                            .debug_selector(move || {
                                                format!("file-cursor-{}-{index}", id.value())
                                            })
                                            .absolute()
                                            .inset(px(2.))
                                            .rounded(px(4.))
                                            .border_2()
                                            .border_color(theme.accent),
                                    )
                                })
                            };
                            if remote {
                                let entries = (start..end).filter_map(|index| {
                                    let arrived = shell
                                        .remote
                                        .state(id)
                                        .and_then(|s| s.visible_entry(index))
                                        .is_some_and(|entry| {
                                            shell.operations.remote_arrived(id, &entry.path)
                                        });
                                    shell
                                        .remote
                                        .render_item(tab, index, theme, &shell.ux, cx)
                                        .map(|row| {
                                            focus(row, index).when(arrived, |el| {
                                                crate::arrival_marker(el, index, theme)
                                            })
                                        })
                                });
                                return render_rows(entries, rows.len(), icons, columns);
                            }
                            let selection_drag = if shell.media.role(id).is_none() {
                                shell.files.selection_drag(tab)
                            } else {
                                None
                            };
                            let entries = (start..end).filter_map(|index| {
                                let entry = tab.explorer.visible_entry(index)?;
                                Some(focus(
                                    render_file_entry(
                                        shell,
                                        tab,
                                        index,
                                        entry,
                                        selection_drag.as_ref(),
                                        theme,
                                        cx,
                                    ),
                                    index,
                                ))
                            });
                            render_rows(entries, rows.len(), icons, columns)
                        })
                        .unwrap_or_default()
                },
            )
            .on_mouse_down(gpui::MouseButton::Left, start)
            .track_scroll(scroll.handle)
            .size_full()
            .into_any_element();
            list.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
            list.prepaint_at(bounds.origin, window, cx);
            list
        },
        |_, mut list, window, cx| list.paint(window, cx),
    )
    .flex_1()
    .min_h_0()
}

fn render_rows(
    mut entries: impl Iterator<Item = gpui::Stateful<gpui::Div>>,
    rows: usize,
    icons: bool,
    columns: usize,
) -> Vec<gpui::AnyElement> {
    if icons {
        (0..rows)
            .map(|_| {
                div()
                    .flex()
                    .children(entries.by_ref().take(columns))
                    .into_any_element()
            })
            .collect()
    } else {
        // Give each row the pane width while keeping item margins inside it.
        entries
            .map(|entry| div().w_full().child(entry).into_any_element())
            .collect()
    }
}
