use super::*;
use crate::file_interaction_tests::{open_workspaces, wait_for};
use gpui::{KeyDownEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext, px, size};
use std::{fs, os::unix::fs::symlink};
use tokio::runtime::Runtime;

fn open_media(cx: &mut VisualTestContext, view: &Entity<ExplorerShell>) -> (TabId, TabId) {
    cx.simulate_keystrokes("cmd-shift-m");
    wait_for(cx, view, |shell| {
        shell.media.active
            && shell
                .tabs
                .active()
                .is_some_and(|tab| matches!(tab.explorer.listing, Listing::Ready { .. }))
    });
    cx.cx.read(|cx| view.read(cx).media.ids.unwrap())
}

fn destination(cx: &mut VisualTestContext, view: &Entity<ExplorerShell>, id: TabId, path: &Path) {
    // GPUI's test platform does not implement prompt_for_paths. Use the same navigation
    // entry point as the native picker's completion and the breadcrumb UI.
    cx.update(|_, cx| view.update(cx, |shell, cx| shell.navigate(id, path.to_owned(), cx)));
    wait_for(cx, view, |shell| {
        shell
            .tabs
            .get(id)
            .is_some_and(|tab| matches!(tab.explorer.listing, Listing::Ready { .. }))
    });
}

#[gpui::test]
fn media_file_sizes_align_with_headers_after_resizing(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    let album = tempfile::tempdir().unwrap();
    for path in [source.path(), album.path()] {
        fs::write(path.join("a.txt"), "short").unwrap();
        fs::write(path.join(format!("long-{}.txt", "name".repeat(30))), "long").unwrap();
    }
    let (view, cx, _, _) = open_workspaces(cx, &runtime, source.path(), album.path(), false);
    let (media_source, media_album) = open_media(cx, &view);
    destination(cx, &view, media_album, album.path());

    for width in [1_600., 800., 540.] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(600.)));
        cx.run_until_parked();
        for id in [media_source, media_album] {
            let header = cx
                .debug_bounds(format!("file-size-header-{}", id.value()).leak())
                .unwrap();
            for index in 0..2 {
                let row = cx
                    .debug_bounds(format!("entry-{}-{index}", id.value()).leak())
                    .unwrap();
                let name = cx
                    .debug_bounds(format!("file-name-{}-{index}", id.value()).leak())
                    .unwrap();
                assert_eq!(row.size.height, gpui::px(28.));
                assert_eq!(name.size.height, gpui::px(24.));
                assert_eq!(name.center().y, row.center().y);
                let cell = cx
                    .debug_bounds(format!("file-size-{}-{index}", id.value()).leak())
                    .unwrap();
                assert_eq!(cell.left(), header.left());
                assert_eq!(cell.right(), header.right());
            }
        }
    }
}

#[gpui::test]
fn media_photos_fit_the_preview_after_window_resizes(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    for (name, width, height) in [("a.png", 200, 400), ("b.png", 400, 200)] {
        image::RgbaImage::from_pixel(width, height, image::Rgba([64, 128, 192, 255]))
            .save(source.path().join(name))
            .unwrap();
    }
    let (view, cx, _, _) = open_workspaces(cx, &runtime, source.path(), source.path(), false);
    open_media(cx, &view);

    for name in ["a.png", "b.png"] {
        let expected_path = source.path().join(name);
        wait_for(cx, &view, |shell| {
            shell.media.preview_key.as_ref().map(|key| &key.path) == Some(&expected_path)
        });
        for (width, height) in [(1_000., 700.), (1_600., 210.), (540., 700.), (1_600., 110.)] {
            cx.simulate_resize(size(px(width), px(height)));
            cx.run_until_parked();
            let pane = cx.debug_bounds("media-preview").unwrap();
            let photo = cx.debug_bounds("media-preview-photo").unwrap();
            assert_eq!(photo, pane, "{name} at {width}×{height}");
            assert!(
                photo.size.width > px(0.)
                    && photo.size.height > px(0.)
                    && photo.right() <= px(width)
                    && photo.bottom() <= px(height),
                "{name} at {width}×{height}: {photo:?}"
            );
        }
        cx.simulate_keystrokes("down");
    }
}

