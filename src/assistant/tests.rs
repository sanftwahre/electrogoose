use super::*;
use crate::{
    file_operations::{FileMutation, FileOperationQueue},
    media::DirectoryIdentity,
};
use chrono::TimeZone;
use std::{fs, path::Path};

#[tokio::test]
#[ignore = "requires LM Studio with meta/muse-glimmer-1.5 at localhost:1234"]
async fn muse_glimmer_smoke() {
    for (question, action) in [
        ("How many files are in this folder?", Action::Count),
        ("Count all files from last month", Action::Count),
        (
            "Delete only files created or modified between 2026-10-01 and 2026-10-31",
            Action::Delete,
        ),
        (
            "Rename all jpg files to Holiday_001.jpg, Holiday_002.jpg and so on",
            Action::Rename,
        ),
        ("Write a poem about the sea", Action::Refuse),
    ] {
        let result = Config::default().ask(question, None).await.unwrap();
        assert_eq!(result.action, action);
        if question.contains("last month") {
            assert_eq!(result.period, Some(Period::LastMonth));
        }
        if action == Action::Delete {
            assert_eq!(result.date, Date::Either);
            assert_eq!(result.from.unwrap().to_string(), "2026-10-01");
            assert_eq!(result.to.unwrap().to_string(), "2026-10-31");
        }
        if action == Action::Rename {
            let temp = tempfile::tempdir().unwrap();
            fs::write(temp.path().join("sample.jpg"), "fixture").unwrap();
            let preview = result.scan(&folder(temp.path())).unwrap();
            assert!(preview.summary.contains("Holiday_001.jpg"));
        }
        result.prepare(question).unwrap();
    }
}

fn folder(path: &Path) -> Folder {
    Folder {
        path: path.to_owned(),
        identity: DirectoryIdentity::from_metadata(&path.metadata().unwrap()),
        show_hidden: false,
        selection: Default::default(),
    }
}

fn request(value: &str) -> Request {
    serde_json::from_str(value).unwrap()
}

