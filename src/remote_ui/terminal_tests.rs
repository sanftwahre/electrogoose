use super::*;
use crate::file_interaction_tests::{drag_panel_top, open_workspaces, wait_for};
use gpui::{Modifiers, TestAppContext};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};

fn remote_tab(shell: &mut ExplorerShell, id: TabId, path: Vec<u8>, port: u16) {
    let saved = SavedRemote {
        id,
        label: format!("fixture@127.0.0.1:{port}"),
        host: "127.0.0.1".into(),
        port,
        username: "fixture".into(),
        authentication: ConnectionAuthentication::Password,
        key_path: String::new(),
        path,
        show_hidden: false,
    };
    shell.remote = RemoteUi::restore(vec![saved], &shell.tabs).unwrap();
}

#[gpui::test]
fn disconnected_terminal_never_opens_a_local_shell(cx: &mut TestAppContext) {
    let runtime = crate::build_runtime().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, temp.path(), temp.path(), true);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            remote_tab(shell, id, b"/".to_vec(), 22);
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert!(shell.terminals.is_empty());
        assert!(
            shell.files.log(id).unwrap().entries[0]
                .message
                .contains("Reconnect")
        );
    });
}

async fn ssh_server() -> (ContainerAsync<GenericImage>, u16, RemoteSession) {
    // Use the SFTP test image with a shell-enabled account and fresh host key.
    let ssh_port = 22.tcp();
    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_entrypoint("/bin/sh")
        .with_exposed_port(ssh_port)
        .with_wait_for(WaitFor::message_on_stderr(
            "Server listening on 0.0.0.0 port 22",
        ))
        .with_platform("linux/amd64")
        .with_cmd([
            "-ec",
            r#"
            useradd -m -s /bin/sh fixture
            echo fixture:testpass | chpasswd
            ssh-keygen -q -t ed25519 -N '' -f /tmp/hostkey
            exec /usr/sbin/sshd -D -e -f /dev/null -h /tmp/hostkey -o 'Subsystem sftp internal-sftp'
        "#,
        ])
        .with_mapped_port(0, ssh_port)
        .with_host_config_modifier(|config| {
            if let Some(bindings) = &mut config.port_bindings {
                for binding in bindings.values_mut().flatten().flatten() {
                    binding.host_ip = Some("127.0.0.1".into());
                }
            }
        })
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(ssh_port).await.unwrap();
    let session = ssh_session(&container, port).await;
    (container, port, session)
}

async fn ssh_session(container: &ContainerAsync<GenericImage>, port: u16) -> RemoteSession {
    let key = container
        .exec(
            ExecCommand::new(["cat", "/tmp/hostkey.pub"])
                .with_cmd_ready_condition(CmdWaitFor::exit_code(0)),
        )
        .await
        .unwrap()
        .stdout_to_vec()
        .await
        .unwrap();
    let key =
        russh::keys::ssh_key::PublicKey::from_openssh(std::str::from_utf8(&key).unwrap().trim())
            .unwrap();
    let timeout = Duration::from_secs(20);
    let connection = VerifiedConnection::connect("127.0.0.1", port, key, timeout)
        .await
        .unwrap();
    connection
        .password("fixture", "testpass".into(), timeout)
        .await
        .unwrap()
}

#[gpui::test]
#[ignore = "requires a local Docker engine"]
fn reconnect_clears_status_and_refreshes_remote_free_space(cx: &mut TestAppContext) {
    let runtime = crate::build_runtime().unwrap();
    let _entered = runtime.enter();
    let (container, port, session) = runtime.block_on(ssh_server());
    let path = b"/home/fixture/free-\xff".to_vec();
    runtime
        .block_on(session.sftp().create_dir(path.clone()))
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, temp.path(), temp.path(), true);
    cx.update(|_, cx| {
        view.update(cx, |shell, _| {
            remote_tab(shell, id, path, port);
            shell.remote.endpoint = shell.remote.title(id).unwrap().to_owned();
        })
    });
    for session in [session, runtime.block_on(ssh_session(&container, port))] {
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                let tab = shell.remote.workspaces.get_mut(&id).unwrap();
                tab.session = Some(Arc::new(session));
                tab.state.reconnect(id.value());
                shell.remote_connected(id, None, cx);
                assert_eq!(shell.files.status(id), None);
                assert!(!shell.ux.available.contains_key(&id));
            })
        });
        wait_for(cx, &view, |shell| shell.ux.available.contains_key(&id));
        cx.update(|_, cx| {
            view.update(cx, |shell, cx| {
                assert!(shell.ux.available[&id] > 0);
                assert_eq!(shell.files.status(id), None);
                shell.disconnect_remote(id, cx);
                assert_eq!(shell.files.status(id), Some("Disconnected"));
                assert!(!shell.ux.available.contains_key(&id));
            })
        });
    }
    cx.cx.read(|cx| {
        let log = view.read(cx).files.log(id).unwrap();
        assert_eq!(
            log.entries
                .iter()
                .filter(|e| e.message == "Disconnected")
                .count(),
            2
        );
    });
}

