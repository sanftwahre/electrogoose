use super::{ExplorerShell, FileActions, FileMenuPath};
use crate::{
    assets,
    explorer_view::local_time,
    modal::{button, dialog_panel, form_actions, form_fields},
    operations::amount,
    theme::Theme,
};
use electro_goose::{
    TabId,
    file_info::{Details, State, Target, Totals},
    remote_workspace::EntryKind,
};
use gpui::{Context, Div, Task, div, prelude::*, px};
use tokio::sync::watch;

pub(super) struct InfoDialog {
    tab: TabId,
    target: Target,
    recursive: bool,
    state: watch::Receiver<State>,
    _updates: Task<()>,
}

impl FileActions {
    pub(crate) fn close_info(&mut self, id: TabId) {
        if self.info.as_ref().is_some_and(|info| info.tab == id) {
            self.info = None;
        }
    }
}

impl ExplorerShell {
    pub(super) fn open_info(
        &mut self,
        id: TabId,
        item: Option<&FileMenuPath>,
        cx: &mut Context<Self>,
    ) {
        // Right-click always inspects the clicked item, even in a selection.
        // The shortcut uses the single selection or the current folder.
        let target = if let Some(state) = self.remote.state(id) {
            let Some(session) = self.remote.session(id) else {
                self.file_message(id, "Reconnect to get file info".into(), cx);
                return;
            };
            let path = match item {
                Some(FileMenuPath::Remote(path)) => path,
                Some(FileMenuPath::Local(_)) => return,
                None if state.selection_count() > 1 => {
                    self.file_message(id, "Select one item to get info".into(), cx);
                    return;
                }
                None => state.selected().next().unwrap_or(&state.path),
            };
            Target::Remote(session, path.clone())
        } else {
            let Some(tab) = self.workspace(id) else {
                return;
            };
            let state = &tab.explorer;
            let path = match item {
                Some(FileMenuPath::Local(path)) => path,
                Some(FileMenuPath::Remote(_)) => return,
                None if state.selection_count() > 1 => {
                    self.file_message(id, "Select one item to get info".into(), cx);
                    return;
                }
                None if state.selection_count() == 0 => &state.path,
                None => state
                    .selected_entries()
                    .next()
                    .map_or(&state.path, |entry| &entry.path),
            };
            Target::Local(path.clone())
        };
        self.inspect(id, target, false, cx);
    }

    fn inspect(&mut self, tab: TabId, target: Target, recursive: bool, cx: &mut Context<Self>) {
        let state = target.inspect(&self.runtime, recursive);
        let mut changes = state.clone();
        // An old scan can only notify. Rendering reads the current receiver.
        let updates = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        self.files.info = Some(InfoDialog {
            tab,
            target,
            recursive,
            state,
            _updates: updates,
        });
        cx.notify();
    }
}

fn permissions(mode: u32) -> String {
    let text = crate::explorer_view::rights(mode);
    format!("{text}  ({:04o})", mode & 0o7777)
}

fn size(bytes: u128) -> String {
    match u64::try_from(bytes) {
        Ok(n) if n >= 1024 => format!("{}  ({n} bytes)", amount(n)),
        _ if bytes == 1 => "1 byte".into(),
        _ => format!("{bytes} bytes"),
    }
}

fn counts(totals: &Totals) -> String {
    let mut items = Vec::new();
    for (n, singular, plural) in [
        (totals.files, "file", "files"),
        (totals.folders, "folder", "folders"),
        (totals.links, "link", "links"),
        (totals.other, "other item", "other items"),
    ] {
        if n > 0 || items.len() < 2 {
            items.push(format!("{n} {}", if n == 1 { singular } else { plural }));
        }
    }
    items.join(" · ")
}

fn row(label: &'static str, value: String, theme: Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .gap_2()
        .child(
            div()
                .w(px(98.))
                .flex_none()
                .text_color(theme.muted)
                .child(label),
        )
        .child(
            div()
                .id(label)
                .min_w_0()
                .flex_1()
                .overflow_x_scroll()
                .whitespace_nowrap()
                .debug_selector(|| format!("info-{label}-{value}"))
                .when(matches!(label, "Path" | "Name" | "Server"), |el| {
                    let text: gpui::SharedString = value.clone().into();
                    el.tooltip(move |_, cx| {
                        cx.new(|_| crate::TextTooltip {
                            text: text.clone(),
                            theme,
                        })
                        .into()
                    })
                })
                .child(value),
        )
}

