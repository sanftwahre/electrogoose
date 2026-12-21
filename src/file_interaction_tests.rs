use super::*;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point};
use std::{
    fs, thread,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;

pub(super) fn open_workspaces<'a>(
    cx: &'a mut TestAppContext,
    runtime: &Runtime,
    first: &Path,
    second: &Path,
    docked: bool,
) -> (
    Entity<ExplorerShell>,
    &'a mut VisualTestContext,
    TabId,
    TabId,
) {
    cx.update(bind_keys);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut shell = ExplorerShell::new(
            FileOperationQueue::new(runtime.handle()),
            Settings::default(),
            false,
            runtime.handle().clone(),
            window,
            cx,
        );
        let group = shell.tabs.active().unwrap().group();
        let first_id = shell.tabs.active_id().unwrap();
        let second_id = if docked {
            shell.tabs.open_docked(group, DockEdge::Right).unwrap()
        } else {
            shell.tabs.open_in(group).unwrap()
        };
        shell.tabs.get_mut(first_id).unwrap().explorer.path = first.to_owned();
        shell.tabs.get_mut(second_id).unwrap().explorer.path = second.to_owned();
        shell.tabs.activate(first_id);
        shell
    });
    let (first, second) = cx.cx.read(|cx| {
        let tabs = view.read(cx).tabs.all();
        (tabs[0].id(), tabs[1].id())
    });
    wait_for(cx, &view, |shell| {
        shell
            .tabs
            .all()
            .iter()
            .all(|tab| matches!(tab.explorer.listing, Listing::Ready { .. }))
    });
    (view, cx, first, second)
}

pub(super) fn wait_for(
    cx: &mut VisualTestContext,
    view: &Entity<ExplorerShell>,
    ready: impl Fn(&ExplorerShell) -> bool,
) {
    let timeout = Instant::now() + Duration::from_secs(3);
    loop {
        cx.run_until_parked();
        if cx.cx.read(|cx| ready(view.read(cx))) {
            return;
        }
        assert!(
            Instant::now() < timeout,
            "workspace did not reach the expected state"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_item(cx: &mut VisualTestContext, view: &Entity<ExplorerShell>, tab: TabId, name: &str) {
    wait_for(cx, view, |shell| {
        shell
            .tabs
            .get(tab)
            .unwrap()
            .explorer
            .visible_entries()
            .any(|entry| entry.name == name)
    });
}

fn assert_confirmation_fits(cx: &mut VisualTestContext) {
    let panel = cx.debug_bounds("file-dialog").unwrap();
    let button = cx.debug_bounds("confirm-file-dialog").unwrap();
    assert!(
        button.left() >= panel.left() + px(16.)
            && button.right() <= panel.right() - px(16.)
            && button.bottom() <= panel.bottom() - px(16.),
        "button {button:?} exceeds the padding of {panel:?}"
    );
}

fn center(cx: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing element {selector}"))
        .center()
}

fn right_click(cx: &mut VisualTestContext, selector: &'static str) {
    let position = center(cx, selector);
    cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
}

fn click(cx: &mut VisualTestContext, selector: &'static str, modifiers: Modifiers) {
    let position = center(cx, selector);
    cx.simulate_click(position, modifiers);
}

pub(super) fn double_click(
    cx: &mut VisualTestContext,
    selector: &'static str,
    modifiers: Modifiers,
) {
    let position = center(cx, selector);
    cx.simulate_event(MouseDownEvent {
        position,
        modifiers,
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        position,
        modifiers,
        button: MouseButton::Left,
        click_count: 2,
    });
}

fn start_drag(cx: &mut VisualTestContext, from: &'static str) {
    let start = center(cx, from);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        start + point(px(8.), px(8.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(cx.cx.read(|cx| cx.has_active_drag()));
}

fn drag(cx: &mut VisualTestContext, from: &'static str, to: &'static str, copy: bool) {
    let end = center(cx, to);
    let modifiers = Modifiers {
        alt: copy,
        ..Modifiers::none()
    };
    start_drag(cx, from);
    cx.simulate_mouse_move(end, MouseButton::Left, modifiers);
    cx.simulate_mouse_up(end, MouseButton::Left, modifiers);
    assert!(!cx.cx.read(|cx| cx.has_active_drag()));
}

#[gpui::test]
fn shortcuts_focus_panes_without_changing_selections_or_resizing(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("sample"), "contents").unwrap();
    let (view, cx, left, right) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    let bottom = cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let group = shell.tabs.get(right).unwrap().group();
            let id = shell.tabs.open_docked(group, DockEdge::Bottom).unwrap();
            shell.tabs.get_mut(id).unwrap().explorer.path = root.path().to_owned();
            shell.tabs.activate(left);
            cx.notify();
            id
        })
    });
    wait_for_item(cx, &view, bottom, "sample");
    cx.simulate_keystrokes("cmd-a alt-right alt-down");
    cx.cx.read(|cx| {
        let tabs = &view.read(cx).tabs;
        assert_eq!(tabs.active_id(), Some(bottom));
        assert_eq!(tabs.get(left).unwrap().explorer.selection_count(), 1);
        assert_eq!(tabs.get(right).unwrap().explorer.selection_count(), 0);
        assert!(tabs.all().iter().all(|tab| tab.split.list_percent() == 60));
    });
    cx.simulate_keystrokes("alt-up alt-left alt-shift-right");
    cx.cx.read(|cx| {
        let tabs = &view.read(cx).tabs;
        assert_eq!(tabs.active_id(), Some(left));
        assert_eq!(tabs.active().unwrap().split.list_percent(), 65);
    });
    cx.simulate_keystrokes("cmd-shift-m alt-right cmd-shift-p c o p y");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(matches!(
            shell.media.role(shell.tabs.active_id().unwrap()),
            Some(MediaRole::Destination)
        ));
        let rows = shell.choices(shell.palette.as_ref().unwrap());
        assert!(
            rows.iter()
                .any(|row| row.label == Command::CopyMedia.label() && row.hint == "F8")
        );
        assert!(
            !rows
                .iter()
                .any(|row| row.label == Command::CopyWorkspace.label())
        );
    });
}

#[gpui::test]
fn keyboard_copy_keeps_disjoint_selection_and_targets_the_chosen_split_tab(
    cx: &mut TestAppContext,
) {
    let runtime = build_runtime().unwrap();
    let src = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c", "d"] {
        fs::write(src.path().join(name), name).unwrap();
    }
    let (view, cx, left, right) = open_workspaces(cx, &runtime, src.path(), other.path(), true);
    let target = cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let group = shell.tabs.get(right).unwrap().group();
            let target = shell.tabs.open_in(group).unwrap();
            shell.tabs.get_mut(target).unwrap().explorer.path = dest.path().to_owned();
            shell.tabs.activate(right);
            shell.tabs.activate(left);
            cx.notify();
            target
        })
    });
    wait_for(cx, &view, |s| {
        matches!(
            s.tabs.get(target).unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });
    cx.simulate_keystrokes("home cmd-shift-down cmd-shift-down shift-space cmd-shift-down");
    assert!(cx.debug_bounds("file-cursor-1-3").is_some());
    cx.simulate_keystrokes("cmd-c ctrl-tab alt-right ctrl-shift-tab");
    cx.cx.read(|cx| {
        let tabs = &view.read(cx).tabs;
        assert_eq!(tabs.active_id(), Some(target));
        assert_eq!(tabs.get(left).unwrap().explorer.selection_count(), 2);
    });
    cx.update(|window, cx| {
        let shell = view.read(cx);
        assert_eq!(
            shell.visible_file_cursor(shell.tabs.get(left).unwrap(), window, cx),
            None
        );
    });
    cx.simulate_keystrokes("cmd-v");
    wait_for_item(cx, &view, target, "c");
    assert_eq!(fs::read(dest.path().join("a")).unwrap(), b"a");
    assert_eq!(fs::read(dest.path().join("c")).unwrap(), b"c");
    assert!(!dest.path().join("b").exists() && !dest.path().join("d").exists());
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    cx.simulate_keystrokes("alt-left");
    assert!(cx.debug_bounds("file-cursor-1-3").is_some());
    cx.simulate_keystrokes("cmd-shift-up shift-space");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let tab = shell.tabs.active().unwrap();
        assert_eq!(tab.explorer.selection_count(), 1);
        assert!(tab.explorer.is_selected(&src.path().join("a")));
        assert_eq!(shell.file_cursor(tab), Some(2));
    });
    cx.simulate_keystrokes("up");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let tab = shell.tabs.active().unwrap();
        assert_eq!(shell.file_cursor(tab), None);
        assert!(tab.explorer.is_selected(&src.path().join("b")));
    });
    cx.simulate_keystrokes("cmd-1 cmd-shift-down");
    assert!(cx.debug_bounds("file-cursor-1-2").is_some());
    cx.simulate_keystrokes("cmd-l cmd-shift-up shift-space escape");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let tab = shell.tabs.active().unwrap();
        assert_eq!(shell.file_cursor(tab), Some(2));
        assert_eq!(tab.explorer.selection_count(), 1);
    });
    cx.simulate_keystrokes("escape");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let tab = shell.tabs.active().unwrap();
        assert_eq!(shell.file_cursor(tab), None);
        assert_eq!(tab.explorer.selection_count(), 0);
    });
}

#[gpui::test]
fn shortcuts_f8_copies_to_other_tab_without_replacing_clipboard(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let source = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    fs::write(source.path().join("a"), "clipboard").unwrap();
    fs::write(source.path().join("b"), "direct").unwrap();
    let (view, cx, first, second) =
        open_workspaces(cx, &runtime, source.path(), dest.path(), false);
    click(cx, "entry-1-0", Modifiers::none());
    cx.simulate_keystrokes("cmd-c");
    click(cx, "entry-1-1", Modifiers::none());
    cx.simulate_keystrokes("f8");
    wait_for_item(cx, &view, second, "b");
    assert_eq!(fs::read(dest.path().join("b")).unwrap(), b"direct");
    assert!(source.path().join("b").is_file());
    assert!(!dest.path().join("a").exists());
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).tabs.active_id(), Some(first)));

    fs::write(dest.path().join("b"), "existing").unwrap();
    cx.simulate_keystrokes("f8");
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(first)
            .is_some_and(|s| s.contains("failed"))
    });
    assert_eq!(fs::read(dest.path().join("b")).unwrap(), b"existing");
    cx.simulate_keystrokes("ctrl-tab cmd-v");
    wait_for_item(cx, &view, second, "a");
    assert_eq!(fs::read(dest.path().join("a")).unwrap(), b"clipboard");
}