#[test]
fn last_calendar_month_includes_both_endpoints_and_ignores_links() {
    let root = tempfile::tempdir().unwrap();
    let scope = folder(root.path());
    for (index, (month, day)) in [(1, 31), (2, 1), (2, 29), (3, 1)].into_iter().enumerate() {
        let time = Local
            .with_ymd_and_hms(2024, month, day, 12, 0, 0)
            .single()
            .unwrap();
        fs::File::create(root.path().join(format!("{index}.txt")))
            .unwrap()
            .set_modified(time.into())
            .unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.path(), root.path().join("loop")).unwrap();
    let Plan::Scan(scan) = request(r#"{"action":"list","period":"last_month","recursive":true}"#)
        .prepare_on(
            "List last month",
            NaiveDate::from_ymd_opt(2024, 3, 2).unwrap(),
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        scan.scan(&scope).unwrap().summary,
        "2 matching files · 0 bytes\n\"1.txt\"\n\"2.txt\""
    );
}

#[test]
fn complete_folder_counts_and_selection_do_not_depend_on_loaded_pages() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    for i in 0..205 {
        fs::write(path.join(i.to_string()), "i").unwrap();
    }
    fs::create_dir(path.join("sub")).unwrap();
    fs::write(path.join("sub/logo.png"), "ab").unwrap();
    fs::write(path.join(".hidden"), "ab").unwrap();
    let mut scope = folder(path);
    scope.selection.insert(path.join("20"));
    for (json, expected) in [
        (r#"{"action":"count"}"#, "205 matching files · 205 bytes"),
        (
            r#"{"action":"size","recursive":true}"#,
            "206 matching files · 207 bytes",
        ),
        (
            r#"{"action":"list","selected":true}"#,
            "1 matching file · 1 byte\n\"20\"",
        ),
    ] {
        assert_eq!(request(json).scan(&scope).unwrap().summary, expected);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn trash_preview_matches_either_timestamp_and_never_includes_directories() {
    let root = tempfile::tempdir().unwrap();
    let scope = folder(root.path());
    fs::create_dir(root.path().join("sub")).unwrap();
    let file = fs::File::create(root.path().join("abc")).unwrap();
    let created =
        chrono::DateTime::<Local>::from(file.metadata().unwrap().created().unwrap()).date_naive();
    file.set_modified(Local.with_ymd_and_hms(2030, 1, 1, 12, 0, 0).unwrap().into())
        .unwrap();
    for date in [
        "2030-01-01".to_owned(),
        created.to_string(),
        "2099-12-31".to_owned(),
    ] {
        let scan = request(&format!(
            r#"{{"action":"delete","date":"either","from":"{date}","to":"{date}"}}"#
        ));
        let report = scan.scan(&scope).unwrap();
        if date == "2099-12-31" {
            assert!(report.changes.is_empty());
        } else {
            assert!(
                matches!(report.changes.as_slice(),[(FileMutation::Trash {path},_)] if path.ends_with("abc"))
            );
        }
        assert!(root.path().join("abc").exists());
    }
}

#[test]
fn refuses_invalid_or_unrequested_operations() {
    for invalid in [
        r#"{"action":"shell"}"#,
        r#"{"action":"rename","path":"/tmp"}"#,
        r#"{"action":"count","from":"2025-02-30"}"#,
    ] {
        assert!(serde_json::from_str::<Request>(invalid).is_err());
    }
    for (json, question) in [
        (r#"{"action":"rename","template":"../abc"}"#, "rename"),
        (r#"{"action":"rename","template":"x"}"#, "count files"),
        (
            r#"{"action":"rename","template":"x"}"#,
            "How do I rename files?",
        ),
        (
            r#"{"action":"rename","template":"x","from":"2026-10-02","to":"2026-10-13"}"#,
            "Rename files between 2026-10-01 and 2026-10-13",
        ),
        (r#"{"action":"rename","template":"x"}"#, "rename selected"),
        (
            r#"{"action":"delete","extension":"tmp"}"#,
            "do not delete tmp files",
        ),
        (
            r#"{"action":"delete"}"#,
            "delete all files between March and April",
        ),
        (
            r#"{"action":"count","from":"2026-06-01","to":"2026-05-01"}"#,
            "count",
        ),
    ] {
        assert!(request(json).prepare(question).is_err());
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn rename_preserves_extensions_and_checks_each_approved_identity_in_queue() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    fs::write(path.join("b.jpg"), "b").unwrap();
    fs::write(path.join("a.jpg"), "a").unwrap();
    let scope = folder(path);
    let plan = request(r#"{"action":"rename","template":"Trip_{nnn}{ext}","extension":"jpg"}"#);
    assert!(
        request(r#"{"action":"rename","template":"conflict"}"#)
            .scan(&scope)
            .is_err()
    );
    let preview = plan.scan(&scope).unwrap();
    assert_eq!(preview.changes.len(), 2);
    assert!(preview.summary.contains("\"a.jpg\" → \"Trip_001.jpg\""));
    fs::write(path.join("a.jpg"), "changed").unwrap();
    let queue = FileOperationQueue::new(&tokio::runtime::Handle::current());
    let mut handles = queue
        .submit_checked_mutations(preview.changes)
        .unwrap()
        .into_iter();
    assert!(handles.next().unwrap().result().await.is_err());
    handles.next().unwrap().result().await.unwrap();
    assert_eq!(fs::read(path.join("a.jpg")).unwrap(), b"changed");
    assert_eq!(fs::read(path.join("Trip_002.jpg")).unwrap(), b"b");
    assert!(!path.join("Trip_001.jpg").exists());
    assert!(plan.scan(&scope).is_err());
}

#[test]
fn endpoints_enforce_locality_and_transport() {
    let mut config = Config::default();
    assert_eq!(config.endpoint().unwrap().path(), "/v1/completions");
    config.local_url = "http://localhost.example.org/v1".into();
    assert!(config.endpoint().is_err());
    config.remote = true;
    config.remote_model = "model".into();
    for url in [
        "http://example.org",
        "https://secret@example.org",
        "https://example.org?key=secret",
    ] {
        config.remote_url = url.into();
        assert!(config.endpoint().is_err());
    }
    config.remote_url = "https://example.org/api/v1/".into();
    assert_eq!(
        config.endpoint().unwrap().as_str(),
        "https://example.org/api/v1/chat/completions"
    );
}

#[tokio::test]
#[ignore = "requires LM Studio with meta/muse-glimmer-1.5 at localhost:1234"]
async fn muse_glimmer_mkv_followup() {
    let root = tempfile::tempdir().unwrap();
    for name in ["a.mkv", "b.mkv", "untouched.txt"] {
        fs::write(root.path().join(name), "fixture").unwrap();
    }
    let scope = folder(root.path());
    let config = Config::default();
    let list = "List all MKV files";
    let Plan::Scan(read) = config.ask(list, None).await.unwrap().prepare(list).unwrap() else {
        panic!()
    };
    assert_eq!(read.action, Action::List);
    assert_eq!(read.extension.as_deref().unwrap().to_lowercase(), "mkv");
    let previous = read.scan(&scope).unwrap().request;
    let question = "Rename them to Episode_001.mkv, Episode_002.mkv and so on";
    let Plan::Scan(change) = config
        .ask(question, Some(&previous))
        .await
        .unwrap()
        .prepare(question)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(change.action, Action::Rename);
    let preview = change.scan(&scope).unwrap();
    assert_eq!(preview.changes.len(), 2);
    assert!(
        preview.summary.contains("Episode_001.mkv") && preview.summary.contains("Episode_002.mkv"),
        "{}",
        preview.summary
    );
}

#[test]
fn followup_changes_require_the_complete_unchanged_list() {
    let root = tempfile::tempdir().unwrap();
    let scope = folder(root.path());
    for name in ["private.MKV", "b.mkv", "untouched.jpg"] {
        fs::write(root.path().join(name), "fixture").unwrap();
    }
    let list = request(r#"{"action":"list","extension":"mkv"}"#);
    let previous = list.scan(&scope).unwrap().request;
    assert!(
        !serde_json::to_string(&previous)
            .unwrap()
            .contains("private")
    );
    let question = "Rename them to Episode_{nnn}{ext}";
    let change = request(r#"{"action":"rename","template":"Episode_{nnn}{ext}"}"#);
    for prior in [None, Some(&list)] {
        assert!(change.clone().in_context(question, prior).is_err());
    }
    for output in [
        r#"{"action":"rename","extension":"jpg","template":"Episode_{nnn}{ext}"}"#,
        r#"{"action":"rename","recursive":true,"template":"Episode_{nnn}{ext}"}"#,
        r#"{"action":"delete"}"#,
    ] {
        assert!(
            request(output)
                .in_context(question, Some(&previous))
                .is_err()
        );
    }
    let Plan::Scan(rename) = change
        .in_context(question, Some(&previous))
        .unwrap()
        .prepare(question)
        .unwrap()
    else {
        panic!()
    };
    let preview = rename.scan(&scope).unwrap();
    assert_eq!(preview.changes.len(), 2);
    assert!(!preview.summary.contains("untouched"));
    fs::write(root.path().join("new.mkv"), "added").unwrap();
    assert!(rename.scan(&scope).is_err());
    let updated = list.scan(&scope).unwrap().request;
    fs::write(root.path().join("b.mkv"), "replacement").unwrap();
    assert!(
        rename
            .in_context(question, Some(&updated))
            .unwrap()
            .scan(&scope)
            .is_err()
    );
}

#[test]
fn provider_cannot_invent_extensions_or_drop_a_rename_filter() {
    for (output, question) in [
        (r#"{"action":"list","extension":"jpg"}"#, "List MKV files"),
        (
            r#"{"action":"rename","extension":"jpg","template":"x"}"#,
            "Rename MKV files to x.jpg",
        ),
        (
            r#"{"action":"rename","template":"x"}"#,
            "Rename MKV files to x",
        ),
        (r#"{"action":"rename","template":"x"}"#, "List MKV files"),
    ] {
        assert!(request(output).in_context(question, None).is_err());
    }
}

#[tokio::test]
async fn file_types_use_extensions_without_names_or_a_provider() {
    let root = tempfile::tempdir().unwrap();
    for i in 0..13 {
        let ext = if i == 0 { "MKV" } else { "mkv" };
        fs::write(root.path().join(format!("Episode {i}.{ext}")), "video").unwrap();
    }
    fs::write(root.path().join("Episode 1.mp4"), "copy").unwrap();
    let config = Config {
        local_url: String::new(),
        ..Config::default()
    };
    let question = "hi, list all file types in this folder";
    let Plan::Scan(plan) = config
        .ask(question, None)
        .await
        .unwrap()
        .prepare(question)
        .unwrap()
    else {
        panic!()
    };
    assert!(plan.description().contains("group by file type"));
    let report = plan.scan(&folder(root.path())).unwrap();
    assert_eq!(
        report.summary,
        "2 file types\n.mkv · 13 files\n.mp4 · 1 file"
    );
    assert!(report.changes.is_empty() && report.request.listed.is_none());
    assert!(
        config
            .ask("List file types from last month", None)
            .await
            .is_err()
    );
}

#[test]
fn tools_consume_previous_results_across_pages() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("nested");
    fs::create_dir(&dir).unwrap();
    for i in 0..205 {
        fs::write(dir.join(format!("{i}.txt")), "ab").unwrap();
    }
    for (name, data) in [
        ("tiny.txt", "a"),
        ("big.mp4", "abcdef"),
        ("a.png", "ab"),
        ("b.png", "ab"),
        ("README", "abc"),
    ] {
        fs::write(root.path().join(name), data).unwrap();
    }
    let scope = folder(root.path());
    let Plan::Scan(plan) = request(
        r#"{"action":"size","recursive":true,"steps":[
        {"tool":"filter_size","min_bytes":2},
        {"tool":"group_by","by":"extension"},
        {"tool":"filter_count","min_count":2},
        {"tool":"filter_size","min_bytes":4},
        {"tool":"top","by":"count","limit":1}
    ]}"#,
    )
    .prepare("rank types")
    .unwrap() else {
        panic!()
    };
    let report = plan.scan(&scope).unwrap();
    assert_eq!(
        report.summary,
        "2 file types · showing 1\n.txt · 205 files · 410 bytes"
    );
    assert!(
        request(r#"{"action":"rename","template":"new{n}"}"#)
            .in_context("rename them to new", Some(&report.request))
            .is_err()
    );
    for (steps, expected) in [
        (
            r#"[{"tool":"group_by","by":"folder"},{"tool":"top","by":"bytes","limit":1}]"#,
            "\"nested\" · 205 files · 410 bytes",
        ),
        (
            r#"[{"tool":"top","by":"bytes","limit":1}]"#,
            "\"big.mp4\" · 6 bytes",
        ),
        (
            r#"[{"tool":"group_by","by":"extension"}]"#,
            "(no extension) · 1 file",
        ),
    ] {
        let plan = request(&format!(
            r#"{{"action":"list","recursive":true,"steps":{steps}}}"#
        ));
        assert!(plan.scan(&scope).unwrap().summary.contains(expected));
    }
}

#[test]
fn invalid_chains_fail_before_approval() {
    for json in [
        r#"{"action":"rename","template":"x","steps":[{"tool":"top","by":"bytes","limit":1}]}"#,
        r#"{"action":"list","steps":[{"tool":"top","by":"count","limit":1}]}"#,
        r#"{"action":"list","steps":[{"tool":"top","by":"bytes","limit":201}]}"#,
        r#"{"action":"list","steps":[{"tool":"top","by":"bytes","limit":3},{"tool":"group_by","by":"folder"}]}"#,
    ] {
        assert!(request(json).prepare("Rename files to x").is_err());
    }
    assert!(
        serde_json::from_str::<Request>(r#"{"action":"list","steps":[{"tool":"delete"}]}"#)
            .is_err()
    );
}

#[test]
fn followup_ranks_previous_groups_without_exposing_names() {
    let root = tempfile::tempdir().unwrap();
    let scope = folder(root.path());
    for name in ["one.txt", "two.txt", "private.pdf"] {
        fs::write(root.path().join(name), "a").unwrap();
    }
    let prior = request(r#"{"action":"list","steps":[{"tool":"group_by","by":"extension"}]}"#)
        .scan(&scope)
        .unwrap()
        .request;
    let question = "Which of those takes the most space?";
    let Plan::Scan(plan) =
        request(r#"{"action":"size","steps":[{"tool":"top","by":"bytes","limit":1}]}"#)
            .in_context(question, Some(&prior))
            .unwrap()
            .prepare(question)
            .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        plan.scan(&scope).unwrap().summary,
        "2 file types · showing 1\n.txt · 2 files · 2 bytes"
    );
}
