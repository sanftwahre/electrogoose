//! Shared measurements for virtualized list rows and their interactive header.
use super::*;
use crate::ExplorerShell;
use electro_goose::{FileColumn as Column, FileColumns, Tab};
use gpui::{Context, CursorStyle, MouseButton, MouseDownEvent, Point, Window};

pub(super) fn key(column: Column) -> &'static str {
    match column {
        Column::Name => "name",
        Column::Modified => "date",
        Column::Size => "size",
        Column::Rights => "rights",
        Column::Owner => "owner",
        Column::Group => "group",
    }
}

pub(super) fn label(column: Column) -> &'static str {
    match column {
        Column::Name => "Name",
        Column::Modified => "Modified",
        Column::Size => "Size",
        Column::Rights => "Rights",
        Column::Owner => "Owner",
        Column::Group => "Group",
    }
}

fn minimum(column: Column) -> Pixels {
    px(match column {
        Column::Name => 96.,
        Column::Modified => 84.,
        Column::Rights => 75.,
        _ => 58.,
    })
}

fn preferred(column: Column, theme: Theme) -> Pixels {
    px(match column {
        Column::Name => 0.,
        Column::Modified => theme.font_size * 11.,
        Column::Size => 108.,
        Column::Rights => theme.font_size * 7.5,
        Column::Owner | Column::Group => theme.font_size * 6.5,
    })
}

fn measure(columns: FileColumns, width: Pixels, theme: Theme) -> Vec<(Column, Pixels)> {
    let mut cells: Vec<_> = columns
        .visible()
        .map(|(column, custom)| {
            let width = custom.map_or_else(|| preferred(column, theme), |w| px(w.into()));
            (column, width.max(minimum(column)))
        })
        .collect();
    // Preserve the compact Name/Size layout in narrow splits. Explicitly added
    // columns share the available width instead of falling off the right edge.
    let default_width = preferred(Column::Modified, theme)
        + px(206.)
        + if columns.enabled(Column::Size) {
            preferred(Column::Size, theme)
        } else {
            px(0.)
        };
    let mut min = cells.iter().fold(px(0.), |sum, (c, _)| sum + minimum(*c));
    if columns.enabled(Column::Modified) && width < default_width.max(min) {
        min -= minimum(Column::Modified);
        cells.retain(|(c, _)| *c != Column::Modified);
    }
    let total = cells.iter().fold(px(0.), |sum, (_, w)| sum + *w);
    for (column, value) in &mut cells {
        let floor = minimum(*column);
        if width < min {
            *value = floor * (width / min);
        } else if width < total {
            *value = floor + (*value - floor) * ((width - min) / (total - min));
        } else if *column == Column::Name {
            *value += width - total;
        }
    }
    cells
}

pub(super) fn line(
    columns: FileColumns,
    theme: Theme,
    height: Pixels,
    render: impl FnOnce(Vec<(Column, Pixels)>, Pixels) -> Div + 'static,
) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, cx| {
            let cells = measure(columns, bounds.size.width, theme);
            let mut row = render(cells, bounds.left())
                .size_full()
                .flex()
                .items_center()
                .into_any_element();
            row.layout_as_root(bounds.size.map(gpui::AvailableSpace::Definite), window, cx);
            row.prepaint_at(bounds.origin, window, cx);
            row
        },
        |_, mut row, window, cx| row.paint(window, cx),
    )
    .flex_1()
    .min_w_0()
    .h(height)
}

pub(super) fn cell(column: Column, width: Pixels) -> Div {
    div()
        .w(width)
        .flex_shrink_0()
        .min_w_0()
        .overflow_hidden()
        .when(column != Column::Name, |el| {
            el.truncate().text_right().px_1()
        })
}

#[derive(Clone, Copy)]
struct MoveColumn {
    tab: TabId,
    column: Column,
    center: Pixels,
}

impl MoveColumn {
    // A drop on the midpoint of a neighbor should always cross that neighbor.
    fn after(self, target: Pixels, pointer: Pixels) -> bool {
        if (pointer - target).abs() <= px(1.) {
            self.center < target
        } else {
            pointer > target
        }
    }
}

struct ColumnLabel {
    column: Column,
    offset: Point<Pixels>,
    theme: Theme,
}