#[gpui::test]
fn shortcuts_workspace_chooser_is_modal_and_remembers_the_destination(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let source = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    fs::write(source.path().join("a"), "first").unwrap();
    fs::write(source.path().join("b"), "second").unwrap();
    let (view, cx, first, _) = open_workspaces(cx, &runtime, source.path(), other.path(), true);
    let third = cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let id = shell.tabs.open();
            shell.tabs.get_mut(id).unwrap().explorer.path = dest.path().to_owned();
            shell.tabs.activate(first);
            cx.notify();
            id
        })
    });
    wait_for(cx, &view, |shell| {
        matches!(
            shell.tabs.get(third).unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });
    click(cx, "entry-1-0", Modifiers::none());
    cx.simulate_keystrokes("cmd-l alt-right f8");
    assert!(cx.debug_bounds("address-input").is_some());
    assert!(cx.debug_bounds("workspace-copy").is_none());
    cx.simulate_keystrokes("escape");
    cx.cx.read(|cx| assert!(view.read(cx).address.is_none()));
    cx.simulate_event(KeyDownEvent {
        keystroke: gpui::Keystroke::parse("f8").unwrap(),
        is_held: true,
    });
    assert!(cx.debug_bounds("workspace-copy").is_none());
    cx.simulate_keystrokes("f8 alt-right cmd-w");
    assert!(cx.debug_bounds("workspace-copy").is_some());
    cx.cx.read(|cx| {
        let tabs = &view.read(cx).tabs;
        assert_eq!(tabs.active_id(), Some(first));
        assert_eq!(tabs.all().len(), 3);
    });
    cx.simulate_keystrokes("escape");
    cx.cx
        .read(|cx| assert!(!view.read(cx).workspace_copy_open()));
    cx.simulate_keystrokes("f8 down space enter");
    wait_for_item(cx, &view, third, "a");
    click(cx, "entry-1-1", Modifiers::none());
    cx.simulate_keystrokes("f8");
    cx.cx
        .read(|cx| assert!(!view.read(cx).workspace_copy_open()));
    wait_for_item(cx, &view, third, "b");
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    assert_eq!(fs::read(dest.path().join("a")).unwrap(), b"first");
    assert_eq!(fs::read(dest.path().join("b")).unwrap(), b"second");

    cx.simulate_keystrokes("cmd-shift-p c o p y space t o space w o r k");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let rows = shell.choices(shell.palette.as_ref().unwrap());
        assert!(
            rows.iter()
                .any(|row| row.label == Command::CopyWorkspace.label() && row.hint == "F8")
        );
        assert!(
            rows.iter()
                .any(|row| row.label == Command::ChooseWorkspace.label())
        );
    });
    cx.simulate_keystrokes("space c h o o s e enter");
    cx.cx
        .read(|cx| assert!(view.read(cx).workspace_copy_open()));
    cx.simulate_resize(size(px(480.), px(360.)));
    cx.run_until_parked();
    let panel = cx.debug_bounds("workspace-copy").unwrap();
    let remember = cx.debug_bounds("workspace-copy-remember").unwrap();
    let submit = cx.debug_bounds("workspace-copy-submit").unwrap();
    assert!(panel.bottom() <= px(360.) && panel.right() <= px(480.));
    assert!(remember.bottom() <= submit.top() && submit.bottom() < panel.bottom());
    click(cx, "workspace-copy-cancel", Modifiers::none());
    cx.cx
        .read(|cx| assert!(!view.read(cx).workspace_copy_open()));
}

#[gpui::test]
fn shortcuts_settings_filter_record_save_and_update_palette(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    let (file, _) = settings_ui::ShortcutFile::open(config.path()).unwrap();
    let (view, cx, left, right) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    cx.update(|_, cx| view.update(cx, |shell, _| shell.shortcut_file = Some(file)));
    cx.simulate_keystrokes("cmd-, up enter f o c u s space r i g h t");
    assert!(cx.debug_bounds("shortcut-Focus Workspace Right").is_some());
    // A duplicate must keep recording without dispatching Close Workspace.
    cx.simulate_keystrokes("enter cmd-w cmd-shift-j cmd-s");
    wait_for(cx, &view, |shell| {
        shell.shortcuts.changed(Command::FocusRight)
    });
    let (_, disk) = settings_ui::ShortcutFile::open(config.path()).unwrap();
    assert!(disk.changed(Command::FocusRight));
    cx.simulate_keystrokes("escape alt-right");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).tabs.active_id(), Some(left)));
    cx.simulate_keystrokes("cmd-shift-j");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).tabs.active_id(), Some(right)));
    cx.simulate_keystrokes("alt-left cmd-shift-p f o c u s space r i g h t");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active_id(), Some(left));
        let rows = shell.choices(shell.palette.as_ref().unwrap());
        let row = rows
            .iter()
            .find(|row| row.label == Command::FocusRight.label())
            .unwrap();
        assert_eq!(row.hint, disk.label(Command::FocusRight));
        assert!(row.hint.contains('J'));
    });
    cx.simulate_keystrokes("enter");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).tabs.active_id(), Some(right)));
    cx.simulate_keystrokes("cmd-shift-p k e y b o a r d enter");
    assert!(cx.debug_bounds("save-shortcuts").is_some());
    cx.simulate_keystrokes("escape");
    cx.cx
        .read(|cx| assert!(view.read(cx).preferences.is_none()));
}

#[gpui::test]
fn tab_cycle_reveals_an_offscreen_tab_without_crossing_the_split(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (view, cx, left, right) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    cx.simulate_resize(size(px(720.), px(500.)));
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            for _ in 0..6 {
                shell.tabs.open();
                shell.tabs.active_mut().unwrap().explorer.path = root.path().to_owned();
            }
            shell.tabs.activate(left);
            cx.notify();
        })
    });
    wait_for(cx, &view, |shell| {
        shell
            .tabs
            .all()
            .iter()
            .all(|tab| matches!(tab.explorer.listing, Listing::Ready { .. }))
    });
    let strip = cx.debug_bounds("group-tabs-1").unwrap();
    assert!(cx.debug_bounds("tab-8").unwrap().right() > strip.right());
    cx.simulate_keystrokes("ctrl-shift-tab");
    let last = cx.debug_bounds("tab-8").unwrap();
    assert!(
        last.left() >= strip.left() && last.right() <= strip.right(),
        "{last:?} outside {strip:?}"
    );
    cx.simulate_keystrokes("ctrl-tab");
    let first = cx.debug_bounds("tab-1").unwrap();
    assert!(first.left() >= strip.left() && first.right() <= strip.right());
    cx.cx.read(|cx| {
        let tabs = &view.read(cx).tabs;
        assert_eq!(tabs.active_id(), Some(left));
        assert_eq!(tabs.neighbor(DockEdge::Right), Some(right));
    });
}

#[gpui::test]
fn workspace_header_keeps_tabs_and_controls_in_one_compact_row(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    fs::write(fixture.path().join("sample.txt"), "contents").unwrap();
    let (_view, cx, _, _) = open_workspaces(cx, &runtime, fixture.path(), fixture.path(), true);
    let header = cx.debug_bounds("group-tabs-2").unwrap();
    assert_eq!(header.size.height, px(28.));
    let file_header = cx.debug_bounds("file-header-1").unwrap();
    assert_eq!(file_header.size.height, header.size.height);
    for selector in ["tab-1", "new-tab-2", "new-tab-menu-2"] {
        let control = cx.debug_bounds(selector).unwrap();
        assert!(control.top() >= header.top() && control.bottom() <= header.bottom());
    }
}

#[gpui::test]
fn connection_form_switches_credentials_and_keeps_actions_available(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, fixture.path(), fixture.path(), true);
    click(cx, "new-tab-2", Modifiers::none());
    click(cx, "new-ssh", Modifiers::none());
    let host = cx.debug_bounds("sftp-host").unwrap();
    let port = cx.debug_bounds("sftp-port").unwrap();
    assert_eq!(host.top(), port.top());
    assert!(host.right() < port.left() && host.size.width > port.size.width);
    click(cx, "save-connection", Modifiers::none());
    assert!(cx.debug_bounds("remember-password").is_some());
    click(cx, "Key file", Modifiers::none());
    assert!(center(cx, "sftp-password").y > center(cx, "sftp-key-file").y);
    let key_form_height = center(cx, "save-connection").y - center(cx, "sftp-host").y;
    click(cx, "SSH agent", Modifiers::none());
    assert!(center(cx, "save-connection").y - center(cx, "sftp-host").y < key_form_height);
    click(cx, "connect-server-submit", Modifiers::none());
    assert!(cx.cx.read(|cx| view.read(cx).remote.dialog_open()));
    click(cx, "connect-server-cancel", Modifiers::none());
    assert!(!cx.cx.read(|cx| view.read(cx).remote.dialog_open()));
}

#[gpui::test]
fn workspace_plus_offers_local_and_ssh_in_the_clicked_group(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let (view, cx, _, second) = open_workspaces(cx, &runtime, fixture.path(), fixture.path(), true);

    click(cx, "new-tab-2", Modifiers::none());
    assert!(cx.debug_bounds("new-local").is_some());
    assert!(cx.debug_bounds("new-ssh").is_some());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.all().len(), 2);
        assert_eq!(shell.tabs.active_id(), Some(second));
    });
    cx.simulate_keystrokes("escape");
    assert!(cx.cx.read(|cx| view.read(cx).new_workspace_menu.is_none()));

    click(cx, "new-tab-2", Modifiers::none());
    click(cx, "new-ssh", Modifiers::none());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.new_workspace_menu.is_none());
        assert!(shell.remote.dialog_open());
        assert_eq!(shell.tabs.all().len(), 2);
    });
    cx.simulate_keystrokes("escape");
    assert!(!cx.cx.read(|cx| view.read(cx).remote.dialog_open()));

    click(cx, "new-tab-2", Modifiers::none());
    click(cx, "new-local", Modifiers::none());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.new_workspace_menu.is_none());
        let tab = shell.tabs.active().unwrap();
        assert_eq!(shell.tabs.all().len(), 3);
        assert_ne!(tab.id(), second);
        assert_eq!(tab.group(), shell.tabs.get(second).unwrap().group());
    });

    click(cx, "new-tab-menu-2", Modifiers::none());
    click(cx, "new-vertical", Modifiers::none());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.all().len(), 4);
        assert_ne!(
            shell.tabs.active().unwrap().group(),
            shell.tabs.get(second).unwrap().group()
        );
    });
}

#[gpui::test]
fn file_activation_uses_the_focused_selection_and_reports_launch_failures(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a file.txt");
    let other = dir.path().join("b.txt");
    fs::write(&file, "initial").unwrap();
    fs::write(&other, "other").unwrap();
    let (view, cx, left, right) = open_workspaces(cx, &runtime, dir.path(), dir.path(), true);

    // Keep the listed versions stale so neither gesture launches a real application.
    fs::write(&file, "changed after listing").unwrap();
    fs::remove_file(&other).unwrap();
    click(cx, "entry-1-0", Modifiers::none());
    double_click(cx, "entry-1-1", Modifiers::secondary_key());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.get(left).unwrap().explorer.selection_count(), 2);
        assert!(shell.files.status(left).is_none());
    });

    click(cx, "entry-1-0", Modifiers::none());
    cx.simulate_keystrokes("enter");
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(left)
            .is_some_and(|s| s.contains("a file.txt") && s.contains("changed"))
    });

    cx.update(|_, cx| view.update(cx, |shell, cx| shell.change_view(right, Command::Icons, cx)));
    double_click(cx, "entry-2-1", Modifiers::none());
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(right)
            .is_some_and(|s| s.contains("Could not open") && s.contains("b.txt"))
    });
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active_id(), Some(right));
        assert!(shell.tabs.get(left).unwrap().explorer.is_selected(&file));
        assert!(shell.tabs.get(right).unwrap().explorer.is_selected(&other));
        assert_eq!(shell.tabs.get(right).unwrap().explorer.path, dir.path());
    });
}

#[gpui::test]
fn mouse_navigation_buttons_follow_active_workspace_history(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let first = fixture.path().join("first");
    let child = first.join("child");
    let second = fixture.path().join("second");
    fs::create_dir_all(&child).unwrap();
    fs::create_dir(&second).unwrap();
    let (view, cx, first_id, second_id) = open_workspaces(cx, &runtime, &first, &second, true);

    let modifiers = Modifiers::none();
    double_click(cx, "entry-1-0", modifiers);
    let at = |shell: &ExplorerShell, path: &Path| {
        let explorer = &shell.tabs.get(first_id).unwrap().explorer;
        explorer.path == path && matches!(explorer.listing, Listing::Ready { .. })
    };
    wait_for(cx, &view, |shell| at(shell, &child));

    for (direction, expected) in [
        (NavigationDirection::Back, &first),
        (NavigationDirection::Forward, &child),
    ] {
        let position = center(cx, "files-2");
        let button = MouseButton::Navigate(direction);
        cx.simulate_mouse_down(position, button, modifiers);
        cx.simulate_mouse_up(position, button, modifiers);
        wait_for(cx, &view, |shell| at(shell, expected));
        cx.cx.read(|cx| {
            let shell = view.read(cx);
            assert_eq!(shell.tabs.active_id(), Some(first_id));
            assert_eq!(shell.tabs.get(second_id).unwrap().explorer.path, second);
            if expected == &first {
                assert!(
                    shell
                        .tabs
                        .get(first_id)
                        .unwrap()
                        .explorer
                        .is_selected(&child)
                );
            }
        });
    }
}

