use super::*;
use std::fs;

fn read(a: &Path, b: &Path, hash: bool) -> Comparison {
    Comparison::read(
        [a.into(), b.into()],
        Tabs::default().active_id().unwrap(),
        hash,
        &AtomicBool::new(false),
    )
    .unwrap()
}

#[test]
fn name_and_hash_plans_keep_conflicts_separate() {
    let l = tempfile::tempdir().unwrap();
    let r = tempfile::tempdir().unwrap();
    let (a, b) = (l.path(), r.path());
    for root in [a, b] {
        fs::write(root.join("same"), "hello").unwrap();
        fs::write(root.join("change"), "abc").unwrap();
    }
    fs::write(b.join("change"), "xyz").unwrap();
    fs::write(a.join("large"), "long").unwrap();
    fs::write(b.join("large"), "x").unwrap();
    fs::write(a.join(".hidden"), "a").unwrap();
    fs::write(b.join("only"), "b").unwrap();
    let quick = read(a, b, false);
    assert_eq!(quick.differences.len(), 3);
    let hash = read(a, b, true);
    assert_eq!(hash.differences.len(), 4);
    assert_eq!(hash.plan(None, None).len(), 2);
    assert_eq!(hash.plan(Some(1), None).len(), 3);
    let index = hash
        .rows
        .iter()
        .position(|r| r.path == Path::new("change"))
        .unwrap();
    let plan = hash.plan(Some(0), Some(index));
    assert_eq!(plan.len(), 1);
    assert!(plan[0].destination.ends_with("change.from-left"));
    assert!(
        Comparison::read(
            [a.into(), a.into()],
            Tabs::default().active_id().unwrap(),
            false,
            &AtomicBool::new(false)
        )
        .is_err()
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn reviewed_copy_rejects_changed_sources_new_targets_and_linked_parents() {
    let rt = build_runtime().unwrap();
    let queue = FileOperationQueue::new(rt.handle());
    let l = tempfile::tempdir().unwrap();
    let r = tempfile::tempdir().unwrap();
    let (a, b) = (l.path(), r.path());
    fs::create_dir(a.join("nested")).unwrap();
    fs::write(a.join("nested/file"), "abc").unwrap();
    let initial = read(a, b, false);
    let run = |c: &Comparison| {
        rt.block_on(
            queue
                .submit_reviewed_copy(c.plan(None, None).remove(0))
                .unwrap()
                .result(),
        )
    };
    fs::write(a.join("nested/file"), "changed").unwrap();
    assert!(run(&initial).is_err());
    assert!(!b.join("nested").exists());
    let next = read(a, b, false);
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), b.join("nested")).unwrap();
    assert!(run(&next).is_err());
    assert!(!outside.path().join("file").exists());
    assert!(read(a, b, false).plan(None, None).is_empty());
    fs::remove_file(b.join("nested")).unwrap();
    run(&next).unwrap();
    assert_eq!(fs::read(b.join("nested/file")).unwrap(), b"changed");
    fs::write(b.join("nested/file"), "mine").unwrap();
    assert!(run(&next).is_err());
    assert_eq!(fs::read(b.join("nested/file")).unwrap(), b"mine");
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn diff_keyboard_filter_and_additive_merge(cx: &mut gpui::TestAppContext) {
    use crate::file_interaction_tests::{open_workspaces, wait_for};
    let rt = build_runtime().unwrap();
    let l = tempfile::tempdir().unwrap();
    let r = tempfile::tempdir().unwrap();
    let (a, b) = (l.path(), r.path());
    fs::write(a.join("one"), "left").unwrap();
    fs::write(b.join("two"), "right").unwrap();
    let (view, cx, first, _) = open_workspaces(cx, &rt, a, b, true);
    cx.simulate_keystrokes("cmd-shift-d");
    wait_for(cx, &view, |s| {
        s.diff.as_ref().is_some_and(|d| d.count() == 2)
    });
    cx.simulate_keystrokes("down");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).diff.as_ref().unwrap().selected, 1));
    cx.simulate_keystrokes("left");
    cx.cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!a.join("two").exists());
    let button = cx.debug_bounds("diff-merge").unwrap();
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.cx.simulate_prompt_answer("Copy");
    wait_for(cx, &view, |s| {
        s.diff
            .as_ref()
            .unwrap()
            .result
            .as_ref()
            .is_some_and(|r| r.differences.is_empty())
    });
    assert_eq!(fs::read(a.join("two")).unwrap(), b"right");
    assert_eq!(fs::read(b.join("one")).unwrap(), b"left");
    cx.simulate_keystrokes("f");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).diff.as_ref().unwrap().count(), 0));
    cx.simulate_keystrokes("escape");
    cx.cx.read(|cx| {
        assert!(view.read(cx).diff.is_none());
        assert_eq!(view.read(cx).tabs.active_id(), Some(first));
    });
}

#[cfg(target_os = "linux")]
#[test]
fn non_unicode_names_remain_distinct() {
    use std::os::unix::ffi::OsStringExt;
    let l = tempfile::tempdir().unwrap();
    let r = tempfile::tempdir().unwrap();
    for byte in [0xfe, 0xff] {
        fs::write(
            l.path().join(std::ffi::OsString::from_vec(vec![byte])),
            [byte],
        )
        .unwrap();
    }
    let comparison = read(l.path(), r.path(), false);
    let plan = comparison.plan(None, None);
    assert_eq!(plan.len(), 2);
    assert_ne!(plan[0].destination, plan[1].destination);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn hashed_single_and_directional_copy_keep_both_versions(cx: &mut gpui::TestAppContext) {
    use crate::file_interaction_tests::{open_workspaces, wait_for};
    let rt = build_runtime().unwrap();
    let l = tempfile::tempdir().unwrap();
    let r = tempfile::tempdir().unwrap();
    let (a, b) = (l.path(), r.path());
    let long = "a".repeat(190);
    fs::write(a.join(&long), "left").unwrap();
    fs::write(b.join(&long), "abcd").unwrap();
    fs::write(a.join("z"), "left only").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &rt, a, b, false);
    cx.simulate_keystrokes("cmd-shift-d h");
    wait_for(cx, &view, |s| {
        s.diff
            .as_ref()
            .and_then(|d| d.result.as_ref())
            .is_some_and(|r| r.changed == 1)
    });
    cx.simulate_keystrokes("right");
    cx.cx.simulate_prompt_answer("Copy");
    wait_for(cx, &view, |s| {
        s.diff.as_ref().is_some_and(|d| d.count() == 3)
    });
    assert_eq!(fs::read(b.join(&long)).unwrap(), b"abcd");
    assert_eq!(
        fs::read(b.join(format!("{long}.from-left"))).unwrap(),
        b"left"
    );
    assert!(!b.join("z").exists());
    cx.simulate_keystrokes("shift-right");
    cx.cx.simulate_prompt_answer("Copy");
    wait_for(cx, &view, |s| {
        s.diff
            .as_ref()
            .is_some_and(|d| d.message.contains("Copied 1 of 2") && d.result.is_some())
    });
    assert_eq!(fs::read(b.join("z")).unwrap(), b"left only");
    cx.simulate_keystrokes("cmd-shift-d");
    cx.cx.read(|cx| assert!(view.read(cx).diff.is_none()));
}
