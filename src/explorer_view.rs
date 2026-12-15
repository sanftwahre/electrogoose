//! Shared presentation for local and SFTP explorer tabs.

use crate::{TextTooltip, assets, format_size, theme::Theme, ux::FolderSize};
use electro_goose::{FileColumn, FileColumns, FileView, GroupId, TabId, explorer::FileAccess};
use gpui::{Animation, AnimationExt};
use gpui::{AnyElement, Div, Pixels, SharedString, Stateful, div, prelude::*, px, relative, svg};

pub(super) fn breadcrumb_bar<P>(
    id: TabId,
    theme: Theme,
    components: impl IntoIterator<Item = (String, String, P)>,
    mut decorate: impl FnMut(Stateful<Div>, P, bool) -> Stateful<Div>,
) -> Stateful<Div> {
    let breadcrumbs = div()
        .id(("breadcrumbs", id.value()))
        .debug_selector(move || format!("breadcrumbs-{}", id.value()))
        .flex()
        .items_center()
        .overflow_hidden()
        .p_1()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_size(px(theme.font_size))
        .line_height(px(20.));

    let parts: Vec<_> = components.into_iter().collect();
    let len = parts.len();
    let mut trail = Vec::with_capacity(len);
    let mut components = parts.into_iter().enumerate().peekable();
    while let Some((index, (label, full_path, destination))) = components.next() {
        let full_path: SharedString = full_path.into();

        let is_current = components.peek().is_none();
        let key = format!("breadcrumb-{}-{index}", id.value());
        let segment = div()
            .debug_selector(|| key.clone())
            .id(SharedString::from(key))
            .flex()
            .when(is_current, |el| el.flex_shrink_0())
            .min_w(px(22.))
            .overflow_hidden()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .text_color(theme.muted)
            .cursor_pointer()
            .hover(move |style| {
                let background = if is_current {
                    theme.accent.opacity(0.14)
                } else {
                    theme.elevated
                };
                style.bg(background).text_color(theme.text)
            })
            .active(move |style| style.bg(theme.accent.opacity(0.20)))
            .when(is_current, |el| {
                el.bg(theme.selected).text_color(theme.text).child(
                    svg()
                        .path(assets::FOLDER_ICON)
                        .size(px(16.))
                        .flex_shrink_0()
                        .text_color(theme.accent),
                )
            })
            .tooltip(move |_, cx| {
                cx.new(|_| TextTooltip {
                    text: full_path.clone(),
                    theme,
                })
                .into()
            })
            .child(
                div()
                    .max_w(px(if index > 0 && index + 2 < len {
                        76.
                    } else {
                        192.
                    }))
                    .truncate()
                    .child(label),
            );
        trail.push(decorate(segment, destination, is_current));
    }
    breadcrumbs.child(
        gpui::canvas(
            move |bounds, window, cx| {
                // Measure each actual pane, including docked and preview splits.
                let width = bounds.size.width;
                let compact = len > 3 && width < px(135. + len as f32 * 74.);
                let mut row = div()
                    .id("breadcrumb-trail")
                    .size_full()
                    .flex()
                    .gap_1()
                    .items_center()
                    .overflow_x_scroll();
                let mut skip = 0;
                if compact {
                    let expanded = window.use_state(cx, |_, _| false);
                    if !expanded.read(cx) {
                        skip = if width < px(200.) { len - 1 } else { len - 2 };
                        row = row.child(
                            div()
                                .id("show-ancestors")
                                .debug_selector(move || format!("show-ancestors-{}", id.value()))
                                .px_2()
                                .rounded(px(6.))
                                .flex_shrink_0()
                                .cursor_pointer()
                                .hover(move |el| el.bg(theme.elevated))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    expanded.update(cx, |shown, cx| {
                                        *shown = true;
                                        cx.notify();
                                    });
                                })
                                .child("…"),
                        );
                    }
                }
                for (index, segment) in trail.into_iter().enumerate().skip(skip) {
                    if index > 0 {
                        row = row.child(
                            svg()
                                .path(assets::CARET_RIGHT_ICON)
                                .size(px(12.))
                                .flex_shrink_0()
                                .text_color(theme.muted),
                        );
                    }
                    row = row.child(segment.when(index + 1 == len && skip > 0, |el| {
                        el.max_w((width - px(if skip == len - 1 { 55. } else { 98. })).max(px(40.)))
                    }));
                }
                let mut row = row.into_any_element();
                row.layout_as_root(bounds.size.map(gpui::AvailableSpace::Definite), window, cx);
                row.prepaint_at(bounds.origin, window, cx);
                row
            },
            |_, mut row, window, cx| row.paint(window, cx),
        )
        .flex_1()
        .min_w_0()
        .h(px(28.)),
    )
}

