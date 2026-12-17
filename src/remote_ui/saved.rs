use super::*;

#[derive(Default)]
pub(super) struct SavedConnections {
    pub(super) visible: bool,
    draft: Option<Entity<ConnectionDialog>>,
    scroll: gpui::ScrollHandle,
    pub(super) error: Option<String>,
    pub(super) deleting: Option<String>,
}

impl ExplorerShell {
    pub(super) fn connection_tabs(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let saved = &self.remote.saved;
        let mut tabs = div()
            .flex()
            .flex_none()
            .mx_6()
            .mb_4()
            .border_b_1()
            .border_color(theme.border);
        for (id, label, list) in [
            ("new-connection-tab", "New connection", false),
            ("saved-connections-tab", "Saved connections", true),
        ] {
            tabs = tabs.child(
                modal::tab(
                    id,
                    label,
                    list == (saved.visible || saved.draft.is_some()),
                    theme,
                )
                .flex_1()
                .px_1()
                .focusable()
                .tab_stop(true)
                .on_action(|_: &crate::Activate, _, cx| cx.stop_propagation())
                .focus(move |el| el.bg(theme.selected).border_1().border_color(theme.accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.switch_connection_tab(list, window, cx);
                })),
            );
        }
        tabs
    }

    pub(super) fn switch_connection_tab(
        &mut self,
        list: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = self.remote.saved.draft.take() {
            self.remote.dialog = Some(draft);
            self.remote.selected_profile = None;
        }
        self.remote.saved.visible = list;
        self.remote.saved.deleting = None;
        if list {
            self.focus.focus(window);
        } else if let Some(dialog) = &self.remote.dialog {
            dialog.read(cx).host.read(cx).focus.focus(window);
        }
        cx.notify();
    }

    pub(crate) fn use_saved_connection(
        &mut self,
        index: usize,
        connect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A second click can arrive before GPUI has redrawn the saved list.
        // Only the active list may start a connection and request Keychain access.
        if self.remote.dialog.is_none() || (connect && !self.remote.saved.visible) {
            return;
        }
        let Some(profile) = self.remote.profiles.get(index).cloned() else {
            return;
        };
        let dialog = cx.new(|cx| {
            let mut form = ConnectionDialog::new(self.theme, cx);
            form.host
                .update(cx, |input, cx| input.set_text(profile.host.clone(), cx));
            form.port
                .update(cx, |input, cx| input.set_text(profile.port.to_string(), cx));
            form.username
                .update(cx, |input, cx| input.set_text(profile.username.clone(), cx));
            form.authentication = match &profile.authentication {
                Authentication::Password => ConnectionAuthentication::Password,
                Authentication::KeyboardInteractive => ConnectionAuthentication::Interactive,
                Authentication::Agent { .. } => ConnectionAuthentication::Agent,
                Authentication::KeyFile { path } => {
                    if let Some(path) = path.to_str() {
                        form.key_file
                            .update(cx, |input, cx| input.set_text(path.to_owned(), cx));
                    } else {
                        form.error =
                            Some("This key path cannot be displayed. Choose a key file.".into());
                    }
                    ConnectionAuthentication::KeyFile
                }
            };
            form.save_connection = !connect;
            form
        });
        let can_connect = dialog.read(cx).error.is_none();
        dialog.read(cx).host.read(cx).focus.focus(window);
        self.remote.saved.draft = self.remote.dialog.replace(dialog);
        self.remote.saved.visible = false;
        self.remote.saved.deleting = None;
        self.remote.selected_profile = Some(profile);
        if connect && can_connect {
            self.connect_remote(window, cx);
        }
        cx.notify();
    }

    pub(super) fn editing_connection(&self) -> bool {
        self.remote.saved.draft.is_some()
    }

    pub(super) fn saved_connections(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let saved = &self.remote.saved;
        let mut list = div()
            .id("saved-connections")
            .debug_selector(|| "saved-connections".into())
            .size_full()
            .track_scroll(&saved.scroll)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .pr_4();
        if self.remote.profiles.is_empty() && saved.error.is_none() {
            list = list.child(
                div()
                    .m_auto()
                    .text_color(theme.muted)
                    .child("No saved connections yet"),
            );
        }
        for (index, profile) in self.remote.profiles.iter().enumerate() {
            let endpoint = format!("{}@{}:{}", profile.username, profile.host, profile.port);
            let action =
                |id: &'static str, label: &'static str, icon: &'static str, color: gpui::Hsla| {
                    control((id, index), theme)
                        .debug_selector(move || format!("{id}-{index}"))
                        .size(px(32.))
                        .flex_none()
                        .child(svg().path(icon).size(px(17.)).text_color(color))
                        .tooltip(move |_, cx| {
                            cx.new(|_| TextTooltip {
                                text: label.into(),
                                theme,
                            })
                            .into()
                        })
                };
            let mut row = div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .h(px(60.))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .truncate()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(profile.label.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(theme.muted)
                                .child(endpoint),
                        ),
                );
            if saved.deleting.as_ref() == Some(&profile.id) {
                let id = profile.id.clone();
                row = row
                    .child(
                        control(("keep-connection", index), theme)
                            .px_2()
                            .h(px(32.))
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.remote.saved.deleting = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        control(("confirm-delete", index), theme)
                            .px_2()
                            .h(px(32.))
                            .text_color(theme.danger)
                            .child("Delete")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remote.saved.deleting = None;
                                this.remove_saved_connection(id.clone(), cx);
                                cx.notify();
                            })),
                    );
            } else {
                let id = profile.id.clone();
                row = row
                    .child(
                        action(
                            "edit-connection",
                            "Edit connection",
                            assets::RENAME_ICON,
                            theme.text,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.use_saved_connection(index, false, window, cx)
                            },
                        )),
                    )
                    .child(
                        action(
                            "delete-connection",
                            "Delete connection and saved password",
                            assets::TRASH_ICON,
                            theme.danger,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remote.saved.deleting = Some(id.clone());
                            cx.notify();
                        })),
                    )
                    .child(
                        action(
                            "connect-saved",
                            "Connect",
                            assets::RECONNECT_ICON,
                            theme.accent,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.use_saved_connection(index, true, window, cx)
                            },
                        )),
                    );
            }
            list = list.child(row);
        }
        div()
            .mx_6()
            .mb_4()
            .min_h_0()
            .h(px(360.))
            .flex()
            .flex_col()
            .when_some(saved.error.clone(), |el, error| {
                el.child(div().text_color(theme.danger).child(error))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(self.scrollbar_drag.connections(saved.scroll.clone(), theme)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
    }

    fn open_shell<'a>(
        cx: &'a mut TestAppContext,
        runtime: &tokio::runtime::Runtime,
    ) -> (Entity<ExplorerShell>, &'a mut VisualTestContext) {
        cx.update(|cx| crate::apply_shortcuts(&crate::Shortcuts::default(), cx));
        cx.add_window_view(|window, cx| {
            ExplorerShell::new(
                crate::FileOperationQueue::new(runtime.handle()),
                crate::Settings::default(),
                false,
                runtime.handle().clone(),
                window,
                cx,
            )
        })
    }

    #[gpui::test]
    fn repeated_saved_connect_starts_one_attempt(cx: &mut TestAppContext) {
        // Leave the connection task queued so the test never contacts a server.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (view, cx) = open_shell(cx, &runtime);
        cx.update(|window, cx| {
            view.update(cx, |shell, cx| {
                shell.remote.dialog = Some(cx.new(|cx| ConnectionDialog::new(shell.theme, cx)));
                shell.remote.saved.visible = true;
                shell.remote.profiles.push(ConnectionProfile {
                    id: "one".into(),
                    revision: 1,
                    label: "Server".into(),
                    host: "server.invalid".into(),
                    username: "user".into(),
                    port: 22,
                    authentication: Authentication::Password,
                    initial_directory: None,
                    credential_reference: Some("reference".into()),
                    credential_host_key: Some("fingerprint".into()),
                });
                shell.use_saved_connection(0, true, window, cx);
                assert!(shell.remote.connecting);
                let generation = shell.remote.generation;
                shell.use_saved_connection(0, true, window, cx);
                assert_eq!(shell.remote.generation, generation);
                assert!(shell.remote.dialog.is_none());
                shell.cancel_remote_dialog(window, cx);
            });
        });
    }

    #[gpui::test]
    fn saved_list_scrolls_without_growing_and_preserves_new_form(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (view, cx) = open_shell(cx, &runtime);
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                let form = cx.new(|cx| ConnectionDialog::new(shell.theme, cx));
                form.read(cx)
                    .host
                    .clone()
                    .update(cx, |input, cx| input.set_text("draft".into(), cx));
                shell.remote.dialog = Some(form);
                cx.notify();
            })
        });
        cx.run_until_parked();
        click(cx, "saved-connections-tab");
        let viewport = cx.debug_bounds("saved-connections").unwrap();
        assert!(cx.debug_bounds("connections-scrollbar").is_none());
        cx.simulate_keystrokes("enter");
        assert!(
            cx.cx
                .read(|cx| view.read(cx).remote.saved.visible && !view.read(cx).remote.connecting)
        );
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                shell.remote.profiles = (0..40)
                    .map(|i| ConnectionProfile {
                        id: i.to_string(),
                        revision: 1,
                        label: format!("Server {i}"),
                        host: format!("host-{i}"),
                        username: "user".into(),
                        port: 22,
                        authentication: Authentication::Password,
                        initial_directory: None,
                        credential_reference: None,
                        credential_host_key: None,
                    })
                    .collect();
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("saved-connections").unwrap(), viewport);
        let thumb = cx.debug_bounds("connections-scrollbar-thumb").unwrap();
        assert!(cx.debug_bounds("connect-saved-0").is_some());
        assert!(viewport.bottom() <= cx.debug_bounds("connect-server-cancel").unwrap().top());
        click(cx, "delete-connection-0");
        assert!(
            cx.cx
                .read(|cx| view.read(cx).remote.saved.deleting.as_deref() == Some("0"))
        );
        click(cx, "saved-connections-tab");
        click(cx, "edit-connection-0");
        let host = |cx: &mut VisualTestContext| {
            cx.cx.read(|cx| {
                view.read(cx)
                    .remote
                    .dialog
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .host
                    .read(cx)
                    .text()
                    .to_owned()
            })
        };
        assert_eq!(host(cx), "host-0");
        click(cx, "new-connection-tab");
        assert_eq!(host(cx), "draft");
        click(cx, "saved-connections-tab");
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: viewport.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-180.))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        assert!(
            cx.debug_bounds("connections-scrollbar-thumb")
                .unwrap()
                .top()
                > thumb.top()
        );
    }
}