impl Render for ColumnLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Keep the label near the pointer even when grabbing a very wide Name cell.
        div()
            .relative()
            .left(self.offset.x + px(10.))
            .top(self.offset.y + px(8.))
            .px_2()
            .py_1()
            .rounded(px(5.))
            .shadow_md()
            .bg(self.theme.surface)
            .text_color(self.theme.text)
            .border_1()
            .border_color(self.theme.accent)
            .text_size(px(self.theme.font_size))
            .child(label(self.column))
    }
}

#[derive(Clone, Copy)]
struct Divider {
    tab: TabId,
    x: Pixels,
    left: (Column, Pixels),
    right: (Column, Pixels),
}

impl Divider {
    fn resize(self, pointer: Pixels, columns: &mut FileColumns, theme: Theme) {
        let (left, a) = self.left;
        let (right, b) = self.right;
        let low = minimum(left) - a;
        let high = b - minimum(right);
        if low >= high {
            return;
        }
        let raw = pointer - self.x;
        let delta = [preferred(left, theme) - a, b - preferred(right, theme)]
            .into_iter()
            .find(|snap| (*snap - raw).abs() <= px(5.))
            .unwrap_or(raw)
            .clamp(low, high);
        columns.resize(left, f32::from(a + delta).round() as u16);
        columns.resize(right, f32::from(b - delta).round() as u16);
    }
}

impl Render for Divider {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn header_content_height() -> Pixels {
    // The bottom border occupies one pixel of the shared header height.
    crate::WORKSPACE_HEADER_HEIGHT - px(1.)
}

pub(crate) fn file_list_header(
    tab: &Tab,
    theme: Theme,
    cx: &Context<ExplorerShell>,
) -> impl IntoElement {
    let id = tab.id();
    let shell = cx.weak_entity();
    let sort = tab.folder_sort();
    div()
        .id(("file-header", id.value()))
        .debug_selector(move || format!("file-header-{}", id.value()))
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.border)
        .text_size(px(theme.font_size - 1.))
        .text_color(theme.muted)
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.focus_workspace(id, window, cx);
                this.column_menu = Some(ColumnMenu::header(id, event.position));
                cx.notify();
            }),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_drag_move::<Divider>(cx.listener(
            move |this, event: &gpui::DragMoveEvent<Divider>, _, cx| {
                let divider = *event.drag(cx);
                if divider.tab == id
                    && let Some(tab) = this.tabs.get_mut(id)
                {
                    divider.resize(event.event.position.x, &mut tab.columns, theme);
                    cx.notify();
                }
            },
        ))
        .child(
            div()
                .flex()
                .mx_2()
                .px_2()
                .border_x_1()
                .border_color(gpui::transparent_black())
                .child(line(
                    tab.columns,
                    theme,
                    header_content_height(),
                    move |cells, origin| header_cells(id, cells, origin, theme, sort, shell),
                )),
        )
}

fn header_cell(column: Column, width: Pixels, theme: Theme) -> Div {
    let mut header = cell(column, width)
        .h_full()
        .line_height(header_content_height())
        .cursor(CursorStyle::OpenHand);
    // GPUI replaces the entire text style when a hover color is set.
    let text = header.text_style().clone();
    header.hover(|mut style| {
        style.text = text;
        style.bg(theme.elevated).text_color(theme.text)
    })
}

