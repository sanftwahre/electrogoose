use super::*;
use crate::file_interaction_tests::{drag_panel_top, open_workspaces, wait_for};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::fs;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("Missing {id}"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn provider_settings_validate_save_and_restore_focus(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let root = tempfile::tempdir().unwrap();
    let (file, _) = settings_ui::JsonFile::open_ai(root.path()).unwrap();
    let (view, cx, _, _) = open_workspaces(cx, &runtime, root.path(), root.path(), false);
    cx.update(|_, cx| view.update(cx, |shell, _| shell.ai_file = Some(file)));
    cx.simulate_keystrokes("cmd-, up up enter");
    click(cx, "provider-remote");
    click(cx, "save-providers");
    assert!(!root.path().join("ai.json").exists());
    cx.simulate_input("https://example.org/v1");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("test-model");
    cx.simulate_keystrokes("enter");
    wait_for(cx, &view, |shell| shell.ai_config.remote);
    let (_, saved) = settings_ui::JsonFile::open_ai(root.path()).unwrap();
    assert_eq!(saved.model(), "test-model");
    assert_eq!(saved.local_model, Config::default().local_model);
    cx.simulate_keystrokes("escape");
    assert!(cx.cx.read(|cx| view.read(cx).preferences.is_none()));
}

#[gpui::test]
fn chat_reviews_scans_and_changes_in_the_invoking_workspace(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    for dir in [&first, &second] {
        fs::write(dir.path().join("private.jpg"), "fixture").unwrap();
    }
    let server = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let endpoint = format!("http://{}/v1", server.local_addr().unwrap());
    let provider = runtime.spawn(async move {
        for (index, response) in [
            r#"{"action":"rename"}"#,
            r#"{"action":"rename"}"#,
            r#"{"renames":[{"from":"private.jpg","to":"Trip_001.jpg"}]}"#,
            r#"{"action":"rename"}"#,
            r#"{"renames":[{"from":"private.jpg","to":"Trip_001.jpg"}]}"#,
            r#"{"action":"size","steps":[{"tool":"group_by","by":"extension"}]}"#,
            r#"{"action":"refine","source":1,"row":99,"output":"count"}"#,
            r#"{"action":"refine","source":1,"row":1,"output":"count"}"#,
            r#"{"action":"finish","results":[2]}"#,
        ]
        .into_iter()
        .enumerate()
        {
            let (socket, _) = server.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            let mut size = 0;
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length: ") {
                    size = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; size];
            stream.read_exact(&mut body).await.unwrap();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["model"], "test-chat");
            let instructions = json["messages"][1]["content"].as_str().unwrap();
            assert_eq!(
                json.to_string().contains("private.jpg"),
                matches!(index, 2 | 4)
            );
            if matches!(index, 2 | 4) {
                assert!(instructions.contains(r#""filenames":["private.jpg"]"#));
                assert!(!instructions.contains("fixture"));
            }
            assert!(!json.to_string().contains("Trip_001.jpg") || index < 5);
            if index >= 6 {
                assert!(instructions.contains(r#""rows":[[1,7]]"#));
            }
            if index == 7 {
                assert!(instructions.contains("Choose a visible group row"));
            }
            if index == 8 {
                assert!(instructions.contains(r#""id":2"#));
            }
            let reply =
                serde_json::json!({"choices":[{"message":{"content":response}}]}).to_string();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let (view, cx, _left, right) = open_workspaces(cx, &runtime, first.path(), second.path(), true);
    cx.update(|_, cx| {
        view.update(cx, |shell, _| {
            shell.ai_config.local_url = endpoint;
            shell.ai_config.local_model = "test-chat".into();
        })
    });
    click(cx, "ai-chat-2");
    cx.simulate_resize(size(px(460.), px(360.)));
    assert!(cx.debug_bounds("chat-input").unwrap().bottom() <= px(360.));
    for (share, approve) in [(false, false), (true, false), (true, true)] {
        cx.simulate_input("Rename files to Trip_001.jpg and so on");
        cx.simulate_keystrokes("enter");
        wait_for(cx, &view, |shell| {
            matches!(shell.chats[&right].phase, Phase::Review(_))
        });
        click(cx, "chat-approve");
        wait_for(cx, &view, |shell| {
            matches!(shell.chats[&right].phase, Phase::ShareNames(_))
        });
        assert!(second.path().join("private.jpg").exists());
        if !share {
            click(cx, "chat-reject");
            wait_for(cx, &view, |shell| {
                matches!(shell.chats[&right].phase, Phase::Idle)
            });
            continue;
        }
        click(cx, "chat-approve");
        wait_for(cx, &view, |shell| {
            matches!(shell.chats[&right].phase, Phase::Confirm(_))
        });
        click(cx, "ai-chat-2");
        assert!(!cx.cx.read(|cx| view.read(cx).chats[&right].open));
        click(cx, "ai-chat-2");
        assert!(!second.path().join("Trip_001.jpg").exists());
        click(
            cx,
            if approve {
                "chat-approve"
            } else {
                "chat-reject"
            },
        );
        wait_for(cx, &view, |shell| {
            matches!(shell.chats[&right].phase, Phase::Idle)
        });
        assert_eq!(second.path().join("Trip_001.jpg").exists(), approve);
        assert!(first.path().join("private.jpg").exists());
    }
    wait_for(cx, &view, |shell| {
        shell
            .workspace(right)
            .unwrap()
            .explorer
            .directory_identity()
            .is_some()
    });
    click(cx, "chat-auto");
    cx.simulate_input("Count files in the largest file type");
    click(cx, "chat-send");
    wait_for(cx, &view, |shell| {
        shell
            .chats
            .get(&right)
            .unwrap()
            .messages
            .last()
            .unwrap()
            .1
            .contains("1 matching file")
    });
    runtime.block_on(provider).unwrap();
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| {
        view.update(cx, |shell, _| {
            assert!(!shell.chats[&right].open);
            assert!(shell.focus.is_focused(window));
            assert_eq!(shell.tabs.active_id(), Some(right));
        })
    });
    cx.simulate_keystrokes("cmd-shift-p a i space c h a t enter");
    assert!(cx.cx.read(|cx| {
        view.read(cx)
            .chats
            .get(&right)
            .is_some_and(|chat| chat.open && chat.auto)
    }));
    let panel = cx.debug_bounds("chat-panel-2").unwrap();
    for selector in [
        "chat-close",
        "chat-auto",
        "chat-clear",
        "chat-send",
        "chat-input",
    ] {
        let bounds = cx.debug_bounds(selector).unwrap();
        assert!(
            bounds.left() >= panel.left()
                && bounds.right() <= panel.right()
                && bounds.bottom() <= panel.bottom(),
            "{selector} {bounds:?} outside {panel:?}"
        );
    }
    cx.simulate_input("draft");
    click(cx, "chat-clear");
    cx.simulate_keystrokes("up");
    cx.update(|window, cx| {
        let chat = &view.read(cx).chats[&right];
        assert!(chat.open && chat.auto);
        assert!(chat.messages.is_empty() && chat.previous.is_none());
        assert!(chat.selection.status().is_none());
        assert!(chat.input.read(cx).focus.is_focused(window));
        assert_eq!(chat.input.read(cx).text(), "draft");
    });
    click(cx, "chat-close");
    assert!(cx.cx.read(|cx| view.read(cx).chats.is_empty()));
}

#[gpui::test]
#[ignore = "requires LM Studio serving meta/muse-glimmer-1.5"]
fn muse_glimmer_chat_approves_fixture_rename(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    fs::write(path.join("a.jpg"), b"first").unwrap();
    fs::write(path.join("b.jpg"), b"second").unwrap();
    fs::write(path.join("keep.txt"), b"unrelated").unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, path, path, false);
    click(cx, "ai-chat-1");
    cx.simulate_input("Rename all jpg files to Holiday_001.jpg, Holiday_002.jpg and so on");
    cx.simulate_keystrokes("enter");
    let start = std::time::Instant::now();
    loop {
        cx.run_until_parked();
        if cx
            .cx
            .read(|cx| !matches!(view.read(cx).chats[&id].phase, Phase::Planning))
        {
            break;
        }
        assert!(start.elapsed().as_secs() < 95);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    click(cx, "chat-approve");
    wait_for(cx, &view, |shell| {
        matches!(shell.chats[&id].phase, Phase::ShareNames(_))
    });
    click(cx, "chat-approve");
    wait_for(cx, &view, |shell| {
        matches!(shell.chats[&id].phase, Phase::Confirm(_))
    });
    assert!(path.join("a.jpg").exists());
    cx.cx.read(|cx| {
        let preview = &view
            .read(cx)
            .chats
            .get(&id)
            .unwrap()
            .messages
            .last()
            .unwrap()
            .1;
        assert!(preview.contains("Holiday_001.jpg") && preview.contains("Holiday_002.jpg"));
        assert!(!preview.contains("keep.txt"));
    });
    click(cx, "chat-approve");
    wait_for(cx, &view, |shell| {
        matches!(shell.chats[&id].phase, Phase::Idle)
    });
    assert_eq!(fs::read(path.join("Holiday_001.jpg")).unwrap(), b"first");
    assert_eq!(fs::read(path.join("Holiday_002.jpg")).unwrap(), b"second");
    assert_eq!(fs::read(path.join("keep.txt")).unwrap(), b"unrelated");
    cx.cx.read(|cx| {
        assert!(
            view.read(cx)
                .chats
                .get(&id)
                .unwrap()
                .messages
                .last()
                .unwrap()
                .1
                .contains("2 of 2 items")
        )
    });
}

#[gpui::test]
fn chats_dock_resize_and_preserve_independent_drafts(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("item"), "test").unwrap();
    let (view, cx, left, right) = open_workspaces(cx, &runtime, dir.path(), dir.path(), true);
    cx.simulate_resize(size(px(1200.), px(1000.)));
    click(cx, "ai-chat-1");
    assert!(cx.debug_bounds("modal-chat").is_none());
    cx.simulate_input("first draft");
    let initial = cx.debug_bounds("chat-panel-1").unwrap();
    assert!(initial.bottom() <= cx.debug_bounds("ai-chat-1").unwrap().top());
    drag_panel_top(cx, "chat-panel-1", 60.);
    let resized = cx.debug_bounds("chat-panel-1").unwrap();
    assert_eq!(resized.size.height, initial.size.height - px(60.));
    click(cx, "entry-1-0");
    cx.update(|window, cx| {
        let shell = view.read(cx);
        assert!(shell.focus.is_focused(window));
        assert_eq!(shell.tabs.get(left).unwrap().explorer.selection_count(), 1);
    });
    click(cx, "chat-input");
    cx.simulate_input("!");
    click(cx, "ai-chat-1");
    click(cx, "ai-chat-2");
    cx.simulate_input("second draft");
    click(cx, "ai-chat-1");
    assert_eq!(cx.debug_bounds("chat-panel-1").unwrap(), resized);
    assert!(cx.debug_bounds("chat-panel-2").is_some());
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active_id(), Some(left));
        assert!(shell.chats[&left].input.read(cx).text().contains('!'));
        assert_eq!(shell.chats[&right].input.read(cx).text(), "second draft");
    });
    click(cx, "terminal-1");
    click(cx, "logs-1");
    let log = cx.debug_bounds("activity-1").unwrap();
    let chat = cx.debug_bounds("chat-panel-1").unwrap();
    let terminal = cx.debug_bounds("terminal-panel-1").unwrap();
    assert!(terminal.bottom() <= log.top() && log.bottom() <= chat.top());
    drag_panel_top(cx, "terminal-panel-1", 35.);
    assert_eq!(cx.debug_bounds("chat-panel-1").unwrap(), chat);
    assert_eq!(cx.debug_bounds("activity-1").unwrap(), log);
    drag_panel_top(cx, "chat-panel-1", -1000.);
    assert_eq!(
        cx.debug_bounds("terminal-panel-1").unwrap().size.height,
        px(90.)
    );
    assert_eq!(cx.debug_bounds("activity-1").unwrap().size.height, px(72.));
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.close_tab(left);
            cx.notify();
        })
    });
    cx.cx.read(|cx| {
        assert!(!view.read(cx).chats.contains_key(&left));
        assert!(view.read(cx).chats[&right].open);
    });
}

