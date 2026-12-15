//! Filesystem browsing state, independent of the UI and filesystem I/O.
use crate::file_operations::{DirectoryCursor, DirectoryRead, OperationError, OperationProgress};
use crate::media::{DirectoryIdentity, FileIdentity, MediaKind};
use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
};

/// POSIX attributes supplied by a directory listing. SFTP servers may omit them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FileAccess {
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl From<&std::fs::Metadata> for FileAccess {
    #[cfg(unix)]
    fn from(metadata: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            mode: Some(metadata.mode()),
            uid: Some(metadata.uid()),
            gid: Some(metadata.gid()),
        }
    }

    #[cfg(not(unix))]
    fn from(_: &std::fs::Metadata) -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub name: OsString,
    pub is_dir: bool,
    pub hidden: bool,
    pub size: Option<u64>,
    pub modified: Option<std::time::SystemTime>,
    pub access: FileAccess,
    pub identity: Option<FileIdentity>,
    pub directory_identity: Option<DirectoryIdentity>,
}

/// Identity observed while listing a source for a later upload.
#[derive(Clone, Debug)]
pub enum UploadIdentity {
    File(FileIdentity),
    Directory(DirectoryIdentity),
}

#[derive(Clone, Debug)]
pub struct UploadSource {
    pub path: PathBuf,
    pub identity: Option<UploadIdentity>,
}

impl Entry {
    pub fn upload_source(&self) -> UploadSource {
        UploadSource {
            path: self.path.clone(),
            identity: self.identity.clone().map(UploadIdentity::File).or_else(|| {
                self.directory_identity
                    .clone()
                    .map(UploadIdentity::Directory)
            }),
        }
    }
    /// Eligible entries are regular files. Visibility is supplied by the listing.
    pub fn media_kind(&self) -> Option<MediaKind> {
        self.identity.as_ref()?;
        MediaKind::from_path(&self.path)
    }
}

#[derive(Debug)]
pub enum Listing {
    Unloaded,
    Loading(OperationProgress),
    Ready {
        entries: Vec<Entry>,
        warning: Option<String>,
    },
    Error(String),
}

#[derive(Debug)]
pub struct Explorer {
    pub path: PathBuf,
    pub listing: Listing,
    pub show_hidden: bool,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    selected: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
    generation: u64,
    next: Option<DirectoryCursor>,
    loading_page: bool,
    index: ListingIndex,
    selection_generation: u64,
    directory_identity: Option<DirectoryIdentity>,
}

/// The end opposite the Shift-click anchor is the moving end of a range.
/// A discontiguous selection starts a new range at the last clicked entry.
pub(crate) fn range_tip<'a, P: Eq + std::hash::Hash + 'a>(
    mut entries: impl Iterator<Item = &'a P>,
    selected: &HashSet<P>,
    anchor: Option<&P>,
) -> Option<usize> {
    // Ordinary single-row navigation only needs to search as far as the anchor.
    if let Some(origin) = anchor
        && (selected.is_empty() || (selected.len() == 1 && selected.contains(origin)))
    {
        return entries.position(|path| path == origin);
    }
    if selected.is_empty() {
        return None;
    }
    let mut first = None;
    let mut last = None;
    let mut start = None;
    for (i, path) in entries.enumerate() {
        if Some(path) == anchor {
            start = Some(i);
        }
        if selected.contains(path) {
            first.get_or_insert(i);
            last = Some(i);
        }
    }
    match (first, last, start) {
        (Some(a), Some(b), Some(origin))
            if b - a + 1 == selected.len() && (origin == a || origin == b) =>
        {
            Some(if a == origin { b } else { a })
        }
        _ => start.or(first),
    }
}

/// How an item click updates the current workspace selection.
#[derive(Clone, Copy)]
pub enum SelectionMode {
    Replace,
    Toggle,
    Range,
}

impl Default for Explorer {
    fn default() -> Self {
        // Resolve the current-directory fallback in the file operation worker.
        let path = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        Self {
            path,
            listing: Listing::Unloaded,
            show_hidden: false,
            back: Vec::new(),
            forward: Vec::new(),
            selected: HashSet::new(),
            anchor: None,
            generation: 0,
            next: None,
            loading_page: false,
            index: ListingIndex::default(),
            selection_generation: 0,
            directory_identity: None,
        }
    }
}
#[derive(Default, Debug)]
pub(crate) struct ListingIndex {
    visible: Vec<usize>,
    folders: usize,
    visible_folders: usize,
    unreadable: usize,
}

