//! Full-window local folder comparison. Explorer tabs stay intact behind the mode.
mod model;
#[cfg(test)]
mod tests;
mod view;

use crate::*;
use electro_goose::file_operations::{MutationCancellation, ReviewedCopy};
use gpui::{PathPromptOptions, UniformListScrollHandle};
use model::{Comparison, Status};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct DiffMode {
    roots: [PathBuf; 2],
    previous: Option<FocusHandle>,
    hash: bool,
    filtered: bool,
    result: Option<Comparison>,
    selected: usize,
    scroll: UniformListScrollHandle,
    message: String,
    stop: Arc<AtomicBool>,
    copying: Option<MutationCancellation>,
    pending: bool,
    scanning: bool,
}

impl Drop for DiffMode {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(job) = &self.copying {
            job.cancel()
        }
    }
}

impl DiffMode {
    fn index(&self, i: usize) -> Option<usize> {
        let result = self.result.as_ref()?;
        if self.filtered {
            result.differences.get(i).copied()
        } else {
            result.rows.get(i).map(|_| i)
        }
    }
    fn count(&self) -> usize {
        self.result.as_ref().map_or(0, |r| {
            if self.filtered {
                r.differences.len()
            } else {
                r.rows.len()
            }
        })
    }
}

impl ExplorerShell {
    pub(super) fn open_diff(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.tabs.active() else {
            return;
        };
        if self.remote.contains(active.id()) {
            self.file_message(
                active.id(),
                "Diff Mode needs local folders. Use Compare Workspaces for SFTP.".into(),
                cx,
            );
            return;
        }
        let left = active.explorer.path.clone();
        let right = self
            .tabs
            .all()
            .iter()
            .find(|t| {
                !self.remote.contains(t.id())
                    && !t.explorer.path.as_os_str().is_empty()
                    && t.explorer.path != left
            })
            .map(|t| t.explorer.path.clone())
            .unwrap_or_default();
        self.diff = Some(DiffMode {
            roots: [left, right],
            previous: w.focused(cx),
            hash: false,
            filtered: false,
            result: None,
            selected: 0,
            scroll: Default::default(),
            message: String::new(),
            stop: Default::default(),
            copying: None,
            pending: false,
            scanning: false,
        });
        self.focus.focus(w);
        self.scan_diff(cx);
    }