#[gpui::test]
#[ignore = "requires a local Docker engine"]
fn ssh_terminal_uses_remote_folder_and_survives_toggle(cx: &mut TestAppContext) {
    let runtime = crate::build_runtime().unwrap();
    // Testcontainers needs a current runtime when the fixture is dropped.
    let _entered = runtime.enter();
    let (_container, port, session) = runtime.block_on(ssh_server());
    let path = b"/home/fixture/it's $(echo hi) \\ \xff\n".to_vec();
    let next = "/home/fixture/other";
    let mut marker = path.clone();
    marker.extend_from_slice(b"/remotefixture");
    runtime.block_on(async {
        session.sftp().create_dir(path.clone()).await.unwrap();
        session.sftp().create_dir(marker.clone()).await.unwrap();
        session.sftp().create_dir(next).await.unwrap();
    });
    let session = Arc::new(session);
    let temp = tempfile::tempdir().unwrap();
    let (view, cx, _, id) = open_workspaces(cx, &runtime, temp.path(), temp.path(), true);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            remote_tab(shell, id, path, port);
            let tab = shell.remote.workspaces.get_mut(&id).unwrap();
            tab.session = Some(session.clone());
            tab.state.reconnect(id.value());
            shell.load_remote(id, None, cx);
        })
    });
    wait_for(cx, &view, |shell| {
        shell.remote.state(id).unwrap().loaded_count() == 1
    });
    let button = cx.debug_bounds("terminal-2").unwrap().center();
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_keystrokes("l s enter");
    wait_for(cx, &view, |shell| {
        shell
            .terminals
            .get(&id)
            .is_some_and(|term| term.contents().contains("remotefixture"))
    });
    let rows = cx.cx.read(|cx| view.read(cx).terminals[&id].size().0);
    drag_panel_top(cx, "terminal-panel-2", -54.);
    cx.cx
        .read(|cx| assert!(view.read(cx).terminals[&id].size().0 > rows));
    cx.simulate_keystrokes("s t t y space s i z e enter");
    wait_for(cx, &view, |shell| {
        let terminal = &shell.terminals[&id];
        let (rows, cols) = terminal.size();
        terminal.contents().contains(&format!("{rows} {cols}"))
    });
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(!view.read(cx).terminals[&id].open));
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.load_remote(id, RemotePath::new(next.as_bytes().to_vec()), cx);
        })
    });
    wait_for(cx, &view, |shell| {
        matches!(
            shell.remote.state(id).unwrap().listing,
            RemoteListing::Ready(_)
        )
    });
    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.cx.read(|cx| {
        assert!(
            view.read(cx).terminals[&id]
                .contents()
                .contains("remotefixture")
        )
    });
    cx.simulate_keystrokes("e x i t enter");
    wait_for(cx, &view, |shell| !shell.terminals.contains_key(&id));
    runtime.block_on(session.sftp().metadata(marker)).unwrap();

    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.simulate_keystrokes("p w d enter");
    wait_for(cx, &view, |shell| {
        shell.terminals[&id].contents().contains(next)
    });
    let close = cx.debug_bounds("close-terminal-2").unwrap().center();
    cx.simulate_click(close, Modifiers::none());
    cx.run_until_parked();
    cx.cx.read(|cx| assert!(view.read(cx).terminals.is_empty()));
    runtime.block_on(session.sftp().metadata(next)).unwrap();

    cx.simulate_keystrokes("ctrl-`");
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            assert!(shell.terminals[&id].open);
            shell.disconnect_remote(id, cx);
            assert!(shell.terminals.is_empty());
        })
    });
}