pub(super) fn explorer_path_bar(
    breadcrumbs: Stateful<Div>,
    action: Option<AnyElement>,
    theme: Theme,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .flex_shrink_0()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.background)
        .child(div().flex_1().min_w_0().child(breadcrumbs))
        .children(action)
}

pub(super) fn explorer_message(message: impl Into<SharedString>, error: bool, theme: Theme) -> Div {
    div()
        .p_6()
        .text_color(if error { theme.text } else { theme.muted })
        .child(message.into())
}

pub(super) fn empty_folder_message(show_hidden: bool) -> &'static str {
    if show_hidden {
        "This folder is empty."
    } else {
        "No visible items in this folder."
    }
}

pub(super) const FILE_TILE_WIDTH: Pixels = px(116.);
pub(super) const FILE_TILE_HEIGHT: Pixels = px(106.);
pub(super) const TILE_INSET: Pixels = px(4.);
const FILE_ROW_SCALE: f32 = 1.12;

mod filename;
use filename::filename;
pub(crate) use filename::match_range;

pub(super) fn numeric(mut column: Div) -> Div {
    static DIGITS: std::sync::LazyLock<gpui::FontFeatures> = std::sync::LazyLock::new(|| {
        gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
    });
    column
        .text_style()
        .get_or_insert_with(Default::default)
        .font_features = Some(DIGITS.clone());
    column
}

pub(super) fn local_time(time: std::time::SystemTime) -> Option<chrono::DateTime<chrono::Local>> {
    let seconds = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok()?,
        Err(e) => {
            -i64::try_from(e.duration().as_secs()).ok()?
                - i64::from(e.duration().subsec_nanos() != 0)
        }
    };
    chrono::DateTime::from_timestamp(seconds, 0).map(|t| t.with_timezone(&chrono::Local))
}

pub(crate) fn rights(mode: u32) -> String {
    let mut text = String::new();
    for (shift, special, on, off) in [
        (6, 0o4000, 's', 'S'),
        (3, 0o2000, 's', 'S'),
        (0, 0o1000, 't', 'T'),
    ] {
        let bits = mode >> shift;
        text.push(if bits & 4 != 0 { 'r' } else { '-' });
        text.push(if bits & 2 != 0 { 'w' } else { '-' });
        text.push(match (mode & special != 0, bits & 1 != 0) {
            (true, true) => on,
            (true, false) => off,
            (false, true) => 'x',
            (false, false) => '-',
        });
    }
    text
}

fn modified_label(time: Option<std::time::SystemTime>) -> String {
    time.and_then(local_time)
        .map_or_else(|| "—".into(), |t| t.format("%Y-%m-%d %H:%M").to_string())
}

mod columns;
pub(super) use columns::file_list_header;
mod folder_menu;
pub(super) use folder_menu::ColumnMenu;