impl ListingIndex {
    fn append(&mut self, start: usize, entries: &[Entry], unreadable: usize) {
        self.unreadable += unreadable;
        self.extend(
            start,
            entries.iter().map(|entry| (entry.is_dir, entry.hidden)),
        );
    }

    pub(crate) fn extend(&mut self, start: usize, kinds: impl Iterator<Item = (bool, bool)>) {
        for (offset, (folder, hidden)) in kinds.enumerate() {
            self.folders += usize::from(folder);
            if !hidden {
                self.visible.push(start + offset);
                self.visible_folders += usize::from(folder);
            }
        }
    }

    pub(crate) fn counts(&self, total: usize, show_hidden: bool) -> (usize, usize) {
        if show_hidden {
            (self.folders, total - self.folders)
        } else {
            (
                self.visible_folders,
                self.visible.len() - self.visible_folders,
            )
        }
    }

    pub(crate) fn get<'a, T>(
        &self,
        entries: &'a [T],
        index: usize,
        show_hidden: bool,
    ) -> Option<&'a T> {
        entries.get(if show_hidden {
            index
        } else {
            *self.visible.get(index)?
        })
    }

    fn warning(&self) -> Option<String> {
        (self.unreadable > 0).then(|| format!("{} item(s) could not be read.", self.unreadable))
    }
}

impl Explorer {
    pub fn listing_generation(&self) -> u64 {
        self.generation
    }
    pub fn loaded_count(&self) -> usize {
        match &self.listing {
            Listing::Ready { entries, .. } => entries.len(),
            _ => 0,
        }
    }

    pub fn counts(&self) -> (usize, usize) {
        self.index.counts(self.loaded_count(), self.show_hidden)
    }

    pub fn visible_entry(&self, index: usize) -> Option<&Entry> {
        let Listing::Ready { entries, .. } = &self.listing else {
            return None;
        };
        self.index.get(entries, index, self.show_hidden)
    }

    /// Reorder a complete, single-page listing without another filesystem scan.
    /// Larger and incomplete listings need a background read.
    pub fn sort_page(&mut self, sort: crate::FileSort) -> bool {
        if self.partial() || self.loaded_count() > crate::file_operations::PAGE_SIZE {
            return false;
        }
        let Listing::Ready { entries, .. } = &mut self.listing else {
            return false;
        };
        sort.local(entries);
        let unreadable = self.index.unreadable;
        self.index = ListingIndex::default();
        self.index.append(0, entries, unreadable);
        self.generation = self.generation.wrapping_add(1);
        true
    }

    pub fn partial(&self) -> bool {
        self.next.is_some() || self.loading_page
    }

    pub fn begin_page(&mut self) -> Option<(u64, DirectoryCursor)> {
        let next = self.next.take()?;
        self.loading_page = true;
        Some((self.generation, next))
    }

    pub fn append_page(
        &mut self,
        generation: u64,
        result: Result<DirectoryRead, OperationError>,
    ) -> bool {
        if generation != self.generation || !self.loading_page {
            return false;
        }
        let Listing::Ready { entries, warning } = &mut self.listing else {
            return false;
        };
        self.loading_page = false;
        match result {
            Ok(page) => {
                self.index
                    .append(entries.len(), &page.entries, page.unreadable_entries);
                entries.extend(page.entries);
                self.next = page.next;
                *warning = self.index.warning();
            }
            Err(error) => *warning = Some(format!("Incomplete folder. {error} Refresh to retry.")),
        }
        true
    }

    fn entries(listing: &Listing, show_hidden: bool) -> impl Iterator<Item = &Entry> {
        let entries = match listing {
            Listing::Ready { entries, .. } => entries.as_slice(),
            _ => &[],
        };
        entries
            .iter()
            .filter(move |entry| show_hidden || !entry.hidden)
    }

    pub fn visible_entries(&self) -> impl Iterator<Item = &Entry> {
        Self::entries(&self.listing, self.show_hidden)
    }

    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected.contains(path)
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

    /// Selected entries in the same order as the visible listing.
    pub fn selected_entries(&self) -> impl Iterator<Item = &Entry> {
        self.visible_entries()
            .filter(|entry| self.is_selected(&entry.path))
    }

    pub fn clear_selection(&mut self) {
        if !self.selected.is_empty() {
            self.selection_generation = self.selection_generation.wrapping_add(1);
        }
        self.selected.clear();
        self.anchor = None;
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
        let mut entries = Self::entries(&self.listing, self.show_hidden);
        self.anchor = entries.next().map(|entry| entry.path.clone());
        self.selected.clear();
        self.selected.extend(self.anchor.iter().cloned());
        self.selected
            .extend(entries.map(|entry| entry.path.clone()));
    }

