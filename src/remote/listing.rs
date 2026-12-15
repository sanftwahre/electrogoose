//! Demand-driven remote browsing. Only the worker owns the SFTP channel.
use super::transport::{DirectoryReader, REQUEST_TIMEOUT, RemoteSession, TransportError};
use crate::{
    file_operations::PAGE_SIZE,
    remote_workspace::{EntryKind, RemoteEntry, RemotePath},
};
use std::sync::Arc;
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

pub struct Page {
    pub(crate) directory: RemotePath,
    pub(crate) offset: usize,
    pub(crate) entries: Vec<RemoteEntry>,
    pub(crate) more: bool,
}

impl Page {
    /// Consume a page when streaming entries outside a workspace listing.
    pub fn into_entries(self) -> (Vec<RemoteEntry>, bool) {
        (self.entries, self.more)
    }
}

type Reply = oneshot::Sender<Result<Page, TransportError>>;

pub struct Browser {
    requests: mpsc::Sender<(usize, Reply)>,
    worker: JoinHandle<()>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

impl Browser {
    pub fn new(runtime: &Handle, session: Arc<RemoteSession>, path: RemotePath) -> Self {
        Self::with_sort(runtime, session, path, None)
    }

    /// An explicit order requires all entries in one response, regardless of
    /// the requested page size.
    pub fn with_sort(
        runtime: &Handle,
        session: Arc<RemoteSession>,
        path: RemotePath,
        sort: Option<crate::FileSort>,
    ) -> Self {
        let (requests, mut receiver) = mpsc::channel::<(usize, Reply)>(1);
        let worker = runtime.spawn(async move {
            let Some((mut limit, mut reply)) = receiver.recv().await else {
                return;
            };
            if sort.is_some() {
                limit = usize::MAX;
            }
            let open = DirectoryReader::open(&session, path.as_bytes().to_vec(), 100_000);
            let mut reader = match tokio::time::timeout(REQUEST_TIMEOUT, open)
                .await
                .unwrap_or(Err(TransportError::Timeout))
            {
                Ok(reader) => reader,
                Err(error) => {
                    let _ = reply.send(Err(error));
                    return;
                }
            };
            let mut pending = Vec::new().into_iter();
            let mut offset = 0;
            loop {
                // User time between pages does not count against the network timeout.
                let result = tokio::time::timeout(
                    REQUEST_TIMEOUT,
                    read_page(&path, &mut reader, &mut pending, offset, limit, sort),
                )
                .await
                .unwrap_or(Err(TransportError::Timeout));
                let more = result.as_ref().is_ok_and(|page| page.more);
                if reply.send(result).is_err() || !more {
                    break;
                }
                offset += limit;
                let Some(next) = receiver.recv().await else {
                    break;
                };
                (limit, reply) = next;
            }
        });
        Self { requests, worker }
    }

    pub fn request(&self, limit: usize) -> oneshot::Receiver<Result<Page, TransportError>> {
        let (reply, result) = oneshot::channel();
        let _ = self.requests.try_send((limit.max(PAGE_SIZE), reply));
        result
    }
}

// Keep the tail of one server packet when its boundary crosses the UI page.
async fn read_page(
    path: &RemotePath,
    reader: &mut DirectoryReader,
    pending: &mut std::vec::IntoIter<russh_sftp::protocol::File>,
    offset: usize,
    limit: usize,
    sort: Option<crate::FileSort>,
) -> Result<Page, TransportError> {
    let mut entries = Vec::with_capacity(PAGE_SIZE);
    let mut more = true;
    while entries.len() < limit {
        if pending.len() == 0 {
            let Some(batch) = reader.read().await? else {
                more = false;
                break;
            };
            *pending = batch.into_iter();
        }
        for file in pending.by_ref().take(limit - entries.len()) {
            let name = file.filename.into_bytes();
            let path = path.child(&name).ok_or(TransportError::InvalidListing)?;
            let kind = if file.attrs.is_dir() {
                EntryKind::Directory
            } else if file.attrs.is_symlink() {
                EntryKind::Symlink
            } else if file.attrs.is_regular() {
                EntryKind::File
            } else {
                EntryKind::Unknown
            };
            entries.push(RemoteEntry {
                path,
                name,
                kind,
                size: file.attrs.size,
                modified: file.attrs.mtime,
                access: crate::explorer::FileAccess {
                    mode: file.attrs.permissions,
                    uid: file.attrs.uid,
                    gid: file.attrs.gid,
                },
            });
        }
    }
    if let Some(sort) = sort {
        sort.remote(&mut entries);
    } else {
        for page in entries.chunks_mut(PAGE_SIZE) {
            crate::FileSort::default().remote(page);
        }
    }

    Ok(Page {
        directory: path.clone(),
        offset,
        entries,
        more,
    })
}