#[gpui::test]
fn workspace_scrollbar_tracks_overflow_wheel_and_drag(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let long = tempfile::tempdir().unwrap();
    let short = tempfile::tempdir().unwrap();
    for index in 0..18 {
        fs::write(long.path().join(format!("file-{index:02}")), "").unwrap();
    }
    fs::write(short.path().join("one-file"), "").unwrap();
    let (view, cx, long_id, _) = open_workspaces(cx, &runtime, long.path(), short.path(), true);

    for file_view in [FileView::List, FileView::Icons] {
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                shell.tabs.get_mut(long_id).unwrap().file_view = file_view;
                cx.notify();
            })
        });
        cx.simulate_resize(size(px(1_000.), px(330.)));
        cx.run_until_parked();
        let track = cx.debug_bounds("file-scrollbar-1").unwrap();
        let thumb = cx.debug_bounds("file-scrollbar-thumb-1").unwrap();
        assert!(cx.debug_bounds("file-scrollbar-2").is_none());
        assert_eq!(thumb.top(), track.top());

        cx.simulate_event(gpui::ScrollWheelEvent {
            position: thumb.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-80.))),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        let thumb = cx.debug_bounds("file-scrollbar-thumb-1").unwrap();
        assert!(thumb.top() > track.top());

        cx.simulate_mouse_down(thumb.center(), MouseButton::Left, Modifiers::none());
        let outside_track = point(track.left() - px(32.), track.bottom() + px(8.));
        cx.simulate_mouse_move(outside_track, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(outside_track, MouseButton::Left, Modifiers::none());
        let thumb = cx.debug_bounds("file-scrollbar-thumb-1").unwrap();
        assert!((thumb.bottom() - track.bottom()).abs() <= px(1.));
        let pane = cx.debug_bounds("files-1").unwrap();
        assert!(pane.contains(&center(cx, "entry-1-17")));
        assert!(cx.debug_bounds("file-scrollbar-2").is_none());

        cx.simulate_click(
            point(track.center().x, track.top() + px(1.)),
            Modifiers::none(),
        );
        assert_eq!(
            cx.debug_bounds("file-scrollbar-thumb-1").unwrap().top(),
            track.top()
        );

        cx.simulate_resize(size(px(1_000.), px(1_100.)));
        cx.run_until_parked();
        cx.cx.read(|cx| {
            assert_eq!(
                view.read(cx).file_scrolls[&long_id].max_offset().height,
                px(0.)
            );
        });
        click(cx, "entry-1-0", Modifiers::none());
        cx.simulate_click(
            point(track.center().x, track.top() + px(1.)),
            Modifiers::none(),
        );
        cx.cx.read(|cx| {
            assert_eq!(
                view.read(cx)
                    .tabs
                    .get(long_id)
                    .unwrap()
                    .explorer
                    .selection_count(),
                0
            );
        });
    }
}

#[gpui::test]
fn full_list_background_menu_acts_on_the_current_folder(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let current = root.path().join("current");
    fs::create_dir_all(current.join("child")).unwrap();
    for i in 0..60 {
        fs::write(current.join(format!("file-{i:02}")), "data").unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, &current, &current, false);
    cx.simulate_resize(size(px(900.), px(480.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("entry-1-60").is_none());
    click(cx, "entry-1-0", Modifiers::none());
    let name = cx.debug_bounds("file-name-1-0").unwrap();
    let child = cx.debug_bounds("entry-target-1-0").unwrap();
    assert!(child.right() < name.center().x);
    right_click(cx, "file-name-1-0");
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx)
                .tabs
                .get(id)
                .unwrap()
                .explorer
                .selection_count(),
            0
        );
    });
    click(cx, "menu-Get Info", Modifiers::none());
    wait_for_element(cx, "info-Name-current");
    cx.simulate_keystrokes("escape");

    right_click(cx, "file-size-1-1");
    click(cx, "file-menu-action-1", Modifiers::none());
    cx.simulate_keystrokes("n e w enter");
    wait_for_item(cx, &view, id, "new");
    assert!(current.join("new").is_dir());
    assert!(!current.join("child/new").exists());
}

#[gpui::test]
fn list_targets_follow_reordered_and_truncated_names(cx: &mut TestAppContext) {
    use electro_goose::FileColumn::{Name, Size};
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("a"), "short").unwrap();
    fs::write(root.path().join("wide-name-".repeat(18)), "long").unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell
                .tabs
                .get_mut(id)
                .unwrap()
                .columns
                .move_to(Size, Name, false);
            cx.notify();
        })
    });
    cx.simulate_resize(size(px(650.), px(480.)));
    cx.run_until_parked();
    let short = cx.debug_bounds("entry-target-1-0").unwrap();
    let long = cx.debug_bounds("entry-target-1-1").unwrap();
    let name = cx.debug_bounds("file-name-1-1").unwrap();
    let bytes = cx.debug_bounds("file-size-1-1").unwrap();
    assert!(bytes.right() <= long.left());
    assert_eq!(short.left(), long.left());
    assert!(short.right() < name.center().x);
    assert!(long.right() > name.center().x && long.right() <= name.right());

    let menu_selection = |cx: &gpui::App| {
        let shell = view.read(cx);
        assert!(shell.files.menu_open());
        shell.tabs.get(id).unwrap().explorer.selection_count()
    };
    right_click(cx, "file-name-1-1");
    assert_eq!(cx.cx.read(menu_selection), 1);
    cx.simulate_keystrokes("escape");
    right_click(cx, "file-size-1-1");
    assert_eq!(cx.cx.read(menu_selection), 0);
}

#[gpui::test]
fn leaving_a_folder_name_cancels_hover_and_drops_in_the_current_folder(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    fs::write(source.path().join("sample"), "contents").unwrap();
    fs::create_dir(destination.path().join("child")).unwrap();
    let (view, cx, _, id) = open_workspaces(cx, &runtime, source.path(), destination.path(), true);
    cx.simulate_resize(size(px(1500.), px(600.)));
    cx.run_until_parked();
    let child = cx.debug_bounds("entry-target-2-0").unwrap();
    let blank = center(cx, "file-name-2-0");
    assert!(blank.x > child.right());
    cx.simulate_mouse_down(blank, MouseButton::Left, Modifiers::none());
    let moved = blank + point(px(12.), px(0.));
    cx.simulate_mouse_move(moved, MouseButton::Left, Modifiers::none());
    assert!(!cx.cx.read(|cx| cx.has_active_drag()));
    cx.simulate_mouse_up(moved, MouseButton::Left, Modifiers::none());

    start_drag(cx, "entry-target-1-0");
    let copy = Modifiers {
        alt: true,
        ..Modifiers::none()
    };
    cx.simulate_mouse_move(child.center(), MouseButton::Left, copy);
    cx.simulate_mouse_move(blank, MouseButton::Left, copy);
    cx.executor().advance_clock(Duration::from_millis(850));
    cx.run_until_parked();
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).tabs.get(id).unwrap().explorer.path,
            destination.path()
        );
    });
    cx.simulate_mouse_up(blank, MouseButton::Left, copy);
    wait_for_item(cx, &view, id, "sample");
    assert_eq!(
        fs::read(destination.path().join("sample")).unwrap(),
        b"contents"
    );
    assert!(!destination.path().join("child/sample").exists());
    assert!(source.path().join("sample").exists());
}

#[gpui::test]
fn menu_and_shortcuts_share_file_operations(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let first = fixture.path().join("first");
    let second = fixture.path().join("second");
    fs::create_dir_all(first.join("folder")).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(first.join("source"), "contents").unwrap();
    let (view, cx, first_id, second_id) = open_workspaces(cx, &runtime, &first, &second, false);

    right_click(cx, "entry-target-1-1");
    let copy = center(cx, "file-menu-action-1");
    cx.simulate_click(copy, Modifiers::none());
    right_click(cx, "entry-target-1-0");
    cx.simulate_keystrokes("down down down enter"); // Paste into the right-clicked folder.
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(first_id)
            .is_some_and(|status| status.starts_with("Copied to "))
            && matches!(
                shell.tabs.get(first_id).unwrap().explorer.listing,
                Listing::Ready { .. }
            )
    });
    assert_eq!(
        fs::read_to_string(first.join("folder/source")).unwrap(),
        "contents"
    );

    fs::write(first.join("folder/source"), "existing destination").unwrap();
    let source = center(cx, "entry-1-1");
    cx.simulate_click(source, Modifiers::none());
    cx.simulate_keystrokes("cmd-c");
    right_click(cx, "entry-target-1-0");
    cx.simulate_keystrokes("down down down enter");
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(first_id)
            .is_some_and(|status| status.starts_with("Copying failed"))
    });
    assert_eq!(
        fs::read_to_string(first.join("folder/source")).unwrap(),
        "existing destination"
    );

    cx.simulate_keystrokes("cmd-shift-n");
    assert!(cx.cx.read(|cx| view.read(cx).files.dialog_open()));
    cx.simulate_keystrokes("n e w enter");
    wait_for_item(cx, &view, first_id, "new");

    let source = center(cx, "entry-1-2");
    cx.simulate_click(source, Modifiers::none());
    cx.simulate_keystrokes("f2");
    assert!(cx.cx.read(|cx| view.read(cx).files.dialog_open()));
    cx.simulate_keystrokes("n a m e d enter");
    wait_for_item(cx, &view, first_id, "named");

    let source = center(cx, "entry-1-2");
    cx.simulate_click(source, Modifiers::none());
    cx.simulate_keystrokes("cmd-backspace");
    assert!(cx.debug_bounds("Move 1 item to Trash?").is_some());
    assert_confirmation_fits(cx);
    cx.simulate_keystrokes("escape");
    assert!(first.join("named").is_file());

    fs::write(second.join("named"), "existing destination").unwrap();
    cx.simulate_keystrokes("cmd-x ctrl-tab cmd-v");
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(second_id)
            .is_some_and(|status| status.starts_with("Moving failed"))
    });
    assert!(first.join("named").is_file());
    assert_eq!(
        fs::read_to_string(second.join("named")).unwrap(),
        "existing destination"
    );

    fs::remove_file(second.join("named")).unwrap();
    cx.simulate_keystrokes("cmd-v");
    wait_for_item(cx, &view, second_id, "named");
    assert!(!first.join("named").exists());
    assert_eq!(
        fs::read_to_string(second.join("named")).unwrap(),
        "contents"
    );
}

#[gpui::test]
fn file_drops_reach_folders_docked_workspaces_and_background_tabs(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let first = fixture.path().join("first");
    let second = fixture.path().join("second");
    let third = fixture.path().join("third");
    fs::create_dir_all(first.join("folder")).unwrap();
    fs::create_dir(&second).unwrap();
    fs::create_dir(&third).unwrap();
    fs::write(first.join("move"), "one").unwrap();
    fs::write(first.join("copy"), "two").unwrap();

    let (view, cx, first_id, second_id) = open_workspaces(cx, &runtime, &first, &second, true);
    let third_id = cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let group = shell.tabs.get(second_id).unwrap().group();
            let id = shell.tabs.open_in(group).unwrap();
            shell.navigate(id, third.clone(), cx);
            shell.tabs.activate(second_id);
            cx.notify();
            id
        })
    });
    wait_for(cx, &view, |shell| {
        matches!(
            shell.tabs.get(third_id).unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });

    drag(cx, "entry-target-1-2", "entry-target-1-0", false);
    wait_for(cx, &view, |shell| {
        let explorer = &shell.tabs.get(first_id).unwrap().explorer;
        matches!(explorer.listing, Listing::Ready { .. })
            && explorer.visible_entries().all(|entry| entry.name != "move")
    });
    assert_eq!(
        fs::read_to_string(first.join("folder/move")).unwrap(),
        "one"
    );

    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.tabs.get_mut(first_id).unwrap().file_view = FileView::Icons;
            cx.notify();
        })
    });
    cx.run_until_parked();

    start_drag(cx, "entry-1-1");
    cx.simulate_keystrokes("escape");
    assert!(!cx.cx.read(|cx| cx.has_active_drag()));
    let destination = center(cx, "files-2");
    cx.simulate_mouse_up(destination, MouseButton::Left, Modifiers::none());

    drag(cx, "entry-1-1", "files-2", true);
    wait_for_item(cx, &view, second_id, "copy");
    assert_eq!(fs::read_to_string(second.join("copy")).unwrap(), "two");
    assert!(first.join("copy").exists());

    drag(cx, "entry-1-1", "tab-3", false);
    wait_for_item(cx, &view, third_id, "copy");
    assert_eq!(fs::read_to_string(third.join("copy")).unwrap(), "two");
    assert!(!first.join("copy").exists());
}