fn folder_size_label(size: FolderSize, id: TabId, index: usize, theme: Theme) -> Stateful<Div> {
    let (label, detail, color) = match size {
        FolderSize::Queued => ("Queued".into(), "Waiting to scan".into(), theme.muted),
        FolderSize::Counting => (
            "Counting…".into(),
            "Including subfolders".into(),
            theme.muted,
        ),
        FolderSize::Complete(bytes) => (
            format_size(bytes),
            format!("{bytes} bytes including subfolders"),
            theme.muted,
        ),
        FolderSize::Partial(bytes, error) => (
            format!("≥ {}", format_size(bytes)),
            format!("Partial total · {bytes} bytes · {error}"),
            theme.danger,
        ),
        FolderSize::Failed(error) => ("Error".into(), error, theme.danger),
    };
    let detail: SharedString = detail.into();
    numeric(div())
        .id("folder-size")
        .debug_selector(|| format!("folder-size-{}-{index}-{label}", id.value()))
        .text_color(color)
        .text_size(px((theme.font_size - 1.) * FILE_ROW_SCALE))
        .truncate()
        .tooltip(move |_, cx| {
            cx.new(|_| TextTooltip {
                text: detail.clone(),
                theme,
            })
            .into()
        })
        .child(label)
}

pub(super) struct FileItem {
    pub id: TabId,
    pub index: usize,
    pub view: FileView,
    pub columns: FileColumns,
    pub access: FileAccess,
    pub name: String,
    pub size: Option<u64>,
    pub folder_size: Option<FolderSize>,
    pub modified: Option<std::time::SystemTime>,
    pub icon: &'static str,
    pub is_dir: bool,
    pub hidden: bool,
    pub selected: bool,
    pub joins: (bool, bool),
    pub thumbnail: Option<Div>,
    pub highlights: Vec<std::ops::Range<usize>>,
}

impl FileItem {
    pub(super) fn render(
        self,
        theme: Theme,
        decorate_target: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
    ) -> Stateful<Div> {
        let Self {
            id,
            index,
            view,
            columns,
            access,
            name,
            size,
            folder_size,
            modified,
            icon,
            is_dir,
            hidden,
            selected,
            joins,
            thumbnail,
            highlights,
        } = self;
        let mut folder_size = folder_size.map(|size| folder_size_label(size, id, index, theme));
        let tooltip: SharedString = name.clone().into();
        let style = theme.entry_style(hidden, selected);
        let icon = svg()
            .path(icon)
            .opacity(style.icon_opacity)
            .text_color(if is_dir { theme.accent } else { theme.muted });
        let key = format!("entry-{}-{index}", id.value());
        let mut item = div()
            .debug_selector(|| key.clone())
            .id(gpui::SharedString::from(key))
            .text_color(style.name)
            .cursor_pointer()
            .relative()
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .hover(move |s| s.bg(theme.elevated))
            .when(selected, |s| {
                s.bg(theme.selected)
                    .border_color(theme.accent)
                    .when(view == FileView::List && joins.0, |s| {
                        s.rounded_t_none().border_t_0()
                    })
                    .when(view == FileView::List && joins.1, |s| {
                        s.rounded_b_none().border_b_0()
                    })
                    .when(theme.motion, |s| {
                        s.child(
                            div()
                                .absolute()
                                .inset_0()
                                .bg(theme.accent.opacity(0.12))
                                .with_animation(
                                    ("selection", index),
                                    Animation::new(std::time::Duration::from_millis(125)),
                                    |el, t| el.opacity(1. - t),
                                ),
                        )
                    })
            });
        // Left clicks still select the full row. Only the icon and displayed
        // name (or the whole tile) own item menus and drag interactions.
        let target = |el: Stateful<Div>| {
            // Reserve the press for file dragging, while letting row clicks bubble.
            decorate_target(el.on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default();
            }))
            .tooltip(move |_, cx| {
                cx.new(|_| TextTooltip {
                    text: tooltip.clone(),
                    theme,
                })
                .into()
            })
        };
        if view == FileView::Icons {
            item = target(item)
                .m(TILE_INSET)
                .w(FILE_TILE_WIDTH - TILE_INSET * 2.)
                .h(FILE_TILE_HEIGHT - TILE_INSET * 2.)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .when(folder_size.is_none(), |el| el.gap_2())
                .p(TILE_INSET)
                .child(match thumbnail {
                    Some(tile) => tile.opacity(style.icon_opacity).into_any_element(),
                    None => icon.size(px(38.)).into_any_element(),
                })
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(theme.font_size))
                        .overflow_hidden()
                        .child(filename(name, is_dir, theme, highlights, None)),
                )
                .when_some(folder_size, |el, label| {
                    el.child(
                        label
                            .text_size(px(theme.font_size - 1.))
                            .line_height(px(14.)),
                    )
                });
        } else {
            let target = target(
                div()
                    .id("name-target")
                    .debug_selector(|| format!("entry-target-{}-{index}", id.value()))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .flex()
                    .items_center()
                    .child(icon.size(filename::ICON_SIZE).flex_shrink_0()),
            );
            item = item
                .h(px(theme.row_height))
                .flex()
                .items_center()
                .mx_2()
                .px_2()
                .line_height(px(24.))
                .child(columns::line(columns, theme, px(24.), move |cells, _| {
                    let mut row = div();
                    let mut filename_cell = Some(
                        div()
                            .h(px(theme.row_height))
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .debug_selector(|| format!("file-name-{}-{index}", id.value()))
                                    .text_size(px(theme.font_size * FILE_ROW_SCALE))
                                    .child(filename(name, is_dir, theme, highlights, Some(target))),
                            )
                            .when(!columns.enabled(FileColumn::Size), |el| {
                                el.children(folder_size.take())
                            }),
                    );
                    for (column, width) in cells {
                        let cell = columns::cell(column, width);
                        let value = match column {
                            FileColumn::Name => {
                                row = row.child(cell.children(filename_cell.take()));
                                continue;
                            }
                            FileColumn::Modified => Some(modified_label(modified)),
                            FileColumn::Size if folder_size.is_some() => {
                                row = row.child(
                                    cell.debug_selector(move || {
                                        format!("file-size-{}-{index}", id.value())
                                    })
                                    .children(folder_size.take()),
                                );
                                continue;
                            }
                            FileColumn::Size => size.map(|bytes| format_size(bytes.into())),
                            FileColumn::Rights => access.mode.map(rights),
                            FileColumn::Owner => access.uid.map(|n| n.to_string()),
                            FileColumn::Group => access.gid.map(|n| n.to_string()),
                        };
                        let scale = if column == FileColumn::Size {
                            FILE_ROW_SCALE
                        } else {
                            1.
                        };
                        row = row.child(
                            numeric(cell)
                                .debug_selector(move || {
                                    format!("file-{}-{}-{index}", columns::key(column), id.value())
                                })
                                .text_size(px((theme.font_size - 1.) * scale))
                                .text_color(theme.muted)
                                .child(value.unwrap_or_else(|| "—".into())),
                        );
                    }
                    row
                }));
        }
        item
    }
}