#[gpui::test]
fn chat_invalidates_stale_approvals_and_returns_focus_on_tab_switch(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child");
    fs::create_dir(&child).unwrap();
    fs::write(dir.path().join("file.txt"), "test").unwrap();
    let (view, cx, id, other) = open_workspaces(cx, &runtime, dir.path(), dir.path(), false);
    click(cx, "ai-chat-1");
    cx.simulate_keystrokes("ctrl-tab");
    cx.update(|window, cx| {
        let shell = view.read(cx);
        assert_eq!(shell.tabs.active_id(), Some(other));
        assert!(shell.focus.is_focused(window));
    });
    cx.simulate_keystrokes("ctrl-tab");
    let stage_review = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                let generation = shell.tabs.get(id).unwrap().explorer.selection_generation();
                let chat = shell.chats.get_mut(&id).unwrap();
                chat.selection_generation = generation;
                chat.phase = Phase::Review(
                    serde_json::from_str(r#"{"action":"count","selected":true}"#).unwrap(),
                );
                cx.notify();
            })
        });
        cx.run_until_parked();
    };
    stage_review(cx);
    click(cx, "entry-1-1");
    click(cx, "chat-approve");
    cx.cx.read(|cx| {
        let chat = &view.read(cx).chats[&id];
        assert!(matches!(chat.phase, Phase::Idle));
        assert_eq!(chat.messages.last().unwrap().0, "Cancelled");
    });
    click(cx, "chat-auto");
    stage_review(cx);
    let session = cx.cx.read(|cx| view.read(cx).chats[&id].session);
    cx.update(|_, cx| view.update(cx, |shell, cx| shell.navigate(id, child.clone(), cx)));
    wait_for(cx, &view, |shell| {
        shell.chats[&id]
            .folder
            .as_ref()
            .is_some_and(|folder| folder.path == child)
    });
    cx.update(|_, cx| {
        view.update(cx, |shell, _| {
            shell.finish_chat_batch(id, session, "stale".into());
            let chat = &shell.chats[&id];
            assert!(!chat.auto && matches!(chat.phase, Phase::Idle));
            assert_ne!(chat.messages.last().unwrap().1.as_ref(), "stale");
        })
    });
}

