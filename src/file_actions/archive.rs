//! Archive menu contribution, options dialog and dispatch to the captured workspace.
use super::{
    ExplorerShell, FileMutation, NameInput,
    menu::{Command, MenuContext, Row, Selection},
    valid_name,
};
use crate::{
    assets,
    modal::{button, dialog_panel, field, form_actions, form_fields},
};
use electro_goose::{
    TabId,
    archive::{ArchiveOptions, Format},
    remote,
};
use gpui::{Context, Div, Entity, Window, div, prelude::*, px};
use std::{ffi::OsString, os::unix::ffi::OsStringExt, sync::Arc};

#[derive(Clone, Copy)]
pub(super) struct Action {
    format: Format,
    extract: bool,
    configure: bool,
}

fn icon() -> &'static str {
    assets::file_icon(b"archive.tar", false)
}

pub(super) fn contribute(context: &MenuContext, rows: &mut Vec<Row>) {
    if context.selection.is_none() || (!context.remote && !super::TRANSFERS_AVAILABLE) {
        return;
    }
    let detected = context
        .filename()
        .filter(|_| context.count == 1 && !context.into_folder)
        .and_then(Format::detect)
        .map(|(format, _)| format);
    let row = |label, format, extract, configure| Row {
        label,
        icon: icon(),
        shortcut: "",
        enabled: true,
        command: Command::Archive(Action {
            format,
            extract,
            configure,
        }),
    };
    if let Some(format) = detected {
        rows.push(row("Uncompress", format, true, false));
        rows.push(row("Uncompress As…", format, true, true));
    } else {
        let label = match (context.count, context.into_folder) {
            (1, true) => "Compress Folder",
            (1, false) => "Compress File",
            _ => "Compress Selection",
        };
        rows.push(row(label, Format::Zip, false, false));
    }
    rows.push(Row {
        label: "Compress As",
        icon: icon(),
        shortcut: "›",
        enabled: true,
        command: Command::Submenu(vec![
            row("ZIP…", Format::Zip, false, true),
            row("TAR.GZ…", Format::TarGz, false, true),
            row("TAR…", Format::Tar, false, true),
        ]),
    });
}

impl Selection {
    fn default_name(&self, action: Action) -> Vec<u8> {
        let name = match self {
            Self::Local(paths) if paths.len() == 1 => {
                paths[0].file_name().map(|n| n.as_encoded_bytes())
            }
            Self::Remote { names, .. } if names.len() == 1 => Some(names[0].as_slice()),
            _ => None,
        }
        .unwrap_or(b"Archive");
        if action.extract {
            let base = Format::detect(name).map_or(name, |(_, base)| base);
            [base, b" (extracted)"].concat()
        } else {
            [name, action.format.suffix().as_bytes()].concat()
        }
    }
}

pub(super) struct Dialog {
    pub tab: TabId,
    selection: Selection,
    action: Action,
    filename: Entity<NameInput>,
    password: Entity<NameInput>,
    error: Option<&'static str>,
}

impl Dialog {
    fn set_format(&mut self, format: Format, cx: &mut Context<ExplorerShell>) {
        if !format.supports_password() && !self.password.read(cx).text().is_empty() {
            self.error = Some("TAR cannot be encrypted. Clear the password before switching.");
            cx.notify();
            return;
        }
        let suffix = self.action.format.suffix();
        self.action.format = format;
        if suffix != format.suffix() {
            self.filename.update(cx, |input, cx| {
                let base = input.text().strip_suffix(suffix).unwrap_or(input.text());
                input.set_text(format!("{base}{}", format.suffix()), cx);
            });
        }
        self.error = None;
        cx.notify();
    }

    pub(super) fn render(&self, shell: &ExplorerShell, cx: &mut Context<ExplorerShell>) -> Div {
        let theme = shell.theme;
        let extract = self.action.extract;
        let format = self.action.format;
        let remote = matches!(self.selection, Selection::Remote { .. });
        let (title, verb, label) = if extract {
            ("Uncompress As", "Uncompress", "New folder")
        } else {
            ("Compress As", "Compress", "Filename")
        };
        let folder = match &self.selection {
            Selection::Local(paths) => paths
                .first()
                .and_then(|path| path.parent())
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            Selection::Remote { folder, .. } => format!(
                "{} · {}",
                shell.remote.title(self.tab).unwrap_or("Remote"),
                String::from_utf8_lossy(folder.as_bytes())
            ),
        };
        let note = match (remote, format.supports_password()) {
            (true, true) => {
                "Runs on the server with Python 3. Passwords require pyzipper. Existing items are never replaced."
            }
            (true, false) => "Runs on the server with Python 3. Existing items are never replaced.",
            (false, _) => "Originals are kept. Existing items are never replaced.",
        };
        let fields = form_fields("archive-fields")
            .child(
                field(
                    "Destination",
                    div().truncate().text_color(theme.muted).child(folder),
                    theme,
                )
                .flex_none(),
            )
            .child(field(label, self.filename.clone(), theme).flex_none())
            .when(!extract, |fields| {
                let choices = [
                    ("archive-deflate", "ZIP · Deflate", Format::Zip),
                    ("archive-store", "ZIP · Store", Format::StoredZip),
                    ("archive-gzip", "TAR.GZ", Format::TarGz),
                    ("archive-tar", "TAR", Format::Tar),
                ];
                let controls = div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(choices.into_iter().map(|(id, label, choice)| {
                        button(id, label, theme, choice == format)
                            .px_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(dialog) = &mut this.files.archive {
                                    dialog.set_format(choice, cx);
                                }
                            }))
                    }));
                fields.child(field("Format and compression", controls, theme).flex_none())
            })
            .when(format.supports_password(), |fields| {
                fields.child(
                    field(
                        if extract {
                            "Password (optional)"
                        } else {
                            "Password (optional, AES-256)"
                        },
                        self.password.clone(),
                        theme,
                    )
                    .flex_none(),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child(note),
            )
            .when_some(self.error, |el, error| {
                el.child(
                    div()
                        .debug_selector(|| "archive-error".into())
                        .text_color(theme.danger)
                        .child(error),
                )
            });
        let actions = form_actions(theme)
            .child(
                button("cancel-archive", "Cancel", theme, false).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.dismiss_file_dialog(window, cx);
                    },
                )),
            )
            .child(
                button("confirm-archive", verb, theme, true).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.confirm_archive(window, cx);
                    },
                )),
            );
        crate::modal::overlay("modal-archive", theme).child(
            dialog_panel(title, icon(), if remote { "SSH" } else { "Local" }, theme)
                .debug_selector(|| "archive-dialog".into())
                .child(fields)
                .child(actions),
        )
    }
}

