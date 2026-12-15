//! Navigation state for an SFTP workspace.

use crate::explorer::ListingIndex;
use std::collections::HashSet;

/// A remote path in the server's namespace, retaining its original bytes.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RemotePath(Vec<u8>);

impl RemotePath {
    pub fn new(path: Vec<u8>) -> Option<Self> {
        if path.first() != Some(&b'/')
            || path.contains(&0)
            || (path.len() > 1
                && path[1..].split(|byte| *byte == b'/').any(|component| {
                    component.is_empty() || component == b"." || component == b".."
                }))
        {
            return None;
        }
        Some(Self(path))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Yield the root and each successive path component with its absolute destination.
    pub fn breadcrumbs(&self) -> impl Iterator<Item = (&[u8], Self)> {
        std::iter::once((&self.0[..1], Self(vec![b'/']))).chain(
            self.0[1..]
                .split(|byte| *byte == b'/')
                .filter(|name| !name.is_empty())
                .scan(1, |start, name| {
                    let end = *start + name.len();
                    *start = end + 1;
                    Some((name, Self(self.0[..end].to_vec())))
                }),
        )
    }

    /// Check whether this path is at or below a directory in the server's namespace.
    pub fn starts_with(&self, directory: &Self) -> bool {
        directory.0 == b"/"
            || self
                .0
                .strip_prefix(directory.as_bytes())
                .is_some_and(|suffix| suffix.is_empty() || suffix.first() == Some(&b'/'))
    }

    /// Join a single component from a directory listing.
    pub fn child(&self, name: &[u8]) -> Option<Self> {
        if name.is_empty()
            || name == b"."
            || name == b".."
            || name.contains(&b'/')
            || name.contains(&0)
        {
            return None;
        }
        let mut path = self.0.clone();
        if !path.ends_with(b"/") {
            path.push(b'/');
        }
        path.extend_from_slice(name);
        Some(Self(path))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteEntry {
    pub path: RemotePath,
    pub name: Vec<u8>,
    pub kind: EntryKind,
    pub size: Option<u64>,
    pub modified: Option<u32>,
    pub access: crate::explorer::FileAccess,
}

impl RemoteEntry {
    pub fn is_hidden(&self) -> bool {
        self.name.starts_with(b".")
    }
}

#[derive(Debug)]
pub enum RemoteListing {
    Unloaded,
    Loading,
    Ready(Vec<RemoteEntry>),
    Error(String),
    Disconnected,
}

/// A token ties an asynchronous result to the navigation and connection that created it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ListingRequest {
    generation: u64,
    session: u64,
}

pub struct RemoteWorkspace {
    pub path: RemotePath,
    pub listing: RemoteListing,
    pub show_hidden: bool,
    index: ListingIndex,
    selection_generation: u64,
    partial: bool,
    back: Vec<RemotePath>,
    forward: Vec<RemotePath>,
    selected: HashSet<RemotePath>,
    anchor: Option<RemotePath>,
    generation: u64,
    session: u64,
}

impl RemoteWorkspace {
    pub fn new(path: RemotePath, session: u64) -> Self {
        Self {
            path,
            listing: RemoteListing::Unloaded,
            show_hidden: false,
            index: Default::default(),
            selection_generation: 0,
            partial: false,
            back: Vec::new(),
            forward: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            generation: 0,
            session,
        }
    }

    pub fn navigate(&mut self, path: RemotePath) -> ListingRequest {
        if path != self.path {
            self.back.push(std::mem::replace(&mut self.path, path));
            self.forward.clear();
        }
        self.selected.clear();
        self.anchor = None;
        self.reload()
    }

    pub fn back(&mut self) -> Option<ListingRequest> {
        let path = self.back.pop()?;
        self.forward.push(std::mem::replace(&mut self.path, path));
        self.selected.clear();
        self.anchor = None;
        Some(self.reload())
    }

    pub fn forward(&mut self) -> Option<ListingRequest> {
        let path = self.forward.pop()?;
        self.back.push(std::mem::replace(&mut self.path, path));
        self.selected.clear();
        self.anchor = None;
        Some(self.reload())
    }

    pub fn reload(&mut self) -> ListingRequest {
        self.index = ListingIndex::default();
        self.partial = false;
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.generation = self.generation.wrapping_add(1);
        self.listing = RemoteListing::Loading;
        ListingRequest {
            generation: self.generation,
            session: self.session,
        }
    }

    pub fn reconnect(&mut self, session: u64) -> ListingRequest {
        self.session = session;
        self.reload()
    }

    pub fn disconnect(&mut self) {
        self.index = ListingIndex::default();
        self.partial = false;
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.generation = self.generation.wrapping_add(1);
        self.listing = RemoteListing::Disconnected;
        self.select(None);
    }

    pub fn listing_generation(&self) -> u64 {
        self.generation
    }

    pub fn selection_generation(&self) -> u64 {
        self.selection_generation
    }

    /// Avoid reopening the SFTP directory for a complete, single-page listing.
    pub fn sort_page(&mut self, sort: crate::FileSort) -> bool {
        if self.partial || self.loaded_count() > crate::file_operations::PAGE_SIZE {
            return false;
        }
        let RemoteListing::Ready(entries) = &mut self.listing else {
            return false;
        };
        sort.remote(entries);
        self.index = ListingIndex::default();
        self.index.extend(
            0,
            entries
                .iter()
                .map(|e| (e.kind == EntryKind::Directory, e.is_hidden())),
        );
        self.generation = self.generation.wrapping_add(1);
        true
    }

    pub fn partial(&self) -> bool {
        self.partial
    }

    pub fn loaded_count(&self) -> usize {
        self.entries().len()
    }

    pub fn counts(&self) -> (usize, usize) {
        self.index.counts(self.loaded_count(), self.show_hidden)
    }

    pub fn visible_entry(&self, index: usize) -> Option<&RemoteEntry> {
        self.index.get(self.entries(), index, self.show_hidden)
    }

    fn entries(&self) -> &[RemoteEntry] {
        match &self.listing {
            RemoteListing::Ready(entries) => entries,
            _ => &[],
        }
    }

    pub fn visible_entries(&self) -> impl Iterator<Item = &RemoteEntry> {
        let entries = self.entries();
        entries
            .iter()
            .filter(|entry| self.show_hidden || !entry.is_hidden())
    }

    pub fn is_selected(&self, path: &RemotePath) -> bool {
        self.selected.contains(path)
    }

    pub fn selected_entries(&self) -> impl Iterator<Item = &RemoteEntry> {
        self.visible_entries()
            .filter(|entry| self.is_selected(&entry.path))
    }

    pub fn range_tip(&self) -> Option<usize> {
        crate::explorer::range_tip(
            self.visible_entries().map(|e| &e.path),
            &self.selected,
            self.anchor.as_ref(),
        )
    }

    pub fn selection_count(&self) -> usize {
        self.selected.len()
    }

    /// Select a currently visible entry, or clear selection when given `None`.
    pub fn select(&mut self, path: Option<&RemotePath>) -> bool {
        self.selection_generation = self.selection_generation.wrapping_add(1);
        match path {
            None => {
                self.selected.clear();
                self.anchor = None;
                true
            }
            Some(path) => {
                let visible = self.visible_entries().any(|entry| &entry.path == path);
                if visible {
                    self.selected.clear();
                    self.selected.insert(path.clone());
                    self.anchor = Some(path.clone());
                }
                visible
            }
        }
    }

    /// Replace the selection in display order, ignoring hidden or missing entries.
    /// The first supplied visible item anchors subsequent Shift selections.
    pub fn select_indices(&mut self, indices: impl IntoIterator<Item = usize>) {
        let mut paths = indices
            .into_iter()
            .filter_map(|i| self.visible_entry(i).map(|e| e.path.clone()));
        let anchor = paths.next();
        self.selected = anchor.iter().cloned().chain(paths).collect();
        self.anchor = anchor;
        self.selection_generation = self.selection_generation.wrapping_add(1);
    }

    pub fn select_all(&mut self) {
        self.selection_generation = self.selection_generation.wrapping_add(1);
        if let RemoteListing::Ready(entries) = &self.listing {
            self.selected = entries
                .iter()
                .filter(|entry| self.show_hidden || !entry.is_hidden())
                .map(|entry| entry.path.clone())
                .collect();
            self.anchor = entries
                .iter()
                .find(|entry| self.selected.contains(&entry.path))
                .map(|entry| entry.path.clone());
        }
    }

    pub fn toggle_hidden(&mut self) {
        self.selection_generation = self.selection_generation.wrapping_add(1);
        self.show_hidden = !self.show_hidden;
        if !self.show_hidden {
            self.selected.retain(|path| {
                !path
                    .as_bytes()
                    .rsplit(|b| *b == b'/')
                    .next()
                    .is_some_and(|name| name.starts_with(b"."))
            });
            if self
                .anchor
                .as_ref()
                .is_some_and(|path| !self.selected.contains(path))
            {
                self.anchor = None;
            }
        }
    }

    pub fn select_mode(&mut self, path: &RemotePath, mode: crate::explorer::SelectionMode) {
        self.selection_generation = self.selection_generation.wrapping_add(1);
        use crate::explorer::SelectionMode;
        let Some(index) = self.visible_entries().position(|entry| &entry.path == path) else {
            return;
        };
        if matches!(mode, SelectionMode::Range)
            && let Some(start) = self.anchor.as_ref().and_then(|anchor| {
                self.visible_entries()
                    .position(|entry| &entry.path == anchor)
            })
        {
            self.selected = self
                .visible_entries()
                .skip(start.min(index))
                .take(start.abs_diff(index) + 1)
                .map(|entry| entry.path.clone())
                .collect();
        } else {
            self.anchor = Some(path.clone());
            if matches!(mode, SelectionMode::Toggle) {
                if !self.selected.remove(path) {
                    self.selected.insert(path.clone());
                }
            } else {
                self.selected.clear();
                self.selected.insert(path.clone());
            }
        }
    }

    pub fn selected(&self) -> impl Iterator<Item = &RemotePath> {
        self.selected.iter()
    }

    pub fn is_current(&self, request: ListingRequest) -> bool {
        request.generation == self.generation && request.session == self.session
    }

    pub fn finish(
        &mut self,
        request: ListingRequest,
        result: Result<Vec<RemoteEntry>, String>,
    ) -> bool {
        if !self.is_current(request) || !matches!(self.listing, RemoteListing::Loading) {
            return false;
        }
        let result = result.and_then(|entries| {
            let mut names = HashSet::new();
            if entries.iter().all(|entry| {
                self.path.child(&entry.name).as_ref() == Some(&entry.path)
                    && names.insert(&entry.name)
            }) {
                Ok(crate::remote::listing::Page {
                    directory: self.path.clone(),
                    offset: 0,
                    entries,
                    more: false,
                })
            } else {
                Err("Invalid or duplicate remote directory entry".into())
            }
        });
        self.finish_page(request, result)
    }

    /// The listing worker validates child paths and duplicate names across packets.
    pub fn finish_page(
        &mut self,
        request: ListingRequest,
        result: Result<crate::remote::listing::Page, String>,
    ) -> bool {
        if !self.is_current(request)
            || !(matches!(self.listing, RemoteListing::Loading) || self.partial)
        {
            return false;
        }
        match result {
            Ok(page) => {
                if page.directory != self.path || page.offset != self.loaded_count() {
                    return false;
                }
                self.index.extend(
                    self.loaded_count(),
                    page.entries
                        .iter()
                        .map(|entry| (entry.kind == EntryKind::Directory, entry.is_hidden())),
                );
                self.partial = page.more;
                if let RemoteListing::Ready(entries) = &mut self.listing {
                    entries.extend(page.entries);
                } else {
                    if !self.selected.is_empty() {
                        let paths: HashSet<_> = page.entries.iter().map(|e| &e.path).collect();
                        self.selected.retain(|path| paths.contains(path));
                    }
                    self.listing = RemoteListing::Ready(page.entries);
                }
            }
            Err(error) => {
                self.partial = false;
                self.index = ListingIndex::default();
                self.select(None);
                self.listing = RemoteListing::Error(error);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_joins_only_safe_components_and_preserves_bytes() {
        let path = RemotePath::new(b"/tmp".to_vec()).unwrap();
        assert_eq!(path.child(&[0xff]).unwrap().as_bytes(), b"/tmp/\xff");
        for name in [b"".as_slice(), b".", b"..", b"a/b", b"a\0b"] {
            assert!(path.child(name).is_none());
        }
        for invalid in [
            b"relative".as_slice(),
            b"/a/../b",
            b"/a//b",
            b"/a/.",
            b"/a/",
        ] {
            assert!(RemotePath::new(invalid.to_vec()).is_none());
        }
    }

    #[test]
    fn breadcrumbs_keep_exact_remote_destinations() {
        let root = RemotePath::new(b"/".to_vec()).unwrap();
        let parent = root.child(b"media").unwrap();
        let folder = parent.child(b"raw\xff").unwrap();
        assert_eq!(
            folder.breadcrumbs().collect::<Vec<_>>(),
            vec![
                (b"/".as_slice(), root.clone()),
                (b"media".as_slice(), parent.clone()),
                (b"raw\xff".as_slice(), folder.clone()),
            ],
        );
        assert_eq!(
            root.breadcrumbs().collect::<Vec<_>>(),
            vec![(b"/".as_slice(), root.clone())],
        );
        assert!(folder.starts_with(&root));
        assert!(folder.starts_with(&parent));
        assert!(folder.starts_with(&folder));
        assert!(!folder.starts_with(&root.child(b"med").unwrap()));
        assert!(!parent.starts_with(&folder));
    }

    #[test]
    fn navigation_and_reconnect_discard_stale_results() {
        let root = RemotePath::new(b"/".to_vec()).unwrap();
        let child = root.child(b"x").unwrap();
        let mut workspace = RemoteWorkspace::new(root.clone(), 1);
        let old = workspace.reload();
        let next = workspace.navigate(child.clone());
        assert!(!workspace.is_current(old));
        assert!(!workspace.finish(old, Ok(vec![])));
        workspace.disconnect();
        assert!(!workspace.is_current(next));
        let new_session = workspace.reconnect(2);
        assert!(!workspace.finish(next, Ok(vec![])));
        assert!(workspace.finish(new_session, Ok(vec![])));
        assert!(workspace.is_current(new_session));
        workspace.back();
        assert_eq!(workspace.path, root);
        workspace.forward();
        assert_eq!(workspace.path, child);
    }

    #[test]
    fn malformed_entries_cannot_become_a_listing() {
        let root = RemotePath::new(b"/".to_vec()).unwrap();
        let mut workspace = RemoteWorkspace::new(root.clone(), 1);
        let request = workspace.reload();
        let entry = RemoteEntry {
            path: root.child(b"other").unwrap(),
            name: b"../other".to_vec(),
            kind: EntryKind::File,
            size: None,
            modified: None,
            access: Default::default(),
        };
        assert!(workspace.finish(request, Ok(vec![entry])));
        assert!(matches!(workspace.listing, RemoteListing::Error(_)));
    }

    #[test]
    fn pages_preserve_hidden_filter_selection_and_reject_stale_offsets() {
        use crate::remote::listing::Page;
        let path = RemotePath::new(b"/".to_vec()).unwrap();
        let mut state = RemoteWorkspace::new(path.clone(), 1);
        let request = state.reload();
        let page = |name: &[u8], offset, more| Page {
            directory: path.clone(),
            offset,
            more,
            entries: vec![RemoteEntry {
                path: path.child(name).unwrap(),
                name: name.to_vec(),
                kind: EntryKind::Directory,
                size: None,
                modified: None,
                access: Default::default(),
            }],
        };
        assert!(state.finish_page(request, Ok(page(b".hidden", 0, true))));
        assert_eq!(state.counts(), (0, 0));
        assert!(state.partial());
        assert!(!state.finish_page(request, Ok(page(b"duplicate", 0, true))));
        assert!(state.finish_page(request, Ok(page(b"visible", 1, true))));
        assert_eq!(state.visible_entry(0).unwrap().name, b"visible");
        state.select(Some(&path.child(b"visible").unwrap()));
        state.toggle_hidden();
        assert!(state.finish_page(request, Ok(page(b"last", 2, false))));
        assert_eq!(state.counts(), (3, 0));
        assert_eq!(state.selection_count(), 1);
        assert_eq!(state.visible_entry(1).unwrap().name, b"visible");
        assert!(!state.partial());
        let next = state.reload();
        assert!(state.finish_page(next, Ok(page(b"first", 0, true))));
        state.disconnect();
        assert!(!state.finish_page(next, Ok(page(b"late", 1, false))));
        assert_eq!(state.counts(), (0, 0));
    }

    #[test]
    fn hiding_files_prunes_remote_selection() {
        let root = RemotePath::new(b"/".to_vec()).unwrap();
        let mut workspace = RemoteWorkspace::new(root.clone(), 1);
        let request = workspace.reload();
        let entries = [b"visible".as_slice(), b".hidden"]
            .into_iter()
            .map(|name| RemoteEntry {
                path: root.child(name).unwrap(),
                name: name.to_vec(),
                kind: EntryKind::File,
                size: None,
                modified: None,
                access: Default::default(),
            })
            .collect();
        assert!(workspace.finish(request, Ok(entries)));
        workspace.toggle_hidden();
        workspace.select_all();
        assert_eq!(workspace.selected().count(), 2);
        workspace.toggle_hidden();
        assert_eq!(workspace.selected().count(), 1);
        assert_eq!(
            workspace.selected().next(),
            Some(&root.child(b"visible").unwrap())
        );
    }

    #[test]
    fn select_indices_uses_visible_remote_paths_and_anchors_the_first_item() {
        let root = RemotePath::new(b"/".to_vec()).unwrap();
        let mut workspace = RemoteWorkspace::new(root.clone(), 1);
        let request = workspace.reload();
        let entries = [b"a".as_slice(), b".hidden", b"b", b"c", b"d"]
            .into_iter()
            .map(|name| RemoteEntry {
                path: root.child(name).unwrap(),
                name: name.to_vec(),
                kind: EntryKind::File,
                size: None,
                modified: None,
                access: Default::default(),
            })
            .collect();
        assert!(workspace.finish(request, Ok(entries)));
        let generation = workspace.selection_generation();
        workspace.select_indices([1, 3, 99]);
        assert_ne!(workspace.selection_generation(), generation);
        assert_eq!(workspace.selection_count(), 2);
        assert!(workspace.is_selected(&root.child(b"b").unwrap()));
        assert!(workspace.is_selected(&root.child(b"d").unwrap()));
        workspace.select_mode(
            &root.child(b"a").unwrap(),
            crate::explorer::SelectionMode::Range,
        );
        assert_eq!(workspace.selection_count(), 2);
        assert!(workspace.is_selected(&root.child(b"b").unwrap()));
        assert!(!workspace.is_selected(&root.child(b"d").unwrap()));
        workspace.select_indices([]);
        assert_eq!(workspace.range_tip(), None);
    }

    #[test]
    fn first_shift_click_anchors_the_visible_range() {
        use crate::explorer::SelectionMode;

        let root = RemotePath::new(b"/".to_vec()).unwrap();
        let mut workspace = RemoteWorkspace::new(root.clone(), 1);
        let request = workspace.reload();
        let entries = [b"first".as_slice(), b".hidden", b"last"]
            .into_iter()
            .map(|name| RemoteEntry {
                path: root.child(name).unwrap(),
                name: name.to_vec(),
                kind: EntryKind::File,
                size: None,
                modified: None,
                access: Default::default(),
            })
            .collect();
        assert!(workspace.finish(request, Ok(entries)));
        workspace.select_mode(&root.child(b"first").unwrap(), SelectionMode::Range);
        workspace.select_mode(&root.child(b"last").unwrap(), SelectionMode::Range);
        let names: Vec<_> = workspace
            .selected_entries()
            .map(|entry| entry.name.as_slice())
            .collect();
        assert_eq!(names, [b"first".as_slice(), b"last"]);
    }
}