#[gpui::test]
fn copy_messages_in_conversation_order_without_disturbing_the_draft(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, dir.path(), dir.path(), false);
    click(cx, "ai-chat-1");
    cx.simulate_input("draft");
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let chat = shell.chats.get_mut(&id).unwrap();
            assert!(chat.messages[0].1.starts_with("Hi!"));
            assert!(chat.messages[1].1.contains("Visible files only"));
            chat.say("You", "List PDFs");
            chat.say("Assistant", "Résumé.pdf");
            chat.say("You", "Thanks");
            cx.notify();
        })
    });
    cx.run_until_parked();
    let message = cx.debug_bounds("chat-message-2").unwrap();
    let reply = cx.debug_bounds("chat-message-3").unwrap();
    assert!(message.left() > reply.left() && message.right() > reply.right());
    let clipboard = |cx: &VisualTestContext| {
        cx.cx
            .read(|cx| cx.read_from_clipboard().unwrap().text().unwrap())
    };
    click(cx, "chat-message-3");
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(cx), "Résumé.pdf");
    cx.simulate_keystrokes("shift-up cmd-c");
    assert_eq!(clipboard(cx), "You: List PDFs\n\nAssistant: Résumé.pdf");
    click(cx, "chat-message-4");
    cx.simulate_click(
        message.center(),
        Modifiers {
            platform: true,
            ..Default::default()
        },
    );
    cx.simulate_mouse_down(message.center(), MouseButton::Right, Modifiers::none());
    assert_eq!(clipboard(cx), "You: List PDFs\n\nYou: Thanks");
    cx.simulate_keystrokes("enter cmd-a cmd-c");
    assert_eq!(clipboard(cx), "draft");
    cx.simulate_keystrokes("up cmd-c");
    assert_eq!(clipboard(cx), "Thanks");
    cx.simulate_keystrokes("cmd-a cmd-c");
    assert!(clipboard(cx).starts_with("Assistant: Hi!"));
}

