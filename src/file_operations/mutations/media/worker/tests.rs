use super::*;
use crate::{
    file_operations::{FileHistory, FileMutation, RecordedMutation, mutations::*},
    media::MergeSelection,
};
use std::{
    cell::RefCell,
    os::unix::{
        ffi::OsStringExt,
        fs::{PermissionsExt, symlink},
    },
};
use tempfile::TempDir;

#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Comparison,
    Candidate,
    Sidecar,
    Trash,
}

type Hook = Box<dyn FnMut(At, &Path, &Path)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = RefCell::new(None);
}

pub(super) fn before_publish(path: &Path, plan: &CopyPlan, after_sidecar: bool) {
    let moment = if after_sidecar {
        At::Sidecar
    } else {
        At::Candidate
    };
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(moment, path, &path.join(&plan.media.name));
        }
    });
}

pub(super) fn during_comparison(source: &Path, destination: &Path) {
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(At::Comparison, source, destination);
        }
    });
}

pub(super) fn before_trash(payload: &Path) {
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(At::Trash, payload, payload);
        }
    });
}

struct Fixture {
    _root: TempDir,
    source: PathBuf,
    destination: PathBuf,
    trash: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = Self {
            source: root.path().join("source"),
            destination: root.path().join("destination"),
            trash: root.path().join("trash"),
            _root: root,
        };
        for folder in [&fixture.source, &fixture.destination, &fixture.trash] {
            fs::create_dir(folder).unwrap();
        }
        fixture
    }

    fn request(&self, name: &OsStr, selection: MergeSelection) -> MediaCopyRequest {
        let source = self.source.join(name);
        MediaCopyRequest {
            source_identity: FileIdentity::from_metadata(&fs::symlink_metadata(&source).unwrap()),
            source_directory: identity(&self.source),
            destination_directory: identity(&self.destination),
            destination: self.destination.clone(),
            source,
            selection,
        }
    }

    fn write(&self, name: &str) {
        fs::write(self.source.join(name), b"original media").unwrap();
    }

    fn copy(&self, name: &str, selection: MergeSelection) -> MutationOutcome {
        let request = self.request(OsStr::new(name), selection);
        execute(FileMutation::CopyMedia(request), None).unwrap()
    }

    fn fake_trash(&self, path: &Path, _: &Reporter) -> Result<(), OperationError> {
        let name = entry_name(path)?;
        at(
            fs::rename(path, self.trash.join(name)),
            path,
            "move to test Trash",
        )
    }

    fn no_staging(&self) {
        for entry in fs::read_dir(&self.destination).unwrap() {
            assert!(
                !entry
                    .unwrap()
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b".electro-goose-media-")
            );
        }
    }
}

fn identity(path: &Path) -> DirectoryIdentity {
    DirectoryIdentity::from_metadata(&fs::metadata(path).unwrap())
}

fn execute(
    mutation: FileMutation,
    history: Option<&FileHistory>,
) -> Result<MutationOutcome, OperationError> {
    let (mut job, _) = QueuedMutation::new(mutation);
    run_mutation(job.operation, &mut job.reporter, history)
}

fn copied(outcome: MutationOutcome) -> MediaUndoRecord {
    assert!(outcome.cleanup_warning.is_none(), "{outcome:?}");
    assert!(outcome.history_warning.is_none(), "{outcome:?}");
    match outcome.media {
        Some(MediaMutationOutcome::Copied(record)) => record,
        _ => panic!("expected copy to commit: {outcome:?}"),
    }
}

#[test]
fn records_committed_paths_and_duplicate_keeps_existing_settings() {
    let fixture = Fixture::new();
    fixture.write("holiday.MOV");
    let request =
        |selection| FileMutation::CopyMedia(fixture.request(OsStr::new("holiday.MOV"), selection));
    let history = FileHistory::open(fixture._root.path()).unwrap();
    let expected_sidecar = MergeSelection::Whole.sidecar().unwrap().unwrap();

    let record = copied(execute(request(MergeSelection::Whole), Some(&history)).unwrap());
    assert_eq!(fs::read(record.media_path()).unwrap(), b"original media");
    assert_eq!(
        fs::read(record.sidecar_path().unwrap()).unwrap(),
        expected_sidecar
    );
    let invalid_draft = MergeSelection::Range {
        start: 4.0,
        end: 3.0,
        duration: 5.0,
    };
    let duplicate = execute(request(invalid_draft), Some(&history)).unwrap();
    assert!(matches!(
        duplicate.media,
        Some(MediaMutationOutcome::AlreadyExists)
    ));
    assert_eq!(duplicate.path.as_deref(), Some(record.media_path()));
    assert_eq!(
        fs::read(record.sidecar_path().unwrap()).unwrap(),
        expected_sidecar
    );
    let entries = history.entries().unwrap();
    let [entry] = entries.as_slice() else {
        panic!("{entries:?}");
    };
    assert!(
        matches!(&entry.operation, RecordedMutation::CopyMedia { destination, sidecar: Some(sidecar), .. }
        if destination.0 == record.media_path() && sidecar.0 == record.sidecar_path().unwrap())
    );
    fixture.no_staging();
}

