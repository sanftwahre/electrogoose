//! End-to-end test against a disposable SFTP server managed by Testcontainers.

#![cfg(unix)]

use electro_goose::{
    file_info::{Details, State, Target},
    media::FileIdentity,
    remote::{
        sftp_transfer::{
            DownloadStatus, FolderUploadIssue, TransferControl, UploadRequest, UploadStatus,
            create_remote_folder, download_directory, download_file, upload_directory, upload_file,
        },
        transport::VerifiedConnection,
    },
    remote_workspace::{EntryKind, RemoteEntry, RemotePath},
};
use russh::keys::ssh_key::PublicKey;
use std::{
    fs,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};

async fn read_host_key(container: &ContainerAsync<GenericImage>, path: &str) -> PublicKey {
    let mut result = container
        .exec(ExecCommand::new(["cat", path]).with_cmd_ready_condition(CmdWaitFor::exit_code(0)))
        .await
        .unwrap_or_else(|error| panic!("read SFTP host key {path}: {error}"));
    let output = result.stdout_to_vec().await.expect("read host key output");
    let key = std::str::from_utf8(&output).expect("host key is UTF-8");
    PublicKey::from_openssh(key.trim()).expect("parse OpenSSH host key")
}

async fn inspect(target: &Target, recursive: bool) -> Details {
    let mut rx = target.inspect(&tokio::runtime::Handle::current(), recursive);
    while rx.changed().await.is_ok() {}
    let State::Ready(info) = rx.borrow().clone() else {
        panic!("unexpected info state {:?}", rx.borrow());
    };
    assert!(!info.scanning);
    assert!(info.contents.first_error.is_none());
    info
}