impl ExplorerShell {
    pub(super) fn archive_action(
        &mut self,
        tab: TabId,
        selection: Selection,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = selection.default_name(action);
        if !action.configure {
            self.submit_archive(tab, selection, action, name, String::new(), cx);
            return;
        }
        let text = String::from_utf8(name)
            .ok()
            .filter(|s| !s.contains(['\n', '\r']))
            .unwrap_or_default();
        let filename = cx.new(|cx| NameInput::new(text, self.theme, cx).with_id("archive-name"));
        let password =
            cx.new(|cx| NameInput::new_secure(self.theme, cx).with_id("archive-password"));
        filename.read(cx).focus.focus(window);
        self.files.archive = Some(Dialog {
            tab,
            selection,
            action,
            filename,
            password,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn confirm_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.files.archive.as_mut() else {
            return;
        };
        if dialog.filename.read(cx).is_composing() || dialog.password.read(cx).is_composing() {
            cx.propagate();
            return;
        }
        let name = dialog.filename.read(cx).text();
        if !valid_name(name) {
            dialog.error = Some("Enter a single name without slashes.");
            cx.notify();
            return;
        }
        let mut name = name.as_bytes().to_vec();
        let suffix = dialog.action.format.suffix().as_bytes();
        if !dialog.action.extract && !name.to_ascii_lowercase().ends_with(suffix) {
            name.extend_from_slice(suffix);
        }
        let Some(dialog) = self.files.archive.take() else {
            return;
        };
        let password = if dialog.action.format.supports_password() {
            dialog.password.update(cx, |input, _| input.take_text())
        } else {
            String::new()
        };
        self.focus.focus(window);
        self.submit_archive(
            dialog.tab,
            dialog.selection,
            dialog.action,
            name,
            password,
            cx,
        );
        cx.notify();
    }

    fn submit_archive(
        &mut self,
        tab: TabId,
        selection: Selection,
        action: Action,
        name: Vec<u8>,
        password: String,
        cx: &mut Context<Self>,
    ) {
        let options = match ArchiveOptions::new(action.format, action.extract, password) {
            Ok(options) => options,
            Err(error) => return self.file_message(tab, error.into(), cx),
        };
        match selection {
            Selection::Local(sources) => {
                let Some(source) = sources.first() else {
                    return;
                };
                let destination = source.with_file_name(OsString::from_vec(name));
                self.submit_batch(
                    tab,
                    vec![FileMutation::Archive {
                        sources,
                        destination,
                        options,
                    }],
                    super::BatchOrigin::InPlace,
                    cx,
                );
            }
            Selection::Remote {
                folder,
                names,
                session,
            } => {
                if !self
                    .remote
                    .session(tab)
                    .is_some_and(|s| Arc::ptr_eq(&s, &session))
                {
                    return self.file_message(
                        tab,
                        "Remote connection changed. Select the items again.".into(),
                        cx,
                    );
                }
                let Some(path) = folder.child(&name) else {
                    return;
                };
                let target = String::from_utf8_lossy(path.as_bytes()).into_owned();
                let (verb, completed) = if action.extract {
                    ("Uncompressing", "Uncompressed")
                } else {
                    ("Compressing", "Compressed")
                };
                let message = format!("{verb} on server · {target}");
                let key = self.operations.remote_mutation(tab, message.clone());
                self.file_message(tab, message, cx);
                let original = session.clone();
                let parent = folder.clone();
                let arrival = name.clone();
                let task = self.runtime.spawn(async move {
                    remote::archive::run(&session, &folder, &names, &name, &options).await
                });
                cx.spawn(async move |this, cx| {
                    let result = task
                        .await
                        .map_err(|error| error.to_string())
                        .and_then(|r| r);
                    let _ = this.update(cx, |this, cx| {
                        let success = result.is_ok();
                        let message = match result {
                            Ok(()) => format!("{completed} on server · {target}"),
                            Err(error) => format!("{verb} failed · {error}"),
                        };
                        this.operations.finish(key, message.clone());
                        cx.notify();
                        if !this
                            .remote
                            .session(tab)
                            .is_some_and(|s| Arc::ptr_eq(&s, &original))
                        {
                            return;
                        }
                        this.file_message(tab, message, cx);
                        if success
                            && this
                                .remote
                                .state(tab)
                                .is_some_and(|state| state.path == parent)
                        {
                            this.operations.expect_arrivals(tab, [arrival]);
                            this.load_remote(tab, None, cx);
                        }
                    });
                })
                .detach();
            }
        }
    }
}
