//! Common ordering for local and SFTP listings. Directories stay first, and
//! entries without the requested metadata stay last within their group.
use crate::{
    FileColumn,
    explorer::{Entry, FileAccess},
    remote_workspace::{EntryKind, RemoteEntry},
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSort {
    pub column: FileColumn,
    pub descending: bool,
}

impl Default for FileSort {
    fn default() -> Self {
        Self {
            column: FileColumn::Name,
            descending: false,
        }
    }
}

impl FileSort {
    fn order<T: Ord>(&self, a: T, b: T) -> Ordering {
        if self.descending {
            b.cmp(&a)
        } else {
            a.cmp(&b)
        }
    }

    fn compare<T: Ord>(&self, a: Option<T>, b: Option<T>) -> Ordering {
        match (a, b) {
            (Some(a), Some(b)) => self.order(a, b),
            (a, b) => a.is_none().cmp(&b.is_none()),
        }
    }

    fn number(&self, size: Option<u64>, access: FileAccess) -> Option<u64> {
        match self.column {
            FileColumn::Size => size,
            FileColumn::Rights => access.mode.map(|mode| u64::from(mode & 0o7777)),
            FileColumn::Owner => access.uid.map(u64::from),
            FileColumn::Group => access.gid.map(u64::from),
            _ => None,
        }
    }

    fn sort<T, N: Ord, D: Ord>(
        &self,
        entries: &mut [T],
        name: impl Fn(&T) -> N,
        folder: impl Fn(&T) -> bool,
        modified: impl Fn(&T) -> Option<D>,
        number: impl Fn(&T) -> Option<u64>,
    ) {
        // Stable metadata sorts break ties by case-folded name, then raw name.
        let reverse = self.column == FileColumn::Name && self.descending;
        entries.sort_by_cached_key(|e| (!folder(e), name(e)));
        if reverse {
            let split = entries.partition_point(&folder);
            entries[..split].reverse();
            entries[split..].reverse();
        } else if self.column != FileColumn::Name {
            entries.sort_by(|a, b| {
                folder(b).cmp(&folder(a)).then_with(|| {
                    if self.column == FileColumn::Modified {
                        self.compare(modified(a), modified(b))
                    } else {
                        self.compare(number(a), number(b))
                    }
                })
            });
        }
    }

    pub(crate) fn local(self, entries: &mut [Entry]) {
        self.sort(
            entries,
            |e| (e.name.to_string_lossy().to_lowercase(), e.name.clone()),
            |e| e.is_dir,
            |e| e.modified,
            |e| self.number(e.size, e.access),
        );
    }

    pub(crate) fn remote(self, entries: &mut [RemoteEntry]) {
        self.sort(
            entries,
            |e| {
                (
                    String::from_utf8_lossy(&e.name).to_lowercase(),
                    e.name.clone(),
                )
            },
            |e| e.kind == EntryKind::Directory,
            |e| e.modified,
            |e| self.number(e.size, e.access),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_workspace::{RemotePath, RemoteWorkspace};

    #[test]
    fn remote_sorts_use_numeric_metadata_and_keep_missing_values_last() {
        let path = RemotePath::new(vec![b'/']).unwrap();
        let entry = |name: &[u8], kind, value: Option<u32>| RemoteEntry {
            path: path.child(name).unwrap(),
            name: name.to_vec(),
            kind,
            modified: value,
            size: value.map(u64::from),
            access: FileAccess {
                mode: value,
                uid: value,
                gid: value,
            },
        };
        let mut state = RemoteWorkspace::new(path.clone(), 1);
        let request = state.reload();
        assert!(state.finish(
            request,
            Ok(vec![
                entry(b"a", EntryKind::File, None),
                entry(b"b", EntryKind::File, Some(10)),
                entry(b".hidden", EntryKind::File, Some(11)),
                entry(b"z", EntryKind::Directory, None),
                entry(b"\xff", EntryKind::File, Some(2)),
            ])
        ));
        for column in FileColumn::ALL {
            for descending in [false, true] {
                assert!(state.sort_page(FileSort { column, descending }));
                assert_eq!(state.visible_entry(0).unwrap().name, b"z");
                let expected = match (column, descending) {
                    (FileColumn::Name, false) => [b'a', b'b', 0xff],
                    (FileColumn::Name, true) => [0xff, b'b', b'a'],
                    (_, false) => [0xff, b'b', b'a'],
                    (_, true) => [b'b', 0xff, b'a'],
                };
                for (i, byte) in expected.into_iter().enumerate() {
                    assert_eq!(state.visible_entry(i + 1).unwrap().name, [byte]);
                }
                assert_eq!(state.counts(), (1, 3));
            }
        }
    }
}