    fn scan_diff(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.diff else { return };
        d.stop.store(true, Ordering::Relaxed);
        d.stop = Arc::default();
        d.result = None;
        d.selected = 0;
        d.scroll = Default::default();
        cx.notify();
        if d.roots.iter().any(|p| p.as_os_str().is_empty()) {
            d.message = "Choose local folders on both sides.".into();
            return;
        }
        let roots = d.roots.clone();
        let stop = d.stop.clone();
        let hash = d.hash;
        let id = self.tabs.active_id().unwrap();
        d.scanning = true;
        let task = self
            .runtime
            .spawn_blocking(move || Comparison::read(roots, id, hash, &stop));
        let token = d.stop.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string()).and_then(|v| v);
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = &mut this.diff
                    && Arc::ptr_eq(&token, &d.stop)
                {
                    d.scanning = false;
                    match result {
                        Ok(result) => d.result = Some(result),
                        Err(e) => d.message = format!("{}  {e}", d.message),
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }

    fn pick_diff(&mut self, side: usize, cx: &mut Context<Self>) {
        let d = self.diff.as_mut().unwrap();
        d.pending = true;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose folder to compare".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = choice.await;
            let _ = this.update(cx, |this, cx| {
                let Some(d) = &mut this.diff else { return };
                d.pending = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(p) = paths.into_iter().next() {
                            d.roots[side] = p;
                            d.message.clear();
                            this.scan_diff(cx)
                        }
                    }
                    Ok(Ok(None)) => (),
                    Ok(Err(e)) => d.message = e.to_string(),
                    Err(e) => d.message = e.to_string(),
                }
                cx.notify()
            });
        })
        .detach();
    }

    fn review_diff(
        &mut self,
        side: Option<usize>,
        single: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let d = self.diff.as_mut().unwrap();
        if !file_actions::TRANSFERS_AVAILABLE {
            d.message = "Copies require macOS or Linux.".into();
            cx.notify();
            return;
        }
        let Some(result) = &d.result else { return };
        let index = if single {
            let Some(i) = d.index(d.selected) else { return };
            Some(i)
        } else {
            None
        };
        let plan = result.plan(side, index);
        if plan.is_empty() {
            d.message = "No eligible files in this direction.".into();
            cx.notify();
            return;
        }
        let [left, right] = &result.roots;
        let direction = match side {
            Some(0) => format!("{} → {}", left.display(), right.display()),
            Some(_) => format!("{} → {}", right.display(), left.display()),
            None => format!("{} ↔ {}", left.display(), right.display()),
        };
        let mut detail = if single {
            format!(
                "{} → {}",
                plan[0].source.display(),
                plan[0].destination.display()
            )
        } else {
            direction
        };
        let conflicts = plan
            .iter()
            .filter(|p| p.source.file_name() != p.destination.file_name())
            .count();
        if conflicts > 0 {
            let suffix = if side == Some(0) {
                ".from-left"
            } else {
                ".from-right"
            };
            detail.push_str(&format!(
                "\nSave differing files alongside originals with {suffix} appended ({conflicts})."
            ));
        }
        if !single {
            detail.push_str("\nIncludes hidden files and subfolders. Links, blocked paths and matches are skipped.");
        }
        detail.push_str("\nNo deletes or overwrites. Existing targets will fail.");
        let title = if plan.len() == 1 {
            "Copy 1 file?".to_owned()
        } else {
            format!("Copy {} files?", plan.len())
        };
        let answer = w.prompt(
            PromptLevel::Warning,
            &title,
            Some(&detail),
            &["Cancel", "Copy"],
            cx,
        );
        d.pending = true;
        cx.spawn(async move |this, cx| {
            let yes = matches!(answer.await, Ok(1));
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = &mut this.diff {
                    d.pending = false;
                    if yes {
                        this.copy_diff(plan, cx)
                    }
                    cx.notify()
                }
            });
        })
        .detach();
    }

    fn copy_diff(&mut self, plan: Vec<ReviewedCopy>, cx: &mut Context<Self>) {
        let queue = self.file_operations.clone();
        let d = self.diff.as_mut().unwrap();
        let stop = d.stop.clone();
        d.pending = true;
        let total = plan.len();
        cx.spawn(async move |this, cx| {
            let mut copied = 0;
            let mut issues = 0;
            let mut first = None;
            for (i, item) in plan.into_iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let path = item.destination.clone();
                let result = match queue.submit_reviewed_copy(item) {
                    Ok(job) => {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(d) = &mut this.diff {
                                d.copying = Some(job.cancellation());
                                d.message =
                                    format!("Copying {} / {total} · {}", i + 1, path.display());
                                cx.notify()
                            }
                        });
                        job.result().await
                    }
                    Err(e) => Err(e),
                };
                let issue = match result {
                    Ok(outcome) => {
                        copied += 1;
                        outcome.cleanup_warning.or(outcome.history_warning)
                    }
                    Err(e) => Some(e),
                };
                if let Some(e) = issue {
                    issues += 1;
                    first.get_or_insert_with(|| format!("{} · {e}", path.display()));
                }
            }
            let _ = this.update(cx, |this, cx| {
                let Some(d) = &mut this.diff else { return };
                d.copying = None;
                d.pending = false;
                d.message = format!("Copied {copied} of {total}.");
                if stop.load(Ordering::Relaxed) {
                    d.message.push_str(" Stopped.")
                }
                if let Some(error) = first {
                    d.message.push_str(&format!(" {issues} issue(s) · {error}"))
                }
                let tabs: Vec<_> = this
                    .tabs
                    .all()
                    .iter()
                    .filter(|t| {
                        !this.remote.contains(t.id())
                            && d.roots.iter().any(|root| t.explorer.path.starts_with(root))
                    })
                    .map(Tab::id)
                    .collect();
                for id in tabs {
                    this.load_directory(id, None, cx)
                }
                this.scan_diff(cx);
            });
        })
        .detach();
    }
}