    pub fn select(&mut self, path: &Path, mode: SelectionMode) {
        let entries = || Self::entries(&self.listing, self.show_hidden);
        let Some(index) = entries().position(|entry| entry.path == path) else {
            return;
        };
        if matches!(mode, SelectionMode::Replace)
            && self.selected.len() == 1
            && self.selected.contains(path)
        {
            return;
        }
        self.selection_generation = self.selection_generation.wrapping_add(1);
        if matches!(mode, SelectionMode::Range)
            && let Some(anchor) = &self.anchor
            && let Some(start) = entries().position(|entry| &entry.path == anchor)
        {
            self.selected.clear();
            self.selected.extend(
                entries()
                    .skip(start.min(index))
                    .take(start.abs_diff(index) + 1)
                    .map(|entry| entry.path.clone()),
            );
        } else {
            self.anchor = Some(path.to_owned());
            if matches!(mode, SelectionMode::Toggle) {
                if !self.selected.remove(path) {
                    self.selected.insert(path.to_owned());
                }
            } else {
                self.selected.clear();
                self.selected.insert(path.to_owned());
            }
        }
    }

    fn prune_selection(&mut self) {
        if self.selected.is_empty() && self.anchor.is_none() {
            return;
        }
        let visible: HashSet<_> = Self::entries(&self.listing, self.show_hidden)
            .filter(|entry| {
                self.selected.contains(&entry.path) || self.anchor.as_ref() == Some(&entry.path)
            })
            .map(|entry| entry.path.as_path())
            .collect();
        let previous_count = self.selected.len();
        self.selected
            .retain(|path| visible.contains(path.as_path()));
        if self.selected.len() != previous_count {
            self.selection_generation = self.selection_generation.wrapping_add(1);
        }
        if self
            .anchor
            .as_ref()
            .is_some_and(|path| !visible.contains(path.as_path()))
        {
            self.anchor = None;
        }
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        if !self.show_hidden && matches!(self.listing, Listing::Ready { .. }) {
            self.prune_selection();
        }
    }

    pub fn navigate(&mut self, path: PathBuf) -> u64 {
        let previous = std::mem::replace(&mut self.path, path);
        if previous != self.path {
            self.back.push(previous);
            self.forward.clear();
        }
        self.start_navigation()
    }

    /// Start loading the previous location, if one is available.
    pub fn go_back(&mut self) -> Option<u64> {
        let path = self.back.pop()?;
        self.forward.push(std::mem::replace(&mut self.path, path));
        Some(self.start_navigation())
    }

    /// Start loading the next location, if one is available.
    pub fn go_forward(&mut self) -> Option<u64> {
        let path = self.forward.pop()?;
        self.back.push(std::mem::replace(&mut self.path, path));
        Some(self.start_navigation())
    }

    fn start_navigation(&mut self) -> u64 {
        self.directory_identity = None;
        self.clear_selection();
        self.reload()
    }

    /// Start a fresh scan of the current location, retaining any still-visible selection.
    pub fn reload(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.index = ListingIndex::default();
        self.next = None;
        self.loading_page = false;
        self.listing = Listing::Loading(OperationProgress::Queued);
        self.generation
    }

    pub fn update_progress(&mut self, generation: u64, progress: OperationProgress) -> bool {
        if self.generation == generation
            && let Listing::Loading(current) = &mut self.listing
        {
            *current = progress;
            return true;
        }
        false
    }

    pub fn finish(
        &mut self,
        generation: u64,
        result: Result<DirectoryRead, OperationError>,
    ) -> bool {
        if self.generation != generation {
            return false;
        }
        self.listing = match result {
            Ok(directory) => {
                self.path = directory.path;
                self.directory_identity = Some(directory.identity);
                self.next = directory.next;
                self.index
                    .append(0, &directory.entries, directory.unreadable_entries);
                Listing::Ready {
                    entries: directory.entries,
                    warning: self.index.warning(),
                }
            }
            Err(error) => {
                self.directory_identity = None;
                let message = error.to_string();
                if let OperationError::OpenDirectory { path, .. } = error {
                    self.path = path;
                }
                Listing::Error(message)
            }
        };
        self.prune_selection();
        true
    }

    pub fn directory_identity(&self) -> Option<&DirectoryIdentity> {
        self.directory_identity.as_ref()
    }

    pub fn selection_generation(&self) -> u64 {
        self.selection_generation
    }