#[gpui::test]
fn chat_scrollbar_tracks_drag_keyboard_and_clear(cx: &mut TestAppContext) {
    let runtime = build_runtime().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, dir.path(), dir.path(), false);
    click(cx, "ai-chat-1");
    assert!(cx.debug_bounds("chat-scrollbar-1").is_none());
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            let chat = shell.chats.get_mut(&id).unwrap();
            for i in 0..40 {
                chat.say("You", format!("Message {i}"));
            }
            cx.notify();
        });
    });
    cx.run_until_parked();
    let track = cx.debug_bounds("chat-scrollbar-1").unwrap();
    let thumb = cx.debug_bounds("chat-scrollbar-thumb-1").unwrap();
    assert!((thumb.bottom() - track.bottom()).abs() <= px(1.));
    let top = gpui::point(track.center().x, track.top());
    cx.simulate_mouse_down(thumb.center(), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(top, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(top, MouseButton::Left, Modifiers::none());
    assert_eq!(
        cx.debug_bounds("chat-scrollbar-thumb-1").unwrap().top(),
        track.top()
    );
    cx.simulate_keystrokes("pagedown");
    assert!(cx.debug_bounds("chat-scrollbar-thumb-1").unwrap().top() > track.top());
    click(cx, "chat-clear");
    // GPUI retains old debug bounds, so check the current scroll range after clearing.
    cx.update(|_, cx| {
        let chat = &view.read(cx).chats[&id];
        assert!(chat.messages.is_empty());
        assert_eq!(chat.scroll.max_offset().height, px(0.));
    });
}
