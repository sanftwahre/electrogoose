use super::*;
use crate::file_interaction_tests::{open_workspaces, wait_for};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::fs;

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).unwrap();
    cx.simulate_click(bounds.center(), Modifiers::none());
}

#[gpui::test]
fn persistent_find_controls_focus_and_navigation(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for name in ["note.txt", "Note-two.txt", ".NOTE"] {
        fs::write(root.path().join(name), []).unwrap();
    }
    fs::create_dir(root.path().join("notes")).unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|window, _| window.activate_window());
    let folder_top = cx.debug_bounds("files-1").unwrap().top();
    cx.simulate_keystrokes("cmd-f");
    assert!(cx.debug_bounds("find-input").is_some());
    cx.simulate_input("note");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.hits.len() == 3);
    let current =
        |cx: &VisualTestContext| cx.cx.read(|cx| view.read(cx).ux.searches[&id].scan.current);
    assert_eq!(current(cx), Some(0));
    cx.simulate_keystrokes("enter");
    assert_eq!(current(cx), Some(1));
    cx.simulate_keystrokes("shift-enter up");
    assert_eq!(current(cx), Some(2));
    click(cx, "find-next");
    assert_eq!(current(cx), Some(0));
    click(cx, "entry-1-0");
    cx.simulate_keystrokes("cmd-g");
    assert_eq!(current(cx), Some(1));
    cx.simulate_keystrokes("cmd-shift-g");
    assert_eq!(current(cx), Some(0));
    click(cx, "find-files");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.hits.len() == 2);
    click(cx, "find-case");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.hits.len() == 1);
    assert!(cx.cx.read(|cx| {
        view.read(cx)
            .tabs
            .active()
            .unwrap()
            .explorer
            .is_selected(&root.path().join("note.txt"))
    }));
    click(cx, "find-regex");
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("[");
    assert_eq!(
        cx.cx.read(|cx| view
            .read(cx)
            .tabs
            .active()
            .unwrap()
            .explorer
            .selection_count()),
        1
    );
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.error.is_some());
    assert!(
        cx.cx
            .read(|cx| view.read(cx).ux.searches[&id].scan.hits.is_empty())
    );
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input(r"^N.*\.txt$");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.hits.len() == 1);
    assert!(cx.cx.read(|cx| {
        view.read(cx)
            .tabs
            .active()
            .unwrap()
            .explorer
            .is_selected(&root.path().join("Note-two.txt"))
    }));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.cx.read(|cx| view.read(cx).ux.searches.is_empty()));
    assert_eq!(cx.debug_bounds("files-1").unwrap().top(), folder_top);
    cx.update(|window, cx| assert!(view.read(cx).focus.is_focused(window)));
}

#[gpui::test]
fn persistent_find_fits_below_breadcrumbs(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (_view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-f");
    for width in [1100., 620., 380., 240.] {
        cx.simulate_resize(size(px(width), px(580.)));
        cx.run_until_parked();
        let row = cx.debug_bounds("find-bar-1").unwrap();
        assert!(row.top() >= cx.debug_bounds("breadcrumbs-1").unwrap().bottom());
        assert!(row.bottom() <= cx.debug_bounds("files-1").unwrap().top());
        if width >= 380. {
            assert!(
                row.size.height < px(84.),
                "at {width}: {row:?} recursive {:?}, kinds {:?}, navigation {:?}",
                cx.debug_bounds("find-recursive"),
                cx.debug_bounds("find-folders"),
                cx.debug_bounds("find-status")
            );
        }
        if width == 1100. {
            assert!(row.size.height < px(52.));
        }
        for key in [
            "find-input",
            "find-case",
            "find-regex",
            "find-word",
            "find-recursive",
            "find-all",
            "find-folders",
            "find-status",
            "find-close",
        ] {
            let bounds = cx.debug_bounds(key).unwrap();
            assert!(
                row.contains(&bounds.origin) && row.contains(&bounds.bottom_right()),
                "{key} outside bar at {width}"
            );
            assert!(bounds.size.width > px(10.));
        }
    }
}

#[gpui::test]
fn persistent_find_pages_and_isolates_tabs(cx: &mut TestAppContext) {
    use electro_goose::file_operations::PAGE_SIZE;
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let total = PAGE_SIZE * 2 + 3;
    for i in 0..total {
        fs::write(root.path().join(format!("image-{i:04}")), []).unwrap();
    }
    let (view, cx, id, other) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("image");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.hits.len() == total);
    cx.simulate_keystrokes("up");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.file_scrolls[&id].offset().y < px(0.));
        assert_eq!(shell.ux.searches[&id].scan.current, Some(total - 1));
    });
    cx.simulate_keystrokes("ctrl-tab cmd-f");
    cx.simulate_input("missing");
    wait_for(cx, &view, |s| s.ux.searches[&other].scan.processed == total);
    cx.cx.read(|cx| {
        let s = view.read(cx);
        assert!(s.ux.searches[&other].scan.hits.is_empty());
        assert_eq!(s.ux.searches[&id].scan.current, Some(total - 1));
        assert_eq!(s.tabs.get(other).unwrap().explorer.selection_count(), 0);
    });
    click(cx, "find-close");
    cx.simulate_keystrokes("ctrl-tab");
    assert!(cx.debug_bounds("find-bar-1").is_some());
}