#[test]
fn numbering_respects_non_utf8_names_links_directories_and_stem_conflicts() {
    let fixture = Fixture::new();
    let name = OsString::from_vec(b"day.one-\xff.MOV".to_vec());
    assert_eq!(numbered(&name, 6).as_encoded_bytes(), b"day.one-\xff_6.MOV");
    let name = match fs::write(fixture.source.join(&name), b"selected") {
        Ok(()) => name,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
            ) || error.raw_os_error() == Some(rustix::io::Errno::ILSEQ.raw_os_error()) =>
        {
            // This volume does not accept the raw fixture name. Exercise publication here
            // with a valid filename while preserving the native-byte assertion above.
            let name = OsString::from("day.one.MOV");
            fs::write(fixture.source.join(&name), b"selected").unwrap();
            name
        }
        Err(error) => panic!("could not create filename fixture: {error}"),
    };
    fs::write(fixture.destination.join(&name), b"occupied").unwrap();
    let candidate = |number| fixture.destination.join(numbered(&name, number));
    fs::create_dir(candidate(1)).unwrap();
    symlink("somewhere", candidate(2)).unwrap();
    fs::write(candidate(3).with_extension("json"), b"orphan").unwrap();
    fs::write(candidate(4).with_extension("mkv"), b"Compy video").unwrap();
    fs::write(candidate(5).with_extension("unfamiliar"), b"possible video").unwrap();

    let request = fixture.request(&name, MergeSelection::Whole);
    let record = copied(execute(FileMutation::CopyMedia(request), None).unwrap());
    assert_eq!(
        record.media_path().file_name(),
        Some(numbered(&name, 6).as_os_str())
    );
    assert_eq!(
        record.sidecar_path().unwrap().file_name(),
        candidate(6).with_extension("json").file_name()
    );
    assert_eq!(fs::read(candidate(0)).unwrap(), b"occupied");
    assert!(candidate(1).is_dir());
    assert_eq!(fs::read_link(candidate(2)).unwrap(), Path::new("somewhere"));
    assert_eq!(
        fs::read(candidate(3).with_extension("json")).unwrap(),
        b"orphan"
    );
    assert_eq!(
        fs::read(candidate(4).with_extension("mkv")).unwrap(),
        b"Compy video"
    );
    assert_eq!(
        fs::read(candidate(5).with_extension("unfamiliar")).unwrap(),
        b"possible video"
    );
    fixture.no_staging();
}

#[test]
fn honors_live_case_equivalence_and_keeps_default_sidecar_free() {
    let fixture = Fixture::new();
    fixture.write("album.mov");
    fs::write(
        fixture.destination.join("ALBUM.JSON"),
        b"existing configuration",
    )
    .unwrap();
    let equivalent = fixture.destination.join("album.json").exists();
    let default = copied(fixture.copy("album.mov", MergeSelection::Default));
    assert!(default.sidecar_path().is_none());
    let expected = if equivalent {
        "album_1.mov"
    } else {
        "album.mov"
    };
    assert_eq!(default.media_path().file_name(), Some(OsStr::new(expected)));
    assert_eq!(
        fs::read(fixture.destination.join("ALBUM.JSON")).unwrap(),
        b"existing configuration"
    );

    fixture.write("visit.mov");
    fs::write(
        fixture.destination.join("VISIT.MKV"),
        b"existing Compy video",
    )
    .unwrap();
    fs::write(fixture.destination.join("unrelated.MOV"), b"unrelated").unwrap();
    let whole = copied(fixture.copy("visit.mov", MergeSelection::Whole));
    let expected = if equivalent {
        "visit_1.mov"
    } else {
        "visit.mov"
    };
    assert_eq!(whole.media_path().file_name(), Some(OsStr::new(expected)));
    fixture.no_staging();
}

