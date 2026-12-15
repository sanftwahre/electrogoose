//! Row actions are resolved again on click because the worker can finish while
//! the menu is open. A new transfer group or clearing history closes the menu.
use super::*;
use transfers::{Item, Outcome, Row};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Pause,
    Resume,
    Cancel,
    Retry,
    Copy,
}

impl Action {
    fn enabled(self, item: &Item, active: bool) -> bool {
        let pending = active && item.outcome.is_none() && !item.control.is_cancelled();
        match self {
            Self::Pause => pending && !item.control.is_paused(),
            Self::Resume => pending && item.control.is_paused(),
            Self::Cancel => pending,
            Self::Retry => {
                !active
                    && matches!(
                        item.outcome,
                        Some(Outcome::Failed | Outcome::Cancelled | Outcome::Conflict)
                    )
            }
            Self::Copy => true,
        }
    }
}

pub(super) fn button(
    row: Row,
    index: usize,
    shell: gpui::Entity<ExplorerShell>,
    theme: Theme,
) -> impl IntoElement {
    div()
        .id(("transfer-actions", index))
        .debug_selector(move || format!("transfer-actions-{index}"))
        .flex_shrink_0()
        .w(px(32.))
        .h(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(theme.muted)
        .hover(move |el| el.bg(theme.elevated).text_color(theme.text))
        .tooltip(move |_, cx| {
            cx.new(|_| TextTooltip {
                text: "Transfer actions".into(),
                theme,
            })
            .into()
        })
        .on_click(move |event, _, cx| {
            cx.stop_propagation();
            shell.update(cx, |this, cx| {
                if let Some(overlay) = &mut this.operations.overlay {
                    overlay.actions = Some((row, event.position()));
                    overlay.notice = None;
                    cx.notify();
                }
            });
        })
        .child("•••")
}

impl ExplorerShell {
    pub(super) fn dismiss_transfer_menu(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .operations
            .overlay
            .as_mut()
            .and_then(|o| o.actions.take())
            .is_some()
        {
            cx.notify();
            return true;
        }
        false
    }

    fn run_transfer_action(
        &mut self,
        row: Row,
        action: Action,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let batch = self
            .operations
            .batches
            .get(row.batch)
            .ok_or("Transfer no longer available.")?;
        let transfer = batch.updates.borrow();
        let item = transfer
            .items
            .get(row.position)
            .ok_or("Item no longer available.")?;
        if !action.enabled(item, batch.active) {
            return Err("The transfer status has changed.");
        }
        match action {
            Action::Pause => item.control.pause(),
            Action::Resume => item.control.resume(),
            Action::Cancel => item.control.cancel(),
            Action::Copy => {
                let server = transfer
                    .server
                    .as_ref()
                    .ok_or("SSH connection details unavailable.")?;
                let command = server.command(&item.original, &transfer.folder)?;
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(command));
                return Ok(());
            }
            Action::Retry => {
                let server = transfer
                    .server
                    .clone()
                    .ok_or("SSH connection details unavailable.")?;
                let endpoints = batch.endpoints;
                let folder = transfer.folder.clone();
                let source = item.original.clone();
                drop(transfer);
                return self.retry_transfer(row, endpoints, &server, source, folder, cx);
            }
        }
        drop(transfer);
        // Wake the status bar observer even if a paused item produces no bytes.
        batch.updates.send_modify(|_| {});
        Ok(())
    }

    fn choose_action(&mut self, row: Row, action: Action, cx: &mut Context<Self>) {
        self.dismiss_transfer_menu(cx);
        let result = self.run_transfer_action(row, action, cx);
        if let Some(overlay) = &mut self.operations.overlay {
            overlay.notice = match result {
                Err(message) => Some(message),
                Ok(()) if action == Action::Copy => {
                    Some("SCP command copied. Running it can overwrite existing files.")
                }
                Ok(()) => None,
            };
        }
        cx.notify();
    }

    pub(super) fn transfer_menu(
        &self,
        overlay: &Overlay,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (row, position) = overlay.actions?;
        let batch = self.operations.batches.get(row.batch)?;
        let transfer = batch.updates.borrow();
        let item = transfer.items.get(row.position)?;
        let theme = self.theme;
        let pause = if item.control.is_paused() && !item.control.is_cancelled() {
            (Action::Resume, "Resume", assets::PLAY_ICON)
        } else {
            (Action::Pause, "Pause", assets::PAUSE_ICON)
        };
        let choices = [
            pause,
            (Action::Cancel, "Cancel", assets::STOP_ICON),
            (Action::Retry, "Retry", assets::PLAY_ICON),
            (Action::Copy, "Copy command", assets::COPY_ICON),
        ];
        let menu = div()
            .id("transfer-menu")
            .debug_selector(|| "transfer-menu".into())
            .w(px(188.))
            .p_1()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded_lg()
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(choices.into_iter().map(|(action, label, icon)| {
                let enabled = action.enabled(item, batch.active);
                div()
                    .id(label)
                    .debug_selector(move || format!("transfer-{label}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(32.))
                    .rounded_md()
                    .when(!enabled, |el| el.text_color(theme.muted).opacity(0.6))
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .when(action == Action::Cancel, |el| el.text_color(theme.danger))
                            .hover(move |el| el.bg(theme.elevated))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.choose_action(row, action, cx);
                            }))
                    })
                    .child(svg().path(icon).size(px(16.)).text_color(if enabled {
                        theme.text
                    } else {
                        theme.muted
                    }))
                    .child(label)
            }));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_transfer_menu(cx);
                    }),
                )
                .child(
                    anchored()
                        .anchor(gpui::Corner::TopRight)
                        .position(position)
                        .snap_to_window()
                        .child(menu),
                ),
        )
    }
}
