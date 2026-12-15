//! A folder override temporarily replaces the workspace's usual view.
use super::{FileColumns, FileView, Tab};
use crate::{
    FileSort,
    remote_workspace::{RemotePath, RemoteWorkspace},
};
use serde::{Deserialize, Serialize};
use std::{ffi::OsString, path::Path};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Folder {
    Local(OsString),
    Remote(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct View {
    columns: FileColumns,
    layout: FileView,
    hidden: bool,
    sort: Option<FileSort>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FolderViews {
    // The active view lives on the tab so shortcuts and heading drags edit it too.
    defaults: Option<View>,
    sort: Option<FileSort>,
    saved: Vec<(Folder, View)>,
}

impl FolderViews {
    pub(super) fn valid(&self) -> bool {
        self.defaults
            .is_none_or(|view| view.columns.valid() && view.sort.is_none())
            && (self.sort.is_none() || self.defaults.is_some())
            && self.saved.iter().all(|(_, view)| view.columns.valid())
    }
}

impl Tab {
    fn view(&self, hidden: bool) -> View {
        View {
            columns: self.columns,
            layout: self.file_view,
            hidden,
            sort: self.folders.sort,
        }
    }

    fn apply_view(&mut self, view: View) -> bool {
        self.columns = view.columns;
        self.file_view = view.layout;
        self.folders.sort = view.sort;
        view.hidden
    }

    /// Start editing the current folder, retaining the workspace defaults.
    pub fn customize_folder(&mut self, hidden: bool) {
        if self.folders.defaults.is_none() {
            self.folders.defaults = Some(self.view(hidden));
        }
    }

    pub fn folder_customized(&self) -> bool {
        self.folders.defaults.is_some()
    }

    /// Restore the workspace view and return its hidden-files preference.
    pub fn reset_folder(&mut self) -> Option<bool> {
        let defaults = self.folders.defaults.take()?;
        Some(self.apply_view(defaults))
    }

    pub fn folder_sort(&self) -> Option<FileSort> {
        self.folders.sort
    }

    pub fn set_folder_sort(&mut self, sort: FileSort, hidden: bool) {
        self.customize_folder(hidden);
        self.folders.sort = Some(sort);
    }

    fn switch_folder(&mut self, previous: Folder, next: Folder, hidden: bool) -> bool {
        if previous == next {
            return hidden;
        }
        let mut hidden = hidden;
        if let Some(defaults) = self.folders.defaults.take() {
            self.folders.saved.push((previous, self.view(hidden)));
            hidden = self.apply_view(defaults);
        }
        if let Some(index) = self
            .folders
            .saved
            .iter()
            .position(|(folder, _)| *folder == next)
        {
            let (_, saved) = self.folders.saved.swap_remove(index);
            self.customize_folder(hidden);
            hidden = self.apply_view(saved);
        }
        hidden
    }

    /// Called after navigation clears the previous listing and selection.
    pub fn enter_local_folder(&mut self, previous: &Path) {
        self.explorer.show_hidden = self.switch_folder(
            Folder::Local(previous.as_os_str().to_owned()),
            Folder::Local(self.explorer.path.as_os_str().to_owned()),
            self.explorer.show_hidden,
        );
    }

    pub fn enter_remote_folder(&mut self, previous: &RemotePath, state: &mut RemoteWorkspace) {
        state.show_hidden = self.switch_folder(
            Folder::Remote(previous.as_bytes().to_vec()),
            Folder::Remote(state.path.as_bytes().to_vec()),
            state.show_hidden,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileColumn, SavedTabs, Tabs};

    #[test]
    fn session_restores_current_and_previous_remote_folder_views() {
        let mut tabs = Tabs::default();
        let tab = tabs.active_mut().unwrap();
        let parent = RemotePath::new(vec![b'/']).unwrap();
        let child = parent.child(&[0xff]).unwrap();
        let mut remote = RemoteWorkspace::new(parent.clone(), 1);
        let sort = FileSort {
            column: FileColumn::Modified,
            descending: true,
        };
        tab.set_folder_sort(sort, remote.show_hidden);
        tab.columns.toggle(FileColumn::Group);
        remote.toggle_hidden();
        remote.navigate(child.clone());
        tab.enter_remote_folder(&parent, &mut remote);
        assert!(!remote.show_hidden && !tab.folder_customized());
        tab.customize_folder(remote.show_hidden);
        tab.file_view = FileView::Icons;
        let bytes = serde_json::to_vec(&tabs.snapshot()).unwrap();
        let saved: SavedTabs = serde_json::from_slice(&bytes).unwrap();
        let mut tabs = saved.restore(Default::default()).unwrap();
        let tab = tabs.active_mut().unwrap();
        assert_eq!(tab.file_view, FileView::Icons);
        remote.back().unwrap();
        tab.enter_remote_folder(&child, &mut remote);
        assert!(remote.show_hidden && tab.columns.enabled(FileColumn::Group));
        assert_eq!(tab.folder_sort(), Some(sort));
        assert_eq!(tab.file_view, FileView::List);
        remote.forward().unwrap();
        tab.enter_remote_folder(&parent, &mut remote);
        assert_eq!(tab.file_view, FileView::Icons);
        assert_eq!(tab.reset_folder(), Some(false));
        assert_eq!(tab.file_view, FileView::List);
        assert!(!tab.columns.enabled(FileColumn::Group));
    }
}