#[test]
fn rejects_source_replaced_during_duplicate_comparison_and_aliased_destination() {
    let fixture = Fixture::new();
    fixture.write("image.JPG");
    fs::write(fixture.destination.join("image.JPG"), b"original media").unwrap();
    HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(|point, source, _| {
            if point == At::Comparison {
                fs::rename(source, source.with_extension("old")).unwrap();
                fs::write(source, b"original media").unwrap();
            }
        }))
    });
    let request = fixture.request(OsStr::new("image.JPG"), MergeSelection::Default);
    assert!(execute(FileMutation::CopyMedia(request), None).is_err());
    HOOK.with_borrow_mut(|hook| hook.take());

    let alias = fixture._root.path().join("alias");
    symlink(&fixture.source, &alias).unwrap();
    let mut request = fixture.request(OsStr::new("image.JPG"), MergeSelection::Default);
    request.destination = alias;
    request.destination_directory = identity(&fixture.source);
    assert!(
        execute(FileMutation::CopyMedia(request), None)
            .unwrap_err()
            .to_string()
            .contains("match")
    );
    fixture.no_staging();
}

#[test]
fn publication_races_recheck_duplicates_and_number_both_outputs() {
    let fixture = Fixture::new();
    fixture.write("movie.mov");
    HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(|point, _, candidate| {
            if point == At::Candidate && candidate.ends_with("movie.mov") && !candidate.exists() {
                fs::write(candidate, b"original media").unwrap();
            }
        }))
    });
    let duplicate = fixture.copy("movie.mov", MergeSelection::Whole);
    assert!(matches!(
        duplicate.media,
        Some(MediaMutationOutcome::AlreadyExists)
    ));
    assert!(!fixture.destination.join("movie.json").exists());

    fixture.write("clip.mov");
    HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(|point, _, candidate| {
            if point == At::Sidecar && candidate.ends_with("clip.mov") {
                assert!(candidate.with_extension("json").is_file());
                fs::write(candidate, b"other app").unwrap();
            }
        }))
    });
    let copy = copied(fixture.copy("clip.mov", MergeSelection::Whole));
    HOOK.with_borrow_mut(|hook| hook.take());
    assert_eq!(
        copy.media_path().file_name(),
        Some(OsStr::new("clip_1.mov"))
    );
    assert_eq!(
        copy.sidecar_path().unwrap().file_name(),
        Some(OsStr::new("clip_1.json"))
    );
    assert_eq!(
        fs::read(fixture.destination.join("clip.mov")).unwrap(),
        b"other app"
    );
    assert!(!fixture.destination.join("clip.json").exists());
    fixture.no_staging();
}

#[test]
fn cancellation_and_failure_after_settings_publish_roll_back_the_pair() {
    let fixture = Fixture::new();
    fixture.write("clip.mov");
    let request = || fixture.request(OsStr::new("clip.mov"), MergeSelection::Whole);
    let (mut job, handle) = QueuedMutation::new(FileMutation::CopyMedia(request()));
    let cancellation = handle.cancellation();
    HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move |point, _, _| {
            if point == At::Sidecar {
                cancellation.cancel();
            }
        }))
    });
    assert!(matches!(
        run_mutation(job.operation, &mut job.reporter, None),
        Err(OperationError::Cancelled)
    ));
    assert_eq!(fs::read_dir(&fixture.destination).unwrap().count(), 0);

    let source = fixture.source.join("clip.mov");
    HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move |point, _, _| {
            if point == At::Sidecar {
                fs::write(&source, b"changed during publication").unwrap();
            }
        }))
    });
    let error = execute(FileMutation::CopyMedia(request()), None).unwrap_err();
    HOOK.with_borrow_mut(|hook| hook.take());
    assert!(error.to_string().contains("changed"));
    assert_eq!(fs::read_dir(&fixture.destination).unwrap().count(), 0);
}