fn metadata(info: &Details, recursive: bool, theme: Theme) -> Div {
    let unavailable = || "Unavailable".to_owned();
    let timestamp = |time: Option<std::time::SystemTime>| {
        time.and_then(local_time).map_or_else(unavailable, |t| {
            t.format("%Y-%m-%d %H:%M:%S %:z").to_string()
        })
    };
    let mut fields = div().flex().flex_col().flex_none().gap_2();
    if info.kind == EntryKind::Directory {
        let totals = &info.contents;
        let scope = if recursive {
            "Including subfolders"
        } else {
            "This folder only"
        };
        fields = fields
            .child(row("Contents", counts(totals), theme))
            .child(row("Size", size(totals.bytes), theme))
            .child(
                div()
                    .text_color(theme.muted)
                    .text_size(px(12.))
                    .child(if info.scanning {
                        format!("{scope} · Counting…")
                    } else {
                        scope.to_owned()
                    }),
            )
            .when_some(totals.first_error.as_ref(), |el, error| {
                el.child(
                    div()
                        .text_color(theme.danger)
                        .child(format!("Partial totals · {error}")),
                )
            });
    } else {
        fields = fields.child(row(
            "Size",
            info.size.map_or_else(unavailable, |n| size(n.into())),
            theme,
        ));
    }
    fields
        .child(row("Created", timestamp(info.created), theme))
        .child(row("Modified", timestamp(info.modified), theme))
        .child(row(
            "Permissions",
            info.mode.map_or_else(unavailable, permissions),
            theme,
        ))
        .when_some(info.uid.zip(info.gid), |el, (uid, gid)| {
            el.child(row("Ownership", format!("User {uid} · Group {gid}"), theme))
        })
}

impl InfoDialog {
    pub(super) fn render(&self, shell: &ExplorerShell, cx: &mut Context<ExplorerShell>) -> Div {
        let theme = shell.theme;
        let state = self.state.borrow().clone();
        let (path, caption) = match &self.target {
            Target::Local(path) => (path.display().to_string(), "Local"),
            Target::Remote(_, path) => (
                String::from_utf8_lossy(path.as_bytes()).into_owned(),
                "SFTP",
            ),
        };
        let name = path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("/");
        let kind = match &state {
            State::Ready(info) => Some(info.kind),
            _ => None,
        };
        let title = match kind {
            Some(EntryKind::Directory) => "Folder info",
            Some(EntryKind::Symlink) => "Symbolic link info",
            Some(EntryKind::File) => "File info",
            _ => "Item info",
        };
        let icon = assets::file_icon(name.as_bytes(), kind == Some(EntryKind::Directory));
        let fields = form_fields("info-fields")
            .gap_2()
            .child(row("Name", name.to_owned(), theme))
            .when_some(shell.remote.title(self.tab), |el, server| {
                el.child(row("Server", server.into(), theme))
            })
            .child(row("Path", path, theme))
            .child(div().flex_none().my_1().h(px(1.)).bg(theme.border))
            .child(match &state {
                State::Loading => div().text_color(theme.muted).child("Reading info…"),
                State::Failed(error) => div()
                    .text_color(theme.danger)
                    .debug_selector(|| "info-error".into())
                    .child(format!("Could not read info · {error}")),
                State::Ready(info) => metadata(info, self.recursive, theme),
            });
        let actions = form_actions(theme)
            .flex_wrap()
            .when(kind == Some(EntryKind::Directory), |el| {
                let label = match (&state, self.recursive) {
                    (_, false) => "Scan subfolders",
                    (State::Ready(info), true) if info.scanning => "Stop scan",
                    _ => "This folder only",
                };
                el.child(
                    button("info-scan", label, theme, false).on_click(cx.listener(
                        |shell, _, _, cx| {
                            if let Some(info) = &shell.files.info {
                                shell.inspect(info.tab, info.target.clone(), !info.recursive, cx);
                            }
                        },
                    )),
                )
            })
            .child(
                button("info-close", "Close", theme, true).on_click(cx.listener(
                    |shell, _, window, cx| {
                        shell.dismiss_file_dialog(window, cx);
                    },
                )),
            );
        crate::modal::overlay("modal-file-info", theme).child(
            dialog_panel(title, icon, caption, theme)
                .debug_selector(|| "info-dialog".into())
                .child(fields)
                .child(actions),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_show_octal_and_special_bits() {
        assert_eq!(permissions(0o100644), "rw-r--r--  (0644)");
        assert_eq!(permissions(0o41777), "rwxrwxrwt  (1777)");
        assert_eq!(permissions(0o6740), "rwsr-S---  (6740)");
        assert_eq!(permissions(0o1000), "--------T  (1000)");
    }
}