#[gpui::test]
fn media_list_and_icons_only_draw_visible_entries_and_reveal_offscreen_selection(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    for index in 0..100 {
        fs::write(source.path().join(format!("file-{index:03}.txt")), "").unwrap();
    }
    let first_photo = source.path().join("a.png");
    let last_photo = source.path().join("z.png");
    let photo = image::RgbaImage::from_pixel(4, 4, image::Rgba([64, 128, 192, 255]));
    photo.save(&first_photo).unwrap();
    photo.save(&last_photo).unwrap();

    for file_view in [crate::FileView::List, crate::FileView::Icons] {
        let (view, cx, normal_source, _) =
            open_workspaces(cx, &runtime, source.path(), source.path(), false);
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                shell.tabs.get_mut(normal_source).unwrap().file_view = file_view;
                cx.notify();
            })
        });
        cx.simulate_resize(gpui::size(gpui::px(1_600.), gpui::px(600.)));
        let (media_source, _) = open_media(cx, &view);
        let entry_selector = |index| format!("entry-{}-{index}", media_source.value()).leak();
        let first: &'static str = entry_selector(0);
        let second: &'static str = entry_selector(1);
        let last: &'static str = entry_selector(101);
        let thumb_selector = format!("file-scrollbar-thumb-{}", media_source.value()).leak();
        let first_bounds = cx.debug_bounds(first).unwrap();
        let second_bounds = cx.debug_bounds(second).unwrap();
        assert_eq!(
            first_bounds.top() == second_bounds.top(),
            file_view == crate::FileView::Icons,
        );
        assert!(cx.debug_bounds(last).is_none());

        cx.simulate_resize(gpui::size(gpui::px(800.), gpui::px(550.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds(first).unwrap().top() < cx.debug_bounds(second).unwrap().top());
        assert!(cx.debug_bounds(last).is_none());
        let thumb_before = cx.debug_bounds(thumb_selector).unwrap();

        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                shell
                    .tabs
                    .get_mut(media_source)
                    .unwrap()
                    .explorer
                    .clear_selection();
                shell.sync_media_preview(cx);
                cx.notify();
            })
        });
        cx.simulate_keystrokes("up");
        let bounds = cx.debug_bounds("media-source-list").unwrap();
        assert!(bounds.contains(&cx.debug_bounds(last).unwrap().center()));
        assert!(cx.debug_bounds(thumb_selector).unwrap().top() > thumb_before.top());
        cx.cx.read(|cx| {
            let shell = view.read(cx);
            assert_eq!(shell.media.preview_key.as_ref().unwrap().path, last_photo);
        });
    }
}

