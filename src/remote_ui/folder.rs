use super::*;
use crate::{modal::field, name_input::NameInput};

pub(super) fn child_path(parent: &RemotePath, name: &str) -> Result<RemotePath, &'static str> {
    parent.child(name.as_bytes()).ok_or(match name {
        "" => "Enter a folder name.",
        "." | ".." => "Choose a name other than “.” or “..”.",
        _ => "Enter a name without slashes or null characters.",
    })
}

pub(super) fn panel(
    theme: Theme,
    destination: gpui::SharedString,
    input: Entity<NameInput>,
    error: Option<&'static str>,
    cancel: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    create: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    let location = div()
        .id("remote-folder-destination")
        .debug_selector(|| "remote-folder-destination".into())
        .truncate()
        .text_size(px(12.))
        .text_color(theme.muted)
        .child(destination.clone())
        .tooltip(move |_, cx| {
            cx.new(|_| TextTooltip {
                text: destination.clone(),
                theme,
            })
            .into()
        });
    dialog_panel("New folder", assets::NEW_FOLDER_ICON, "SFTP", theme)
        .debug_selector(|| "remote-folder-panel".into())
        .child(
            form_fields("remote-folder-fields")
                .gap_4()
                .child(field("Folder name", input, theme).flex_none().when_some(
                    error,
                    |el, message| {
                        el.child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme.danger)
                                .child(message),
                        )
                    },
                ))
                .child(field("Create in", location, theme).flex_none()),
        )
        .child(
            form_actions(theme)
                .child(button("cancel-remote-folder", "Cancel", theme, false).on_click(cancel))
                .child(button("create-remote-folder", "Create", theme, true).on_click(create)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn folder_name_must_be_one_component_of_the_captured_parent() {
        let parent = RemotePath::new(b"/archive/\xff".to_vec()).unwrap();
        for name in ["", ".", "..", "a/b", "a\0b"] {
            assert!(child_path(&parent, name).is_err());
        }
        assert_eq!(
            child_path(&parent, "drafts").unwrap().as_bytes(),
            b"/archive/\xff/drafts"
        );
    }

    struct FolderPreview {
        input: Entity<NameInput>,
        width: f32,
        height: f32,
    }

    impl Render for FolderPreview {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().relative().w(px(self.width)).h(px(self.height)).child(
                crate::modal::overlay("modal-remote-folder", Theme::default()).child(panel(
                    Theme::default(),
                    format!("user@example.test:22 · /{}", "projects/".repeat(30)).into(),
                    self.input.clone(),
                    Some("Enter a folder name."),
                    |_, _, _| {},
                    |_, _, _| {},
                )),
            )
        }
    }

    #[gpui::test]
    fn folder_dialog_keeps_field_and_actions_aligned_in_small_windows(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| FolderPreview {
            input: cx.new(|cx| {
                NameInput::new(String::new(), Theme::default(), cx).with_id("remote-folder-name")
            }),
            width: 800.,
            height: 600.,
        });
        for (width, height) in [(800., 600.), (340., 220.)] {
            cx.update(|_, cx| {
                view.update(cx, |preview, cx| {
                    preview.width = width;
                    preview.height = height;
                    cx.notify();
                })
            });
            cx.run_until_parked();
            let panel = cx.debug_bounds("remote-folder-panel").unwrap();
            let name = cx.debug_bounds("remote-folder-name").unwrap();
            let cancel = cx.debug_bounds("cancel-remote-folder").unwrap();
            let create = cx.debug_bounds("create-remote-folder").unwrap();
            assert_eq!(panel.size.width, px(496.).min(px(width - 32.)));
            assert_eq!(panel.center().x, px(width / 2.));
            assert!((panel.center().y - px(height / 2.)).abs() <= px(1.));
            assert_eq!(name.left(), panel.left() + px(25.));
            assert_eq!(name.right(), create.right());
            assert_eq!(name.size.height, px(32.));
            assert!(
                name.bottom() <= create.top() - px(13.),
                "input {name:?} overlaps footer at {create:?}"
            );
            assert_eq!(cancel.right() + px(8.), create.left());
            assert_eq!(cancel.top(), create.top());
            assert_eq!(create.size.height, px(34.));
            assert!(create.bottom() <= px(height - 16.));
            if height == 220. {
                cx.simulate_event(gpui::ScrollWheelEvent {
                    position: name.center(),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-200.))),
                    modifiers: gpui::Modifiers::none(),
                    touch_phase: gpui::TouchPhase::Moved,
                });
                assert_eq!(cx.debug_bounds("create-remote-folder").unwrap(), create);
            }
            let destination = cx.debug_bounds("remote-folder-destination").unwrap();
            assert_eq!(destination.left(), name.left());
            assert!(destination.right() <= name.right());
            assert!(destination.bottom() <= create.top() - px(13.));
        }
    }
}