#[gpui::test]
fn multi_selection_copies_and_retries_conflicting_cut_items(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let first = fixture.path().join("first");
    let second = fixture.path().join("second");
    fs::create_dir_all(first.join("folder")).unwrap();
    fs::create_dir_all(second.join("copies")).unwrap();
    fs::write(first.join("folder/nested"), "nested").unwrap();
    fs::write(first.join("alpha"), "unselected").unwrap();
    fs::write(first.join("beta"), "source").unwrap();
    fs::write(second.join("beta"), "conflict").unwrap();
    let (view, cx, first_id, second_id) = open_workspaces(cx, &runtime, &first, &second, false);

    click(cx, "entry-1-0", Modifiers::none());
    click(
        cx,
        "entry-1-2",
        Modifiers {
            shift: true,
            ..Modifiers::none()
        },
    );
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx)
                .tabs
                .get(first_id)
                .unwrap()
                .explorer
                .selection_count(),
            3
        );
    });
    click(cx, "entry-1-1", Modifiers::secondary_key());
    right_click(cx, "entry-target-1-0");
    click(cx, "file-menu-action-1", Modifiers::none());

    cx.simulate_keystrokes("ctrl-tab cmd-a");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(
            shell.tabs.get(first_id).unwrap().explorer.selection_count(),
            2
        );
        assert_eq!(
            shell
                .tabs
                .get(second_id)
                .unwrap()
                .explorer
                .selection_count(),
            2
        );
    });
    right_click(cx, "entry-target-2-0");
    cx.simulate_keystrokes("down down down enter");
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(second_id)
            .is_some_and(|status| status.contains("2 of 2 items"))
    });
    assert_eq!(
        fs::read_to_string(second.join("copies/folder/nested")).unwrap(),
        "nested"
    );
    assert_eq!(
        fs::read_to_string(second.join("copies/beta")).unwrap(),
        "source"
    );
    assert!(!second.join("copies/alpha").exists());

    cx.simulate_keystrokes("ctrl-tab cmd-x ctrl-tab cmd-v");
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(second_id)
            .is_some_and(|status| status.contains("1 of 2 items · 1 failed"))
            && matches!(
                shell.tabs.get(first_id).unwrap().explorer.listing,
                Listing::Ready { .. }
            )
            && matches!(
                shell.tabs.get(second_id).unwrap().explorer.listing,
                Listing::Ready { .. }
            )
    });
    assert_eq!(
        fs::read_to_string(second.join("folder/nested")).unwrap(),
        "nested"
    );
    assert_eq!(fs::read_to_string(second.join("beta")).unwrap(), "conflict");
    assert!(!first.join("folder").exists());
    assert!(first.join("beta").exists());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let explorer = &shell.tabs.get(first_id).unwrap().explorer;
        assert_eq!(explorer.selection_count(), 1);
        assert!(explorer.is_selected(&first.join("beta")));
        assert!(shell.files.is_cut(&first.join("beta")));
        assert!(!shell.files.is_cut(&first.join("folder")));
    });

    fs::remove_file(second.join("beta")).unwrap();
    cx.simulate_keystrokes("cmd-v");
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(second_id)
            .is_some_and(|status| status == format!("Moved to {}", second.join("beta").display()))
    });
    assert!(!first.join("beta").exists());
    assert_eq!(fs::read_to_string(second.join("beta")).unwrap(), "source");
}

#[gpui::test]
fn multi_selection_drags_and_confirms_trash_in_icon_view(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let first = fixture.path().join("first");
    let second = fixture.path().join("second");
    fs::create_dir_all(first.join("folder")).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(first.join("file"), "contents").unwrap();
    let (view, cx, first_id, second_id) = open_workspaces(cx, &runtime, &first, &second, true);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.tabs.get_mut(first_id).unwrap().file_view = FileView::Icons;
            cx.notify();
        })
    });
    cx.run_until_parked();

    click(cx, "entry-1-0", Modifiers::none());
    click(cx, "entry-1-1", Modifiers::secondary_key());
    drag(cx, "entry-1-1", "files-2", true);
    wait_for(cx, &view, |shell| {
        shell
            .files
            .status(second_id)
            .is_some_and(|status| status.contains("2 of 2 items"))
    });
    assert!(second.join("folder").is_dir());
    assert_eq!(fs::read_to_string(second.join("file")).unwrap(), "contents");
    cx.cx.read(|cx| {
        for id in [first_id, second_id] {
            let log = view.read(cx).files.log(id).unwrap();
            for name in ["folder", "file"] {
                let destination = second.join(name).display().to_string();
                assert!(log.entries.iter().any(|entry| {
                    entry.message.starts_with("Copied to") && entry.message.contains(&destination)
                }));
            }
        }
    });

    click(cx, "files-1", Modifiers::none());
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx)
                .tabs
                .get(first_id)
                .unwrap()
                .explorer
                .selection_count(),
            0
        );
    });
    cx.simulate_keystrokes("cmd-a cmd-backspace");
    assert!(cx.debug_bounds("Move 2 items to Trash?").is_some());
    assert_confirmation_fits(cx);
    cx.simulate_keystrokes("escape");
    assert!(first.join("folder").is_dir());
    assert!(first.join("file").is_file());

    cx.simulate_keystrokes("cmd-backspace");
    assert!(cx.cx.read(|cx| view.read(cx).files.dialog_open()));
    // Exercise both submitted items without requiring access to the system Trash.
    fs::remove_dir(first.join("folder")).unwrap();
    fs::remove_file(first.join("file")).unwrap();
    cx.simulate_keystrokes("enter");
    wait_for(cx, &view, |shell| {
        shell.files.status(first_id).is_some_and(|status| {
            status.starts_with("Moving to Trash failed for 2 items")
                && status.contains("Refresh and select again")
                && status.contains("Logs")
                && !status.contains("inspect item for Trash")
        })
    });
    cx.cx.read(|cx| {
        let entries = &view.read(cx).files.log(first_id).unwrap().entries;
        for name in ["folder", "file"] {
            assert!(
                entries
                    .iter()
                    .any(|line| line.message.contains("inspect item for Trash")
                        && line.message.contains(first.join(name).to_str().unwrap()))
            );
        }
    });
}

#[gpui::test]
fn delete_actions_fit_in_a_short_window(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    for i in 0..20 {
        fs::write(root.path().join(format!("item-{i}")), []).unwrap();
    }
    let (_view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), empty.path(), false);
    click(cx, "entry-1-0", Modifiers::none());
    cx.simulate_keystrokes("cmd-a cmd-backspace");
    assert_confirmation_fits(cx);
    cx.simulate_resize(size(px(240.), px(420.)));
    cx.run_until_parked();
    assert_confirmation_fits(cx);
    cx.simulate_resize(size(px(500.), px(210.)));
    cx.run_until_parked();
    assert_confirmation_fits(cx);
    assert!(cx.debug_bounds("file-dialog").unwrap().bottom() <= px(210.));
    cx.simulate_keystrokes("escape");
}

#[gpui::test]
fn large_folder_only_loads_more_near_the_viewport(cx: &mut TestAppContext) {
    use electro_goose::file_operations::PAGE_SIZE;
    let runtime = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let total = PAGE_SIZE * 3 + 5;
    for i in 0..total {
        fs::write(root.path().join(format!("item-{i:04}")), []).unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), empty.path(), true);
    let state = |shell: &ExplorerShell| shell.tabs.get(id).unwrap().explorer.loaded_count();
    assert_eq!(cx.cx.read(|cx| state(view.read(cx))), PAGE_SIZE);
    assert!(cx.debug_bounds("entry-1-150").is_none());
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let scroll = &shell.file_scrolls[&id];
            scroll.set_offset(point(px(0.), -scroll.max_offset().height));
            cx.notify();
        })
    });
    wait_for(cx, &view, |shell| state(shell) == PAGE_SIZE * 2);
    assert!(cx.debug_bounds("entry-1-191").is_some());
    cx.dispatch_action(SelectAllFiles);
    wait_for(cx, &view, |shell| {
        shell.tabs.get(id).unwrap().explorer.selection_count() == total
    });
}

#[gpui::test]
fn settings_preview_cancel_and_save(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    let (file, _) = SettingsFile::open(path).unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, path, path, false);
    cx.update(|_, cx| view.update(cx, |shell, _| shell.settings_file = Some(file)));
    cx.simulate_keystrokes("cmd-, right");
    cx.cx.read(|cx| {
        let page = view.read(cx).preferences.as_ref().unwrap();
        assert_eq!(page.draft.theme, electro_goose::settings::Appearance::Dark);
    });
    cx.simulate_keystrokes("escape");
    cx.cx
        .read(|cx| assert!(view.read(cx).preferences.is_none()));
    assert_eq!(Settings::load(path).unwrap(), Settings::default());
    cx.simulate_keystrokes("cmd-shift-p s e t t i n g s enter");
    cx.simulate_resize(size(px(480.), px(360.)));
    cx.simulate_keystrokes("down down right down down space");
    cx.simulate_keystrokes("down down down down down down right");
    cx.run_until_parked();
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx)
                .preferences
                .as_ref()
                .unwrap()
                .draft
                .sftp_upload_batch_size,
            6
        );
    });
    click(cx, "SFTP upload batch size-2", Modifiers::none());
    let save = cx.debug_bounds("save-settings").unwrap();
    assert!(save.bottom() <= px(360.));
    cx.simulate_click(save.center(), Modifiers::none());
    wait_for(cx, &view, |shell| shell.preferences.is_none());
    let saved = Settings::load(path).unwrap();
    assert_eq!(saved.font_size, electro_goose::settings::FontSize::Large);
    assert!(saved.show_hidden_files);
    assert_eq!(saved.sftp_upload_batch_size, 3);
    cx.cx
        .read(|cx| assert!(!view.read(cx).tabs.active().unwrap().explorer.show_hidden));
    cx.simulate_keystrokes("cmd-t");
    cx.cx
        .read(|cx| assert!(view.read(cx).tabs.active().unwrap().explorer.show_hidden));
}

#[gpui::test]
fn workspace_logs_toggle_independently(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let second = fixture.path().join("second");
    fs::create_dir(&second).unwrap();
    let (view, cx, first_id, second_id) =
        open_workspaces(cx, &runtime, fixture.path(), &second, true);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.file_message(second_id, "long operation ".repeat(100), cx);
        })
    });
    cx.run_until_parked();
    for (logs, terminal) in [("logs-1", "terminal-1"), ("logs-2", "terminal-2")] {
        assert!(center(cx, logs).x < center(cx, terminal).x);
        click(cx, logs, Modifiers::none());
        cx.run_until_parked();
    }
    assert!(cx.debug_bounds("activity-1").is_some());
    assert!(cx.debug_bounds("activity-2").is_some());
    let time = cx.debug_bounds("log-time-2-0").unwrap();
    let message = cx.debug_bounds("log-message-2-0").unwrap();
    assert!(time.right() < message.left());
    assert_eq!(time.top(), message.top());
    assert!(time.size.height < message.size.height);
    click(cx, "logs-1", Modifiers::none());
    cx.run_until_parked();
    cx.cx.read(|cx| {
        let files = &view.read(cx).files;
        let first = files.log(first_id).unwrap();
        let second = files.log(second_id).unwrap();
        assert!(!first.open && second.open);
        assert!(
            !first
                .entries
                .iter()
                .any(|e| e.message.contains("long operation"))
        );
        assert!(second.entries[0].message.contains("long operation"));
    });

    fs::remove_dir(&second).unwrap();
    click(cx, "terminal-2", Modifiers::none());
    wait_for(cx, &view, |shell| {
        shell.files.log(second_id).unwrap().entries[0]
            .message
            .starts_with("Could not open terminal")
    });
}