#[test]
fn recovers_unfinished_copy_and_leaves_a_locked_stage_alone() {
    let fixture = Fixture::new();
    fixture.write("clip.mov");
    let request = fixture.request(OsStr::new("clip.mov"), MergeSelection::Whole);
    let mutation = || FileMutation::RecoverMedia {
        destination: fixture.destination.clone(),
        destination_directory: request.destination_directory.clone(),
    };
    let destination =
        Directory::open(&fixture.destination, &request.destination_directory).unwrap();
    let source = Directory::open(&fixture.source, &request.source_directory).unwrap();
    let (mut job, _) = QueuedMutation::new(mutation());
    assert!(destination.lock(true, &job.reporter).unwrap());
    {
        let stage = Stage::create(&destination.location).unwrap();
        let mut input = source.location.open_entry(OsStr::new("clip.mov")).unwrap();
        let mut buffer = vec![0; COPY_BUFFER_SIZE];
        let settings = request.selection.sidecar().unwrap().unwrap();
        let files = PreparedFiles::write(
            &stage,
            &mut input,
            Some(&settings),
            &mut job.reporter,
            &mut buffer,
        )
        .unwrap();
        let plan = CopyPlan::new(OsString::from("clip.mov"), &files);
        stage.record(State::Copy(plan)).unwrap();
        assert!(
            stage
                .publish(journal::SETTINGS, OsStr::new("clip.json"))
                .unwrap()
        );

        assert!(execute(mutation(), None).unwrap().path.is_none());
        assert!(fixture.destination.join("clip.json").exists());
    }
    drop(destination);

    assert!(execute(mutation(), None).unwrap().path.is_some());
    assert_eq!(fs::read_dir(&fixture.destination).unwrap().count(), 0);
    assert!(execute(mutation(), None).unwrap().path.is_none());
}

#[test]
fn recovery_clears_empty_interrupted_stages_and_keeps_unidentified_contents() {
    let fixture = Fixture::new();
    let destination_directory = identity(&fixture.destination);
    let stage = fixture
        .destination
        .join(".electro-goose-media-aaaa-bbbb-cccc");
    fs::create_dir(&stage).unwrap();
    fs::set_permissions(&stage, fs::Permissions::from_mode(0o700)).unwrap();
    let recover = || FileMutation::RecoverMedia {
        destination: fixture.destination.clone(),
        destination_directory: destination_directory.clone(),
    };
    assert!(execute(recover(), None).unwrap().path.is_some());
    assert!(!stage.exists());

    fs::create_dir(&stage).unwrap();
    fs::set_permissions(&stage, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(stage.join("unidentified-file"), b"keep this").unwrap();
    let error = execute(recover(), None).unwrap_err().to_string();
    assert!(error.contains(".electro-goose-media-aaaa-bbbb-cccc"));
    assert_eq!(
        fs::read(stage.join("unidentified-file")).unwrap(),
        b"keep this"
    );
}

#[test]
fn changed_replaced_and_missing_copy_outputs_leave_the_remaining_pair_alone() {
    for damage in ["edited", "replaced", "missing"] {
        let fixture = Fixture::new();
        fixture.write("clip.mov");
        let record = copied(fixture.copy("clip.mov", MergeSelection::Whole));
        let settings = record.sidecar_path().unwrap();
        match damage {
            "edited" => fs::write(settings, b"other settings").unwrap(),
            "replaced" => {
                let bytes = fs::read(settings).unwrap();
                fs::rename(settings, settings.with_extension("elsewhere")).unwrap();
                fs::write(settings, bytes).unwrap();
            }
            _ => fs::remove_file(settings).unwrap(),
        }
        let (mut job, _) = QueuedMutation::new(FileMutation::UndoMedia(record.clone()));
        assert!(
            undo(&record, &mut job.reporter, |_, _| panic!(
                "no files should be sent to Trash"
            ))
            .is_err()
        );
        assert_eq!(fs::read(record.media_path()).unwrap(), b"original media");
        fixture.no_staging();
    }
}

#[test]
fn undo_trashes_single_outputs_and_pairs_and_can_retry_failed_trash() {
    for (name, selection) in [
        ("photo.JPG", MergeSelection::Default),
        ("clip.mov", MergeSelection::Whole),
        ("default.mp4", MergeSelection::Default),
    ] {
        let fixture = Fixture::new();
        fixture.write(name);
        let record = copied(fixture.copy(name, selection));
        let (mut job, _) = QueuedMutation::new(FileMutation::UndoMedia(record.clone()));
        assert!(
            undo(&record, &mut job.reporter, |path, _| changed(
                path,
                "move to Trash",
                "test Trash failure"
            ))
            .is_err()
        );
        assert!(record.media_path().is_file());
        assert!(record.sidecar_path().is_none_or(Path::is_file));
        fixture.no_staging();

        assert!(matches!(
            undo(&record, &mut job.reporter, |path, reporter| fixture
                .fake_trash(path, reporter))
            .unwrap()
            .media,
            Some(MediaMutationOutcome::Undone)
        ));
        assert!(!record.media_path().exists());
        assert!(record.sidecar_path().is_none_or(|path| !path.exists()));
        assert_eq!(
            fs::read(fixture.source.join(name)).unwrap(),
            b"original media"
        );
        assert!(undo(&record, &mut job.reporter, |_, _| panic!("already undone")).is_err());
        fixture.no_staging();
    }
}

#[test]
fn failed_restore_preserves_conflict_and_can_recover_the_staged_pair() {
    let fixture = Fixture::new();
    fixture.write("clip.mov");
    let record = copied(fixture.copy("clip.mov", MergeSelection::Whole));
    let (mut job, _) = QueuedMutation::new(FileMutation::UndoMedia(record.clone()));
    let sidecar = record.sidecar_path().unwrap();
    let error = undo(&record, &mut job.reporter, |path, _| {
        fs::write(sidecar, b"unrelated settings").unwrap();
        changed(path, "move to Trash", "test Trash failure")
    })
    .unwrap_err();

    let stage = fs::read_dir(&fixture.destination)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .as_encoded_bytes()
                .starts_with(b".electro-goose-media-")
        })
        .unwrap();
    assert!(
        error.to_string().contains(
            &stage
                .join("payload")
                .join("clip.json")
                .display()
                .to_string()
        )
    );
    assert_eq!(fs::read(sidecar).unwrap(), b"unrelated settings");
    assert!(stage.join("payload").join("clip.json").is_file());
    assert!(
        record.media_path().is_file(),
        "the other owned output can be restored"
    );
    fs::remove_file(sidecar).unwrap();
    let recovered = execute(
        FileMutation::RecoverMedia {
            destination: fixture.destination.clone(),
            destination_directory: record.directory_identity().clone(),
        },
        None,
    )
    .unwrap();
    assert!(recovered.path.is_some());
    assert!(record.media_path().is_file());
    assert_eq!(
        fs::read(sidecar).unwrap(),
        MergeSelection::Whole.sidecar().unwrap().unwrap()
    );
    fixture.no_staging();
}

