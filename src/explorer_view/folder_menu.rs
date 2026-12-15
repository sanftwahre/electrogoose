//! The header's column picker and the breadcrumb's folder settings share actions.
use super::{
    columns::{key, label},
    *,
};
use crate::{Command, ExplorerShell};
use electro_goose::{FileColumn as Column, FileSort};
use gpui::{Context, Corner, MouseButton, MouseDownEvent, Point, anchored, point};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Layout(FileView),
    Hidden,
    Toggle(Column),
    Sort(FileSort),
    Reset,
}

pub(crate) struct ColumnMenu {
    tab: TabId,
    position: Point<Pixels>,
    folder: bool,
    highlighted: Option<Action>,
}

impl ColumnMenu {
    pub(super) fn header(tab: TabId, position: Point<Pixels>) -> Self {
        Self {
            tab,
            position,
            folder: false,
            highlighted: None,
        }
    }

    fn actions(&self, customized: bool) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.folder {
            actions.extend([
                Action::Layout(FileView::List),
                Action::Layout(FileView::Icons),
                Action::Hidden,
            ]);
        }
        for column in Column::ALL {
            if column != Column::Name {
                actions.push(Action::Toggle(column));
            }
            if self.folder {
                for descending in [false, true] {
                    actions.push(Action::Sort(FileSort { column, descending }));
                }
            }
        }
        if self.folder && customized {
            actions.push(Action::Reset);
        }
        actions
    }
}

impl ExplorerShell {
    pub(crate) fn folder_settings_button(&self, id: TabId, cx: &Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let open = self
            .column_menu
            .as_ref()
            .is_some_and(|menu| menu.folder && menu.tab == id);
        let anchor = Rc::new(Cell::new(Point::default()));
        div()
            .on_children_prepainted({
                let anchor = anchor.clone();
                move |bounds, _, _| {
                    if let Some(icon) = bounds.first() {
                        anchor.set(icon.bottom_right() + point(px(8.), px(12.)));
                    }
                }
            })
            .id(("folder-settings", id.value()))
            .debug_selector(move || format!("folder-settings-{}", id.value()))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .ml_1()
            .w(px(32.))
            .h(px(28.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(theme.elevated))
            .when(open, |s| s.bg(theme.selected))
            .tooltip(move |_, cx| {
                cx.new(|_| TextTooltip {
                    text: "Folder settings".into(),
                    theme,
                })
                .into()
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.focus_workspace(id, window, cx);
                this.column_menu = Some(ColumnMenu {
                    tab: id,
                    position: anchor.get(),
                    folder: true,
                    highlighted: None,
                });
                cx.notify();
            }))
            .child(
                svg()
                    .path(assets::GEAR_ICON)
                    .debug_selector(move || format!("folder-gear-{}", id.value()))
                    .size(px(24.))
                    .text_color(if open { theme.accent } else { theme.muted }),
            )
    }

    pub(crate) fn sync_column_menu(&mut self) {
        if self.column_menu.as_ref().is_some_and(|menu| {
            self.tabs.active().is_none_or(|tab| {
                tab.id() != menu.tab || (!menu.folder && tab.file_view != FileView::List)
            })
        }) {
            self.column_menu = None;
        }
    }

    pub(crate) fn step_column_menu(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &mut self.column_menu else {
            return false;
        };
        let mut actions = menu.actions(
            self.tabs
                .get(menu.tab)
                .is_some_and(|tab| tab.folder_customized()),
        );
        if !forward {
            actions.reverse();
        }
        let index = actions
            .iter()
            .position(|a| Some(*a) == menu.highlighted)
            .map_or(0, |i| (i + 1) % actions.len());
        menu.highlighted = actions.get(index).copied();
        cx.notify();
        true
    }