pub(super) fn drag_panel_top(cx: &mut VisualTestContext, selector: &'static str, dy: f32) {
    let panel = cx.debug_bounds(selector).unwrap();
    let start = point(panel.center().x, panel.top());
    let end = start + point(px(0.), px(dy));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn workspace_panel_heights_follow_the_drag_and_stay_with_the_tab(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, dir.path(), dir.path(), true);
    cx.simulate_resize(size(px(1200.), px(900.)));
    for button in ["logs-2", "logs-1", "terminal-1"] {
        click(cx, button, Modifiers::none());
    }
    let terminal = cx.debug_bounds("terminal-panel-1").unwrap();
    let log = cx.debug_bounds("activity-1").unwrap();
    let other = cx.debug_bounds("activity-2").unwrap();
    let (rows, cols) = cx.cx.read(|cx| view.read(cx).terminals[&id].size());
    drag_panel_top(cx, "terminal-panel-1", -45.);
    let taller = cx.debug_bounds("terminal-panel-1").unwrap();
    assert_eq!(taller.size.height, terminal.size.height + px(45.));
    assert_eq!(cx.debug_bounds("activity-1").unwrap(), log);
    cx.update(|window, cx| {
        let term = &view.read(cx).terminals[&id];
        assert!(term.focus.is_focused(window));
        assert!(term.size().0 > rows);
        assert_eq!(term.size().1, cols);
    });

    drag_panel_top(cx, "activity-1", 32.);
    let shorter = cx.debug_bounds("activity-1").unwrap();
    assert_eq!(shorter.size.height, log.size.height - px(32.));
    assert_eq!(
        cx.debug_bounds("terminal-panel-1").unwrap().size,
        taller.size
    );
    assert_eq!(cx.debug_bounds("activity-2").unwrap(), other);
    for _ in 0..2 {
        click(cx, "logs-1", Modifiers::none());
    }
    assert_eq!(cx.debug_bounds("activity-1").unwrap(), shorter);

    cx.simulate_resize(size(px(900.), px(360.)));
    cx.run_until_parked();
    let compact = cx.debug_bounds("terminal-panel-1").unwrap();
    assert!(compact.top() > cx.debug_bounds("group-tabs-1").unwrap().bottom() + px(60.));
    assert!(cx.debug_bounds("terminal-1").unwrap().bottom() <= px(360.));
    drag_panel_top(cx, "terminal-panel-1", 24.);
    assert_eq!(
        cx.debug_bounds("terminal-panel-1").unwrap().size.height,
        compact.size.height - px(24.)
    );
    drag_panel_top(cx, "activity-1", -200.);
    assert_eq!(
        cx.debug_bounds("terminal-panel-1").unwrap().size.height,
        px(90.)
    );
    cx.cx
        .read(|cx| assert!(view.read(cx).terminals[&id].size().0 >= 2));
    drag_panel_top(cx, "activity-1", 200.);
    assert_eq!(cx.debug_bounds("activity-1").unwrap().size.height, px(72.));
    click(cx, "close-terminal-1", Modifiers::none());
    cx.run_until_parked();
    cx.cx
        .read(|cx| assert!(!view.read(cx).terminals.contains_key(&id)));
}

#[gpui::test]
fn operations_panel_resizes_around_its_center(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, dir.path(), dir.path(), false);
    click(cx, "operations-1", Modifiers::none());
    let initial = cx.debug_bounds("operations-panel").unwrap();
    drag_panel_top(cx, "operations-panel", -50.);
    let resized = cx.debug_bounds("operations-panel").unwrap();
    assert_eq!(resized.center(), initial.center());
    assert_eq!(resized.top(), initial.top() - px(50.));
    cx.simulate_keystrokes("escape");
    cx.cx.read(|cx| assert!(!view.read(cx).operations.open()));
    click(cx, "operations-1", Modifiers::none());
    let close = center(cx, "close-operations");
    cx.simulate_mouse_down(close, MouseButton::Left, Modifiers::none());
    cx.cx.read(|cx| assert!(view.read(cx).operations.open()));
    cx.simulate_mouse_up(close, MouseButton::Left, Modifiers::none());
    cx.cx.read(|cx| assert!(!view.read(cx).operations.open()));
}

#[gpui::test]
fn terminal_runs_in_workspace_and_survives_toggle(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let second = fixture.path().join("second");
    fs::create_dir(&second).unwrap();
    fs::write(second.join("egfixture"), b"").unwrap();
    let (view, cx, _, id) = open_workspaces(cx, &runtime, fixture.path(), &second, true);
    click(cx, "terminal-2", Modifiers::none());
    cx.run_until_parked();
    assert!(cx.debug_bounds("terminal-panel-2").is_some());
    assert!(cx.debug_bounds("terminal-panel-1").is_none());
    cx.simulate_keystrokes("l s enter");
    wait_for(cx, &view, |shell| {
        shell
            .terminals
            .get(&id)
            .is_some_and(|term| term.contents().contains("egfixture"))
    });
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(!view.read(cx).terminals[&id].open));
    click(cx, "terminal-2", Modifiers::none());
    cx.run_until_parked();
    cx.cx.read(|cx| {
        assert!(
            view.read(cx).terminals[&id]
                .contents()
                .contains("egfixture")
        )
    });
    click(cx, "close-terminal-2", Modifiers::none());
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(view.read(cx).terminals.is_empty()));
}

#[gpui::test]
fn terminal_exit_restores_workspace_shortcuts(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, fixture.path(), fixture.path(), true);
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(view.read(cx).terminals[&id].open));
    cx.simulate_keystrokes("e x i t enter");
    wait_for(cx, &view, |shell| !shell.terminals.contains_key(&id));
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(view.read(cx).terminals[&id].open));
    cx.simulate_keystrokes("cmd-w");
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(view.read(cx).terminals.is_empty()));
}

#[gpui::test]
fn address_editing_discards_on_blur_and_navigates_on_enter(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("new folder");
    fs::create_dir(&child).unwrap();
    let (view, cx, first, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|window, _| window.activate_window());
    let bar = cx.debug_bounds("breadcrumbs-1").unwrap();
    let position = point(bar.right() - px(3.), bar.center().y);
    cx.simulate_click(position, Modifiers::none());
    assert!(cx.debug_bounds("address-input").is_some());
    cx.update(|window, cx| view.read(cx).focus.focus(window));
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(view.read(cx).address.is_none()));
    cx.simulate_click(position, Modifiers::none());
    cx.simulate_input("discard");
    click(cx, "files-1", Modifiers::none());
    assert!(cx.debug_bounds("breadcrumbs-1").is_some());
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).tabs.get(first).unwrap().explorer.path,
            root.path()
        )
    });
    cx.simulate_click(position, Modifiers::none());
    cx.simulate_keystrokes("escape");
    cx.cx.read(|cx| assert!(view.read(cx).address.is_none()));
    assert!(cx.debug_bounds("breadcrumbs-1").is_some());
    cx.simulate_click(position, Modifiers::none());
    assert!(cx.debug_bounds("address-input").is_some());
    cx.simulate_input("new folder");
    cx.simulate_keystrokes("enter");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).tabs.get(first).unwrap().explorer.path, child));
    assert!(cx.debug_bounds("breadcrumbs-1").is_some());
}

#[gpui::test]
fn workspace_intersection_drags_all_three_dividers_without_snapping(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let (view, cx, left, right) =
        open_workspaces(cx, &runtime, fixture.path(), fixture.path(), true);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            for id in [left, right] {
                let group = shell.tabs.get(id).unwrap().group();
                let bottom = shell.tabs.open_docked(group, DockEdge::Bottom).unwrap();
                shell.tabs.get_mut(bottom).unwrap().explorer.path = fixture.path().to_owned();
            }
            cx.notify();
        })
    });
    cx.run_until_parked();
    let corner = |cx: &mut VisualTestContext| {
        let left = cx.debug_bounds("group-tabs-3").unwrap();
        let right = cx.debug_bounds("group-tabs-4").unwrap();
        assert_eq!(left.top(), right.top());
        point(left.right(), left.top())
    };
    let before = corner(cx);
    let start = before + point(px(7.), px(-7.));
    let delta = point(px(44.), px(28.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(start + delta, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(start + delta, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(corner(cx), before + delta);

    let start = corner(cx) + point(px(0.), px(-32.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(start + delta, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(start + delta, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(corner(cx), before + delta + point(delta.x, px(0.)));
}

#[gpui::test]
fn ux_overview_find_and_compare_photos(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for name in ["sun.png", "moon.png"] {
        image::RgbaImage::new(32, 32)
            .save(root.path().join(name))
            .unwrap();
    }
    let (view, cx, first, second) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("s u n");
    cx.cx.read(|cx| {
        assert!(
            view.read(cx)
                .tabs
                .get(first)
                .unwrap()
                .explorer
                .is_selected(&root.path().join("sun.png"))
        )
    });
    cx.simulate_keystrokes("space");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).ux.look, Some(first)));
    cx.simulate_keystrokes("left");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.ux.look_path, Some(root.path().join("moon.png")));
        assert!(
            shell
                .tabs
                .get(first)
                .unwrap()
                .explorer
                .is_selected(&root.path().join("sun.png"))
        );
    });
    cx.simulate_keystrokes("escape cmd-a space");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.ux.look, Some(first));
        assert_eq!(shell.tabs.get(first).unwrap().explorer.selection_count(), 2);
    });
    cx.simulate_keystrokes("space cmd-shift-o down enter");
    cx.cx
        .read(|cx| assert_eq!(view.read(cx).tabs.active_id(), Some(second)));
}

#[gpui::test]
fn ux_overview_restores_when_every_workspace_is_minimized(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (view, cx, first, second) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.tabs.minimize(first);
            shell.tabs.minimize(second);
            assert_eq!(shell.tabs.active_id(), None);
            cx.notify();
        })
    });
    cx.simulate_keystrokes("cmd-shift-o down enter");
    cx.cx.read(|cx| {
        let tabs = &view.read(cx).tabs;
        assert_eq!(tabs.active_id(), Some(second));
        assert!(tabs.get(first).unwrap().is_minimized());
        assert!(!tabs.get(second).unwrap().is_minimized());
    });
}

#[gpui::test]
fn ux_palette_shelf_keeps_originals(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    fs::write(root.path().join("paper.txt"), "paper").unwrap();
    let (view, cx, _, second) = open_workspaces(cx, &runtime, root.path(), dest.path(), false);
    cx.simulate_keystrokes("cmd-a cmd-shift-p a d d space s e l enter");
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.tabs.activate(second);
            cx.notify();
        })
    });
    cx.simulate_keystrokes("cmd-shift-p c o p y space s h e l f enter");
    cx.cx.simulate_prompt_answer("Copy");
    wait_for_item(cx, &view, second, "paper.txt");
    assert_eq!(fs::read(root.path().join("paper.txt")).unwrap(), b"paper");
    assert_eq!(fs::read(dest.path().join("paper.txt")).unwrap(), b"paper");
}

#[gpui::test]
fn ux_spring_navigation_cancels_without_mutating(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(root.path().join("one"), "one").unwrap();
    let (view, cx, first, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    let over = center(cx, "entry-target-1-0");
    start_drag(cx, "entry-target-1-1");
    cx.simulate_mouse_move(over, MouseButton::Left, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(850));
    wait_for(cx, &view, |s| {
        s.tabs.get(first).unwrap().explorer.path == folder
    });
    cx.simulate_keystrokes("escape");
    wait_for(cx, &view, |s| {
        s.tabs.get(first).unwrap().explorer.path == root.path()
    });
    assert!(root.path().join("one").exists());
    assert!(!folder.join("one").exists());
}

#[gpui::test]
fn ux_folder_cover_requires_opt_in_and_ignores_hidden_photos(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("album");
    fs::create_dir(&folder).unwrap();
    let photo = image::RgbaImage::new(32, 32);
    photo.save(folder.join(".hidden.png")).unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.tabs.get_mut(id).unwrap().file_view = FileView::Icons;
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("folder-cover").is_none());
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let mut settings = shell.tabs.settings();
            settings.folder_covers = true;
            shell.tabs.set_defaults(settings);
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("folder-cover").is_none());
    photo.save(folder.join("cover.png")).unwrap();
    cx.update(|_, cx| view.update(cx, |shell, cx| shell.load_directory(id, None, cx)));
    wait_for(cx, &view, |s| {
        matches!(
            s.tabs.get(id).unwrap().explorer.listing,
            Listing::Ready { .. }
        )
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("folder-cover").is_some());
}

