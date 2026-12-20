use super::*;
use crate::name_input::NameInput;
use electro_goose::assistant::Config;
use gpui::Entity;

pub(super) struct Providers {
    remote: bool,
    local_url: Entity<NameInput>,
    local_model: Entity<NameInput>,
    remote_url: Entity<NameInput>,
    remote_model: Entity<NameInput>,
    pub(super) error: Option<String>,
}

impl ExplorerShell {
    pub(super) fn open_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences else {
            return;
        };
        if page.saving {
            return;
        }
        let t = self.theme;
        let mut input =
            |id, value: &str| cx.new(|cx| NameInput::new(value.into(), t, cx).with_id(id));
        let config = &self.ai_config;
        let providers = Providers {
            remote: config.remote,
            local_url: input("ai-local-url", &config.local_url),
            local_model: input("ai-local-model", &config.local_model),
            remote_url: input("ai-remote-url", &config.remote_url),
            remote_model: input("ai-remote-model", &config.remote_model),
            error: None,
        };
        providers.fields().0.read(cx).focus.focus(window);
        page.providers = Some(providers);
        cx.notify();
    }

    pub(super) fn save_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.preferences else {
            return;
        };
        let Some(form) = &mut page.providers else {
            return;
        };
        if page.saving
            || form.fields().0.read(cx).is_composing()
            || form.fields().1.read(cx).is_composing()
        {
            return;
        }
        let value = |field: &Entity<NameInput>| field.read(cx).text().trim().to_owned();
        let draft = Config {
            remote: form.remote,
            local_url: value(&form.local_url),
            local_model: value(&form.local_model),
            remote_url: value(&form.remote_url),
            remote_model: value(&form.remote_model),
        };
        if let Err(error) = draft.endpoint() {
            let (url, model) = form.fields();
            let field = if draft.model().is_empty() && !url.read(cx).text().trim().is_empty() {
                model
            } else {
                url
            };
            field.read(cx).focus.focus(window);
            form.error = Some(error);
            cx.notify();
            return;
        }
        let Some(file) = self.ai_file.clone() else {
            form.error = Some("Check ~/.eg/ai.json and restart Elgo before saving.".into());
            cx.notify();
            return;
        };
        page.saving = true;
        form.error = None;
        cx.notify();
        let save = cx
            .background_executor()
            .spawn(async move { file.save(&draft).map(|file| (file, draft)) });
        cx.spawn_in(window, async move |this, cx| {
            let result = save.await;
            let _ = this.update_in(cx, |shell, window, cx| {
                let Some(page) = &mut shell.preferences else {
                    return;
                };
                page.saving = false;
                match result {
                    Ok((file, draft)) => {
                        shell.ai_file = Some(file);
                        shell.ai_config = draft;
                        shell.close_settings(window, cx);
                    }
                    Err(e) => {
                        if let Some(form) = &mut page.providers {
                            form.error = Some(format!("Could not save ai.json · {e}"));
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

impl Providers {
    fn fields(&self) -> (&Entity<NameInput>, &Entity<NameInput>) {
        if self.remote {
            (&self.remote_url, &self.remote_model)
        } else {
            (&self.local_url, &self.local_model)
        }
    }

    pub(super) fn body(&self, t: Theme, cx: &mut Context<ExplorerShell>) -> AnyElement {
        let (url, model) = self.fields();
        let mut tabs = div().flex().gap_2();
        for (remote, id, title) in [
            (false, "provider-local", "Local"),
            (true, "provider-remote", "Remote"),
        ] {
            tabs = tabs.child(
                modal::tab(id, title, self.remote == remote, t)
                    .focusable()
                    .tab_stop(true)
                    .focus(move |el| el.bg(t.selected))
                    .on_action(|_: &Activate, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |shell, _, window, cx| {
                        if let Some(page) = &mut shell.preferences
                            && !page.saving
                            && let Some(form) = &mut page.providers
                        {
                            form.remote = remote;
                            form.error = None;
                            form.fields().0.read(cx).focus.focus(window);
                            cx.notify();
                        }
                    })),
            );
        }
        let hint = if self.remote {
            "Use an HTTPS OpenAI-compatible chat endpoint. Set ELGO_REMOTE_API_KEY in Elgo’s environment if required."
        } else {
            "Use a loopback server such as LM Studio. Muse Glimmer uses text completions. Other models use chat completions. Set ELGO_LOCAL_API_KEY if required."
        };
        let privacy = "The provider receives your message, request parameters, counts and byte totals. Renames share scanned filenames only with your approval. Scanned paths, contents and hashes stay on this device.";
        modal::form_fields("providers-body")
            .pt_3()
            .child(tabs)
            .child("Save to use the selected provider for AI chat.")
            .child(modal::field("API base URL (including /v1)", url.clone(), t))
            .child(modal::field("Model ID", model.clone(), t))
            .child(div().text_color(t.muted).child(hint))
            .child(div().text_color(t.muted).child(privacy))
            .into_any_element()
    }
}