#[gpui::test]
#[ignore = "requires a local Docker engine"]
fn workspace_copy_shortcut_round_trips_over_sftp(cx: &mut TestAppContext) {
    let runtime = crate::build_runtime().unwrap();
    let _entered = runtime.enter();
    let (_container, port, session) = runtime.block_on(ssh_server());
    let path = b"/home/fixture/drop-\xff".to_vec();
    runtime
        .block_on(session.sftp().create_dir(path.clone()))
        .unwrap();
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    std::fs::write(source.path().join("sample"), b"direct transfer").unwrap();
    let (view, cx, local, remote) =
        open_workspaces(cx, &runtime, source.path(), target.path(), true);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            remote_tab(shell, remote, path, port);
            let tab = shell.remote.workspaces.get_mut(&remote).unwrap();
            tab.session = Some(Arc::new(session));
            tab.state.reconnect(remote.value());
            shell.load_remote(remote, None, cx);
        })
    });
    wait_for(cx, &view, |shell| {
        matches!(
            shell.remote.state(remote).unwrap().listing,
            RemoteListing::Ready(_)
        )
    });
    cx.simulate_keystrokes("cmd-a f8");
    wait_for(cx, &view, |shell| {
        shell.remote.state(remote).unwrap().loaded_count() == 1
    });
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            assert_eq!(shell.tabs.active_id(), Some(local));
            shell.navigate(local, target.path().to_owned(), cx);
        })
    });
    wait_for(cx, &view, |shell| {
        matches!(
            shell.tabs.get(local).unwrap().explorer.listing,
            crate::Listing::Ready { .. }
        )
    });
    cx.simulate_keystrokes("alt-right cmd-a shift-space");
    cx.cx.read(|cx| {
        let shell = view.read(cx);
        assert_eq!(shell.remote.state(remote).unwrap().selection_count(), 0);
        assert_eq!(shell.file_cursor(shell.tabs.active().unwrap()), Some(0));
    });
    cx.simulate_keystrokes("shift-space f8");
    wait_for(cx, &view, |shell| {
        shell.tabs.get(local).unwrap().explorer.loaded_count() == 1
    });
    assert_eq!(
        std::fs::read(target.path().join("sample")).unwrap(),
        b"direct transfer"
    );
    assert!(source.path().join("sample").is_file());
}

#[gpui::test]
#[ignore = "requires a local Docker engine"]
fn folder_sizes_over_sftp_preserve_non_utf8_paths(cx: &mut TestAppContext) {
    let runtime = crate::build_runtime().unwrap();
    let _entered = runtime.enter();
    let (_container, port, session) = runtime.block_on(ssh_server());
    let root = b"/home/fixture/sizes";
    runtime.block_on(async {
        let sftp = session.sftp();
        for dir in [
            root.as_slice(),
            b"/home/fixture/sizes/a-\xff",
            b"/home/fixture/sizes/b",
        ] {
            sftp.create_dir(dir.to_vec()).await.unwrap();
        }
        sftp.write(b"/home/fixture/sizes/a-\xff/.hidden".to_vec(), b"abc")
            .await
            .unwrap();
    });
    let temp = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, temp.path(), temp.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            remote_tab(shell, id, root.to_vec(), port);
            let tab = shell.remote.workspaces.get_mut(&id).unwrap();
            tab.session = Some(Arc::new(session));
            tab.state.reconnect(id.value());
            shell.load_remote(id, None, cx);
        })
    });
    wait_for(cx, &view, |shell| {
        shell.remote.state(id).unwrap().loaded_count() == 2
    });
    let point = cx.debug_bounds("entry-target-1-0").unwrap().center();
    cx.simulate_mouse_down(point, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(point, MouseButton::Right, Modifiers::none());
    let action = cx
        .debug_bounds("menu-Calculate Folder Size")
        .unwrap()
        .center();
    cx.simulate_click(action, Modifiers::none());
    wait_for(cx, &view, |shell| {
        matches!(
            shell.ux.folder_size(id, 0),
            Some(crate::ux::FolderSize::Complete(3))
        )
    });
    assert!(cx.debug_bounds("folder-size-1-0-3 B").is_some());
    assert!(
        cx.cx
            .read(|cx| view.read(cx).ux.folder_size(id, 1).is_none())
    );
}

