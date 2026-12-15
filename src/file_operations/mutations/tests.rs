use super::*;
use crate::file_operations::FileOperationQueue;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::file_operations::{RecordedMutation, RecordedPath};
use tokio::runtime::{Builder, Runtime};

fn queue() -> (Runtime, FileOperationQueue) {
    let runtime = Builder::new_current_thread().build().unwrap();
    let queue = FileOperationQueue::new(runtime.handle());
    (runtime, queue)
}

fn assert_io_kind(error: OperationError, expected: io::ErrorKind) {
    assert!(
        matches!(&error, OperationError::Filesystem { source, .. } if source.kind() == expected),
        "expected {expected:?}, got {error:?}"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn copies_report_bytes_and_publish_the_completed_file() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("video");
    let destination = root.path().join("video copy");
    let bytes = vec![0xa5; 3 * 1024 * 1024];
    fs::write(&source, &bytes).unwrap();
    let (runtime, queue) = queue();
    let mut copy = queue
        .submit_mutation(FileMutation::Copy {
            source: source.clone(),
            destination: destination.clone(),
        })
        .unwrap();
    assert_eq!(copy.progress().status, MutationStatus::Queued);

    runtime.block_on(async {
        let mut latest = copy.progress();
        while let Some(progress) = copy.next_progress().await {
            assert!(progress.bytes_copied >= latest.bytes_copied);
            latest = progress;
        }
        assert_eq!(latest.status, MutationStatus::Completed);
        assert_eq!(latest.bytes_copied, bytes.len() as u64);
        assert_eq!(latest.total_bytes, Some(bytes.len() as u64));
        assert_eq!(latest.percent_copied(), Some(100));
        let outcome = copy.result().await.unwrap();
        assert_eq!(outcome.path, Some(destination.clone()));
        assert!(outcome.cleanup_warning.is_none());
    });
    assert_eq!(fs::read(&destination).unwrap(), bytes);
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn copy_emits_a_nonterminal_byte_update() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let destination = root.path().join("copy");
    let total = 1024 * 1024;
    fs::File::create_new(&source)
        .unwrap()
        .set_len(total)
        .unwrap();
    let (mut job, handle) = QueuedMutation::new(FileMutation::Copy {
        source: source.clone(),
        destination: destination.clone(),
    });
    job.reporter.set_status(MutationStatus::Running);
    transfer::copy(&source, &destination, &mut job.reporter).unwrap();

    // Check the live update independently of the queue's coalesced terminal update.
    let progress = handle.progress();
    assert_eq!(progress.status, MutationStatus::Running);
    assert_eq!(progress.total_bytes, Some(total));
    assert!(progress.bytes_copied > 0);
    assert!(job.reporter.snapshot.bytes_copied == total);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn creates_renames_and_moves_in_queue_order_without_replacing_entries() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let renamed = root.path().join("renamed");
    let parent = root.path().join("parent");
    let destination = parent.join("moved");
    let history = FileHistory::open(root.path()).unwrap();
    let runtime = Builder::new_current_thread().build().unwrap();
    let queue = FileOperationQueue::with_history(runtime.handle(), Some(history));
    let operations = [
        (
            FileMutation::CreateDirectory {
                path: source.clone(),
            },
            &source,
        ),
        (
            FileMutation::CreateDirectory {
                path: parent.clone(),
            },
            &parent,
        ),
        (
            FileMutation::Rename {
                source: source.clone(),
                name: "renamed".into(),
            },
            &renamed,
        ),
        (
            FileMutation::Move {
                source: renamed.clone(),
                destination: destination.clone(),
            },
            &destination,
        ),
    ];
    let handles = operations.map(|(request, path)| (queue.submit_mutation(request).unwrap(), path));
    assert_ne!(handles[0].0.id(), handles[1].0.id());

    runtime.block_on(async {
        for (handle, path) in handles {
            let outcome = handle.result().await.unwrap();
            assert_eq!(outcome.path.as_ref(), Some(path));
            assert!(outcome.history_warning.is_none());
        }
        let conflict = queue
            .submit_mutation(FileMutation::Move {
                source: destination.clone(),
                destination: parent.clone(),
            })
            .unwrap();
        assert_io_kind(
            conflict.result().await.unwrap_err(),
            io::ErrorKind::AlreadyExists,
        );
        let invalid = queue
            .submit_mutation(FileMutation::Rename {
                source: destination.clone(),
                name: "../other".into(),
            })
            .unwrap();
        assert_io_kind(
            invalid.result().await.unwrap_err(),
            io::ErrorKind::InvalidInput,
        );
    });
    assert!(!source.exists() && !renamed.exists());
    assert!(destination.is_dir());
    drop(queue);
    drop(runtime);

    let history = FileHistory::open(root.path()).unwrap();
    let recorded: Vec<_> = history
        .entries()
        .unwrap()
        .into_iter()
        .map(|entry| entry.operation)
        .collect();
    assert_eq!(
        recorded,
        [
            RecordedMutation::CreateDirectory {
                path: RecordedPath(source.clone()),
            },
            RecordedMutation::CreateDirectory {
                path: RecordedPath(parent),
            },
            RecordedMutation::Rename {
                source: RecordedPath(source),
                destination: RecordedPath(renamed.clone()),
            },
            RecordedMutation::Move {
                source: RecordedPath(renamed),
                destination: RecordedPath(destination),
            },
        ]
    );
}

#[test]
fn journal_failure_is_reported_with_the_committed_result() {
    let root = tempfile::tempdir().unwrap();
    let history = FileHistory::open(root.path()).unwrap();
    fs::write(root.path().join("history.jsonl"), b"unrecognized data").unwrap();
    let runtime = Builder::new_current_thread().build().unwrap();
    let queue = FileOperationQueue::with_history(runtime.handle(), Some(history));
    let path = root.path().join("created");
    let operation = queue
        .submit_mutation(FileMutation::CreateDirectory { path: path.clone() })
        .unwrap();
    let outcome = runtime.block_on(operation.result()).unwrap();

    assert!(path.is_dir());
    assert_eq!(outcome.path, Some(path));
    assert_io_kind(outcome.history_warning.unwrap(), io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read(root.path().join("history.jsonl")).unwrap(),
        b"unrecognized data"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn rename_can_change_only_the_case_of_a_filename() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("report");
    fs::write(&source, b"test report").unwrap();
    let (runtime, queue) = queue();
    let rename = queue
        .submit_mutation(FileMutation::Rename {
            source,
            name: "Report".into(),
        })
        .unwrap();
    runtime.block_on(rename.result()).unwrap();
    assert_eq!(
        fs::read_dir(root.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name(),
        "Report"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn folder_copy_preserves_links_and_rejects_aliases_into_its_source() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("folder");
    let destination = root.path().join("copy");
    let alias = root.path().join("alias");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("file"), b"contents").unwrap();
    symlink("file", source.join("link")).unwrap();
    symlink("missing", source.join("dangling")).unwrap();
    symlink("folder", &alias).unwrap();

    let (runtime, queue) = queue();
    runtime.block_on(async {
        for (target, expected) in [
            (alias.join("nested copy"), io::ErrorKind::InvalidInput),
            (source.join("dangling"), io::ErrorKind::AlreadyExists),
        ] {
            let copy = queue
                .submit_mutation(FileMutation::Copy {
                    source: source.clone(),
                    destination: target,
                })
                .unwrap();
            assert_io_kind(copy.result().await.unwrap_err(), expected);
        }
        let mut copy = queue
            .submit_mutation(FileMutation::Copy {
                source: source.clone(),
                destination: destination.clone(),
            })
            .unwrap();
        while copy.next_progress().await.is_some() {}
        assert_eq!(copy.progress().bytes_copied, 8);
        assert_eq!(copy.progress().total_bytes, None);
        assert!(copy.result().await.unwrap().cleanup_warning.is_none());
    });
    assert_eq!(fs::read(destination.join("file")).unwrap(), b"contents");
    assert_eq!(
        fs::read_link(destination.join("link")).unwrap(),
        Path::new("file")
    );
    assert_eq!(
        fs::read_link(destination.join("dangling")).unwrap(),
        Path::new("missing")
    );
    assert_eq!(fs::read_dir(&source).unwrap().count(), 3);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn failed_and_cancelled_copies_leave_no_output_or_staging_folders() {
    use std::os::unix::net::UnixListener;

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("folder");
    let destination = root.path().join("copy");
    fs::create_dir(&source).unwrap();
    let _socket = UnixListener::bind(source.join("socket")).unwrap();
    let (runtime, queue) = queue();
    let request = || FileMutation::Copy {
        source: source.clone(),
        destination: destination.clone(),
    };
    let mut cancelled = queue.submit_mutation(request()).unwrap();
    cancelled.cancel();
    let mut failed = queue.submit_mutation(request()).unwrap();

    runtime.block_on(async {
        while cancelled.next_progress().await.is_some() {}
        assert_eq!(cancelled.progress().status, MutationStatus::Cancelled);
        assert!(matches!(
            cancelled.result().await,
            Err(OperationError::Cancelled)
        ));

        while failed.next_progress().await.is_some() {}
        assert_eq!(failed.progress().status, MutationStatus::Failed);
        assert_io_kind(
            failed.result().await.unwrap_err(),
            io::ErrorKind::Unsupported,
        );
    });
    assert!(source.is_dir());
    assert!(!destination.exists());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn delete_removes_folder_contents_and_preserves_symlink_targets() {
    #[cfg(target_os = "linux")]
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    #[cfg(target_os = "linux")]
    let file = root.path().join(OsStr::from_bytes(b"file-\xff"));
    #[cfg(not(target_os = "linux"))]
    let file = root.path().join("file");
    let empty = root.path().join("empty");
    let folder = root.path().join("folder");
    let outside = root.path().join("outside");
    let link = root.path().join("link");
    fs::write(&file, b"delete me").unwrap();
    fs::create_dir(&empty).unwrap();
    fs::create_dir_all(folder.join("nested")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(folder.join("nested/child"), b"delete me").unwrap();
    fs::write(outside.join("keep"), b"keep me").unwrap();
    symlink(&outside, &link).unwrap();
    symlink(&outside, folder.join("nested/linked-dir")).unwrap();

    let (runtime, queue) = queue();
    let handles = queue
        .submit_mutations(
            [&file, &link, &folder, &empty]
                .into_iter()
                .map(|path| FileMutation::Delete { path: path.clone() })
                .collect(),
        )
        .unwrap();
    let results = runtime.block_on(async {
        let mut results = Vec::new();
        for handle in handles {
            results.push(handle.result().await);
        }
        results
    });
    assert!(results[0].is_ok());
    assert!(results[1].is_ok());
    assert!(results[2].is_ok());
    assert!(results[3].is_ok());
    assert!(!file.exists());
    assert!(link.symlink_metadata().is_err());
    assert!(!folder.exists());
    assert_eq!(fs::read(outside.join("keep")).unwrap(), b"keep me");
    assert!(!empty.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn trash_reports_missing_items() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, queue) = queue();
    let trash = queue
        .submit_mutation(FileMutation::Trash {
            path: root.path().join("missing"),
        })
        .unwrap();
    assert_io_kind(
        runtime.block_on(trash.result()).unwrap_err(),
        io::ErrorKind::NotFound,
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires permission to write to the macOS Trash"]
fn trash_moves_a_group_without_following_symlinks() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    let link = root.path().join(root.path().file_name().unwrap());
    let folder = root.path().join("folder");
    fs::write(&target, b"keep me").unwrap();
    symlink(&target, &link).unwrap();
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("child"), b"folder contents").unwrap();

    let (runtime, queue) = queue();
    let paths = [link.clone(), folder.clone()];
    let handles = queue
        .submit_mutations(
            paths
                .iter()
                .cloned()
                .map(|path| FileMutation::Trash { path })
                .collect(),
        )
        .unwrap();
    let restored = runtime.block_on(async {
        let mut restored = Vec::new();
        for (handle, original) in handles.into_iter().zip(paths) {
            let result = async {
                let outcome = handle.result().await.map_err(|error| error.to_string())?;
                let trashed = outcome
                    .path
                    .ok_or("Trash did not report the item's location")?;
                let removed = original.symlink_metadata().is_err();
                // Restore each fixture for cleanup even if another item failed.
                queue
                    .submit_mutation(FileMutation::Move {
                        source: trashed,
                        destination: original,
                    })
                    .map_err(|error| error.to_string())?
                    .result()
                    .await
                    .map_err(|error| error.to_string())?;
                Ok::<_, String>(removed)
            }
            .await;
            restored.push(result);
        }
        restored
    });
    assert_eq!(restored, [Ok(true), Ok(true)]);
    assert_eq!(fs::read_link(link).unwrap(), target);
    assert_eq!(fs::read(target).unwrap(), b"keep me");
    assert_eq!(fs::read(folder.join("child")).unwrap(), b"folder contents");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod archive_tests {
    use super::*;
    use crate::archive::{ArchiveOptions, Format};
    use std::os::unix::{ffi::OsStrExt, fs::symlink};

    fn run(
        root: &Path,
        sources: &[&str],
        destination: &str,
        format: Format,
        extract: bool,
        password: &str,
    ) -> Result<MutationOutcome, OperationError> {
        let (runtime, queue) = queue();
        let operation = FileMutation::Archive {
            sources: sources.iter().map(|s| root.join(s)).collect(),
            destination: root.join(destination),
            options: ArchiveOptions::new(format, extract, password.to_string()).unwrap(),
        };
        if !password.is_empty() {
            assert!(!format!("{operation:?}").contains(password));
        }
        runtime.block_on(queue.submit_mutation(operation).unwrap().result())
    }

    #[test]
    fn archive_round_trip_preserves_selection_and_empty_folders() {
        for format in [Format::Zip, Format::StoredZip, Format::TarGz, Format::Tar] {
            let fixture = tempfile::tempdir().unwrap();
            let root = fixture.path();
            fs::create_dir_all(root.join("folder/empty")).unwrap();
            fs::write(root.join("folder/.hidden"), [42; 12345]).unwrap();
            fs::write(root.join("sample"), "sample text").unwrap();
            run(root, &["folder", "sample"], "archive", format, false, "").unwrap();
            run(root, &["archive"], "output", format, true, "").unwrap();
            assert!(root.join("output/folder/empty").is_dir());
            assert_eq!(
                fs::read(root.join("output/folder/.hidden")).unwrap(),
                vec![42; 12345]
            );
            assert_eq!(
                fs::read(root.join("output/sample")).unwrap(),
                b"sample text"
            );
            assert_io_kind(
                run(root, &["archive"], "output", format, true, "").unwrap_err(),
                io::ErrorKind::AlreadyExists,
            );
            assert_io_kind(
                run(root, &["folder"], "sample", format, false, "").unwrap_err(),
                io::ErrorKind::AlreadyExists,
            );
            assert_eq!(fs::read(root.join("sample")).unwrap(), b"sample text");
        }
    }

    #[test]
    fn encrypted_zip_requires_correct_password_without_leaving_partial_output() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(root.join("item"), "private").unwrap();
        run(
            root,
            &["item"],
            "archive",
            Format::Zip,
            false,
            "secure password",
        )
        .unwrap();
        for password in ["", "wrong password"] {
            assert!(run(root, &["archive"], "output", Format::Zip, true, password).is_err());
            assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        }
        run(
            root,
            &["archive"],
            "output",
            Format::Zip,
            true,
            "secure password",
        )
        .unwrap();
        assert_eq!(fs::read(root.join("output/item")).unwrap(), b"private");
        assert!(ArchiveOptions::new(Format::TarGz, false, "password".into()).is_err());
    }

    #[test]
    fn archive_rejects_links_and_traversal_and_preserves_native_tar_names() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::create_dir(root.join("folder")).unwrap();
        symlink("../folder", root.join("folder/link")).unwrap();
        assert!(run(root, &["folder"], "archive", Format::Zip, false, "").is_err());
        assert!(!root.join("archive").exists());
        let mut zip = zip::ZipWriter::new(fs::File::create_new(root.join("bad.zip")).unwrap());
        zip.start_file("../../escaped", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"bad").unwrap();
        zip.finish().unwrap();
        assert!(run(root, &["bad.zip"], "output", Format::Zip, true, "").is_err());
        assert!(!root.join("escaped").exists());
        assert!(!root.join("output").exists());

        let name = if cfg!(target_os = "macos") {
            OsStr::new("native-文")
        } else {
            OsStr::from_bytes(b"native-\xff")
        };
        fs::create_dir(root.join("native")).unwrap();
        fs::write(root.join("native").join(name), "ok").unwrap();
        run(root, &["native"], "archive", Format::TarGz, false, "").unwrap();
        run(root, &["archive"], "output", Format::TarGz, true, "").unwrap();
        assert_eq!(
            fs::read(root.join("output/native").join(name)).unwrap(),
            b"ok"
        );
    }
}