pub(super) fn explorer_status_bar(
    group: GroupId,
    counts: Option<(usize, usize)>,
    selected: usize,
    bytes: Option<u64>,
    message: Option<&str>,
    controls: impl IntoElement,
    theme: Theme,
) -> impl IntoElement {
    let (folders, files) = counts.map_or_else(
        || ("—".into(), "—".into()),
        |(folders, files)| (folders.to_string(), files.to_string()),
    );
    div()
        .id(("explorer-status", group.value()))
        .flex()
        .flex_shrink_0()
        .items_center()
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.background)
        .px_3()
        .py_1()
        .text_size(px(theme.font_size - 1.))
        .text_color(theme.muted)
        .child(
            div()
                .id("counts")
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap_4()
                .overflow_x_scroll()
                .whitespace_nowrap()
                .when_some(message, |el, message| {
                    let text: gpui::SharedString = message.to_owned().into();
                    let tooltip = text.clone();
                    el.child(
                        div()
                            .id("mutation-status")
                            .flex_shrink_0()
                            .max_w(relative(0.9))
                            .truncate()
                            .text_color(theme.text)
                            .tooltip(move |_, cx| {
                                cx.new(|_| TextTooltip {
                                    text: tooltip.clone(),
                                    theme,
                                })
                                .into()
                            })
                            .child(text),
                    )
                })
                .child(format!("Folders {folders}"))
                .child(format!("Files {files}"))
                .child(format!("Selected {selected}"))
                .when_some(bytes, |el, n| el.child(crate::operations::amount(n))),
        )
        .child(controls)
}
