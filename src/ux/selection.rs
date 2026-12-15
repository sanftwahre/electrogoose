//! Keyboard focus is independent of the paths used for file operations.
use super::*;
use crate::address_bar::Address;
use electro_goose::remote_workspace::EntryKind;
use electro_goose::{explorer::Explorer, remote_workspace::RemoteWorkspace};

pub(super) struct FileCursor {
    index: usize,
    revision: (u64, bool),
    selection: u64,
}

pub(super) enum Source<'a> {
    Local(&'a Explorer),
    Remote(&'a RemoteWorkspace),
}

impl<'a> Source<'a> {
    pub(super) fn new(tab: &'a Tab, remote: &'a remote_ui::RemoteUi) -> Self {
        remote
            .state(tab.id())
            .map(Self::Remote)
            .unwrap_or(Self::Local(&tab.explorer))
    }

    pub(super) fn revision(&self) -> (u64, bool) {
        match self {
            Self::Local(s) => (s.listing_generation(), s.show_hidden),
            Self::Remote(s) => (s.listing_generation(), s.show_hidden),
        }
    }

    pub(super) fn selection(&self) -> u64 {
        match self {
            Self::Local(s) => s.selection_generation(),
            Self::Remote(s) => s.selection_generation(),
        }
    }

    pub(super) fn count(&self) -> usize {
        let (folders, files) = match self {
            Self::Local(s) => s.counts(),
            Self::Remote(s) => s.counts(),
        };
        folders + files
    }

    pub(super) fn selected(&self, i: usize) -> bool {
        match self {
            Self::Local(s) => s.visible_entry(i).is_some_and(|e| s.is_selected(&e.path)),
            Self::Remote(s) => s.visible_entry(i).is_some_and(|e| s.is_selected(&e.path)),
        }
    }

    pub(super) fn partial(&self) -> bool {
        match self {
            Self::Local(s) => s.partial(),
            Self::Remote(s) => s.partial(),
        }
    }

    pub(super) fn folder(&self, index: usize) -> Option<Address> {
        match self {
            Self::Local(s) => s
                .visible_entry(index)
                .filter(|e| e.is_dir)
                .map(|e| Address::Local(e.path.clone())),
            Self::Remote(s) => s
                .visible_entry(index)
                .filter(|e| e.kind == EntryKind::Directory)
                .map(|e| Address::Remote(e.path.clone())),
        }
    }

    pub(super) fn range_tip(&self) -> Option<usize> {
        match self {
            Self::Local(s) => s.range_tip(),
            Self::Remote(s) => s.range_tip(),
        }
    }
}

impl ExplorerShell {
    // Pages only append. A new listing, visibility filter or selection invalidates the index.
    pub(crate) fn file_cursor(&self, tab: &Tab) -> Option<usize> {
        let cursor = self.ux.cursors.get(&tab.id())?;
        let source = Source::new(tab, &self.remote);
        (cursor.revision == source.revision() && cursor.selection == source.selection())
            .then_some(cursor.index)
    }

    pub(crate) fn visible_file_cursor(
        &self,
        tab: &Tab,
        window: &Window,
        cx: &App,
    ) -> Option<usize> {
        if self.tabs.active_id() == Some(tab.id())
            && self.ux.look.is_none()
            && self.browse_ready(window, cx)
        {
            self.file_cursor(tab)
        } else {
            None
        }
    }

    pub(crate) fn focus_file_item(&mut self, id: TabId, command: Command, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(id) else { return };
        let source = Source::new(tab, &self.remote);
        let Some(last) = source.count().checked_sub(1) else {
            return;
        };
        let at = self.file_cursor(tab).or_else(|| source.range_tip());
        let index = match command {
            Command::FocusPreviousItem => at.unwrap_or(0).saturating_sub(1),
            Command::FocusNextItem => at.map_or(0, |i| (i + 1).min(last)),
            Command::ToggleSelection => at.unwrap_or(0),
            _ => return,
        };
        self.ux.find = None;
        if command == Command::ToggleSelection {
            self.select_file_index(id, index, SelectionMode::Toggle, cx);
        } else {
            self.ux.reveal.insert(id, index);
        }
        if let Some(tab) = self.tabs.get(id) {
            let source = Source::new(tab, &self.remote);
            self.ux.cursors.insert(
                id,
                FileCursor {
                    index,
                    revision: source.revision(),
                    selection: source.selection(),
                },
            );
        }
        cx.notify();
    }
}