#[test]
fn unexpected_undo_payload_entries_are_never_sent_to_trash() {
    let fixture = Fixture::new();
    fixture.write("clip.mov");
    let record = copied(fixture.copy("clip.mov", MergeSelection::Whole));
    let (mut job, _) = QueuedMutation::new(FileMutation::UndoMedia(record.clone()));
    HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(|point, payload, _| {
            if point == At::Trash {
                fs::write(payload.join("unexpected"), b"unrelated file").unwrap();
            }
        }))
    });
    let error = undo(&record, &mut job.reporter, |_, _| {
        panic!("no items may be sent to Trash")
    })
    .unwrap_err();
    HOOK.with_borrow_mut(|hook| hook.take());
    assert!(error.to_string().contains("unexpected entries"));
    assert!(record.media_path().is_file());
    assert!(record.sidecar_path().unwrap().is_file());
    let stage = fs::read_dir(&fixture.destination)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|entry| entry.is_dir())
        .unwrap();
    assert_eq!(
        fs::read(stage.join("payload").join("unexpected")).unwrap(),
        b"unrelated file"
    );
}

#[test]
fn invalid_range_and_unusable_destination_never_create_output() {
    let fixture = Fixture::new();
    fixture.write("clip.mov");
    let request = |selection| fixture.request(OsStr::new("clip.mov"), selection);
    let invalid = request(MergeSelection::Range {
        start: 0.0,
        end: 10.0,
        duration: 8.0,
    });
    assert!(
        execute(FileMutation::CopyMedia(invalid), None)
            .unwrap_err()
            .to_string()
            .contains("merge settings")
    );
    assert_eq!(fs::read_dir(&fixture.destination).unwrap().count(), 0);

    let captured = request(MergeSelection::Default);
    fs::rename(&fixture.destination, fixture._root.path().join("relocated")).unwrap();
    fs::create_dir(&fixture.destination).unwrap();
    assert!(
        execute(FileMutation::CopyMedia(captured), None)
            .unwrap_err()
            .to_string()
            .contains("replaced")
    );
    assert_eq!(fs::read_dir(&fixture.destination).unwrap().count(), 0);

    let captured = request(MergeSelection::Default);
    fs::set_permissions(&fixture.destination, fs::Permissions::from_mode(0o500)).unwrap();
    let result = execute(FileMutation::CopyMedia(captured), None);
    fs::set_permissions(&fixture.destination, fs::Permissions::from_mode(0o700)).unwrap();
    if rustix::process::geteuid().as_raw() != 0 {
        assert!(result.unwrap_err().to_string().contains("staging folder"));
        assert_eq!(fs::read_dir(&fixture.destination).unwrap().count(), 0);
    }
}
