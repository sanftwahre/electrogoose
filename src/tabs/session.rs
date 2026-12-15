//! Persist only workspace configuration. Listings and selections start fresh.
use super::*;
use std::{collections::HashSet, ffi::OsString, io, path::PathBuf};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedTabs {
    layout: DockLayout,
    active: Option<TabId>,
    tabs: Vec<SavedTab>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct SavedTab {
    id: TabId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<u64>,
    group: GroupId,
    selected: bool,
    minimized: bool,
    path: OsString,
    show_hidden: bool,
    file_view: FileView,
    #[serde(default)]
    columns: FileColumns,
    #[serde(default)]
    folders: folders::FolderViews,
    preview_visible: bool,
    list_percent: u8,
}

impl Tabs {
    pub fn snapshot(&self) -> SavedTabs {
        SavedTabs {
            layout: self.layout.clone(),
            active: self.active,
            tabs: self
                .tabs
                .iter()
                .map(|tab| SavedTab {
                    id: tab.id,
                    number: (tab.number != tab.id.0).then_some(tab.number),
                    group: tab.group,
                    selected: self.selected.get(&tab.group) == Some(&tab.id),
                    minimized: tab.minimized,
                    path: tab.explorer.path.as_os_str().to_owned(),
                    show_hidden: tab.explorer.show_hidden,
                    file_view: tab.file_view,
                    columns: tab.columns,
                    folders: tab.folders.clone(),
                    preview_visible: tab.preview_visible,
                    list_percent: tab.split.list_percent(),
                })
                .collect(),
        }
    }

    /// Imported tabs must never receive pending callbacks for a replaced tab.
    /// Keep the displayed workspace numbers independent of their runtime IDs.
    pub fn rekey_after(&mut self, previous: &Self) -> HashMap<TabId, TabId> {
        self.reserve_ids_from(previous);
        let mut mapping = HashMap::new();
        for tab in &mut self.tabs {
            let id = TabId(self.next_id);
            self.next_id += 1;
            mapping.insert(tab.id, id);
            tab.id = id;
        }
        self.active = self.active.map(|id| mapping[&id]);
        for id in self.selected.values_mut() {
            *id = mapping[id];
        }
        mapping
    }

    /// Reserve IDs from the inactive layout too, so background work stays isolated.
    pub fn reserve_ids_from(&mut self, other: &Self) {
        self.next_id = self.next_id.max(other.next_id);
        self.next_group = self.next_group.max(other.next_group);
    }
}

fn valid_layout(layout: &DockLayout, groups: &mut HashSet<GroupId>) -> bool {
    match layout {
        DockLayout::Group(id) => (1..=u64::from(u32::MAX)).contains(&id.0) && groups.insert(*id),
        DockLayout::Split {
            share,
            first,
            second,
            ..
        } => {
            share.is_none_or(|share| (0.1..=0.9).contains(&share))
                && valid_layout(first, groups)
                && valid_layout(second, groups)
        }
    }
}

impl SavedTabs {
    pub fn restore(self, settings: Settings) -> io::Result<Tabs> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid workspace layout");
        let mut groups = HashSet::new();
        if !valid_layout(&self.layout, &mut groups) {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        let mut numbers = HashSet::new();
        let mut selected = HashMap::new();
        let mut tabs = Vec::with_capacity(self.tabs.len());
        let mut next_id = 1;
        let mut next_group = 1;
        for saved in self.tabs {
            let path = PathBuf::from(saved.path);
            if !ids.insert(saved.id)
                || !(1..=u64::from(u32::MAX)).contains(&saved.id.0)
                || !numbers.insert(saved.number.unwrap_or(saved.id.0))
                || saved
                    .number
                    .is_some_and(|number| number == 0 || number > saved.id.0)
                || !groups.contains(&saved.group)
                || !saved.columns.valid()
                || !saved.folders.valid()
                || !path.is_absolute()
                || path.as_os_str().as_encoded_bytes().contains(&0)
                || !(25..=75).contains(&saved.list_percent)
                || (saved.selected
                    && (saved.minimized || selected.insert(saved.group, saved.id).is_some()))
                || (self.active == Some(saved.id) && !saved.selected)
            {
                return Err(invalid());
            }
            next_id = next_id.max(saved.id.0 + 1);
            next_group = next_group.max(saved.group.0 + 1);
            let mut explorer = crate::explorer::Explorer::default();
            explorer.path = path;
            explorer.show_hidden = saved.show_hidden;
            tabs.push(Tab {
                id: saved.id,
                number: saved.number.unwrap_or(saved.id.0),
                group: saved.group,
                minimized: saved.minimized,
                split: SplitLayout {
                    list_percent: saved.list_percent,
                },
                preview_visible: saved.preview_visible,
                file_view: saved.file_view,
                columns: saved.columns,
                folders: saved.folders,
                explorer,
            });
        }
        if self.active.is_some_and(|id| !ids.contains(&id))
            || self.active.is_none() != selected.is_empty()
            || tabs
                .iter()
                .any(|tab| !tab.minimized && !selected.contains_key(&tab.group))
            || tabs.iter().map(|tab| tab.group).collect::<HashSet<_>>() != groups
        {
            return Err(invalid());
        }
        Ok(Tabs {
            tabs,
            settings,
            active: self.active,
            next_id,
            next_group,
            layout: self.layout,
            selected,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_layout_order_and_per_tab_preferences() {
        let mut tabs = Tabs::default();
        let first = tabs.active_id().unwrap();
        let group = tabs.active().unwrap().group();
        let second = tabs.open();
        tabs.move_active(false);
        let third = tabs.open_docked(group, DockEdge::Bottom).unwrap();
        tabs.resize_dock(&[], 0.33);
        tabs.minimize(first);
        tabs.activate(second);
        let tab = tabs.get_mut(third).unwrap();
        tab.file_view = FileView::Icons;
        tab.columns.toggle(FileColumn::Owner);
        tab.columns.resize(FileColumn::Owner, 110);
        tab.columns
            .move_to(FileColumn::Owner, FileColumn::Name, false);
        tab.preview_visible = true;
        tab.split.set_share(0.32);
        tab.explorer.show_hidden = true;
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            tab.explorer.path = OsString::from_vec(b"/missing/\xff".to_vec()).into();
        }
        let bytes = serde_json::to_vec(&tabs.snapshot()).unwrap();
        let saved: SavedTabs = serde_json::from_slice(&bytes).unwrap();
        let mut restored = saved.restore(Settings::default()).unwrap();
        assert_eq!(restored.snapshot(), tabs.snapshot());
        assert_eq!(restored.selected_in(group).unwrap().id(), second);
        assert!(restored.get(first).unwrap().is_minimized());
        assert!(restored.open().value() > third.value());
    }

    #[test]
    fn old_sessions_get_default_columns_and_invalid_layouts_are_rejected() {
        let mut json = serde_json::to_value(Tabs::default().snapshot()).unwrap();
        let columns = json["tabs"][0]
            .as_object_mut()
            .unwrap()
            .remove("columns")
            .unwrap();
        let restore = |json: &serde_json::Value| {
            serde_json::from_value::<SavedTabs>(json.clone())
                .unwrap()
                .restore(Settings::default())
        };
        assert_eq!(
            restore(&json).unwrap().active().unwrap().columns,
            FileColumns::default()
        );
        json["tabs"][0]["columns"] = columns;
        json["tabs"][0]["columns"][0]["visible"] = false.into();
        assert!(restore(&json).is_err());
        json["tabs"][0]["columns"][0]["visible"] = true.into();
        json["tabs"][0]["columns"][1]["column"] = "name".into();
        assert!(restore(&json).is_err());
    }

    #[test]
    fn invalid_state_is_rejected_but_all_minimized_is_valid() {
        let mut tabs = Tabs::default();
        tabs.minimize(tabs.active_id().unwrap());
        assert!(tabs.snapshot().restore(Settings::default()).is_ok());
        tabs.open();
        let mut saved = tabs.snapshot();
        saved.tabs[0].id = saved.tabs[1].id;
        assert!(saved.restore(Settings::default()).is_err());
        let mut saved = tabs.snapshot();
        saved.tabs[0].path = "relative".into();
        assert!(saved.restore(Settings::default()).is_err());
    }
}