#[gpui::test]
fn quick_look_keeps_nonzero_list_scroll_and_selection(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for i in 0..70 {
        fs::write(root.path().join(format!("a{i:03}.txt")), "a").unwrap();
    }
    for name in ["z1.png", "z2.png"] {
        image::RgbaImage::new(12, 12)
            .save(root.path().join(name))
            .unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("z 1");
    let before = cx.cx.read(|cx| view.read(cx).file_scrolls[&id].offset());
    assert!(before.y < px(0.));
    cx.simulate_keystrokes("space right");
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).ux.look_path.as_deref(),
            Some(root.path().join("z2.png").as_path())
        )
    });
    cx.simulate_keystrokes("escape");
    cx.cx.read(|cx| {
        let s = view.read(cx);
        assert!(
            s.tabs
                .get(id)
                .unwrap()
                .explorer
                .is_selected(&root.path().join("z1.png"))
        );
        assert_eq!(before, s.file_scrolls[&id].offset());
    });
}
#[gpui::test]
fn drag_hover_on_ancestor_opens_parent(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let sub = root.path().join("sub");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("one"), "one").unwrap();
    let (view, cx, first, _) = open_workspaces(cx, &runtime, &sub, &sub, false);
    cx.simulate_resize(gpui::size(px(1800.), px(700.)));
    let over = center(
        cx,
        format!("breadcrumb-1-{}", root.path().components().count() - 1).leak(),
    );
    start_drag(cx, "entry-target-1-0");
    cx.simulate_mouse_move(over, MouseButton::Left, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(1100));
    cx.run_until_parked();
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).tabs.get(first).unwrap().explorer.path,
            root.path()
        )
    });
}
#[gpui::test]
fn invalid_drop_restores_spring_origin(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(root.path().join("one"), "one").unwrap();
    let (view, cx, first, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    let over = center(cx, "entry-target-1-0");
    start_drag(cx, "entry-target-1-1");
    cx.simulate_mouse_move(over, MouseButton::Left, Modifiers::none());
    cx.executor().advance_clock(Duration::from_millis(850));
    wait_for(cx, &view, |s| {
        let t = s.tabs.get(first).unwrap();
        t.explorer.path == folder && matches!(t.explorer.listing, Listing::Ready { .. })
    });
    let end = center(cx, "new-tab-1");
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(root.path().join("one").exists());
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).tabs.get(first).unwrap().explorer.path,
            root.path()
        )
    });
}

#[gpui::test]
fn docking_preview_is_half_width_with_a_stable_edge_target(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (_view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    let before = cx.debug_bounds("zone-left-1").unwrap();
    let width = cx.debug_bounds("files-1").unwrap().size.width;
    let start = center(cx, "tab-1");
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        start + point(px(-10.), px(6.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(cx.cx.read(|cx| cx.has_active_drag()));
    for _ in 0..3 {
        cx.simulate_mouse_move(before.center(), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }
    assert_eq!(before, cx.debug_bounds("zone-left-1").unwrap());
    let hovered = cx.debug_bounds("dock-preview-left-1").unwrap();
    assert_eq!(
        hovered.size.width,
        width / 2.0,
        "before={before:?} on drag={hovered:?}"
    );
}
#[gpui::test]
fn returning_to_parent_restores_offset_and_folder(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for i in 0..60 {
        fs::create_dir(root.path().join(format!("folder-{i:03}"))).unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("0 5 2");
    let before = cx.cx.read(|cx| view.read(cx).file_scrolls[&id].offset());
    assert!(before.y < px(0.));
    for path in [root.path().join("folder-052"), root.path().to_owned()] {
        cx.update(|_, cx| view.update(cx, |s, cx| s.navigate(id, path.clone(), cx)));
        wait_for(cx, &view, |s| {
            matches!(
                s.tabs.get(id).unwrap().explorer.listing,
                Listing::Ready { .. }
            )
        });
    }
    cx.cx.read(|cx| {
        let s = view.read(cx);
        assert!(
            s.tabs
                .get(id)
                .unwrap()
                .explorer
                .is_selected(&root.path().join("folder-052"))
        );
        assert_eq!(before, s.file_scrolls[&id].offset());
    });
}

#[gpui::test]
fn consecutive_selected_rows_touch(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        fs::write(root.path().join(name), "item").unwrap();
    }
    let (_view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-a");
    let a = cx.debug_bounds("entry-1-0").unwrap();
    let b = cx.debug_bounds("entry-1-1").unwrap();
    let c = cx.debug_bounds("entry-1-2").unwrap();
    assert_eq!(a.bottom(), b.top());
    assert_eq!(b.bottom(), c.top());
}
#[gpui::test]
fn type_to_find_tracks_current_match(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for name in ["vac_a", "vac_b", "vac_c"] {
        fs::write(root.path().join(name), "item").unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("v a c down");
    cx.cx.read(|cx| {
        let s = view.read(cx);
        assert!(
            s.tabs
                .get(id)
                .unwrap()
                .explorer
                .is_selected(&root.path().join("vac_b"))
        );
        let status = &s.ux.find.as_ref().unwrap().2;
        assert!(status.contains("2/3"), "actual status {status}");
    });
    cx.executor().advance_clock(Duration::from_millis(1000));
    cx.simulate_keystrokes("up up");
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    cx.cx
        .read(|cx| assert!(view.read(cx).ux.find.as_ref().unwrap().2.contains("3/3")));
    cx.simulate_keystrokes("z");
    cx.cx
        .read(|cx| assert!(view.read(cx).ux.find.as_ref().unwrap().2.contains("0/0")));
    cx.executor().advance_clock(Duration::from_millis(1600));
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(view.read(cx).ux.find.is_none()));
}

#[gpui::test]
fn overview_preserves_uneven_pane_widths(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (view, cx, a, b) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    let selectors = view.update(cx, |shell, cx| {
        shell.tabs.resize_dock(&[], 0.3);
        cx.notify();
        [a, b].map(|tab| {
            let id = shell.tabs.get(tab).unwrap().group();
            format!("overview-group-{}", id.value()).leak() as &'static str
        })
    });
    cx.simulate_keystrokes("cmd-shift-o");
    cx.run_until_parked();
    let [left, right] = selectors.map(|label| cx.debug_bounds(label).unwrap().size.width);
    assert!(
        (left / (left + right) - 0.3).abs() < 0.03,
        "{left:?} {right:?}"
    );
}

#[gpui::test]
fn modified_and_size_columns_align_with_their_headers(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("folder")).unwrap();
    fs::write(root.path().join("a\nlong-file_v34.txt"), "contents").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.cx.read(|cx| {
        let state = &view.read(cx).tabs.active().unwrap().explorer;
        assert!(
            state
                .visible_entries()
                .all(|entry| entry.modified.is_some())
        );
    });
    for column in ["date", "size"] {
        let header = cx
            .debug_bounds(format!("file-{column}-header-1").leak())
            .unwrap();
        for i in 0..2 {
            let row = cx
                .debug_bounds(format!("file-{column}-1-{i}").leak())
                .unwrap();
            assert_eq!((row.left(), row.right()), (header.left(), header.right()));
        }
    }
    cx.simulate_resize(size(px(410.), px(540.)));
    cx.run_until_parked();
    let name = cx.debug_bounds("file-name-1-1").unwrap();
    let bytes = cx.debug_bounds("file-size-1-1").unwrap();
    assert!(name.size.width > px(160.) && name.right() <= bytes.left());
}

fn wait_for_element(cx: &mut VisualTestContext, selector: &'static str) {
    let timeout = Instant::now() + Duration::from_secs(3);
    loop {
        cx.run_until_parked();
        if cx.debug_bounds(selector).is_some() {
            break;
        }
        assert!(Instant::now() < timeout, "missing element {selector}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn folder_sizes_follow_only_requested_folders_and_survive_view_changes(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("a");
    fs::create_dir_all(first.join("nested")).unwrap();
    fs::write(first.join(".hidden"), "abc").unwrap();
    fs::write(first.join("nested/file"), "text").unwrap();
    std::os::unix::fs::symlink(root.path(), first.join("loop")).unwrap();
    fs::create_dir(root.path().join("b")).unwrap();
    fs::create_dir(root.path().join("c")).unwrap();
    fs::write(root.path().join("file"), "data").unwrap();
    let (view, cx, id, other) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    right_click(cx, "entry-target-1-3");
    assert!(cx.debug_bounds("menu-Calculate Folder Size").is_none());
    assert!(cx.debug_bounds("menu-Calculate All Folder Sizes").is_none());
    cx.simulate_keystrokes("escape");
    right_click(cx, "entry-target-1-0");
    click(cx, "menu-Calculate Folder Size", Modifiers::none());
    wait_for_element(cx, "folder-size-1-0-7 B");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(!shell.files.dialog_open());
        assert!(shell.ux.folder_size(id, 1).is_none());
        assert!(shell.ux.folder_size(id, 2).is_none());
        assert!(shell.ux.folder_size(other, 0).is_none());
    });

    fs::write(first.join("extra"), "more").unwrap();
    let toggle = Modifiers {
        platform: true,
        ..Modifiers::none()
    };
    click(cx, "entry-1-2", toggle);
    click(cx, "entry-1-3", toggle);
    right_click(cx, "entry-target-1-2");
    click(cx, "menu-Calculate Folder Sizes", Modifiers::none());
    wait_for_element(cx, "folder-size-1-0-11 B");
    wait_for_element(cx, "folder-size-1-2-0 B");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.ux.folder_size(id, 1).is_none());
        assert!(shell.ux.folder_size(id, 3).is_none());
        assert_eq!(shell.tabs.get(id).unwrap().explorer.selection_count(), 3);
    });
    cx.simulate_keystrokes("cmd-1");
    wait_for_element(cx, "folder-size-1-0-11 B");
    let tile = cx.debug_bounds("entry-1-0").unwrap();
    let label = cx.debug_bounds("folder-size-1-0-11 B").unwrap();
    assert!(tile.contains(&label.center()));
    cx.simulate_keystrokes("cmd-2");
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell
                .tabs
                .get_mut(id)
                .unwrap()
                .columns
                .toggle(electro_goose::FileColumn::Size);
            cx.notify();
        })
    });
    wait_for_element(cx, "folder-size-1-0-11 B");
    let name_header = cx.debug_bounds("file-name-header-1").unwrap();
    let inline = cx.debug_bounds("folder-size-1-0-11 B").unwrap();
    assert!(inline.left() >= name_header.left() && inline.right() <= name_header.right());
    fs::remove_dir(root.path().join("b")).unwrap();
    right_click(cx, "file-name-1-0");
    click(cx, "menu-Calculate All Folder Sizes", Modifiers::none());
    wait_for_element(cx, "folder-size-1-1-Error");
    wait_for(cx, &view, |shell| {
        matches!(
            shell.ux.folder_size(id, 2),
            Some(ux::FolderSize::Complete(0))
        )
    });
    cx.update(|_, cx| view.update(cx, |shell, cx| shell.load_directory(id, None, cx)));
    wait_for(cx, &view, |shell| shell.ux.folder_size(id, 0).is_none());
}

#[gpui::test]
fn stopping_folder_sizes_discards_pending_work_and_keeps_finished_rows(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        fs::create_dir(root.path().join(name)).unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    right_click(cx, "entry-target-1-0");
    click(cx, "menu-Calculate Folder Size", Modifiers::none());
    wait_for_element(cx, "folder-size-1-0-0 B");

    // Stop before yielding to the worker so the test is independent of disk speed.
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let state = &mut shell.tabs.get_mut(id).unwrap().explorer;
            state.select(&root.path().join("b"), SelectionMode::Replace);
            state.select(&root.path().join("c"), SelectionMode::Toggle);
            let selected = shell.size_request(id, false).unwrap();
            shell.calculate_sizes(id, selected);
            shell.sync_folder_sizes(cx);
            assert!(matches!(
                shell.ux.folder_size(id, 1),
                Some(ux::FolderSize::Counting)
            ));
            assert!(matches!(
                shell.ux.folder_size(id, 2),
                Some(ux::FolderSize::Queued)
            ));
            let stop = shell.size_request(id, true).unwrap();
            assert_eq!(stop.label(), "Stop Calculating Sizes");
            shell.calculate_sizes(id, stop);
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(matches!(
            shell.ux.folder_size(id, 0),
            Some(ux::FolderSize::Complete(0))
        ));
        assert!(shell.ux.folder_size(id, 1).is_none());
        assert!(shell.ux.folder_size(id, 2).is_none());
    });
}