#[gpui::test]
fn find_respects_hidden_names_and_navigation(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let hidden = root.path().join(".hidden-doc");
    fs::write(&hidden, []).unwrap();
    let child = root.path().join("child");
    fs::create_dir(&child).unwrap();
    fs::write(child.join(".nested-doc"), []).unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("doc");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.processed == 1);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            assert!(s.ux.searches[&id].scan.hits.is_empty());
            s.tabs.active_mut().unwrap().explorer.toggle_hidden();
            cx.notify();
        })
    });
    wait_for(cx, &view, |s| {
        s.tabs.active().unwrap().explorer.is_selected(&hidden)
            && s.ux.searches[&id].scan.nested.len() == 1
    });
    cx.cx
        .read(|cx| assert!(view.read(cx).ux.searches[&id].scan.nested[0].hidden));
    cx.update(|_, cx| view.update(cx, |s, cx| s.navigate(id, child.clone(), cx)));
    wait_for(cx, &view, |s| {
        matches!(
            s.tabs.active().unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });
    cx.cx.read(|cx| {
        let s = view.read(cx);
        assert!(!s.ux.searches.contains_key(&id));
        let folder = &s.tabs.active().unwrap().explorer;
        assert_eq!(folder.path, child);
        assert_eq!(folder.selection_count(), 0);
    });
}

#[gpui::test]
fn recursive_by_default_with_scoped_navigation_and_reveal(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let deep = root.path().join("project/notes");
    fs::create_dir_all(&deep).unwrap();
    fs::write(root.path().join("report.txt"), []).unwrap();
    fs::write(deep.join("REPORT.txt"), []).unwrap();
    fs::create_dir(deep.join("report")).unwrap();
    fs::create_dir_all(root.path().join("project/.private")).unwrap();
    fs::write(root.path().join("project/.private/report.txt"), []).unwrap();
    std::os::unix::fs::symlink(root.path(), deep.join("loop")).unwrap();

    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("report");
    wait_for(cx, &view, |s| {
        let scan = &s.ux.searches[&id].scan;
        scan.total() == 3 && scan.job.is_none()
    });
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let scan = &shell.ux.searches[&id].scan;
        assert_eq!(scan.current, Some(0));
        assert_eq!(scan.nested.len(), 2);
        assert_eq!(scan.checked_count(), 6);
        assert!(
            scan.nested
                .iter()
                .all(|row| row.ranges.first() == Some(&(0..6)))
        );
    });
    let expanded_top = cx.debug_bounds("files-1").unwrap().top();
    assert!(cx.debug_bounds("nested-match-1-0").unwrap().bottom() <= expanded_top);
    cx.simulate_keystrokes("enter");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.ux.searches[&id].scan.current, Some(1));
        assert_eq!(shell.tabs.active().unwrap().explorer.selection_count(), 0);
    });
    cx.simulate_keystrokes("shift-enter");
    assert!(cx.cx.read(|cx| {
        view.read(cx)
            .tabs
            .active()
            .unwrap()
            .explorer
            .is_selected(&root.path().join("report.txt"))
    }));
    click(cx, "find-recursive");
    wait_for(cx, &view, |s| {
        let bar = &s.ux.searches[&id];
        !bar.recursive && bar.scan.total() == 1 && bar.scan.job.is_none()
    });
    assert!(cx.debug_bounds("files-1").unwrap().top() < expanded_top);
    assert!(
        cx.cx
            .read(|cx| view.read(cx).ux.searches[&id].scan.nested.is_empty())
    );
    click(cx, "find-recursive");
    click(cx, "find-folders");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.nested.len() == 1);
    cx.simulate_keystrokes("enter");
    wait_for(cx, &view, |s| {
        s.tabs
            .active()
            .unwrap()
            .explorer
            .is_selected(&deep.join("report"))
    });
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active().unwrap().explorer.path, deep);
        assert!(!shell.ux.searches.contains_key(&id));
    });
}