#[gpui::test]
fn media_mode_preserves_normal_layout_and_copies_in_source_order_from_destination_focus(
    cx: &mut TestAppContext,
) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source");
    let album = fixture.path().join("album");
    fs::create_dir_all(source.join("folder")).unwrap();
    fs::create_dir(&album).unwrap();
    for (name, data) in [
        ("a.JPG", "photo a"),
        ("b.json", "{}"),
        ("c.png", "photo c"),
        (".hidden.jpg", "hidden"),
        ("d.gif", "photo d"),
    ] {
        fs::write(source.join(name), data).unwrap();
    }
    for index in 0..64 {
        fs::write(source.join(format!("cc-{index:02}.txt")), "skip").unwrap();
    }
    symlink(source.join("a.JPG"), source.join("a2.JPG")).unwrap();
    fs::write(album.join("a.JPG"), "photo a").unwrap();
    let (view, cx, normal_source, normal_album) =
        open_workspaces(cx, &runtime, &source, &album, true);
    cx.update(|_, cx| {
        view.update(cx, |shell, _| {
            shell.tabs.resize_dock(&[], 0.55);
            shell
                .tabs
                .get_mut(normal_source)
                .unwrap()
                .explorer
                .select(&source.join("c.png"), SelectionMode::Replace);
        })
    });

    let (media_source, media_album) = open_media(cx, &view);
    assert_ne!(media_source, normal_source);
    assert_ne!(media_album, normal_album);
    wait_for(cx, &view, |shell| {
        matches!(
            shell.tabs.get(media_album).unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |shell, _| {
            assert_eq!(shell.tabs.all().len(), 2);
            assert!(
                shell
                    .tabs
                    .get(media_source)
                    .unwrap()
                    .explorer
                    .is_selected(&source.join("c.png"))
            );
            let destination = &shell.tabs.get(media_album).unwrap().explorer;
            assert_eq!(destination.path, source);
            assert!(
                destination
                    .visible_entries()
                    .any(|entry| entry.name == "a.JPG")
            );
            assert!(shell.media.source_focus.is_focused(window));
        })
    });
    cx.simulate_keystrokes("up up up"); // Browse through the JSON and symlink to a.JPG.
    cx.simulate_keystrokes("f8");
    cx.cx.read(|cx| {
        assert!(
            view.read(cx)
                .media
                .status
                .as_ref()
                .unwrap()
                .contains("different folders")
        )
    });

    let alias = fixture.path().join("alias");
    symlink(&source, &alias).unwrap();
    destination(cx, &view, media_album, &alias);
    cx.simulate_keystrokes("f8");
    cx.cx.read(|cx| {
        assert!(
            view.read(cx)
                .media
                .status
                .as_ref()
                .unwrap()
                .contains("different folders")
        )
    });

    destination(cx, &view, media_album, &album);
    let destination_panel = cx.debug_bounds("media-destination-list").unwrap();
    cx.simulate_click(destination_panel.center(), Modifiers::none());
    cx.update(|window, cx| {
        view.update(cx, |shell, _| {
            assert!(shell.media.destination_focus.is_focused(window))
        })
    });
    cx.simulate_keystrokes("f8");
    wait_for(cx, &view, |shell| {
        shell
            .media
            .status
            .as_ref()
            .is_some_and(|value| value.starts_with("Already exists"))
            && matches!(
                shell.tabs.get(media_album).unwrap().explorer.listing,
                Listing::Ready { .. }
            )
    });
    cx.update(|window, cx| {
        view.update(cx, |shell, _| {
            assert!(shell.media.undo.is_empty());
            assert!(
                shell
                    .tabs
                    .get(media_source)
                    .unwrap()
                    .explorer
                    .is_selected(&source.join("c.png"))
            );
            assert!(shell.media.source_focus.is_focused(window));
        })
    });

    cx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse("f8").unwrap(),
        is_held: true,
    });
    cx.cx
        .read(|cx| assert!(view.read(cx).media.pending.is_none()));
    cx.simulate_keystrokes("f8");
    wait_for(cx, &view, |shell| {
        shell.media.undo.len() == 1
            && matches!(
                shell.tabs.get(media_album).unwrap().explorer.listing,
                Listing::Ready { .. }
            )
    });
    assert_eq!(fs::read(album.join("c.png")).unwrap(), b"photo c");
    assert!(!album.join("a2.JPG").exists());
    cx.cx
        .read(|cx| assert!(view.read(cx).media.source_scroll.vertical_offset() < gpui::px(0.)));

    cx.simulate_keystrokes("cmd-shift-m");
    cx.update(|window, cx| view.update(cx, |shell, _| {
        assert!(!shell.media.active);
        assert!(shell.focus.is_focused(window));
        assert_eq!(shell.tabs.active_id(), Some(normal_source));
            assert!(shell.tabs.get(normal_source).unwrap().explorer.is_selected(&source.join("c.png")));
        assert!(matches!(shell.tabs.layout(), crate::DockLayout::Split { horizontal: true, share: Some(value), .. } if *value == 0.55));
    }));
    cx.simulate_keystrokes("f7 f8");
    assert!(album.join("c.png").exists());
    assert_eq!(open_media(cx, &view), (media_source, media_album));
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.get(media_album).unwrap().explorer.path, album);
        assert!(
            shell
                .tabs
                .get(media_source)
                .unwrap()
                .explorer
                .is_selected(&source.join("d.gif"))
        );
        assert_eq!(shell.media.undo.len(), 1);
    });
    cx.simulate_keystrokes("f7");
    wait_for(cx, &view, |shell| shell.media.pending.is_none());
    let trashed = cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(
            shell
                .tabs
                .get(media_source)
                .unwrap()
                .explorer
                .is_selected(&source.join("d.gif"))
        );
        let status = shell.media.status.as_deref().unwrap();
        if status.starts_with("Moved to Trash") {
            assert!(shell.media.undo.is_empty());
            true
        } else {
            assert!(
                status.contains("permission") && status.contains("Trash"),
                "{status}"
            );
            assert_eq!(shell.media.undo.len(), 1);
            false
        }
    });
    assert_eq!(album.join("c.png").exists(), !trashed);
    if trashed {
        cx.simulate_keystrokes("f7");
        cx.cx.read(|cx| {
            assert_eq!(
                view.read(cx).media.status.as_deref(),
                Some("No media copy to undo")
            );
        });
    }
    wait_for(cx, &view, |shell| {
        matches!(
            shell.tabs.get(media_album).unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });
    cx.simulate_keystrokes("cmd-shift-p f8");
    cx.cx
        .read(|cx| assert!(view.read(cx).media.pending.is_none()));
    cx.simulate_keystrokes("escape f8");
    wait_for(cx, &view, |shell| {
        shell
            .media
            .status(MediaRole::Source)
            .is_some_and(|status| status.contains("Pass complete"))
    });
    cx.cx
        .read(|cx| assert!(view.read(cx).media.pass_notice.is_some()));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    cx.cx.read(|cx| {
        assert!(view.read(cx).media.pass_notice.is_none());
        assert!(
            view.read(cx)
                .tabs
                .get(media_source)
                .unwrap()
                .explorer
                .is_selected(&source.join("d.gif"))
        )
    });
}