#[gpui::test]
fn all_folder_sizes_include_later_pages(cx: &mut TestAppContext) {
    use electro_goose::file_operations::PAGE_SIZE;
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for i in 0..=PAGE_SIZE {
        fs::create_dir(root.path().join(format!("dir-{i:03}"))).unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    assert!(
        cx.cx
            .read(|cx| view.read(cx).tabs.get(id).unwrap().explorer.partial())
    );
    right_click(cx, "file-size-1-0");
    click(cx, "menu-Calculate All Folder Sizes", Modifiers::none());
    wait_for_element(cx, "folder-size-1-0-0 B");
    // Tokio scans one folder at a time. Pump GPUI between completions and
    // bound the time without progress, independent of the page size.
    for index in 0..=PAGE_SIZE {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            cx.run_until_parked();
            let size = cx.cx.read(|cx| view.read(cx).ux.folder_size(id, index));
            match size {
                Some(ux::FolderSize::Complete(0)) => break,
                None | Some(ux::FolderSize::Queued | ux::FolderSize::Counting)
                    if Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(1));
                }
                _ => panic!("expected 0 bytes for folder {index}, got {size:?}"),
            }
        }
    }
}

#[gpui::test]
fn folder_info_scans_only_on_request_and_keeps_actions_visible(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("folder");
    fs::create_dir_all(folder.join("nested")).unwrap();
    fs::write(folder.join("direct"), "abc").unwrap();
    fs::write(folder.join("nested/file"), "text").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    right_click(cx, "entry-target-1-0");
    click(cx, "menu-Get Info", Modifiers::none());
    wait_for_element(cx, "info-Size-3 bytes");
    assert!(cx.debug_bounds("info-Contents-1 file · 1 folder").is_some());
    click(cx, "info-scan", Modifiers::none());
    wait_for_element(cx, "info-Size-7 bytes");
    assert!(
        cx.debug_bounds("info-Contents-2 files · 1 folder")
            .is_some()
    );
    cx.simulate_resize(size(px(360.), px(235.)));
    cx.run_until_parked();
    let panel = cx.debug_bounds("info-dialog").unwrap();
    for selector in ["info-close", "info-scan"] {
        let bounds = cx.debug_bounds(selector).unwrap();
        assert!(panel.contains(&bounds.center()));
        assert!(bounds.bottom() <= px(235.));
    }
    click(cx, "info-scan", Modifiers::none());
    wait_for_element(cx, "info-Size-3 bytes");
    click(cx, "info-close", Modifiers::none());
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(!view.read(cx).files.dialog_open()));
}

#[gpui::test]
fn file_info_targets_clicked_item_and_handles_disappearing_files(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("first"), "a").unwrap();
    fs::write(root.path().join("second"), "bb").unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    click(cx, "entry-1-0", Modifiers::none());
    cx.simulate_keystrokes("cmd-a");
    right_click(cx, "entry-target-1-1");
    cx.simulate_keystrokes("up enter");
    wait_for_element(cx, "info-Size-2 bytes");
    assert!(cx.debug_bounds("info-Name-second").is_some());
    assert!(cx.debug_bounds("info-scan").is_none());
    cx.simulate_keystrokes("escape");
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx)
                .tabs
                .get(id)
                .unwrap()
                .explorer
                .selection_count(),
            2
        )
    });
    click(cx, "entry-1-0", Modifiers::none());
    cx.simulate_keystrokes("cmd-i");
    wait_for_element(cx, "info-Size-1 byte");
    cx.simulate_keystrokes("enter");
    fs::remove_file(root.path().join("first")).unwrap();
    cx.simulate_keystrokes("cmd-i");
    wait_for_element(cx, "info-error");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(!view.read(cx).files.dialog_open()));
}

#[gpui::test]
fn column_menu_toggles_metadata_without_changing_selection(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sample.txt");
    fs::write(&path, "contents").unwrap();
    let (view, cx, first, second) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    click(cx, "entry-1-0", Modifiers::none());
    right_click(cx, "file-size-header-1");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.column_menu.is_some());
        assert!(!shell.files.menu_open());
    });
    for key in ["rights", "owner", "group", "size"] {
        click(cx, format!("column-toggle-{key}").leak(), Modifiers::none());
    }
    cx.run_until_parked();
    for key in ["rights", "owner", "group"] {
        let header = cx
            .debug_bounds(format!("file-{key}-header-1").leak())
            .unwrap();
        let cell = cx.debug_bounds(format!("file-{key}-1-0").leak()).unwrap();
        assert_eq!((cell.left(), cell.right()), (header.left(), header.right()));
    }
    cx.simulate_keystrokes("down enter escape");
    cx.run_until_parked();
    cx.cx.read(|cx| {
        use electro_goose::FileColumn::*;
        let shell = view.read(cx);
        assert!(shell.column_menu.is_none());
        let tab = shell.tabs.get(first).unwrap();
        assert!(tab.explorer.is_selected(&path));
        assert_eq!(
            tab.columns.visible().map(|(c, _)| c).collect::<Vec<_>>(),
            [Name, Rights, Owner, Group]
        );
        assert_eq!(shell.tabs.get(second).unwrap().columns, Default::default());
    });
    right_click(cx, "entry-target-1-0");
    assert!(cx.cx.read(|cx| view.read(cx).files.menu_open()));
}

#[gpui::test]
fn column_drag_snaps_to_header_edges_and_dividers_resize_cells(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("sample.txt");
    fs::write(&path, "contents").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    click(cx, "entry-1-0", Modifiers::none());
    let mouse = MouseButton::Left;
    let modifiers = Modifiers::none();
    let name = cx.debug_bounds("file-name-header-1").unwrap();
    let end = point(name.left() + px(5.), name.center().y);
    start_drag(cx, "file-size-header-1");
    cx.simulate_mouse_move(end, mouse, modifiers);
    cx.simulate_mouse_up(end, mouse, modifiers);
    cx.run_until_parked();
    let size = cx.debug_bounds("file-size-header-1").unwrap();
    assert_eq!(size.left(), name.left());
    assert_eq!(
        size.right(),
        cx.debug_bounds("file-name-header-1").unwrap().left()
    );
    let divider = center(cx, "divider-size-1");
    start_drag(cx, "divider-size-1");
    let end = divider + point(px(50.), px(0.));
    cx.simulate_mouse_move(end, mouse, modifiers);
    cx.simulate_mouse_up(end, mouse, modifiers);
    cx.run_until_parked();
    let resized = cx.debug_bounds("file-size-header-1").unwrap();
    assert_eq!(resized.size.width, size.size.width + px(50.));
    let row = cx.debug_bounds("file-size-1-0").unwrap();
    assert_eq!((row.left(), row.right()), (resized.left(), resized.right()));

    drag(cx, "file-date-header-1", "divider-size-1", false);
    cx.run_until_parked();
    let date = cx.debug_bounds("file-date-header-1").unwrap();
    assert_eq!(date.left(), resized.right());
    assert_eq!(
        date.right(),
        cx.debug_bounds("file-name-header-1").unwrap().left()
    );
    right_click(cx, "divider-size-1");
    assert!(cx.cx.read(|cx| view.read(cx).column_menu.is_some()));
    assert!(cx.cx.read(|cx| {
        view.read(cx)
            .tabs
            .active()
            .unwrap()
            .explorer
            .is_selected(&path)
    }));
}

#[gpui::test]
fn archive_menu_quick_actions_and_options(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("note.txt"), "contents").unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    right_click(cx, "entry-target-1-0");
    assert!(cx.debug_bounds("menu-Uncompress").is_none());
    click(cx, "menu-Compress File", Modifiers::none());
    wait_for_item(cx, &view, id, "note.txt.zip");
    right_click(cx, "entry-target-1-1");
    click(cx, "menu-Uncompress", Modifiers::none());
    wait_for_item(cx, &view, id, "note.txt (extracted)");
    assert_eq!(
        fs::read(root.path().join("note.txt (extracted)/note.txt")).unwrap(),
        b"contents"
    );

    right_click(cx, "entry-target-1-0");
    assert!(cx.debug_bounds("menu-Compress Folder").is_some());
    click(cx, "menu-Compress As", Modifiers::none());
    click(cx, "menu-TAR.GZ…", Modifiers::none());
    assert!(cx.debug_bounds("archive-password").is_none());
    click(cx, "archive-deflate", Modifiers::none());
    assert!(cx.debug_bounds("archive-password").is_some());
    click(cx, "archive-gzip", Modifiers::none());
    click(cx, "archive-name", Modifiers::none());
    cx.simulate_keystrokes("cmd-a x");
    click(cx, "confirm-archive", Modifiers::none());
    wait_for_item(cx, &view, id, "x.tar.gz");
}

#[gpui::test]
fn archive_context_respects_selection_and_protects_password_on_format_change(
    cx: &mut TestAppContext,
) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("folder.zip")).unwrap();
    fs::write(root.path().join("item.TGZ"), "invalid").unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);

    right_click(cx, "entry-target-1-0");
    assert!(cx.debug_bounds("menu-Compress Folder").is_some());
    assert!(cx.debug_bounds("menu-Uncompress").is_none());
    cx.simulate_keystrokes("escape");
    right_click(cx, "entry-target-1-1");
    assert!(cx.debug_bounds("menu-Uncompress").is_some());
    cx.simulate_keystrokes("escape");
    click(cx, "entry-1-0", Modifiers::none());
    cx.simulate_keystrokes("cmd-a");
    right_click(cx, "entry-target-1-1");
    assert_eq!(
        cx.cx.read(|cx| view
            .read(cx)
            .tabs
            .get(id)
            .unwrap()
            .explorer
            .selection_count()),
        2
    );
    assert!(cx.debug_bounds("menu-Compress Selection").is_some());
    cx.simulate_keystrokes("up up right enter");
    click(cx, "archive-password", Modifiers::none());
    cx.simulate_keystrokes("t e s t");
    click(cx, "archive-gzip", Modifiers::none());
    assert!(cx.debug_bounds("archive-error").is_some());
    cx.simulate_keystrokes("escape");
    assert!(!root.path().join("Archive.zip").exists());
    right_click(cx, "entry-target-1-1");
    click(cx, "menu-Compress Selection", Modifiers::none());
    wait_for_item(cx, &view, id, "Archive.zip");
    let zip =
        zip::ZipArchive::new(fs::File::open(root.path().join("Archive.zip")).unwrap()).unwrap();
    assert_eq!(zip.len(), 2);
    assert!(zip.index_for_name("folder.zip/").is_some());
    assert!(zip.index_for_name("item.TGZ").is_some());
}

#[gpui::test]
fn shortcuts_folder_history_ranges_views_and_context_menu(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("folder");
    fs::create_dir(&child).unwrap();
    for name in ["a", "b", ".hidden"] {
        fs::write(root.path().join(name), []).unwrap();
    }
    let (view, cx, id, other) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    let at = |s: &ExplorerShell, path: &Path| {
        let e = &s.tabs.get(id).unwrap().explorer;
        e.path == path && matches!(e.listing, Listing::Ready { .. })
    };
    cx.simulate_keystrokes("home enter");
    wait_for(cx, &view, |s| at(s, &child));
    cx.simulate_keystrokes("cmd-[");
    wait_for(cx, &view, |s| at(s, root.path()));
    cx.simulate_keystrokes("cmd-]");
    wait_for(cx, &view, |s| at(s, &child));
    cx.simulate_keystrokes("cmd-up");
    wait_for(cx, &view, |s| at(s, root.path()));
    cx.simulate_keystrokes("home shift-down shift-down shift-up shift-f10");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.files.menu_open());
        assert_eq!(shell.tabs.active().unwrap().explorer.selection_count(), 2);
    });
    cx.simulate_keystrokes("escape end shift-home");
    assert_eq!(
        cx.cx.read(|cx| view
            .read(cx)
            .tabs
            .active()
            .unwrap()
            .explorer
            .selection_count()),
        3
    );
    cx.simulate_keystrokes("cmd-1 cmd-> cmd-shift-y cmd-j");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.operations.open());
        let current = shell.tabs.active().unwrap();
        assert!(current.explorer.show_hidden && current.preview_visible);
        assert_eq!(current.file_view, FileView::Icons);
        assert_eq!(shell.tabs.get(other).unwrap().file_view, FileView::List);
    });
    cx.simulate_keystrokes("escape cmd-2 cmd-shift-.");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(!shell.operations.open());
        let current = shell.tabs.active().unwrap();
        assert!(!current.explorer.show_hidden);
        assert_eq!(current.file_view, FileView::List);
    });
}

