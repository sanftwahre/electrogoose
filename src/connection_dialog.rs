//! Fields for a direct SFTP connection.

use crate::{
    modal::{button, control, field},
    name_input::NameInput,
    theme::Theme,
};
use gpui::{Context, Entity, Render, Window, div, prelude::*, px};

/// Input state for the connection dialog. The caller owns submission and trust prompts.
#[allow(dead_code)]
pub(super) struct ConnectionDialog {
    pub host: Entity<NameInput>,
    pub port: Entity<NameInput>,
    pub username: Entity<NameInput>,
    pub password: Entity<NameInput>,
    pub key_file: Entity<NameInput>,
    pub authentication: ConnectionAuthentication,
    pub error: Option<String>,
    pub save_connection: bool,
    pub remember_password: bool,
    picker_open: bool,
    theme: Theme,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum ConnectionAuthentication {
    Password,
    Agent,
    KeyFile,
    Interactive,
}

#[allow(dead_code)]
impl ConnectionDialog {
    pub fn new(theme: Theme, cx: &mut Context<Self>) -> Self {
        Self {
            host: cx.new(|cx| NameInput::new(String::new(), theme, cx).with_id("sftp-host")),
            port: cx.new(|cx| NameInput::new("22".into(), theme, cx).with_id("sftp-port")),
            username: cx
                .new(|cx| NameInput::new(String::new(), theme, cx).with_id("sftp-username")),
            password: cx.new(|cx| NameInput::new_secure(theme, cx).with_id("sftp-password")),
            key_file: cx
                .new(|cx| NameInput::new(String::new(), theme, cx).with_id("sftp-key-file")),
            authentication: ConnectionAuthentication::Password,
            error: None,
            save_connection: false,
            remember_password: false,
            picker_open: false,
            theme,
        }
    }

    pub fn take_password(&mut self, cx: &mut Context<Self>) -> String {
        self.password.update(cx, |input, _| input.take_text())
    }

    fn choose_key_file(&mut self, cx: &mut Context<Self>) {
        if self.picker_open {
            return;
        }
        self.picker_open = true;
        #[cfg(target_os = "macos")]
        let choice = macos_key_picker::open();
        #[cfg(not(target_os = "macos"))]
        let choice = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose Private Key".into()),
        });
        cx.spawn(async move |this, cx| {
            #[cfg(target_os = "macos")]
            let result = choice
                .await
                .map_err(|error| error.to_string())
                .and_then(|r| r);
            #[cfg(not(target_os = "macos"))]
            let result = choice
                .await
                .map_err(|error| error.to_string())
                .and_then(|r| r.map_err(|error| error.to_string()))
                .map(|paths| paths.and_then(|paths| paths.into_iter().next()));
            let _ = this.update(cx, |this, cx| {
                this.picker_open = false;
                match result {
                    Ok(Some(path)) => match path.into_os_string().into_string() {
                        Ok(path) => {
                            this.key_file
                                .update(cx, |input, cx| input.set_text(path, cx));
                            this.error = None;
                        }
                        Err(_) => {
                            this.error =
                                Some("The selected key path cannot be displayed as text.".into())
                        }
                    },
                    Ok(None) => {}
                    Err(error) => {
                        this.error = Some(format!("Could not choose a key file: {error}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn checkbox(
    id: &'static str,
    label: &'static str,
    checked: bool,
    theme: Theme,
) -> gpui::Stateful<gpui::Div> {
    control(id, theme)
        .debug_selector(move || id.to_owned())
        .justify_start()
        .gap_2()
        .h(px(28.))
        .px_1()
        .child(
            div()
                .size(px(16.))
                .flex_none()
                .rounded(px(4.))
                .border_1()
                .border_color(theme.muted)
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |el| {
                    el.bg(theme.accent)
                        .border_color(theme.accent)
                        .text_color(theme.surface)
                        .child("✓")
                }),
        )
        .child(label)
}

impl Render for ConnectionDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use ConnectionAuthentication::*;
        let theme = self.theme;
        let methods = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .p_1()
            .bg(theme.background)
            .rounded(px(8.))
            .children(
                [
                    (Password, "Password"),
                    (Agent, "SSH agent"),
                    (KeyFile, "Key file"),
                    (Interactive, "Interactive"),
                ]
                .into_iter()
                .map(|(method, label)| {
                    control(label, theme)
                        .debug_selector(move || label.to_owned())
                        .flex_grow()
                        .h(px(30.))
                        .px_2()
                        .text_size(px(13.))
                        .when(self.authentication == method, |el| {
                            el.bg(theme.surface)
                                .border_color(theme.border)
                                .shadow_sm()
                                .text_color(theme.accent)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.authentication != method {
                                this.authentication = method;
                                this.remember_password = false;
                                this.password
                                    .update(cx, |input, cx| input.set_text(String::new(), cx));
                                cx.notify();
                            }
                        }))
                }),
            );
        div()
            .flex()
            .flex_col()
            .gap_4()
            .flex_none()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(field("Host", self.host.clone(), theme).flex_1())
                    .child(
                        field("Port", self.port.clone(), theme)
                            .w(px(84.))
                            .flex_none(),
                    ),
            )
            .child(field("Username", self.username.clone(), theme))
            .child(field("Authentication", methods, theme))
            .when(self.authentication == KeyFile, |el| {
                el.child(field(
                    "Private key",
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(self.key_file.clone()))
                        .child(
                            button("browse-key-file", "Browse…", theme, false)
                                .on_click(cx.listener(|this, _, _, cx| this.choose_key_file(cx))),
                        ),
                    theme,
                ))
            })
            .child(match self.authentication {
                Password | KeyFile => field(
                    if self.authentication == KeyFile {
                        "Key passphrase (optional)"
                    } else {
                        "Password"
                    },
                    self.password.clone(),
                    theme,
                ),
                Agent => div()
                    .text_color(theme.muted)
                    .child("Your SSH agent will supply the key for this connection."),
                Interactive => div()
                    .text_color(theme.muted)
                    .child("The server will prompt you to sign in after you connect."),
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(
                        checkbox(
                            "save-connection",
                            "Save connection",
                            self.save_connection,
                            theme,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_connection = !this.save_connection;
                            if !this.save_connection {
                                this.remember_password = false;
                            }
                            cx.notify();
                        })),
                    )
                    .when(
                        self.save_connection && self.authentication == Password,
                        |el| {
                            el.child(
                                checkbox(
                                    "remember-password",
                                    "Remember password in Keychain",
                                    self.remember_password,
                                    theme,
                                )
                                .ml_6()
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.remember_password = !this.remember_password;
                                        cx.notify();
                                    },
                                )),
                            )
                        },
                    ),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(div().text_color(theme.danger).child(error))
            })
    }
}