#[gpui::test]
fn media_completion_does_not_advance_a_new_view_or_navigation(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source");
    let folder = source.join("folder");
    let album = fixture.path().join("album");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir(&album).unwrap();
    fs::write(source.join("a.png"), "a").unwrap();
    fs::write(source.join("b.png"), "b").unwrap();
    fs::write(folder.join("inside.mov"), "inner").unwrap();
    let (view, cx, normal_source, _) = open_workspaces(cx, &runtime, &source, &album, false);
    let (media_source, media_album) = open_media(cx, &view);
    destination(cx, &view, media_album, &album);
    cx.update(|window, cx| {
        view.update(cx, |shell, cx| {
            shell.copy_media(window, cx);
            assert!(shell.media.pending.is_some());
            shell.copy_media(window, cx); // An overlapping action is ignored.
            shell.toggle_media_mode(window, cx);
        })
    });
    wait_for(cx, &view, |shell| shell.media.pending.is_none());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(!shell.media.active);
        assert!(shell.media.preview_key.is_none());
        assert!(
            shell
                .files
                .status(normal_source)
                .unwrap()
                .starts_with("Copied to")
        );
        assert_eq!(shell.media.undo.len(), 1);
    });
    assert_eq!(open_media(cx, &view), (media_source, media_album));
    cx.cx.read(|cx| {
        assert!(
            view.read(cx)
                .tabs
                .get(media_source)
                .unwrap()
                .explorer
                .is_selected(&source.join("a.png"))
        )
    });
    wait_for(cx, &view, |shell| {
        matches!(
            shell.tabs.get(media_album).unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });
    cx.update(|window, cx| {
        view.update(cx, |shell, cx| {
            shell.copy_media(window, cx); // Duplicate would advance to b.png in the unchanged view.
            shell.navigate(media_source, folder.clone(), cx);
        })
    });
    wait_for(cx, &view, |shell| {
        shell.media.pending.is_none()
            && shell
                .tabs
                .get(media_source)
                .unwrap()
                .explorer
                .is_selected(&folder.join("inside.mov"))
    });
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.get(media_source).unwrap().explorer.path, folder);
        assert_eq!(shell.tabs.get(media_album).unwrap().explorer.path, album);
        assert_eq!(shell.media.undo.len(), 1);
    });
}

#[gpui::test]
fn video_volume_supports_drag_and_keyboard_in_a_narrow_preview(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    fs::write(source.path().join("clip.mov"), "unreadable video").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, source.path(), source.path(), false);
    open_media(cx, &view);
    cx.simulate_resize(size(px(540.), px(700.)));

    let pane = cx.debug_bounds("media-preview").unwrap();
    let seek = cx.debug_bounds("media-seek").unwrap();
    let stop = cx.debug_bounds("media-stop").unwrap();
    let volume = cx.debug_bounds("media-volume").unwrap();
    assert!(seek.size.width > volume.size.width);
    for control in [seek, stop, volume] {
        assert!(control.left() >= pane.left() && control.right() <= pane.right());
    }

    let playback = |cx: &VisualTestContext| {
        cx.cx
            .read(|cx| view.read(cx).media.preview.read(cx).playback())
    };
    let modifiers = Modifiers::none();
    let start = volume.center();
    let beyond_end = gpui::point(volume.right() + px(30.), start.y);
    let before_start = gpui::point(volume.left() - px(30.), start.y);
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, modifiers);
    assert!((playback(cx).volume - 0.5).abs() < 0.02);
    cx.simulate_mouse_move(beyond_end, gpui::MouseButton::Left, modifiers);
    assert_eq!(playback(cx).volume, 1.0);
    cx.simulate_mouse_move(before_start, gpui::MouseButton::Left, modifiers);
    cx.simulate_mouse_up(before_start, gpui::MouseButton::Left, modifiers);
    assert_eq!(playback(cx).volume, 0.0);

    cx.simulate_keystrokes("end home right");
    assert_eq!(playback(cx).volume, 0.05);
    cx.simulate_keystrokes("shift-tab space");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: Keystroke::parse("space").unwrap(),
    });
    assert!(playback(cx).muted);
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });
    assert!(!playback(cx).muted);
    assert_eq!(playback(cx).volume, 0.05);
}