#[gpui::test]
fn shortcuts_palette_searches_live_keys_and_uses_the_same_copy_path(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    fs::write(root.path().join("file"), "sample").unwrap();
    let (view, cx, _, other) = open_workspaces(cx, &runtime, root.path(), dest.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell
                .shortcuts
                .assign(
                    Command::CopyWorkspace,
                    &gpui::Keystroke::parse("f9").unwrap(),
                )
                .unwrap();
            apply_shortcuts(&shell.shortcuts, cx);
        })
    });
    cx.simulate_keystrokes("cmd-a f8 cmd-shift-p f 9");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(!shell.operations.busy() && !dest.path().join("file").exists());
        let rows = shell.choices(shell.palette.as_ref().unwrap());
        assert_eq!(rows[0].label, Command::CopyWorkspace.label());
        assert_eq!(rows[0].hint, "F9");
    });
    cx.simulate_keystrokes("enter");
    wait_for_item(cx, &view, other, "file");
    assert_eq!(fs::read(dest.path().join("file")).unwrap(), b"sample");
}

#[gpui::test]
fn shortcuts_block_same_folder_and_allow_dismissing_an_empty_picker(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("file"), "contents").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    cx.simulate_keystrokes("cmd-a f8 down tab");
    assert!(cx.cx.read(|cx| view.read(cx).workspace_copy_open()));
    assert!(cx.debug_bounds("workspace-copy-submit").is_none());
    cx.simulate_keystrokes("enter");
    assert!(!cx.cx.read(|cx| view.read(cx).workspace_copy_open()));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[gpui::test]
fn list_marquee_tracks_the_pointer_and_keeps_clicks_and_file_drags(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for name in [".hidden", "a", "b", "c", "d"] {
        fs::write(root.path().join(name), "").unwrap();
    }
    let (view, cx, left, right) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    cx.simulate_resize(size(px(1400.), px(600.)));
    cx.run_until_parked();
    let selected = |cx: &gpui::App| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active_id(), Some(right));
        assert_eq!(shell.tabs.get(left).unwrap().explorer.selection_count(), 1);
        shell
            .tabs
            .get(right)
            .unwrap()
            .explorer
            .selected_entries()
            .map(|e| e.name.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let none = Modifiers::none();
    click(cx, "entry-target-1-0", none);
    let last = cx.debug_bounds("entry-2-3").unwrap();
    let blank = point(last.right() - px(40.), last.bottom() + px(25.));
    let b = center(cx, "entry-target-2-1");
    let c = center(cx, "entry-target-2-2");
    cx.simulate_mouse_down(blank, MouseButton::Left, none);
    cx.simulate_mouse_move(b, MouseButton::Left, none);
    assert_eq!(cx.cx.read(selected), ["b", "c", "d"]);
    cx.simulate_mouse_move(c, MouseButton::Left, none);
    assert_eq!(cx.cx.read(selected), ["c", "d"]);
    cx.simulate_mouse_up(c, MouseButton::Left, none);
    assert_eq!(cx.cx.read(selected), ["c", "d"]);

    let row = center(cx, "file-name-2-1");
    let cmd = Modifiers {
        platform: true,
        ..none
    };
    cx.simulate_mouse_down(row, MouseButton::Left, cmd);
    cx.simulate_mouse_move(c, MouseButton::Left, cmd);
    assert_eq!(cx.cx.read(selected), ["b", "d"]);
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(row, MouseButton::Left, none);
    assert_eq!(cx.cx.read(selected), ["c", "d"]);

    cx.simulate_click(blank, none);
    assert!(cx.cx.read(selected).is_empty());
    cx.simulate_click(row, none);
    assert_eq!(cx.cx.read(selected), ["b"]);
    start_drag(cx, "entry-target-2-1");
    cx.simulate_mouse_move(c, MouseButton::Left, none);
    assert_eq!(cx.cx.read(selected), ["b"]);
    cx.simulate_keystrokes("escape");
    cx.simulate_mouse_up(c, MouseButton::Left, none);
}

#[gpui::test]
fn icon_marquee_starts_in_a_gap_and_selects_a_rectangle(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for i in 0..12 {
        fs::write(root.path().join(format!("{i:02}")), "").unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.tabs.get_mut(id).unwrap().file_view = FileView::Icons;
            cx.notify();
        })
    });
    cx.simulate_resize(size(px(620.), px(700.)));
    cx.run_until_parked();
    let a = cx.debug_bounds("entry-1-0").unwrap();
    let b = cx.debug_bounds("entry-1-1").unwrap();
    let width = cx
        .cx
        .read(|cx| view.read(cx).file_scrolls[&id].bounds().size.width);
    let cols = file_list::tile_columns(width);
    assert!((3..=6).contains(&cols));
    let start = point((a.right() + b.left()) / 2., b.center().y);
    let end = center(cx, "entry-1-2") + point(px(0.), FILE_TILE_HEIGHT);
    let none = Modifiers::none();
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    assert!(!cx.cx.read(|cx| cx.has_active_drag()));
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    cx.cx.read(|cx| {
        let state = &view.read(cx).tabs.get(id).unwrap().explorer;
        assert_eq!(state.selection_count(), 4);
        for i in [1, 2, cols + 1, cols + 2] {
            assert!(state.is_selected(&state.visible_entry(i).unwrap().path));
        }
    });
}

#[gpui::test]
fn marquee_uses_scrolled_rows_and_stops_on_release_outside_the_pane(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    for i in 0..60 {
        fs::write(root.path().join(format!("{i:02}")), "").unwrap();
    }
    let (view, cx, id, _) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    cx.simulate_resize(size(px(1400.), px(500.)));
    cx.run_until_parked();
    let none = Modifiers::none();
    let first = cx.debug_bounds("entry-1-0").unwrap();
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: first.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), -first.size.height * 10.)),
        modifiers: none,
        touch_phase: gpui::TouchPhase::Moved,
    });
    let start = center(cx, "file-name-1-12");
    let end = point(center(cx, "files-2").x, center(cx, "entry-1-15").y);
    cx.simulate_mouse_down(start, MouseButton::Left, none);
    cx.simulate_mouse_move(end, MouseButton::Left, none);
    cx.simulate_mouse_up(end, MouseButton::Left, none);
    cx.simulate_mouse_move(first.center(), None, none);
    cx.cx.read(|cx| {
        let state = &view.read(cx).tabs.get(id).unwrap().explorer;
        assert_eq!(state.selection_count(), 4);
        for i in 12..=15 {
            assert!(state.is_selected(&state.visible_entry(i).unwrap().path));
        }
    });

    let scroll = cx.cx.read(|cx| view.read(cx).file_scrolls[&id].clone());
    let before = scroll.offset().y;
    let edge = point(start.x, scroll.bounds().bottom() + px(10.));
    let shift = Modifiers {
        shift: true,
        ..none
    };
    let below = center(cx, "file-name-1-17");
    cx.simulate_mouse_down(below, MouseButton::Left, shift);
    cx.simulate_mouse_move(edge, MouseButton::Left, shift);
    // GPUI's test platform does not issue animation frame callbacks.
    for _ in 0..6 {
        cx.update(|window, cx| view.update(cx, |shell, cx| shell.scroll_marquee(window, cx)));
    }
    assert!(scroll.offset().y < before - first.size.height);
    cx.simulate_mouse_up(edge, MouseButton::Left, shift);
    cx.cx.read(|cx| {
        let state = &view.read(cx).tabs.get(id).unwrap().explorer;
        assert!(state.is_selected(&state.visible_entry(12).unwrap().path));
        assert!(!state.is_selected(&state.visible_entry(16).unwrap().path));
        assert!(state.is_selected(&state.visible_entry(17).unwrap().path));
        assert!(state.selection_count() > 8);
    });
}

#[gpui::test]
fn breadcrumb_settings_follow_the_folder_and_preserve_selection(cx: &mut TestAppContext) {
    use electro_goose::FileColumn;
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let child = root.path().join("child");
    fs::create_dir(&child).unwrap();
    fs::write(root.path().join("a"), "a").unwrap();
    fs::write(root.path().join("b"), "bbb").unwrap();
    fs::write(root.path().join(".hidden"), "hh").unwrap();
    let (view, cx, first, second) = open_workspaces(cx, &runtime, root.path(), root.path(), true);
    let bar = cx.debug_bounds("breadcrumbs-2").unwrap();
    let button = cx.debug_bounds("folder-settings-2").unwrap();
    let icon = cx.debug_bounds("folder-gear-2").unwrap();
    assert_eq!(icon.size, size(px(24.), px(24.)));
    assert_eq!(button.center(), icon.center());
    assert!(bar.contains(&button.center()) && bar.right() - button.right() < px(8.));
    click(cx, "folder-settings-2", Modifiers::none());
    let panel = cx.debug_bounds("column-menu").unwrap();
    assert!(panel.top() >= bar.bottom() && panel.right() <= bar.right());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active_id(), Some(second));
        assert!(shell.address.is_none());
    });
    click(cx, "column-toggle-owner", Modifiers::none());
    click(cx, "folder-hidden", Modifiers::none());
    click(cx, "folder-icons", Modifiers::none());
    click(cx, "folder-list", Modifiers::none());
    cx.simulate_keystrokes("escape");
    click(cx, "entry-2-2", Modifiers::none());
    click(cx, "folder-settings-2", Modifiers::none());
    click(cx, "folder-sort-size-descending", Modifiers::none());
    wait_for_item(cx, &view, second, "b");
    cx.cx.read(|cx| {
        let tabs = &view.read(cx).tabs;
        let tab = tabs.get(second).unwrap();
        assert!(tab.columns.enabled(FileColumn::Owner));
        assert!(tab.explorer.is_selected(&root.path().join("a")));
        let names: Vec<_> = tab
            .explorer
            .visible_entries()
            .map(|e| e.name.to_string_lossy())
            .collect();
        assert_eq!(names, ["child", "b", ".hidden", "a"]);
        let other = tabs.get(first).unwrap();
        assert!(!other.explorer.show_hidden && !other.columns.enabled(FileColumn::Owner));
        assert!(other.folder_sort().is_none());
    });
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| view.update(cx, |s, cx| s.navigate(second, child.clone(), cx)));
    cx.cx.read(|cx| {
        let tab = view.read(cx).tabs.get(second).unwrap();
        assert!(!tab.explorer.show_hidden && !tab.columns.enabled(FileColumn::Owner));
        assert!(tab.folder_sort().is_none());
    });
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.load_directory(
                second,
                Some(DirectoryNavigation::History(NavigationDirection::Back)),
                cx,
            )
        })
    });
    wait_for_item(cx, &view, second, ".hidden");
    cx.cx.read(|cx| {
        let tab = view.read(cx).tabs.get(second).unwrap();
        assert!(tab.columns.enabled(FileColumn::Owner));
        assert_eq!(tab.explorer.visible_entry(1).unwrap().name, "b");
    });
    click(cx, "folder-settings-2", Modifiers::none());
    click(cx, "folder-reset", Modifiers::none());
    wait_for_item(cx, &view, second, "a");
    cx.cx.read(|cx| {
        let tab = view.read(cx).tabs.get(second).unwrap();
        assert!(!tab.folder_customized());
        assert!(!tab.explorer.show_hidden && !tab.columns.enabled(FileColumn::Owner));
        assert_eq!(tab.explorer.visible_entry(1).unwrap().name, "a");
    });
}