    /// Select the preferred media file if it remains visible, otherwise the first eligible row.
    pub fn select_initial_media(&mut self, preferred: Option<&Path>) -> Option<usize> {
        let eligible = || {
            self.visible_entries()
                .enumerate()
                .filter(|(_, entry)| entry.media_kind().is_some())
        };
        let (index, entry) = preferred
            .and_then(|path| eligible().find(|(_, entry)| entry.path == path))
            .or_else(|| eligible().next())?;
        let path = entry.path.clone();
        self.select(&path, SelectionMode::Replace);
        Some(index)
    }

    /// Select the next eligible row in displayed order, retaining the selection at the end.
    pub fn advance_media(&mut self, after: &Path) -> Option<usize> {
        let (index, entry) = self
            .visible_entries()
            .enumerate()
            .skip_while(|(_, entry)| entry.path != after)
            .skip(1)
            .find(|(_, entry)| entry.media_kind().is_some())?;
        let path = entry.path.clone();
        self.select(&path, SelectionMode::Replace);
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_entries_are_filtered_per_workspace_and_selection_is_cleared() {
        let mut explorer = Explorer::default();
        let hidden_path = PathBuf::from(".secret");
        explorer.listing = Listing::Ready {
            entries: vec![
                Entry {
                    path: hidden_path.clone(),
                    name: ".secret".into(),
                    is_dir: false,
                    hidden: true,
                    size: None,
                    modified: None,
                    access: Default::default(),
                    identity: None,
                    directory_identity: None,
                },
                Entry {
                    path: "visible".into(),
                    name: "visible".into(),
                    is_dir: true,
                    hidden: false,
                    size: None,
                    modified: None,
                    access: Default::default(),
                    identity: None,
                    directory_identity: None,
                },
            ],
            warning: None,
        };
        let other = Explorer::default();
        assert_eq!(explorer.visible_entries().count(), 1);
        explorer.toggle_hidden();
        assert_eq!(explorer.visible_entries().count(), 2);
        assert!(!other.show_hidden);
        explorer.select_all();
        assert!(explorer.is_selected(&hidden_path));
        explorer.toggle_hidden();
        assert_eq!(explorer.visible_entries().count(), 1);
        assert!(!explorer.is_selected(&hidden_path));
        assert!(explorer.is_selected(Path::new("visible")));
    }

    #[test]
    fn navigation_history_tracks_locations_and_discards_forward_entries_on_new_navigation() {
        let mut explorer = Explorer {
            path: "first".into(),
            ..Explorer::default()
        };
        assert_eq!(explorer.go_back(), None);
        assert_eq!(explorer.go_forward(), None);

        explorer.navigate("second".into());
        let third = explorer.navigate("third".into());
        assert!(explorer.go_back().is_some());
        assert_eq!(explorer.path, Path::new("second"));
        assert!(!explorer.finish(third, Err(OperationError::QueueClosed)));
        assert!(explorer.go_back().is_some());
        assert_eq!(explorer.path, Path::new("first"));
        assert_eq!(explorer.go_back(), None);

        assert!(explorer.go_forward().is_some());
        assert_eq!(explorer.path, Path::new("second"));
        explorer.reload();
        explorer.navigate("second".into());
        assert!(explorer.go_forward().is_some());
        assert_eq!(explorer.path, Path::new("third"));
        assert_eq!(explorer.go_forward(), None);

        assert!(explorer.go_back().is_some());
        explorer.navigate("fourth".into());
        assert_eq!(explorer.go_forward(), None);
        assert!(explorer.go_back().is_some());
        assert_eq!(explorer.path, Path::new("second"));
        assert!(explorer.go_back().is_some());
        assert_eq!(explorer.path, Path::new("first"));
    }

    #[test]
    fn stale_progress_and_results_do_not_replace_new_location() {
        let mut explorer = Explorer::default();
        let first = explorer.navigate(PathBuf::from("first"));
        let second = explorer.navigate(PathBuf::from("second"));
        let progress = OperationProgress::Running { entries_scanned: 4 };
        assert!(!explorer.update_progress(first, progress));
        let old_listing = DirectoryRead {
            path: PathBuf::from("old"),
            identity: DirectoryIdentity::from_metadata(&std::fs::metadata(".").unwrap()),
            entries: Vec::new(),
            unreadable_entries: 0,
            next: None,
        };
        assert!(!explorer.finish(first, Ok(old_listing)));
        assert!(matches!(
            explorer.listing,
            Listing::Loading(OperationProgress::Queued)
        ));
        assert_eq!(explorer.path, PathBuf::from("second"));
        assert!(explorer.update_progress(second, progress));
        assert!(explorer.finish(second, Err(OperationError::QueueClosed)));
        assert!(matches!(explorer.listing, Listing::Error(_)));
        assert!(!explorer.update_progress(second, progress));
    }
}