#[gpui::test]
fn video_range_handles_push_each_other_on_one_track(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    let clip = source.path().join("clip.mov");
    fs::write(&clip, "unreadable video").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, source.path(), source.path(), false);
    open_media(cx, &view);
    cx.simulate_resize(size(px(900.), px(850.)));
    cx.update(|_, cx| {
        let preview = view.read(cx).media.preview.clone();
        preview.update(cx, |preview, cx| preview.set_test_merge_duration(10., cx));
    });
    let mode = cx.debug_bounds("media-merge-range").unwrap();
    let modifiers = Modifiers::none();
    let mouse = gpui::MouseButton::Left;
    cx.simulate_click(mode.center(), modifiers);

    let start_id = "media-range-start-slider";
    let end_id = "media-range-end-slider";
    let track = cx.debug_bounds("media-range-slider").unwrap();
    let selection = |cx: &VisualTestContext| {
        cx.cx
            .read(|cx| view.read(cx).media.drafts[&clip].selection(Some(10.), cx))
    };
    let start = cx.debug_bounds(start_id).unwrap();
    let end = cx.debug_bounds(end_id).unwrap();
    assert!(start.right() < end.left());
    cx.simulate_click(start.center(), modifiers);
    assert_eq!(
        selection(cx),
        MergeSelection::Range {
            start: 0.,
            end: 10.,
            duration: 10.
        }
    );
    let right_side = gpui::point(track.center().x + track.size.width / 4., track.center().y);
    cx.simulate_click(right_side, modifiers);
    assert!(
        matches!(selection(cx), MergeSelection::Range { start: 0., end, .. } if end > 5. && end < 10.)
    );

    let beyond_end = gpui::point(track.right() + px(20.), track.center().y);
    cx.simulate_mouse_down(start.center(), mouse, modifiers);
    cx.simulate_mouse_move(beyond_end, mouse, modifiers);
    cx.simulate_mouse_move(track.center(), mouse, modifiers);
    assert!(
        matches!(selection(cx), MergeSelection::Range { start, end: 10., .. } if (5.0..6.0).contains(&start))
    );
    cx.simulate_mouse_move(beyond_end, mouse, modifiers);
    cx.simulate_mouse_up(beyond_end, mouse, modifiers);
    assert_eq!(
        selection(cx),
        MergeSelection::Range {
            start: 9.9,
            end: 10.,
            duration: 10.
        }
    );

    let end = cx.debug_bounds(end_id).unwrap();
    assert!(cx.debug_bounds(start_id).unwrap().right() < end.left());
    let before_start = gpui::point(track.left() - px(20.), track.center().y);
    cx.simulate_mouse_down(end.center(), mouse, modifiers);
    cx.simulate_mouse_move(before_start, mouse, modifiers);
    cx.simulate_mouse_up(before_start, mouse, modifiers);
    assert_eq!(
        selection(cx),
        MergeSelection::Range {
            start: 0.,
            end: 0.1,
            duration: 10.
        }
    );
    assert!(cx.debug_bounds(start_id).unwrap().right() < cx.debug_bounds(end_id).unwrap().left());

    cx.simulate_keystrokes("end");
    assert_eq!(
        selection(cx),
        MergeSelection::Range {
            start: 0.,
            end: 10.,
            duration: 10.
        }
    );
}

