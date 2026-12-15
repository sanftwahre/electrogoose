//! Shared presentation for in-window modals. Callers own focus, dismissal and actions.
use crate::theme::Theme;
use gpui::{Div, FontWeight, Hsla, div, prelude::*, px, svg};

pub(super) fn scrim(theme: Theme) -> Hsla {
    if theme.surface.l < 0.5 {
        gpui::black().opacity(0.48)
    } else {
        theme.text.opacity(0.28)
    }
}

pub(super) fn overlay(id: &'static str, theme: Theme) -> Div {
    div()
        .debug_selector(move || id.into())
        .key_context("Modal")
        .occlude()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(16.))
        .bg(scrim(theme))
}

pub(super) fn surface(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .max_w_full()
        .max_h_full()
        .rounded(px(12.))
        .overflow_hidden()
        .shadow_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface)
        .text_color(theme.text)
        .text_size(px(theme.font_size + 1.))
}

pub(super) fn dialog_panel(
    title: impl Into<String>,
    icon: &'static str,
    caption: &'static str,
    theme: Theme,
) -> Div {
    let title = title.into();
    surface(theme).w(px(496.)).child(
        div()
            .debug_selector(|| "modal-header".into())
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px_6()
            .py_4()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(8.))
                    .bg(theme.selected)
                    .child(svg().path(icon).size(px(20.)).text_color(theme.accent)),
            )
            .child(
                div()
                    .debug_selector(|| title.clone())
                    .flex_1()
                    .min_w_0()
                    .text_size(px(18.))
                    .line_height(px(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(!caption.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(caption),
                )
            }),
    )
}

/// Palette tabs leave focus in the search field. Form tabs opt into keyboard focus.
pub(super) fn tab(
    id: &'static str,
    label: &'static str,
    selected: bool,
    theme: Theme,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .px_3()
        .h(px(38.))
        .text_size(px(theme.font_size))
        .border_b_2()
        .border_color(gpui::transparent_black())
        .text_color(theme.muted)
        .hover(move |el| el.bg(theme.elevated).text_color(theme.text))
        .when(selected, |el| {
            el.font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .border_color(theme.accent)
        })
        .child(label)
}

pub(super) fn control(id: impl Into<gpui::ElementId>, theme: Theme) -> gpui::Stateful<gpui::Div> {
    base_control(id)
        .hover(move |s| s.bg(theme.elevated))
        .active(move |s| s.bg(theme.selected))
        .focus(move |s| s.border_color(theme.accent))
}

fn base_control(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .focusable()
        .tab_stop(true)
        // GPUI clicks focused controls on key-up. Suppress the shell's Enter action.
        .on_action(|_: &crate::Activate, _, cx| cx.stop_propagation())
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(gpui::transparent_black())
}

pub(super) fn button(
    id: &'static str,
    label: &'static str,
    theme: Theme,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    action_button(id, label, theme, primary.then_some(theme.accent))
}

pub(super) fn action_button(
    id: &'static str,
    label: &'static str,
    theme: Theme,
    fill: Option<gpui::Hsla>,
) -> gpui::Stateful<gpui::Div> {
    (if fill.is_some() {
        base_control(id)
    } else {
        control(id, theme)
    })
    .debug_selector(move || id.to_owned())
    .h(px(34.))
    .flex_none()
    .px_3()
    .rounded(px(8.))
    .font_weight(gpui::FontWeight::MEDIUM)
    .bg(theme.surface)
    .border_color(theme.border)
    .when_some(fill, |el, color| {
        el.bg(color)
            .text_color(theme.surface)
            .border_color(color)
            .hover(move |s| s.bg(color.blend(theme.text.opacity(0.12))))
            .active(move |s| s.bg(theme.text))
            .focus(move |s| s.border_color(theme.text).border_2())
    })
    .child(label)
}

pub(super) fn form_fields(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| "modal-fields".into())
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_3()
        .px_6()
        .pb_4()
}

pub(super) fn form_actions(theme: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .flex_wrap()
        .justify_end()
        .gap_2()
        .px_6()
        .py_3()
        .debug_selector(|| "modal-actions".into())
        .border_t_1()
        .border_color(theme.border)
        .bg(theme.background)
}

pub(super) fn field(label: &'static str, input: impl IntoElement, theme: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(label),
        )
        .child(input)
}