#[cfg(target_os = "macos")]
mod macos_key_picker {
    #![allow(unexpected_cfgs)]

    use block2::RcBlock;
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    use std::{
        cell::RefCell,
        ffi::{CStr, CString, c_char, c_void},
        os::unix::ffi::{OsStrExt, OsStringExt},
        path::PathBuf,
    };

    pub(super) fn open() -> tokio::sync::oneshot::Receiver<Result<Option<PathBuf>, String>> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        // The dialog is opened from GPUI's main thread; AppKit retains the completion block.
        unsafe {
            let panel: *mut Object = msg_send![class!(NSOpenPanel), openPanel];
            let _: () = msg_send![panel, setCanChooseFiles: true];
            let _: () = msg_send![panel, setCanChooseDirectories: false];
            let _: () = msg_send![panel, setAllowsMultipleSelection: false];
            let _: () = msg_send![panel, setShowsHiddenFiles: true];
            if let Some(home) = std::env::var_os("HOME") {
                let ssh = PathBuf::from(home).join(".ssh");
                if let Ok(path) = CString::new(ssh.as_os_str().as_bytes()) {
                    let url: *mut Object = msg_send![class!(NSURL), fileURLWithFileSystemRepresentation: path.as_ptr() isDirectory: true relativeToURL: std::ptr::null::<Object>()];
                    let _: () = msg_send![panel, setDirectoryURL: url];
                }
            }
            let sender = RefCell::new(Some(sender));
            let callback = RcBlock::new(move |response: isize| {
                let result = if response == 1 {
                    let url: *mut Object = msg_send![panel, URL];
                    let path: *const c_char = msg_send![url, fileSystemRepresentation];
                    if path.is_null() {
                        Err("The selected file has no local path.".to_owned())
                    } else {
                        Ok(Some(PathBuf::from(std::ffi::OsString::from_vec(
                            CStr::from_ptr(path).to_bytes().to_vec(),
                        ))))
                    }
                } else {
                    Ok(None)
                };
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(result);
                }
            });
            let block = &*callback as *const _ as *const c_void;
            let _: () = msg_send![panel, beginWithCompletionHandler: block];
        }
        receiver
    }
}