#[gpui::test]
fn whole_video_draft_survives_reselection_and_copies_without_a_decoder(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source");
    let album = fixture.path().join("album");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&album).unwrap();
    fs::write(source.join("a.WEBM"), "unknown codec").unwrap();
    fs::write(source.join("b.MOV"), "unreadable video").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, &source, &album, false);
    let (media_source, media_album) = open_media(cx, &view);
    destination(cx, &view, media_album, &album);

    let position = cx.debug_bounds("media-merge-range").unwrap().center();
    cx.simulate_click(position, Modifiers::none());
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).capture_media_copy(cx).unwrap().0.selection,
            MergeSelection::Default
        )
    });
    for button in ["media-merge-whole", "media-mute"] {
        let position = cx.debug_bounds(button).unwrap().center();
        cx.simulate_click(position, Modifiers::none());
    }
    cx.cx
        .read(|cx| assert!(view.read(cx).media.preview.read(cx).playback().muted));
    cx.update(|window, cx| {
        view.update(cx, |shell, cx| {
            shell.focus_workspace(media_source, window, cx)
        })
    });
    cx.simulate_keystrokes("down up");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(
            shell
                .tabs
                .get(media_source)
                .unwrap()
                .explorer
                .is_selected(&source.join("a.WEBM"))
        );
        assert_eq!(
            shell.capture_media_copy(cx).unwrap().0.selection,
            MergeSelection::Whole
        );
    });
    let mute = cx.debug_bounds("media-mute").unwrap().center();
    cx.simulate_click(mute, Modifiers::none());
    cx.simulate_keystrokes("f8");
    wait_for(cx, &view, |shell| shell.media.undo.len() == 1);
    assert_eq!(fs::read(album.join("a.WEBM")).unwrap(), b"unknown codec");
    let sidecar: serde_json::Value =
        serde_json::from_slice(&fs::read(album.join("a.json")).unwrap()).unwrap();
    assert_eq!(sidecar, serde_json::json!({"version": 1, "mode": "whole"}));
    cx.simulate_keystrokes("f7");
    wait_for(cx, &view, |shell| shell.media.pending.is_none());
    let retained = cx.cx.read(|cx| {
        let media = &view.read(cx).media;
        let status = media.status.as_deref().unwrap();
        if media.undo.is_empty() {
            assert!(status.starts_with("Moved to Trash"), "{status}");
            false
        } else {
            assert!(
                status.contains("permission") && status.contains("Trash"),
                "{status}"
            );
            true
        }
    });
    assert_eq!(album.join("a.WEBM").exists(), retained);
    assert_eq!(album.join("a.json").exists(), retained);
}

#[gpui::test]
fn settings_disable_json_for_existing_video_draft(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    let album = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let (file, _) = crate::SettingsFile::open(config.path()).unwrap();
    fs::write(source.path().join("clip.mov"), "video").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, source.path(), album.path(), false);
    cx.update(|_, cx| view.update(cx, |shell, _| shell.settings_file = Some(file)));
    let (_, id) = open_media(cx, &view);
    destination(cx, &view, id, album.path());
    cx.simulate_resize(size(px(1000.), px(800.)));
    cx.run_until_parked();
    let position = cx.debug_bounds("media-merge-whole").unwrap().center();
    cx.simulate_click(position, Modifiers::none());
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).capture_media_copy(cx).unwrap().0.selection,
            MergeSelection::Whole
        )
    });
    cx.simulate_keystrokes("cmd-, up");
    let position = cx
        .debug_bounds("Create video JSON files-0")
        .unwrap()
        .center();
    cx.simulate_click(position, Modifiers::none());
    cx.cx.read(|cx| {
        assert!(
            !view.read(cx).preferences.as_ref().unwrap().draft.video_json,
            "click at {position:?}"
        )
    });
    cx.simulate_keystrokes("enter");
    wait_for(cx, &view, |shell| shell.preferences.is_none());
    cx.cx
        .read(|cx| assert!(!view.read(cx).tabs.settings().video_json));
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).capture_media_copy(cx).unwrap().0.selection,
            MergeSelection::Default
        )
    });
    cx.simulate_keystrokes("f8");
    wait_for(cx, &view, |shell| shell.media.undo.len() == 1);
    assert!(album.path().join("clip.mov").exists());
    assert!(!album.path().join("clip.json").exists());
    cx.simulate_keystrokes("cmd-shift-m");
    cx.cx
        .read(|cx| assert!(!view.read(cx).tabs.settings().video_json));
}

