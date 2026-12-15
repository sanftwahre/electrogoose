//! Stream descendants after the workspace has supplied all top-level folders.
//! A dropped receiver cancels traversal, including an outstanding SFTP page.
use super::{Address, Pattern};
use async_channel::{Receiver, Sender};
use electro_goose::{
    file_operations::{PAGE_SIZE, is_hidden},
    remote::{listing::Browser, transport::RemoteSession},
    remote_workspace::EntryKind,
};
use std::{
    collections::VecDeque,
    fs,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::runtime::Handle;

const LIMIT: usize = 20_000;

pub(super) struct ResultRow {
    pub parent: Arc<Address>,
    pub name: Vec<u8>,
    pub dir: bool,
    pub hidden: bool,
    pub ranges: Vec<Range<usize>>,
}

#[derive(Default)]
pub(super) struct Batch {
    pub rows: Vec<ResultRow>,
    pub checked: usize,
    pub skipped: usize,
    pub limited: bool,
}

struct Walker {
    pending: VecDeque<Address>,
    pattern: Pattern,
    hidden: bool,
    batch: Batch,
    found: usize,
    last: Instant,
    sender: Sender<Batch>,
}

pub(super) fn start(
    runtime: &Handle,
    pending: VecDeque<Address>,
    session: Option<Arc<RemoteSession>>,
    pattern: Pattern,
    hidden: bool,
) -> Receiver<Batch> {
    let (sender, receiver) = async_channel::bounded(2);
    let walker = Walker {
        pending,
        pattern,
        hidden,
        batch: Batch::default(),
        found: 0,
        last: Instant::now(),
        sender: sender.clone(),
    };
    runtime.spawn(async move {
        // Match the open folder immediately. Let typing settle before opening
        // additional directories or creating SFTP channels.
        tokio::select! {
            _ = sender.closed() => return,
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
        if let Some(session) = session {
            tokio::select! {
                _ = sender.closed() => {},
                _ = walker.remote(session) => {},
            }
        } else {
            tokio::task::spawn_blocking(move || walker.local());
        }
    });
    receiver
}

impl Walker {
    fn visit(&mut self, parent: &Arc<Address>, name: &[u8], dir: bool, hidden: bool) {
        self.batch.checked += 1;
        if let Some(ranges) = self.pattern.ranges(&String::from_utf8_lossy(name), dir) {
            self.batch.rows.push(ResultRow {
                parent: parent.clone(),
                name: name.to_vec(),
                dir,
                hidden,
                ranges,
            });
            self.found += 1;
            self.batch.limited = self.found == LIMIT;
        }
    }

    fn due(&self) -> bool {
        self.batch.rows.len() >= 256 || self.last.elapsed() >= Duration::from_millis(65)
    }

    fn local(mut self) {
        while let Some(folder) = self.pending.pop_front() {
            if self.sender.is_closed() {
                return;
            }
            let parent = Arc::new(folder);
            let Address::Local(path) = &*parent else {
                self.batch.skipped += 1;
                continue;
            };
            // A directory may have become a symlink since its parent was read.
            if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
                self.batch.skipped += 1;
                continue;
            }
            let Ok(entries) = fs::read_dir(path) else {
                self.batch.skipped += 1;
                continue;
            };
            for item in entries {
                if self.sender.is_closed() {
                    return;
                }
                let Ok((entry, metadata)) = item.and_then(|e| e.metadata().map(|m| (e, m))) else {
                    self.batch.skipped += 1;
                    continue;
                };
                let name = entry.file_name();
                let hidden = is_hidden(&name, &metadata);
                if !self.hidden && hidden {
                    continue;
                }
                if metadata.is_dir() {
                    self.pending.push_back(Address::Local(entry.path()));
                }
                self.visit(&parent, name.as_encoded_bytes(), metadata.is_dir(), hidden);
                if self.batch.limited {
                    let _ = self.sender.send_blocking(self.batch);
                    return;
                }
                if self.due() {
                    if self
                        .sender
                        .send_blocking(std::mem::take(&mut self.batch))
                        .is_err()
                    {
                        return;
                    }
                    self.last = Instant::now();
                }
            }
        }
        let _ = self.sender.send_blocking(self.batch);
    }

    async fn remote(mut self, session: Arc<RemoteSession>) {
        while let Some(folder) = self.pending.pop_front() {
            let parent = Arc::new(folder);
            let Address::Remote(path) = &*parent else {
                self.batch.skipped += 1;
                continue;
            };
            let browser = Browser::new(&Handle::current(), session.clone(), path.clone());
            loop {
                let Ok(Ok(page)) = browser.request(PAGE_SIZE).await else {
                    self.batch.skipped += 1;
                    break;
                };
                let (entries, more) = page.into_entries();
                for entry in entries {
                    let hidden = entry.is_hidden();
                    if !self.hidden && hidden {
                        continue;
                    }
                    let dir = entry.kind == EntryKind::Directory;
                    if dir {
                        self.pending.push_back(Address::Remote(entry.path));
                    }
                    self.visit(&parent, &entry.name, dir, hidden);
                    if self.batch.limited {
                        let _ = self.sender.send(self.batch).await;
                        return;
                    }
                }
                if self.due() || !self.batch.rows.is_empty() {
                    if self
                        .sender
                        .send(std::mem::take(&mut self.batch))
                        .await
                        .is_err()
                    {
                        return;
                    }
                    self.last = Instant::now();
                }
                if !more {
                    break;
                }
            }
        }
        let _ = self.sender.send(self.batch).await;
    }
}
