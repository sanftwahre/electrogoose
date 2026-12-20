use super::{DialogTarget, ExplorerShell, Transfer};
use crate::{TextTooltip, assets, modal, theme::Theme};
use electro_goose::{TabId, remote_workspace::RemoteEntry};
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

fn path_list(theme: Theme) -> Stateful<Div> {
    div()
        .id("file-dialog-paths")
        .flex_none()
        .max_h(px(144.))
        .overflow_y_scroll()
        .text_sm()
        .text_color(theme.muted)
}

fn path_row(index: usize, path: gpui::SharedString, theme: Theme) -> Stateful<Div> {
    div()
        .id(("file-dialog-path", index))
        .debug_selector(|| format!("file-dialog-path-{index}"))
        .tooltip(move |_, cx| {
            cx.new(|_| TextTooltip {
                text: path.clone(),
                theme,
            })
            .into()
        })
}

fn local_delete_paths(paths: &[PathBuf], theme: Theme) -> Stateful<Div> {
    delete_paths(
        paths.iter().map(|path| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            (
                name.to_string_lossy().into_owned(),
                path.display().to_string(),
            )
        }),
        theme,
    )
}

fn remote_delete_paths(entries: &[RemoteEntry], theme: Theme) -> Stateful<Div> {
    delete_paths(
        entries.iter().map(|entry| {
            (
                String::from_utf8_lossy(&entry.name).into_owned(),
                String::from_utf8_lossy(entry.path.as_bytes()).into_owned(),
            )
        }),
        theme,
    )
}

fn delete_paths(items: impl Iterator<Item = (String, String)>, theme: Theme) -> Stateful<Div> {
    path_list(theme).children(items.enumerate().map(|(index, (name, path))| {
        path_row(index, path.into(), theme)
            .w_full()
            .whitespace_normal()
            .text_color(theme.text)
            .py_1()
            .when(index > 0, |row| row.border_t_1().border_color(theme.border))
            .child(name)
    }))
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
    let local_row = |index, path: &Path| {
        let text: gpui::SharedString = path.display().to_string().into();
        path_row(index, text.clone(), theme).truncate().child(text)
    };
    let (heading, verb, icon, paths, note) = match &dialog.target {
        DialogTarget::NewFolder(path) => (
            "New folder".into(),
            "Create",
            assets::NEW_FOLDER_ICON,
            path_list(theme).child(local_row(0, path)),
            None,
        ),
        DialogTarget::Rename(path) => (
            "Rename".into(),
            "Rename",
            assets::RENAME_ICON,
            path_list(theme).child(local_row(0, path)),
            None,
        ),
        DialogTarget::Delete(paths) => {
            let count = selected_items(paths.len());
            let paths = local_delete_paths(paths, theme);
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
            (
                format!("Permanently delete {count} from {}?", deletion.label),
                "Delete Permanently",
                assets::TRASH_ICON,
                remote_delete_paths(&deletion.entries, theme),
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
        .child(paths)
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

#[cfg(test)]
mod tests {
    use super::*;
    use electro_goose::remote_workspace::{EntryKind, RemotePath};
    use std::{cell::RefCell, time::Duration};

    enum DeleteList {
        Local(Vec<PathBuf>),
        Remote(Vec<RemoteEntry>),
    }

    impl Render for DeleteList {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(220.)).child(match self {
                Self::Local(paths) => local_delete_paths(paths, Theme::default()),
                Self::Remote(entries) => remote_delete_paths(entries, Theme::default()),
            })
        }
    }

    #[gpui::test]
    fn local_delete_wraps_names_and_shows_full_path_on_hover(cx: &mut gpui::TestAppContext) {
        let parent = PathBuf::from("/archive".repeat(20));
        let paths = vec![
            parent.join("Zürich.jpg"),
            parent.join(format!("{}.jpg", "W".repeat(100))),
        ];
        let expected = paths[0].display().to_string();
        check_delete_list(cx, DeleteList::Local(paths), expected);
    }

    #[gpui::test]
    fn remote_delete_wraps_names_and_shows_full_path_on_hover(cx: &mut gpui::TestAppContext) {
        let parent = RemotePath::new(b"/archive".repeat(20))
            .unwrap()
            .child(b"photos-\xff")
            .unwrap();
        let entry = |name: &str| RemoteEntry {
            path: parent.child(name.as_bytes()).unwrap(),
            name: name.as_bytes().to_vec(),
            kind: EntryKind::File,
            size: None,
            modified: None,
            access: Default::default(),
        };
        let entries = vec![
            entry("Zürich.jpg"),
            entry(&format!("{}.jpg", "W".repeat(100))),
        ];
        let expected = String::from_utf8_lossy(entries[0].path.as_bytes()).into_owned();
        check_delete_list(cx, DeleteList::Remote(entries), expected);
    }

    fn check_delete_list(cx: &mut gpui::TestAppContext, list: DeleteList, expected: String) {
        let tooltip = Rc::new(RefCell::new(String::new()));
        let captured = tooltip.clone();
        let _observer = cx.update(|cx| {
            cx.observe_new::<TextTooltip>(move |tip, _, _| {
                *captured.borrow_mut() = tip.text.to_string();
            })
        });
        let (_, cx) = cx.add_window_view(|_, _| list);
        cx.run_until_parked();
        let short = cx.debug_bounds("file-dialog-path-0").unwrap();
        let long = cx.debug_bounds("file-dialog-path-1").unwrap();
        assert_eq!(long.size.width, px(220.));
        assert!(long.size.height > short.size.height * 2.);
        cx.simulate_mouse_move(short.center(), None, gpui::Modifiers::none());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(*tooltip.borrow(), expected);
    }
}