#[gpui::test]
fn enter_reveals_highlighted_subfolder_file(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let deep = root.path().join("project/notes");
    fs::create_dir_all(&deep).unwrap();
    for name in ["first.txt", "second.txt"] {
        fs::write(deep.join(name), []).unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-f");
    click(cx, "find-files");
    cx.simulate_input(".txt");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.nested.len() == 2);
    cx.simulate_keystrokes("down");
    let expected = cx.cx.read(|cx| {
        let scan = &view.read(cx).ux.searches[&id].scan;
        assert_eq!(scan.current, Some(1));
        deep.join(std::str::from_utf8(&scan.nested[1].name).unwrap())
    });
    cx.simulate_keystrokes("enter");
    wait_for(cx, &view, |s| {
        s.tabs.active().unwrap().explorer.is_selected(&expected)
    });
    cx.update(|window, cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active().unwrap().explorer.path, deep);
        assert!(!shell.ux.searches.contains_key(&id));
        assert!(shell.focus.is_focused(window));
    });
}

#[gpui::test]
fn enter_reveals_nested_match_from_workspace(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let deep = root.path().join("sub");
    fs::create_dir(&deep).unwrap();
    let expected = deep.join("note.txt");
    fs::write(&expected, []).unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("note");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.nested.len() == 1);
    click(cx, "entry-1-0");
    cx.simulate_keystrokes("cmd-g enter");
    wait_for(cx, &view, |s| {
        s.tabs.active().unwrap().explorer.is_selected(&expected)
    });
}

#[gpui::test]
fn nested_results_scroll_and_click_to_reveal(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let deep = root.path().join("sub");
    fs::create_dir(&deep).unwrap();
    let n = 300;
    for i in 0..n {
        fs::write(deep.join(format!("note-{i:04}.txt")), []).unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-f");
    click(cx, "find-regex");
    cx.simulate_input(r"^note-\d+\.txt$");
    wait_for(cx, &view, |s| s.ux.searches[&id].scan.nested.len() == n);
    cx.simulate_keystrokes("up");
    let expected = cx.cx.read(|cx| {
        let scan = &view.read(cx).ux.searches[&id].scan;
        assert_eq!(scan.current, Some(n - 1));
        deep.join(std::str::from_utf8(&scan.nested[n - 1].name).unwrap())
    });
    let last = cx.debug_bounds("nested-match-1-299").unwrap();
    assert!(last.top() > cx.debug_bounds("find-bar-1").unwrap().bottom());
    assert!(last.bottom() <= cx.debug_bounds("files-1").unwrap().top());
    cx.simulate_click(last.center(), Modifiers::none());
    wait_for(cx, &view, |s| {
        s.tabs.active().unwrap().explorer.is_selected(&expected)
    });
}

#[gpui::test]
fn recursive_search_reports_missing_items_and_keeps_readable_results(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let gone = root.path().join("gone");
    let project = root.path().join("project");
    let note = project.join("note.txt");
    fs::create_dir(&gone).unwrap();
    fs::create_dir(&project).unwrap();
    fs::write(&note, []).unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    fs::remove_dir(&gone).unwrap();
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("note");
    wait_for(cx, &view, |s| {
        let scan = &s.ux.searches[&id].scan;
        scan.skipped == 1 && scan.nested.len() == 1 && scan.job.is_none()
    });
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let message = shell.search_progress(shell.tabs.active().unwrap()).unwrap();
        assert!(message.contains("Incomplete") && message.contains("1 unreadable"));
    });
    fs::remove_file(&note).unwrap();
    click(cx, "nested-match-1-0");
    wait_for(cx, &view, |s| {
        s.files
            .status(id)
            .is_some_and(|message| message.contains("Could not locate"))
    });
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active().unwrap().explorer.selection_count(), 0);
        assert!(shell.ux.find_targets.is_empty());
    });
}
