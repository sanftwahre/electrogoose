//! Compare snapshots by native names. A missing name on an incomplete page is unknown.
use super::*;
use electro_goose::{
    remote::transport::RemoteSession,
    remote_workspace::{EntryKind, RemoteEntry},
};
use std::{collections::BTreeMap, sync::Arc};

enum Source {
    Local(PreviewKey),
    Remote(Arc<RemoteSession>, RemoteEntry),
}
struct Item {
    kind: EntryKind,
    size: Option<u64>,
    time: Option<u64>,
    source: Option<Source>,
}
type Snapshot = BTreeMap<Vec<u8>, Item>;

fn incomplete_notice(left: bool, right: bool) -> Option<&'static str> {
    match (left, right) {
        (true, true) => {
            Some("Both listings are incomplete. Load both folders fully and compare again.")
        }
        (true, false) => {
            Some("Left listing is incomplete. Load the full folder and compare again.")
        }
        (false, true) => {
            Some("Right listing is incomplete. Load the full folder and compare again.")
        }
        _ => None,
    }
}

impl Ux {
    pub(crate) fn comparison_notice(&self) -> Option<&'static str> {
        match &self.panel {
            Some(Panel::Comparison { notice, .. }) => *notice,
            _ => None,
        }
    }
}
impl Source {
    async fn digest(&self) -> Result<[u8; 32], String> {
        match self {
            Source::Local(k) => {
                let k = k.clone();
                tokio::task::spawn_blocking(move || crate::media_preview::comparison_digest(&k))
                    .await
                    .map_err(|e| e.to_string())?
            }
            #[cfg(unix)]
            Source::Remote(session, entry) => {
                electro_goose::remote::sftp_transfer::comparison_digest(session, entry).await
            }
            #[cfg(not(unix))]
            Source::Remote(..) => Err("Remote hashing is unavailable on this platform".into()),
        }
    }
}
impl ExplorerShell {
    fn snapshot_entries(&self, id: TabId) -> Option<(Snapshot, bool)> {
        if let Some(r) = self.remote.state(id) {
            let session = self.remote.session(id)?;
            return matches!(r.listing, RemoteListing::Ready(_)).then(|| {
                (
                    r.visible_entries()
                        .map(|e| {
                            (
                                e.name.clone(),
                                Item {
                                    kind: e.kind,
                                    size: e.size,
                                    time: e.modified.map(u64::from),
                                    source: Some(Source::Remote(session.clone(), e.clone())),
                                },
                            )
                        })
                        .collect(),
                    r.partial(),
                )
            });
        }
        let s = &self.tabs.get(id)?.explorer;
        matches!(s.listing, Listing::Ready { .. }).then(|| {
            (
                s.visible_entries()
                    .map(|e| {
                        (
                            e.name.as_encoded_bytes().to_vec(),
                            Item {
                                kind: if e.is_dir {
                                    EntryKind::Directory
                                } else if e.identity.is_some() {
                                    EntryKind::File
                                } else {
                                    EntryKind::Unknown
                                },
                                size: e.size,
                                time: e.identity.as_ref().and_then(|f| f.modified_seconds()),
                                source: e.identity.clone().map(|identity| {
                                    Source::Local(PreviewKey {
                                        workspace: id,
                                        path: e.path.clone(),
                                        identity,
                                        generation: 0,
                                    })
                                }),
                            },
                        )
                    })
                    .collect(),
                s.partial()
                    || matches!(
                        s.listing,
                        Listing::Ready {
                            warning: Some(_),
                            ..
                        }
                    ),
            )
        })
    }
    pub(super) fn compare(
        &mut self,
        a: TabId,
        b: TabId,
        hash: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(((left, l), (right, r))) = self.snapshot_entries(a).zip(self.snapshot_entries(b))
        else {
            self.file_message(a, "Load both folders before comparing.".into(), cx);
            return;
        };
        let label = |id| {
            self.remote
                .state(id)
                .map(|r| {
                    format!(
                        "{} {}",
                        self.remote.title(id).unwrap_or("SFTP"),
                        String::from_utf8_lossy(r.path.as_bytes())
                    )
                })
                .unwrap_or_else(|| {
                    self.tabs
                        .get(id)
                        .unwrap()
                        .explorer
                        .path
                        .display()
                        .to_string()
                })
        };
        let title = format!("{} ↔ {} · Visible items", label(a), label(b));
        self.panel(
            Panel::Comparison {
                title,
                notice: incomplete_notice(l, r),
                rows: vec!["Comparing… · Esc to cancel".into()],
            },
            w,
            cx,
        );
        let (tx, mut cancelled) = tokio::sync::oneshot::channel::<()>();
        let work = self.runtime.spawn(async move {
            tokio::select! {
            _=&mut cancelled=>Vec::new(),
            rows=compare_rows(left,right,l,r,hash)=>rows
            }
        });
        self.ux.job = Some(cx.spawn(async move |this, cx| {
            let rows = work
                .await
                .unwrap_or_else(|e| vec![format!("Comparison failed · {e}")]);
            drop(tx);
            let _ = this.update(cx, |this, cx| {
                if let Some(Panel::Comparison { rows: out, .. }) = &mut this.ux.panel {
                    *out = rows;
                    cx.notify();
                }
            });
        }));
    }
}
async fn compare_rows(
    left: Snapshot,
    right: Snapshot,
    l: bool,
    r: bool,
    hash: bool,
) -> Vec<String> {
    let mut rows = Vec::new();
    for name in left.keys().chain(right.keys()).collect::<BTreeSet<_>>() {
        let diff = match (left.get(name), right.get(name)) {
            (Some(_), None) if r => "Right side incomplete",
            (None, Some(_)) if l => "Left side incomplete",
            (Some(_), None) => "Left only",
            (None, Some(_)) => "Right only",
            (Some(x), Some(y)) if x.kind != y.kind => "Different types",
            (Some(x), Some(_)) if x.kind != EntryKind::File => "Both present · contents unchecked",
            (Some(x), Some(y)) if x.size.is_none() || y.size.is_none() => "Unknown size",
            (Some(x), Some(y)) if x.size != y.size => "Different sizes",
            (Some(x), Some(y)) if hash => {
                let checked = async {
                    let first = x
                        .source
                        .as_ref()
                        .ok_or("Unavailable source")?
                        .digest()
                        .await?;
                    let second = y
                        .source
                        .as_ref()
                        .ok_or("Unavailable destination")?
                        .digest()
                        .await?;
                    Ok::<_, String>(first == second)
                }
                .await;
                match checked {
                    Ok(true) => "SHA-256 match",
                    Ok(false) => "Different contents",
                    Err(e) => {
                        rows.push(format!(
                            "{} · Could not verify · {e}",
                            String::from_utf8_lossy(name)
                        ));
                        continue;
                    }
                }
            }
            (Some(x), Some(y)) if x.time.is_some() && y.time.is_some() => {
                if x.time == y.time {
                    "Same size and modification second"
                } else {
                    "Same size · modified at different times"
                }
            }
            _ => "Same size · time unknown",
        };
        rows.push(format!("{} · {diff}", String::from_utf8_lossy(name)));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use electro_goose::media::FileIdentity;
    fn snapshot(path: &Path) -> Snapshot {
        let identity = FileIdentity::from_metadata(&std::fs::metadata(path).unwrap());
        let key = PreviewKey {
            path: path.into(),
            workspace: Tabs::default().active_id().unwrap(),
            generation: 1,
            identity,
        };
        BTreeMap::from([(
            vec![0xff],
            Item {
                size: Some(3),
                kind: EntryKind::File,
                time: None,
                source: Some(Source::Local(key)),
            },
        )])
    }
    #[test]
    fn incomplete_pages_and_equal_lengths_are_not_content_matches() {
        let rt = build_runtime().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        std::fs::write(&a, b"abc").unwrap();
        std::fs::write(&b, b"xyz").unwrap();
        let result = rt.block_on(compare_rows(snapshot(&a), snapshot(&b), false, false, true));
        assert!(result[0].contains("Different contents"));
        let result = rt.block_on(compare_rows(
            snapshot(&a),
            Snapshot::new(),
            false,
            true,
            false,
        ));
        assert!(result[0].contains("incomplete"));
        let old = snapshot(&a);
        std::fs::write(&a, b"changed").unwrap();
        let result = rt.block_on(compare_rows(old, snapshot(&b), false, false, true));
        assert!(result[0].contains("Could not verify"));
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn incomplete_notice_survives_equal_lists_and_an_empty_filter_result(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::file_interaction_tests::open_workspaces;
        let rt = build_runtime().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("one");
        std::fs::write(&a, b"abc").unwrap();
        let (view, cx, _, _) = open_workspaces(cx, &rt, temp.path(), temp.path(), false);
        let rows = rt.block_on(compare_rows(snapshot(&a), snapshot(&a), true, true, false));
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.panel(
                    Panel::Comparison {
                        title: "Visible items".into(),
                        notice: incomplete_notice(true, true),
                        rows,
                    },
                    w,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("comparison-incomplete").is_some());
        cx.simulate_keystrokes("z z z");
        cx.cx.read(|cx| {
            let s = view.read(cx);
            assert!(s.choices(s.palette.as_ref().unwrap()).is_empty());
            assert!(s.ux.comparison_notice().unwrap().contains("Both"));
        });
        assert!(cx.debug_bounds("comparison-incomplete").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.cx.read(|cx| {
            let shell = view.read(cx);
            assert!(shell.palette.is_none());
            assert!(shell.ux.comparison_notice().is_none());
        });
        assert!(incomplete_notice(false, false).is_none());
        assert!(incomplete_notice(true, false).unwrap().contains("Left"));
        assert!(incomplete_notice(false, true).unwrap().contains("Right"));
    }
}
