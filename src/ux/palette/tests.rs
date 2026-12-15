use super::*;
use crate::file_interaction_tests::open_workspaces;
use electro_goose::remote::security::{Authentication, ConnectionProfile};
use gpui::{Modifiers, TestAppContext};

#[gpui::test]
fn scopes_keep_the_native_query_and_reset_selection(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("orchid.txt"), "sample").unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, _| {
            shell.ux.recent = [root.path().join("orchid")].into();
            shell.ux.profiles = Some(Ok(vec![ConnectionProfile {
                id: "one".into(),
                revision: 1,
                label: "Orchid".into(),
                host: "example.invalid".into(),
                port: 22,
                username: "guest".into(),
                authentication: Authentication::Password,
                initial_directory: None,
                credential_reference: None,
                credential_host_key: None,
            }]));
        })
    });
    cx.simulate_keystrokes("cmd-shift-p o r h left c end i d down");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let p = shell.palette.as_ref().unwrap();
        assert_eq!(p.scope(), (Scope::All, "orchid"));
        assert_eq!(p.search.selected_index(), 1);
        let rows = shell.choices(p);
        assert!(rows.iter().any(|r| matches!(r.action, Action::File(..))));
        assert!(rows.iter().any(|r| matches!(r.action, Action::Folder(_))));
        assert!(rows.iter().any(|r| matches!(r.action, Action::Profile(_))));
    });
    for (keys, scope) in [
        ("tab", Scope::Files),
        ("tab", Scope::Recent),
        ("tab", Scope::Connections),
        ("tab", Scope::All),
        ("shift-tab", Scope::Connections),
    ] {
        cx.simulate_keystrokes(keys);
        cx.update(|window, cx| {
            let shell = view.read(cx);
            let p = shell.palette.as_ref().unwrap();
            assert_eq!(p.scope(), (scope, "orchid"));
            assert!(p.input.read(cx).focus.is_focused(window));
            assert_eq!(p.search.selected_index(), 0);
            let rows = shell.choices(p);
            if scope != Scope::All {
                assert_eq!(rows.len(), 1);
                assert!(matches!(
                    (scope, &rows[0].action),
                    (Scope::Files, Action::File(..))
                        | (Scope::Recent, Action::Folder(_))
                        | (Scope::Connections, Action::Profile(0))
                ));
            }
        });
    }
    let files = cx.debug_bounds("modal-palette-tab-files").unwrap();
    cx.simulate_click(files.center(), Modifiers::none());
    cx.simulate_keystrokes("cmd-a t x t enter");
    cx.update(|window, cx| {
        let shell = view.read(cx);
        assert!(shell.palette.is_none());
        assert!(shell.focus.is_focused(window));
        assert!(
            shell
                .tabs
                .active()
                .unwrap()
                .explorer
                .is_selected(&root.path().join("orchid.txt"))
        );
    });
}

#[gpui::test]
fn palette_fits_small_windows_and_keeps_shortcut_prefixes(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.simulate_keystrokes("cmd-shift-p");
    for (w, h) in [(900., 700.), (340., 250.)] {
        cx.simulate_resize(size(px(w), px(h)));
        cx.run_until_parked();
        let panel = cx.debug_bounds("modal-palette-panel").unwrap();
        let input = cx.debug_bounds("modal-palette-input").unwrap();
        let results = cx.debug_bounds("modal-palette-results").unwrap();
        let footer = cx.debug_bounds("modal-palette-help").unwrap();
        assert!(panel.left() >= px(16.) && panel.top() >= px(16.));
        assert!(panel.right() <= px(w - 16.) && panel.bottom() <= px(h - 16.));
        assert_eq!(input.size.height, px(42.));
        assert!(input.bottom() <= results.top());
        assert!(results.size.height >= px(36.) && results.bottom() <= footer.top());
        assert!(footer.bottom() <= panel.bottom());
        for name in [
            "modal-palette-tab-all",
            "modal-palette-tab-files",
            "modal-palette-tab-recent",
            "modal-palette-tab-connections",
        ] {
            let tab = cx.debug_bounds(name).unwrap();
            assert!(
                tab.left() >= panel.left()
                    && tab.right() <= panel.right()
                    && tab.bottom() <= input.top()
            );
        }
    }
    cx.simulate_keystrokes("/ a b c down enter");
    assert!(cx.debug_bounds("modal-palette-empty").is_some());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let p = shell.palette.as_ref().unwrap();
        assert_eq!(p.scope(), (Scope::Files, "abc"));
        assert!(shell.choices(p).is_empty());
    });
    cx.simulate_keystrokes("shift-tab");
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).palette.as_ref().unwrap().scope(),
            (Scope::All, "abc")
        )
    });
    cx.simulate_keystrokes("escape cmd-shift-o");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        let p = shell.palette.as_ref().unwrap();
        assert_eq!(p.scope(), (Scope::Workspaces, ""));
        assert_eq!(p.input.read(cx).text(), "@");
        assert!(
            shell
                .choices(p)
                .iter()
                .all(|r| matches!(r.action, Action::Tab(_)))
        );
    });
    cx.simulate_keystrokes("escape cmd-shift-p");
    cx.cx.read(|cx| {
        assert_eq!(
            view.read(cx).palette.as_ref().unwrap().scope(),
            (Scope::All, "")
        )
    });
}

#[gpui::test]
fn long_queries_and_unavailable_connections_keep_the_editor_focused(cx: &mut TestAppContext) {
    use electro_goose::settings::{Appearance, FontSize};
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.tabs.set_defaults(Settings {
                theme: Appearance::Dark,
                font_size: FontSize::Large,
                ..Settings::default()
            });
            shell.ux.profiles = Some(Err("Could not load saved connections".into()));
            cx.notify();
        })
    });
    cx.simulate_resize(size(px(350.), px(310.)));
    cx.simulate_keystrokes("cmd-shift-p shift-tab");
    let field = cx.debug_bounds("modal-palette-input").unwrap();
    let query = "résumé🪿".repeat(40);
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(query.clone())));
    cx.simulate_keystrokes("cmd-v backspace enter");
    assert_eq!(cx.debug_bounds("modal-palette-input").unwrap(), field);
    cx.update(|window, cx| {
        let shell = view.read(cx);
        let palette = shell.palette.as_ref().unwrap();
        assert!(palette.input.read(cx).focus.is_focused(window));
        assert_eq!(
            palette.scope(),
            (Scope::Connections, query.strip_suffix('🪿').unwrap())
        );
        let rows = shell.choices(palette);
        assert_eq!(rows.len(), 1);
        assert!(matches!(rows[0].action, Action::Info));
    });
    cx.simulate_keystrokes("cmd-a backspace tab escape");
    cx.update(|window, cx| assert!(view.read(cx).focus.is_focused(window)));
}
