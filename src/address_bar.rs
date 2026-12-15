use crate::{Activate, ClosePalette, ExplorerShell, name_input::NameInput};
use electro_goose::{TabId, remote_workspace::RemotePath};
use gpui::{Context, Div, Entity, Stateful, Subscription, div, prelude::*, px};
use std::path::PathBuf;

pub(super) struct AddressEditor {
    tab: TabId,
    input: Entity<NameInput>,
    _blur: Subscription,
}

#[derive(Clone, PartialEq)]
pub(super) enum Address {
    Local(PathBuf),
    Remote(RemotePath),
}

impl ExplorerShell {
    fn dismiss_address(&mut self, id: TabId, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.address = None;
        self.focus_workspace(id, window, cx);
        cx.notify();
    }

    pub(super) fn edit_address(
        &mut self,
        id: TabId,
        path: &Address,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_workspace(id, window, cx);
        let text = match path {
            Address::Local(path) => path.to_string_lossy(),
            Address::Remote(path) => String::from_utf8_lossy(path.as_bytes()),
        };
        let input =
            cx.new(|cx| NameInput::new(text.into_owned(), self.theme, cx).with_id("address-input"));
        let focus = input.read(cx).focus.clone();
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            this.address = None;
            cx.notify();
        });
        self.address = Some(AddressEditor {
            tab: id,
            input,
            _blur: blur,
        });
        focus.focus(window);
        cx.notify();
    }

    pub(super) fn address_bar(
        &self,
        id: TabId,
        breadcrumbs: Stateful<Div>,
        path: Address,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(editor) = self.address.as_ref().filter(|editor| editor.tab == id) else {
            return breadcrumbs
                .child(self.folder_settings_button(id, cx))
                .cursor_text()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.edit_address(id, &path, window, cx);
                }));
        };

        let input = editor.input.clone();
        div()
            .id(("address-editor", id.value()))
            .h(px(38.))
            .flex()
            .flex_col()
            .justify_center()
            .text_size(px(self.theme.font_size))
            .child(input.clone())
            .on_mouse_down_out(cx.listener(move |this, _, window, cx| {
                this.dismiss_address(id, window, cx);
            }))
            .on_action(cx.listener(move |this, _: &ClosePalette, window, cx| {
                this.dismiss_address(id, window, cx);
            }))
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "tab" && !event.keystroke.modifiers.control {
                        this.dismiss_address(id, window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_action(cx.listener(move |this, _: &Activate, window, cx| {
                let field = input.read(cx);
                if field.is_composing() {
                    return;
                }
                let text = field.text().to_owned();
                let edited = field.was_edited();
                this.dismiss_address(id, window, cx);
                if !edited || text.is_empty() {
                    return;
                }
                match &path {
                    Address::Local(base) => this.navigate(id, base.join(text), cx),
                    Address::Remote(base) => {
                        if let Some(path) = remote_destination(base, &text) {
                            this.load_remote(id, Some(path), cx);
                        }
                    }
                }
            }))
    }
}

pub(super) fn remote_destination(base: &RemotePath, text: &str) -> Option<RemotePath> {
    let mut parts = Vec::new();
    if !text.starts_with('/') {
        parts.extend(
            base.as_bytes()
                .split(|&b| b == b'/')
                .skip(1)
                .filter(|part| !part.is_empty()),
        );
    }
    for part in text.as_bytes().split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let mut path = vec![b'/'];
    path.extend(parts.join(&b'/'));
    RemotePath::new(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_addresses_resolve_from_the_current_folder_or_root() {
        let base = RemotePath::new(b"/raw\xff/files".to_vec()).unwrap();
        assert_eq!(
            remote_destination(&base, "../other/").unwrap().as_bytes(),
            b"/raw\xff/other"
        );
        assert_eq!(
            remote_destination(&base, "/../home//./")
                .unwrap()
                .as_bytes(),
            b"/home"
        );
    }
}