#[gpui::test]
#[ignore = "requires a local Docker engine"]
fn remote_edit_activation_and_final_save(cx: &mut TestAppContext) {
    use crate::file_interaction_tests::double_click;
    let runtime = crate::build_runtime().unwrap();
    let _entered = runtime.enter();
    let (_container, port, session) = runtime.block_on(ssh_server());
    let root = "/home/fixture/edit";
    let path = format!("{root}/sample.txt");
    runtime.block_on(async {
        session.sftp().create_dir(root).await.unwrap();
        session
            .sftp()
            .write(path.clone(), b"original")
            .await
            .unwrap();
    });
    let session = Arc::new(session);
    let temp = tempfile::tempdir().unwrap();
    let (view, cx, id, _) = open_workspaces(cx, &runtime, temp.path(), temp.path(), false);
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            remote_tab(shell, id, root.as_bytes().to_vec(), port);
            let tab = shell.remote.workspaces.get_mut(&id).unwrap();
            tab.session = Some(session.clone());
            tab.state.reconnect(id.value());
            shell.load_remote(id, None, cx);
        })
    });
    wait_for(cx, &view, |shell| {
        shell.remote.state(id).unwrap().loaded_count() == 1
    });
    double_click(cx, "entry-1-0", Modifiers::none());
    assert!(cx.cx.pending_prompt().unwrap().1.contains(&path));
    cx.cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(cx.cx.read(|cx| view.read(cx).remote.edits.is_empty()));
    cx.simulate_keystrokes("enter");
    cx.cx.simulate_prompt_answer("Open and Sync");
    let key = (id, RemotePath::new(path.as_bytes().to_vec()).unwrap());
    wait_for(cx, &view, |shell| {
        shell
            .remote
            .edits
            .get(&key)
            .is_some_and(|w| w.local.is_some())
    });
    let local = cx
        .cx
        .read(|cx| view.read(cx).remote.edits[&key].local.clone().unwrap());
    assert_eq!(std::fs::read(&local).unwrap(), b"original");
    cx.simulate_keystrokes("enter");
    cx.cx.simulate_prompt_answer("Reopen");
    cx.run_until_parked();
    assert_eq!(cx.cx.read(|cx| view.read(cx).remote.edits.len()), 1);
    std::fs::write(&local, b"first save").unwrap();
    wait_for(cx, &view, |shell| {
        shell
            .remote
            .state(id)
            .unwrap()
            .visible_entry(0)
            .is_some_and(|e| e.size == Some(10))
    });
    assert_eq!(
        runtime.block_on(session.sftp().read(path.clone())).unwrap(),
        b"first save"
    );
    std::fs::write(&local, b"final save").unwrap();
    double_click(cx, "entry-1-0", Modifiers::none());
    cx.cx.simulate_prompt_answer("Finish Editing");
    wait_for(cx, &view, |shell| shell.remote.edits.is_empty());
    assert!(!local.exists());
    assert_eq!(
        runtime.block_on(session.sftp().read(path)).unwrap(),
        b"final save"
    );

    wait_for(cx, &view, |shell| {
        shell.remote.state(id).unwrap().loaded_count() == 1
    });
    double_click(cx, "entry-1-0", Modifiers::none());
    cx.cx.simulate_prompt_answer("Open and Sync");
    wait_for(cx, &view, |shell| {
        shell
            .remote
            .edits
            .get(&key)
            .is_some_and(|w| w.local.is_some())
    });
    let local = cx
        .cx
        .read(|cx| view.read(cx).remote.edits[&key].local.clone().unwrap());
    std::fs::write(&local, b"pending").unwrap();
    cx.update(|_, cx| {
        view.update(cx, |shell, cx| {
            shell.disconnect_remote(id, cx);
            assert!(shell.remote.edits.is_empty());
            assert!(
                shell
                    .files
                    .status(id)
                    .unwrap()
                    .contains(local.to_str().unwrap())
            );
        })
    });
    assert_eq!(std::fs::read(&local).unwrap(), b"pending");
    std::fs::remove_file(&local).unwrap();
    std::fs::remove_dir(local.parent().unwrap()).unwrap();
}