    pub(crate) fn activate_column_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(menu) = &self.column_menu else {
            return false;
        };
        if let Some(action) = menu.highlighted {
            self.apply_folder_action(action, cx);
        }
        true
    }

    fn apply_folder_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(menu) = &self.column_menu else {
            return;
        };
        let id = menu.tab;
        let Some(tab) = self.tabs.get_mut(id) else {
            return;
        };
        let hidden = self
            .remote
            .show_hidden(id)
            .unwrap_or(tab.explorer.show_hidden);
        let previous = tab.folder_sort();
        if matches!(action, Action::Layout(layout) if layout == tab.file_view) {
            return;
        }
        if menu.folder
            && matches!(
                action,
                Action::Toggle(_) | Action::Layout(_) | Action::Hidden
            )
        {
            tab.customize_folder(hidden);
        }
        match action {
            Action::Toggle(column) => tab.columns.toggle(column),
            Action::Layout(layout) => tab.file_view = layout,
            Action::Hidden => self.change_view(id, Command::ToggleHidden, cx),
            Action::Sort(sort) => tab.set_folder_sort(sort, hidden),
            Action::Reset => {
                if let Some(default_hidden) = tab.reset_folder()
                    && default_hidden != hidden
                {
                    self.change_view(id, Command::ToggleHidden, cx);
                }
            }
        }
        if self.tabs.get(id).and_then(|tab| tab.folder_sort()) != previous {
            self.reorder_folder(id, cx);
        }
        cx.notify();
    }

    fn reorder_folder(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(id) else {
            return;
        };
        let sort = tab.folder_sort().unwrap_or_default();
        self.ux.clear_file_cursor(id);
        self.ux.reveal.remove(&id);
        if let Some(scroll) = self.file_scrolls.get(&id) {
            scroll.set_offset(Point::default());
        }
        if self.remote.contains(id) {
            if !self.remote.sort_page(id, sort) {
                self.load_remote(id, None, cx);
            }
        } else {
            self.files.invalidate_drag(id);
            if tab.explorer.sort_page(sort) {
                self.sync_media_preview(cx);
            } else {
                self.load_directory(id, None, cx);
            }
        }
    }

    pub(crate) fn render_column_menu(
        &self,
        window: &gpui::Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let menu = self.column_menu.as_ref()?;
        let id = menu.tab;
        let tab = self.tabs.get(id)?;
        let theme = self.theme;
        let sort = tab.folder_sort().unwrap_or_default();
        let hidden = self
            .remote
            .show_hidden(id)
            .unwrap_or(tab.explorer.show_hidden);
        let button = |action: Action, selector: String, checked: bool, text: &'static str| {
            let disabled = matches!(action, Action::Toggle(Column::Name))
                || (action == Action::Reset && !tab.folder_customized());
            let arrow = matches!(action, Action::Sort(_));
            div()
                .debug_selector(|| selector.clone())
                .id(SharedString::from(selector))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(30.))
                .rounded(px(5.))
                .when(!arrow, |el| el.flex_1())
                .when(arrow, |el| {
                    el.w(px(36.))
                        .justify_center()
                        .text_size(px(17.))
                        .when(checked, |el| el.bg(theme.selected).text_color(theme.accent))
                })
                .when(disabled, |el| el.opacity(0.55))
                .when(menu.highlighted == Some(action), |el| {
                    el.bg(theme.elevated).border_1().border_color(theme.accent)
                })
                .when(!disabled, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(theme.elevated))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.apply_folder_action(action, cx);
                        }))
                })
                .when(!arrow && action != Action::Reset, |el| {
                    el.child(
                        div()
                            .w(px(16.))
                            .text_color(theme.accent)
                            .when(checked, |el| el.child("✓")),
                    )
                })
                .child(text)
        };
        let divider = || div().h(px(1.)).my_1().bg(theme.border);
        let mut panel = div()
            .id("column-menu")
            .debug_selector(|| "column-menu".into())
            .w(px(if menu.folder { 268. } else { 180. }).min(window.viewport_size().width))
            .max_h(window.viewport_size().height - px(8.))
            .overflow_y_scroll()
            .p_1()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_lg()
            .text_sm()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if menu.folder {
            panel = panel
                .child(
                    div()
                        .flex()
                        .child(button(
                            Action::Layout(FileView::List),
                            "folder-list".into(),
                            tab.file_view == FileView::List,
                            "List",
                        ))
                        .child(button(
                            Action::Layout(FileView::Icons),
                            "folder-icons".into(),
                            tab.file_view == FileView::Icons,
                            "Icons",
                        )),
                )
                .child(button(
                    Action::Hidden,
                    "folder-hidden".into(),
                    hidden,
                    "Show hidden files",
                ))
                .child(divider())
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .px_2()
                        .py_1()
                        .text_color(theme.muted)
                        .text_size(px(12.))
                        .child("Columns")
                        .child(div().w(px(56.)).text_center().child("Sort by")),
                );
        }
        for column in Column::ALL {
            let mut row = div().flex().items_center().child(button(
                Action::Toggle(column),
                format!("column-toggle-{}", key(column)),
                tab.columns.enabled(column),
                label(column),
            ));
            if menu.folder {
                for (descending, direction, arrow) in
                    [(false, "ascending", "↑"), (true, "descending", "↓")]
                {
                    let order = FileSort { column, descending };
                    let tip = SharedString::from(format!("Sort by {}, {direction}", label(column)));
                    row = row.child(
                        button(
                            Action::Sort(order),
                            format!("folder-sort-{}-{direction}", key(column)),
                            sort == order,
                            arrow,
                        )
                        .tooltip(move |_, cx| {
                            cx.new(|_| TextTooltip {
                                text: tip.clone(),
                                theme,
                            })
                            .into()
                        }),
                    );
                }
            }
            panel = panel.child(row);
        }
        if menu.folder {
            panel = panel.child(divider()).child(button(
                Action::Reset,
                "folder-reset".into(),
                false,
                "Use workspace defaults",
            ));
        }
        let dismiss = || {
            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.column_menu = None;
                cx.notify();
            })
        };
        Some(
            div()
                .id("column-menu-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, dismiss())
                .on_mouse_down(MouseButton::Right, dismiss())
                .child(
                    anchored()
                        .anchor(if menu.folder {
                            Corner::TopRight
                        } else {
                            Corner::TopLeft
                        })
                        .position(menu.position)
                        .snap_to_window()
                        .child(panel),
                ),
        )
    }
}
