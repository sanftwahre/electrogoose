use super::{DialogTarget, ExplorerShell, Transfer};
use crate::{TextTooltip, assets, modal, theme::Theme};
use electro_goose::TabId;
use gpui::{Context, Div, Stateful, Window, div, prelude::*, px};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Clone)]
pub(crate) struct FileDrag {
    pub(crate) tab: TabId,
    pub(crate) sources: Rc<[PathBuf]>,
    pub(crate) upload_sources: Rc<[electro_goose::explorer::UploadSource]>,
    pub(crate) title: String,
}

impl Render for FileDrag {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let mode = Transfer::from_modifier(window.modifiers().alt);
        div()
            .px_3()
            .py_2()
            .max_w(px(320.))
            .rounded(px(6.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.accent)
            .shadow_lg()
            .text_color(theme.text)
            .child(
                div()
                    .truncate()
                    .child(format!("{} {}", mode.label(), self.title)),
            )
    }
}

pub(crate) fn drop_target(
    element: Stateful<Div>,
    id: TabId,
    folder: &Path,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> Stateful<Div> {
    let target = folder.to_owned();
    let remote_target = folder.to_owned();
    let highlight = target.clone();
    let cursor_folder = folder.to_owned();
    element
        .on_drag_move::<FileDrag>(move |e, w, cx| {
            if e.bounds.contains(&e.event.position) {
                let valid = e
                    .drag(cx)
                    .sources
                    .iter()
                    .all(|source| Transfer::check_destination(source, &cursor_folder).is_ok());
                let cursor = if !valid {
                    gpui::CursorStyle::OperationNotAllowed
                } else if w.modifiers().alt {
                    gpui::CursorStyle::DragCopy
                } else {
                    gpui::CursorStyle::ClosedHand
                };
                cx.set_active_drag_cursor_style(cursor, w);
            }
        })
        .on_drag_move::<crate::remote_ui::RemoteFileDrag>(|e, w, cx| {
            if e.bounds.contains(&e.event.position) {
                cx.set_active_drag_cursor_style(gpui::CursorStyle::DragCopy, w);
            }
        })
        .drag_over::<crate::remote_ui::RemoteFileDrag>(move |style, _, _, _| {
            style.bg(theme.selected).border_color(theme.accent)
        })
        .drag_over::<FileDrag>(move |style, drag, _, _| {
            if drag
                .sources
                .iter()
                .all(|source| Transfer::check_destination(source, &highlight).is_ok())
            {
                style.bg(theme.selected).border_color(theme.accent)
            } else {
                style
            }
        })
        .on_drop(cx.listener(move |this, drag: &FileDrag, window, cx| {
            this.drop_file(id, &target, drag, window, cx);
        }))
        .on_drop(cx.listener(
            move |this, drag: &crate::remote_ui::RemoteFileDrag, window, cx| {
                this.drop_remote_on_local(id, &remote_target, drag, window, cx);
            },
        ))
}

pub(crate) fn render_file_dialog(
    shell: &ExplorerShell,
    cx: &mut Context<ExplorerShell>,
) -> Option<gpui::AnyElement> {
    if let Some(dialog) = &shell.files.archive {
        return Some(dialog.render(shell, cx).into_any_element());
    }
    if let Some(info) = &shell.files.info {
        return Some(info.render(shell, cx).into_any_element());
    }
    let dialog = shell.files.dialog.as_ref()?;
    let theme = shell.theme;
    let permanent_delete_note =
        "Selected folders and all their contents will be deleted. This cannot be undone.";
    let (heading, verb, icon, paths, note) = match &dialog.target {
        DialogTarget::NewFolder(path) => (
            "New folder".into(),
            "Create",
            assets::NEW_FOLDER_ICON,
            vec![path.display().to_string()],
            None,
        ),
        DialogTarget::Rename(path) => (
            "Rename".into(),
            "Rename",
            assets::RENAME_ICON,
            vec![path.display().to_string()],
            None,
        ),
        DialogTarget::Delete(paths) => {
            let count = selected_items(paths.len());
            let paths = paths
                .iter()
                .map(|path| path.display().to_string())
                .collect();
            if cfg!(target_os = "macos") {
                (
                    format!("Move {count} to Trash?"),
                    "Move to Trash",
                    assets::TRASH_ICON,
                    paths,
                    None,
                )
            } else {
                (
                    format!("Permanently delete {count}?"),
                    "Delete Permanently",
                    assets::TRASH_ICON,
                    paths,
                    Some(permanent_delete_note),
                )
            }
        }
        DialogTarget::RemoteDelete(deletion) => {
            let count = selected_items(deletion.entries.len());
            let paths = deletion
                .entries
                .iter()
                .map(|entry| String::from_utf8_lossy(entry.path.as_bytes()).into_owned())
                .collect();
            (
                format!("Permanently delete {count} from {}?", deletion.label),
                "Delete Permanently",
                assets::TRASH_ICON,
                paths,
                Some(permanent_delete_note),
            )
        }
    };
    let destructive = matches!(
        dialog.target,
        DialogTarget::Delete(_) | DialogTarget::RemoteDelete(_)
    );
    let caption = if matches!(dialog.target, DialogTarget::RemoteDelete(_)) {
        "SFTP"
    } else {
        "Local"
    };
    let fields = modal::form_fields("file-dialog-fields")
        .when_some(note, |el, note| {
            el.child(div().flex_none().text_color(theme.danger).child(note))
        })
        .child(
            div()
                .id("file-dialog-paths")
                .flex_none()
                .max_h(px(144.))
                .overflow_y_scroll()
                .text_sm()
                .text_color(theme.muted)
                .children(paths.into_iter().enumerate().map(|(index, path)| {
                    let text: gpui::SharedString = path.into();
                    let tooltip = text.clone();
                    div()
                        .id(("file-dialog-path", index))
                        .truncate()
                        .tooltip(move |_, cx| {
                            cx.new(|_| TextTooltip {
                                text: tooltip.clone(),
                                theme,
                            })
                            .into()
                        })
                        .child(text)
                })),
        )
        .when_some(dialog.input.clone(), |el, input| {
            el.child(modal::field("Name", input, theme).flex_none())
        })
        .when_some(dialog.error, |el, error| {
            el.child(div().text_color(theme.danger).child(error))
        });
    let actions = modal::form_actions(theme)
        .pb(px(16.))
        .child(
            modal::button("cancel-file-dialog", "Cancel", theme, false).on_click(cx.listener(
                |this, _, window, cx| {
                    this.dismiss_file_dialog(window, cx);
                },
            )),
        )
        .child(
            modal::action_button(
                "confirm-file-dialog",
                verb,
                theme,
                Some(if destructive {
                    theme.danger
                } else {
                    theme.accent
                }),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.confirm_file_dialog(window, cx);
            })),
        );
    Some(
        modal::overlay("modal-file-action", theme)
            .child(
                modal::dialog_panel(heading, icon, caption, theme)
                    .debug_selector(|| "file-dialog".into())
                    .child(fields)
                    .child(actions),
            )
            .into_any_element(),
    )
}

fn selected_items(count: usize) -> String {
    let noun = if count == 1 { "item" } else { "items" };
    format!("{count} {noun}")
}