#[gpui::test]
fn failed_media_copy_keeps_diagnostics_in_both_workspace_logs(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    let album = tempfile::tempdir().unwrap();
    fs::write(source.path().join("clip.mov"), "video").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, source.path(), album.path(), false);
    let (src, dest) = open_media(cx, &view);
    destination(cx, &view, dest, album.path());
    cx.update(|window, cx| {
        view.update(cx, |shell, cx| {
            let (_, capture) = shell.capture_media_copy(cx).unwrap();
            let error = OperationError::Filesystem {
                action: "copy",
                path: album.path().join("clip.mov"),
                source: std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "diagnostic detail",
                ),
            };
            shell.finish_media(capture, Err(error), window, cx);
            let status = shell.media.status.as_deref().unwrap();
            assert!(status.contains("Check access") && status.contains("Logs"));
            assert!(!status.contains("diagnostic detail"));
            for id in [src, dest] {
                assert!(
                    shell
                        .files
                        .log(id)
                        .unwrap()
                        .entries
                        .iter()
                        .any(|entry| entry.message.contains("diagnostic detail"))
                );
            }
            assert!(shell.media.undo.is_empty());
        })
    });
}

#[gpui::test]
fn copying_the_last_photo_does_not_complete_a_skipped_review(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    let album = tempfile::tempdir().unwrap();
    for name in ["a.png", "b.png", "c.png"] {
        image::RgbaImage::new(10, 10)
            .save(source.path().join(name))
            .unwrap();
    }
    let (view, cx, first, _) = open_workspaces(cx, &runtime, source.path(), album.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |s, _| {
            s.tabs
                .get_mut(first)
                .unwrap()
                .explorer
                .select(&source.path().join("c.png"), SelectionMode::Replace);
        })
    });
    let (_, dest) = open_media(cx, &view);
    destination(cx, &view, dest, album.path());
    cx.simulate_keystrokes("f8");
    wait_for(cx, &view, |s| {
        s.media.pending.is_none() && s.ux.copied.len() == 1
    });
    cx.cx.read(|cx| {
        let s = view.read(cx);
        assert_eq!(s.ux.remaining, 2);
        assert!(s.media.pass_notice.is_none());
        let status = s.media.status(MediaRole::Source).unwrap();
        assert!(status.contains("2 remaining"));
        assert!(!status.contains("Pass complete"));
    });
    cx.simulate_keystrokes("up");
    cx.cx.read(|cx| {
        let s = view.read(cx);
        assert_eq!(s.ux.remaining, 1);
        assert!(
            !s.media
                .status(MediaRole::Source)
                .unwrap()
                .contains("2 remaining")
        );
    });
}

#[gpui::test]
fn media_copy_reveals_new_output_through_aliases_and_name_conflicts(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let source = tempfile::tempdir().unwrap();
    let album = tempfile::tempdir().unwrap();
    let alias = source.path().join("album");
    symlink(album.path(), &alias).unwrap();
    image::RgbaImage::new(10, 10)
        .save(source.path().join("zz.png"))
        .unwrap();
    for i in 0..100 {
        fs::write(album.path().join(format!("a{i:03}.txt")), "a").unwrap();
    }
    let (view, cx, _, _) = open_workspaces(cx, &runtime, source.path(), album.path(), false);
    let (_, dest) = open_media(cx, &view);
    let canonical = fs::canonicalize(album.path()).unwrap();
    for (folder, index, name) in [(&alias, 100, "zz.png"), (&canonical, 101, "zz_1.png")] {
        destination(cx, &view, dest, folder);
        cx.simulate_keystrokes("f8");
        wait_for(cx, &view, |s| {
            s.media.pending.is_none()
                && s.tabs
                    .get(dest)
                    .unwrap()
                    .explorer
                    .visible_entry(index)
                    .is_some()
        });
        cx.cx.read(|cx| {
            let s = view.read(cx);
            let state = &s.tabs.get(dest).unwrap().explorer;
            let entry = state.visible_entry(index).unwrap();
            assert_eq!(entry.path, folder.join(name));
            assert!(s.ux.arrivals.contains_key(&entry.path));
            assert_eq!(state.selection_count(), 0);
        });
        let row = cx
            .debug_bounds(format!("entry-{}-{index}", dest.value()).leak())
            .unwrap();
        assert!(
            cx.debug_bounds("media-destination-list")
                .unwrap()
                .contains(&row.center())
        );
        // Force a numbered publication on the second copy.
        if index == 100 {
            fs::write(album.path().join(name), "different photo").unwrap();
        }
    }
}