#[test]
fn ssh_server_browse_and_file_transfer() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("source.txt");
    let download = fixture.path().join("download.txt");
    let recovery = fixture.path().join("recovery");
    let folder = fixture.path().join("source-folder");
    let folder_download = fixture.path().join("downloaded-folder");
    fs::create_dir(&recovery).unwrap();
    fs::create_dir_all(folder.join("nested")).unwrap();
    fs::write(folder.join("nested/item.txt"), b"nested content").unwrap();
    fs::write(folder.join("root.txt"), b"root").unwrap();
    let extra_files: Vec<_> = (0..8)
        .map(|i| (format!("file {i}.bin"), vec![i; i as usize * 32769]))
        .collect();
    for (name, bytes) in &extra_files {
        fs::write(folder.join(name), bytes).unwrap();
    }
    fs::create_dir(folder.join("empty")).unwrap();
    fs::write(&source, b"SFTP fixture content\n").unwrap();
    let unique = fixture.path().file_name().unwrap().to_string_lossy();
    let remote_name = format!("{unique}-source.txt").into_bytes();
    let folder_name = format!("{unique}-folder").into_bytes();
    let mut remote_file = b"/upload/".to_vec();
    remote_file.extend_from_slice(&remote_name);
    let mut remote_folder = b"/upload/".to_vec();
    remote_folder.extend_from_slice(&folder_name);
    let identity = FileIdentity::from_metadata(&fs::metadata(&source).unwrap());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let ssh_port = 22.tcp();
        let container = GenericImage::new("atmoz/sftp", "latest")
            .with_exposed_port(ssh_port)
            .with_wait_for(WaitFor::message_on_stderr(
                "Server listening on 0.0.0.0 port 22",
            ))
            .with_platform("linux/amd64")
            .with_cmd(["egfixture:egfixturepass:::upload"])
            // Let Docker choose a free port and restrict access to this host.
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
            .expect("start the SFTP test container (requires a running local Docker engine)");
        let port = container
            .get_host_port_ipv4(ssh_port)
            .await
            .expect("get the mapped SFTP port");
        let host_key = read_host_key(&container, "/etc/ssh/ssh_host_ed25519_key.pub").await;
        let wrong_key = read_host_key(&container, "/etc/ssh/ssh_host_rsa_key.pub").await;

        let timeout = Duration::from_secs(20);
        assert!(
            VerifiedConnection::connect("127.0.0.1", port, wrong_key, timeout)
                .await
                .is_err()
        );
        let mut connection = VerifiedConnection::connect("127.0.0.1", port, host_key, timeout)
            .await
            .unwrap();
        let rejected = connection
            .authenticate_password("egfixture", "wrong password".into())
            .await
            .unwrap();
        assert!(!rejected.success());
        assert!(
            connection
                .authenticate_password("egfixture", "egfixturepass".into())
                .await
                .unwrap()
                .success()
        );
        let session = connection.open_sftp().await.unwrap();
        let root = session.list_directory(b"/".to_vec(), 100).await.unwrap();
        assert!(
            root.iter()
                .any(|entry| entry.filename.as_bytes() == b"upload")
        );
        let request = UploadRequest {
            profile: "integration".into(),
            revision: 1,
            endpoint: format!("127.0.0.1:{port}"),
            fingerprint: "fixture".into(),
            remote_directory: b"/upload".to_vec(),
            remote_name: remote_name.clone(),
            source: source.clone(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let uploaded = {
            let control = TransferControl::default();
            let paused = tokio::sync::Notify::new();
            let pending = upload_file(
                &session,
                request.clone(),
                identity.clone(),
                &recovery,
                control.clone(),
                |_| {
                    control.pause();
                    paused.notify_one();
                },
            );
            tokio::pin!(pending);
            tokio::select! {
                result = &mut pending => panic!("upload ended before pause: {result:?}"),
                _ = paused.notified() => {}
            }
            assert!(tokio::time::timeout(Duration::from_millis(180), &mut pending).await.is_err());
            assert!(session.sftp().metadata(remote_file.clone()).await.is_err());
            control.resume();
            pending.await.unwrap()
        };
        assert!(
            matches!(uploaded, UploadStatus::Published { .. }),
            "{uploaded:?}"
        );
        fs::write(
            &source,
            b"different content that must not replace the destination\n",
        )
        .unwrap();
        let updated_identity = FileIdentity::from_metadata(&fs::metadata(&source).unwrap());
        let conflict = upload_file(
            &session,
            request,
            updated_identity,
            &recovery,
            cancel.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(
            matches!(conflict, UploadStatus::Conflict { .. }),
            "{conflict:?}"
        );
        let outcome = download_file(
            &session,
            remote_file.clone(),
            download.clone(),
            cancel.clone(),
            |_| {},
        )
        .await
        .unwrap();
        assert!(
            matches!(outcome, DownloadStatus::Published { .. }),
            "{outcome:?}"
        );
        assert_eq!(fs::read(&download).unwrap(), b"SFTP fixture content\n");
        let conflict = download_file(
            &session,
            remote_file.clone(),
            download.clone(),
            cancel,
            |_| {},
        )
        .await
        .unwrap();
        assert!(matches!(conflict, DownloadStatus::Conflict), "{conflict:?}");
        assert_eq!(fs::read(&download).unwrap(), b"SFTP fixture content\n");

        let request = UploadRequest {
            profile: "integration".into(),
            revision: 1,
            endpoint: format!("127.0.0.1:{port}"),
            fingerprint: "fixture".into(),
            remote_directory: b"/upload".to_vec(),
            remote_name: folder_name,
            source: folder.clone(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let folder_identity =
            electro_goose::media::DirectoryIdentity::from_metadata(&fs::metadata(&folder).unwrap());
        let mut changed_request = request.clone();
        changed_request.remote_name = format!("{unique}-changed").into_bytes();
        let wrong_identity = electro_goose::media::DirectoryIdentity::from_metadata(
            &fs::metadata(&recovery).unwrap(),
        );
        assert!(
            upload_directory(
                &session,
                changed_request,
                wrong_identity,
                &recovery,
                cancel.clone(),
                |_| {}
            )
            .await
            .is_err()
        );
        let entries = session
            .list_directory(b"/upload".to_vec(), 100)
            .await
            .unwrap();
        assert!(
            !entries
                .iter()
                .any(|entry| entry.filename.as_bytes() == format!("{unique}-changed").as_bytes())
        );
        // Pause on the first acknowledged byte. Five private stages should
        // coexist, with the final two files still queued until resume.
        {
            let local = fixture.path().join("batched");
            fs::create_dir(&local).unwrap();
            for index in 0..7 {
                fs::write(local.join(index.to_string()), [index]).unwrap();
            }
            let identity = electro_goose::media::DirectoryIdentity::from_metadata(&fs::metadata(&local).unwrap());
            let mut batched = request.clone();
            batched.source = local;
            batched.remote_name = b"batched".to_vec();
            let control = TransferControl::default();
            let total = std::cell::Cell::new(0);
            let transfer = upload_directory(&session, batched, identity, &recovery, control.clone(), |offset| {
                assert!(offset > total.replace(offset));
                if offset == 1 { control.pause(); }
            });
            let observe = async {
                loop {
                    if control.is_paused() {
                        let entries = session.list_directory(b"/upload/batched".to_vec(), 10).await.unwrap();
                        if entries.len() >= 5 {
                            assert_eq!(entries.len(), 5);
                            assert!(entries.iter().all(|f| f.filename.as_bytes().starts_with(b".electro-goose-copy-")));
                            control.resume();
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            };
            let (result, ()) = tokio::join!(transfer, async { tokio::time::timeout(Duration::from_secs(15), observe).await.unwrap() });
            let result = result.unwrap();
            assert!(result.incomplete.is_none(), "{result:?}");
            assert_eq!(result.copied_files, 7);
            assert_eq!(total.get(), 7);
        }
        let transferred = std::cell::Cell::new(0);
        let track = |offset| assert!(offset > transferred.replace(offset));
        // Leave one transfer channel alongside the main session and other
        // active readers on this OpenSSH fixture (MaxSessions defaults to 10).
        let mut readers = Vec::new();
        for _ in 0..8 {
            readers.push(session.raw_sftp().await.unwrap());
        }
        let uploaded = upload_directory(
            &session,
            request.clone(),
            folder_identity.clone(),
            &recovery,
            cancel.clone(),
            track,
        )
        .await
        .unwrap();
        drop(readers);
        assert!(uploaded.incomplete.is_none(), "{uploaded:?}");
        assert_eq!(uploaded.copied_files, 10);
        let standalone = format!("/upload/{unique}-standalone").into_bytes();
        create_remote_folder(&session, standalone.clone()).await.unwrap();
        for (path, mode) in [
            (remote_file.clone(), 0o644),
            (remote_folder.clone(), 0o755),
            ([remote_folder.as_slice(), b"/nested"].concat(), 0o755),
            ([remote_folder.as_slice(), b"/nested/item.txt"].concat(), 0o644),
            (standalone, 0o755),
        ] {
            let attrs = session.sftp().metadata(path.clone()).await.unwrap();
            assert_eq!(attrs.permissions.unwrap() & 0o777, mode, "{path:?}");
        }
        let duplicate = upload_directory(
            &session,
            request.clone(),
            folder_identity.clone(),
            &recovery,
            cancel.clone(),
            |_| panic!("must not merge into an existing folder"),
        )
        .await
        .unwrap_err();
        assert_eq!(duplicate.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(duplicate.to_string().contains("already exists"));
        let total = (b"nested content".len() + b"root".len()
            + extra_files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()) as u64;
        assert_eq!(transferred.replace(0), total);
        let result = download_directory(
            &session,
            remote_folder.clone(),
            folder_download.clone(),
            cancel.clone(),
            track,
        )
        .await
        .unwrap();
        assert!(
            matches!(result.status, DownloadStatus::Published { bytes } if bytes == total),
            "{result:?}"
        );
        assert_eq!(
            fs::read(folder_download.join("nested/item.txt")).unwrap(),
            b"nested content"
        );
        assert_eq!(transferred.get(), total);
        for (name, bytes) in &extra_files {
            assert_eq!(fs::read(folder_download.join(name)).unwrap(), *bytes);
        }
        assert_eq!(fs::read(folder_download.join("root.txt")).unwrap(), b"root");
        assert!(folder_download.join("empty").is_dir());
        // Stop after an acknowledged chunk, then cancel the paused download.
        // The stage must not publish, and a fresh retry must be able to succeed.
        {
            let control = TransferControl::default();
            let paused = tokio::sync::Notify::new();
            let mut remote = remote_folder.clone();
            remote.extend_from_slice(b"/file 7.bin");
            let target = fixture.path().join("retry.bin");
            let pending = download_file(&session, remote.clone(), target.clone(), control.clone(), |_| {
                control.pause();
                paused.notify_one();
            });
            tokio::pin!(pending);
            tokio::select! {
                result = &mut pending => panic!("download ended before pause: {result:?}"),
                _ = paused.notified() => {}
            }
            assert!(tokio::time::timeout(Duration::from_millis(180), &mut pending).await.is_err());
            control.cancel();
            assert!(matches!(pending.await.unwrap(), DownloadStatus::Cancelled));
            assert!(!target.exists());
            let retry = download_file(&session, remote, target.clone(), TransferControl::default(), |_| {}).await.unwrap();
            assert!(matches!(retry, DownloadStatus::Published { .. }));
            assert_eq!(fs::read(target).unwrap(), extra_files[7].1);
        }
        let result = download_directory(
            &session,
            remote_folder,
            folder_download.clone(),
            cancel,
            |_| {},
        )
        .await
        .unwrap();
        assert!(
            matches!(result.status, DownloadStatus::Conflict),
            "{result:?}"
        );
        assert_eq!(
            fs::read(folder_download.join("nested/item.txt")).unwrap(),
            b"nested content"
        );
        // A source change during the nested file must identify the exact child
        // and leave only the previously published regular file in place.
        let partial = fixture.path().join("partial");
        let changed = partial.join("nested/changed.txt");
        fs::create_dir_all(partial.join("nested")).unwrap();
        fs::write(partial.join("first.txt"), b"a").unwrap();
        fs::write(&changed, b"b").unwrap();
        let mut partial_request = request.clone();
        partial_request.source = partial.clone();
        partial_request.remote_name = b"partial".to_vec();
        let result = upload_directory(
            &session,
            partial_request,
            electro_goose::media::DirectoryIdentity::from_metadata(&fs::metadata(&partial).unwrap()),
            &recovery,
            Arc::new(AtomicBool::new(false)),
            |offset| {
                if offset == 2 {
                    fs::write(&changed, b"changed while copying").unwrap();
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(result.copied_files, 1);
        assert!(matches!(
            &result.incomplete,
            Some(FolderUploadIssue::File { path, status: UploadStatus::Failed { error, recovery } })
                if *path == changed && error.contains("source") && recovery.is_file()
        ), "{result:?}");
        assert!(session.sftp().metadata(b"/upload/partial/first.txt".to_vec()).await.is_ok());
        assert!(session.list_directory(b"/upload/partial/nested".to_vec(), 10).await.unwrap().is_empty());
        let cancelled = Arc::new(AtomicBool::new(true));
        let mut cancel_request = request.clone();
        cancel_request.remote_name = format!("{unique}-cancelled").into_bytes();
        let result = upload_directory(
            &session,
            cancel_request,
            folder_identity,
            &recovery,
            cancelled,
            |_| {},
        )
        .await
        .unwrap();
        assert!(result.incomplete.is_some(), "{result:?}");
        let entries = session
            .list_directory(b"/upload".to_vec(), 100)
            .await
            .unwrap();
        assert!(
            !entries
                .iter()
                .any(|entry| entry.filename.as_bytes() == format!("{unique}-cancelled").as_bytes())
        );

        let parent = RemotePath::new(b"/upload".to_vec()).unwrap();
        let info = &entries.iter().find(|e| e.filename.as_bytes() == remote_name).unwrap().attrs;
        let file = RemoteEntry {
            path: parent.child(&remote_name).unwrap(),
            name: remote_name,
            kind: EntryKind::File,
            size: info.size,
            modified: info.mtime,
            access: Default::default(),
        };
        use sha2::{Digest, Sha256};
        let digest = electro_goose::remote::sftp_transfer::comparison_digest(&session, &file)
            .await
            .unwrap();
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(b"SFTP fixture content\n")));
        let folder = RemoteEntry {
            path: parent.child(&request.remote_name).unwrap(),
            name: request.remote_name,
            kind: EntryKind::Directory,
            size: None,
            modified: None,
            access: Default::default(),
        };
        let empty = RemoteEntry {
            path: folder.path.child(b"empty").unwrap(),
            name: b"empty".to_vec(),
            kind: EntryKind::Directory,
            size: None,
            modified: None,
            access: Default::default(),
        };
        assert!(session.delete_entry(&parent, &empty).await.is_err());
        let link = folder.path.child(b"linked-directory").unwrap();
        // OpenSSH's SFTP v3 SYMLINK takes the target before the link name.
        session
            .sftp()
            .symlink(parent.as_bytes().to_vec(), link.as_bytes().to_vec())
            .await
            .unwrap();
        assert!(
            session
                .sftp()
                .symlink_metadata(link.as_bytes().to_vec())
                .await
                .unwrap()
                .is_symlink()
        );
        let session = Arc::new(session);
        let remote = |path: &RemotePath| Target::Remote(session.clone(), path.clone());
        let details = inspect(&remote(&file.path), false).await;
        assert_eq!(details.kind, EntryKind::File);
        assert_eq!(details.size, file.size);
        assert!(details.created.is_none());
        assert!(details.modified.is_some());
        assert!(details.mode.is_some());
        let target = remote(&folder.path);
        let direct = inspect(&target, false).await.contents;
        assert_eq!((direct.files, direct.folders, direct.links), (9, 2, 1));
        assert_eq!(direct.bytes, u128::from(total) - b"nested content".len() as u128);
        let all = inspect(&target, true).await.contents;
        assert_eq!((all.files, all.folders, all.links), (10, 2, 1));
        assert_eq!(all.bytes, u128::from(total));
        assert_eq!(inspect(&remote(&link), true).await.kind, EntryKind::Symlink);

        let redirected = RemoteEntry {
            path: link,
            name: b"linked-directory".to_vec(),
            kind: EntryKind::Directory,
            size: None,
            modified: None,
            access: Default::default(),
        };
        assert!(
            session
                .delete_entry(&folder.path, &redirected)
                .await
                .is_err()
        );
        session.delete_entry(&parent, &folder).await.unwrap();
        let entries = session
            .list_directory(parent.as_bytes().to_vec(), 100)
            .await
            .unwrap();
        assert!(
            entries
                .iter()
                .all(|entry| entry.filename.as_bytes() != folder.name)
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.filename.as_bytes() == file.name)
        );
        check_remote_edit(session.clone(), file.clone(), &recovery).await;
        session.delete_entry(&parent, &file).await.unwrap();
        let entries = session
            .list_directory(parent.as_bytes().to_vec(), 100)
            .await
            .unwrap();
        assert!(
            entries
                .iter()
                .all(|entry| entry.filename.as_bytes() != file.name)
        );

        // Cross both OpenSSH READDIR packet boundaries and UI page boundaries.
        use electro_goose::{
            file_operations::PAGE_SIZE, remote::listing::Browser, remote_workspace::RemoteWorkspace,
        };
        let total = PAGE_SIZE * 2 + 7;
        let script = format!(
            "mkdir /home/egfixture/upload/pages && cd /home/egfixture/upload/pages && for i in $(seq 1 {total}); do : > item-$i; done"
        );
        container
            .exec(
                ExecCommand::new(["sh", "-ec", &script])
                    .with_cmd_ready_condition(CmdWaitFor::exit_code(0)),
            )
            .await
            .unwrap();
        let path = parent.child(b"pages").unwrap();
        let browser = Browser::new(runtime.handle(), session.clone(), path.clone());
        let mut state = RemoteWorkspace::new(path.clone(), 1);
        let token = state.reload();
        for expected in [PAGE_SIZE, 2 * PAGE_SIZE, total] {
            let page = browser.request(PAGE_SIZE).await.unwrap().unwrap();
            assert!(state.finish_page(token, Ok(page)));
            assert_eq!(state.counts(), (0, expected));
            assert_eq!(state.partial(), expected != total);
            let entry = state.visible_entry(expected - 1).unwrap();
            let attrs = session.sftp().symlink_metadata(entry.path.as_bytes().to_vec()).await.unwrap();
            assert!(entry.access.mode.is_some());
            assert_eq!(entry.access.mode, attrs.permissions);
            assert_eq!(entry.access.uid, attrs.uid);
            assert_eq!(entry.access.gid, attrs.gid);
        }
        assert_eq!(
            state
                .visible_entries()
                .map(|entry| &entry.path)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            total
        );
        let browser = Browser::new(runtime.handle(), session.clone(), path.clone());
        let token = state.reload();
        assert!(state.finish_page(
            token,
            Ok(browser.request(usize::MAX).await.unwrap().unwrap())
        ));
        state.select_all();
        assert_eq!(state.selection_count(), total);

        let sort = electro_goose::FileSort { column: electro_goose::FileColumn::Name, descending: true };
        let browser = Browser::with_sort(runtime.handle(), session.clone(), path.clone(), Some(sort));
        let token = state.reload();
        assert!(state.finish_page(token, Ok(browser.request(PAGE_SIZE).await.unwrap().unwrap())));
        assert!(!state.partial());
        assert_eq!(state.selection_count(), total);
        let names: Vec<_> = state.visible_entries().map(|entry| &entry.name).collect();
        assert!(names.windows(2).all(|pair| pair[0] > pair[1]));
        assert!(
            session
                .list_directory(path.as_bytes().to_vec(), PAGE_SIZE)
                .await
                .is_err()
        );
    });
}

async fn check_remote_edit(
    session: Arc<electro_goose::remote::transport::RemoteSession>,
    mut file: RemoteEntry,
    recovery: &std::path::Path,
) {
    use electro_goose::remote::sftp_transfer::edit::RemoteEdit;
    use std::os::unix::fs::PermissionsExt;
    let path = file.path.as_bytes().to_vec();
    let sftp = session.sftp();
    let attrs = sftp.symlink_metadata(path.clone()).await.unwrap();
    file.access.mode = attrs.permissions;
    file.access.uid = attrs.uid;
    file.access.gid = attrs.gid;
    let mut edit = RemoteEdit::download(
        session.clone(),
        file,
        "fixture".into(),
        "key".into(),
        TransferControl::default(),
    )
    .await
    .unwrap();
    let local = edit.path().to_owned();
    let dir = local.parent().unwrap();
    assert_eq!(
        fs::metadata(dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(fs::read(&local).unwrap(), b"SFTP fixture content\n");
    assert!(!edit.sync(recovery).await.unwrap());
    fs::write(&local, b"").unwrap();
    assert!(edit.sync(recovery).await.unwrap());
    assert!(sftp.read(path.clone()).await.unwrap().is_empty());
    let replacement = dir.join("replacement");
    fs::write(&replacement, b"replacement").unwrap();
    fs::rename(&replacement, &local).unwrap();
    assert!(edit.sync(recovery).await.unwrap());
    assert_eq!(sftp.read(path.clone()).await.unwrap(), b"replacement");
    let updated = sftp.symlink_metadata(path.clone()).await.unwrap();
    assert_eq!(attrs.permissions, updated.permissions);
    // A different writer can preserve both the size and the SFTP timestamp.
    sftp.write(path.clone(), b"conflicting").await.unwrap();
    sftp.set_metadata(
        path.clone(),
        russh_sftp::protocol::FileAttributes {
            atime: updated.atime,
            mtime: updated.mtime,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    fs::write(&local, b"unsynced").unwrap();
    edit.retain_on_drop();
    assert!(
        edit.sync(recovery)
            .await
            .unwrap_err()
            .contains("remote file changed")
    );
    assert_eq!(sftp.read(path).await.unwrap(), b"conflicting");
    drop(edit);
    assert_eq!(fs::read(&local).unwrap(), b"unsynced");
    fs::remove_file(&local).unwrap();
    fs::remove_dir(dir).unwrap();
}