fn header_cells(
    id: TabId,
    cells: Vec<(Column, Pixels)>,
    origin: Pixels,
    theme: Theme,
    sort: Option<electro_goose::FileSort>,
    shell: gpui::WeakEntity<ExplorerShell>,
) -> Div {
    let mut row = div().relative();
    let mut x = origin;
    for &(column, width) in &cells {
        let center = x + width / 2.;
        let shell = shell.clone();
        let selector = format!("file-{}-header-{}", key(column), id.value());
        row = row.child(
            header_cell(column, width, theme)
                .debug_selector(|| selector.clone())
                .id(SharedString::from(selector))
                .on_drag(
                    MoveColumn {
                        tab: id,
                        column,
                        center,
                    },
                    move |_, offset, _, cx| {
                        cx.new(|_| ColumnLabel {
                            column,
                            offset,
                            theme,
                        })
                    },
                )
                .drag_over::<MoveColumn>(move |style, drag, window, _| {
                    if drag.tab != id || drag.column == column {
                        return style;
                    }
                    let style = style.bg(theme.selected).border_color(theme.accent);
                    if !drag.after(center, window.mouse_position().x) {
                        style.border_l_2()
                    } else {
                        style.border_r_2()
                    }
                })
                .on_drop(move |drag: &MoveColumn, window, cx| {
                    if drag.tab == id {
                        let after = drag.after(center, window.mouse_position().x);
                        let _ = shell.update(cx, |this, cx| {
                            if let Some(tab) = this.tabs.get_mut(id) {
                                tab.columns.move_to(drag.column, column, after);
                                cx.notify();
                            }
                        });
                    }
                })
                .child(match sort.filter(|sort| sort.column == column) {
                    Some(sort) => format!(
                        "{} {}",
                        label(column),
                        if sort.descending { "↓" } else { "↑" }
                    ),
                    None => label(column).to_owned(),
                }),
        );
        x += width;
    }
    let mut x = origin;
    for pair in cells.windows(2) {
        let [left, right] = pair else { continue };
        x += left.1;
        let divider = Divider {
            tab: id,
            x,
            left: *left,
            right: *right,
        };
        row = row.child(
            div()
                .id(("column-divider", left.0 as usize))
                .debug_selector(move || format!("divider-{}-{}", key(divider.left.0), id.value()))
                .absolute()
                .left(x - origin - px(4.))
                .top_0()
                .h_full()
                .w(px(8.))
                .cursor(CursorStyle::ResizeColumn)
                .flex()
                .items_center()
                .justify_center()
                .hover(move |el| el.bg(theme.accent.opacity(0.14)))
                .on_drag(divider, |drag, _, _, cx| cx.new(|_| *drag))
                .child(div().w(px(1.)).h(px(16.)).bg(theme.divider)),
        );
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn modified_header_stays_right_aligned_on_hover(cx: &mut gpui::TestAppContext) {
        use gpui::{Hsla, Modifiers, TextAlign, canvas, point};
        use std::{cell::Cell, rc::Rc};

        struct Header(Rc<Cell<(TextAlign, Hsla)>>);

        impl Render for Header {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let style = self.0.clone();
                let theme = Theme::default();
                let probe = canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let text = window.text_style();
                        style.set((text.text_align, text.color));
                    },
                );
                div()
                    .h(header_content_height())
                    .text_color(theme.muted)
                    .child(header_cell(Column::Modified, px(150.), theme).child(probe.size_full()))
            }
        }

        let style = Rc::new(Cell::default());
        let (_, cx) = cx.add_window_view(|_, _| Header(style.clone()));
        let theme = Theme::default();
        for (x, color) in [(200., theme.muted), (75., theme.text), (200., theme.muted)] {
            cx.simulate_mouse_move(point(px(x), px(20.)), None, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(style.get(), (TextAlign::Right, color));
        }
    }

    #[test]
    fn compact_columns_fit_and_recover_when_the_pane_grows() {
        let mut columns = FileColumns::default();
        for column in [Column::Rights, Column::Owner, Column::Group] {
            columns.toggle(column);
        }
        let theme = Theme::default();
        for width in [px(250.), px(400.), px(520.), px(1200.)] {
            let cells = measure(columns, width, theme);
            assert_eq!(cells.len(), if width < px(450.) { 5 } else { 6 });
            let total = cells.iter().fold(px(0.), |sum, (_, value)| sum + *value);
            assert!((total - width).abs() < px(0.01));
            assert!(cells.iter().all(|(_, value)| *value > px(0.)));
        }
    }

    #[test]
    fn divider_snaps_near_default_and_stops_at_both_minimums() {
        let mut columns = FileColumns::default();
        let theme = Theme::default();
        let divider = Divider {
            tab: electro_goose::Tabs::default().active_id().unwrap(),
            x: px(200.),
            left: (Column::Size, px(140.)),
            right: (Column::Name, px(200.)),
        };
        for (pointer, expected) in [(171., 108.), (-100., 58.), (900., 244.)] {
            divider.resize(px(pointer), &mut columns, theme);
            let cells = measure(
                columns,
                px(340.) + preferred(Column::Modified, theme),
                theme,
            );
            assert_eq!(cells.last(), Some(&(Column::Size, px(expected))));
        }
    }
}
