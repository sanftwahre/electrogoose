//! Window-independent state for the explorer shell.

pub mod archive;
pub mod assistant;
pub mod explorer;
#[cfg(unix)]
pub mod file_info;
pub mod file_operations;
pub mod media;
pub mod remote;
pub mod remote_workspace;
pub mod settings;
mod sort;
pub use sort::FileSort;
mod tabs;
pub use tabs::{
    DockEdge, DockLayout, FileColumn, FileColumns, FileView, GroupId, SavedTabs, Tab, TabId, Tabs,
};

/// The file list's share of the available content width, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitLayout {
    list_percent: u8,
}

impl Default for SplitLayout {
    fn default() -> Self {
        Self { list_percent: 60 }
    }
}

impl SplitLayout {
    /// Returns the file list's share of the content width.
    pub fn list_percent(self) -> u8 {
        self.list_percent
    }

    /// Set the file list's share while keeping both panes visible.
    pub fn set_share(&mut self, share: f32) {
        if share.is_finite() {
            self.list_percent = (share * 100.0).round().clamp(25.0, 75.0) as u8;
        }
    }

    /// Changes the split in five-percent steps while keeping both panes visible.
    pub fn resize(&mut self, steps: i8) {
        self.list_percent =
            (i16::from(self.list_percent) + i16::from(steps) * 5).clamp(25, 75) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_resizes_and_keeps_both_panes_visible() {
        let mut split = SplitLayout::default();
        split.set_share(0.71);
        assert_eq!(split.list_percent(), 71);
        split.set_share(f32::NAN);
        assert_eq!(split.list_percent(), 71);
        split.set_share(0.60);
        split.resize(-1);
        assert_eq!(split.list_percent(), 55);
        split.resize(i8::MIN);
        assert_eq!(split.list_percent(), 25);
        split.resize(i8::MAX);
        assert_eq!(split.list_percent(), 75);
    }
}

mod commands;
pub use commands::Command;

pub fn fuzzy(label: &str, word: &str) -> bool {
    let mut chars = label.chars();
    word.chars().all(|ch| chars.any(|c| c == ch))
}

/// Search and selection state for the command palette.
#[derive(Debug, Default)]
pub struct CommandPalette {
    query: String,
    selected: usize,
    media_mode: bool,
}

impl CommandPalette {
    pub fn set_media_mode(&mut self, active: bool) {
        self.media_mode = active;
    }
    /// The current search text.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Replace search text and reset the selected result.
    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.selected = 0;
    }

    /// Commands matching all case-insensitive query words.
    pub fn matches(&self) -> Vec<Command> {
        self.matches_with_hint(|_| String::new())
    }

    /// Include the user's current key labels when searching the live palette.
    pub fn matches_with_hint(&self, hint: impl Fn(Command) -> String) -> Vec<Command> {
        let query = self.query.trim_start_matches('>').trim().to_lowercase();
        Command::ALL
            .iter()
            .copied()
            .filter(|command| *command != Command::Palette && command.in_mode(self.media_mode))
            .filter(|command| {
                let label = command.label().to_lowercase();
                query.split_whitespace().all(|word| fuzzy(&label, word))
                    || hint(*command).to_lowercase().contains(&query)
            })
            .collect()
    }

    /// Select the next or previous result, wrapping at either end.
    pub fn move_selection(&mut self, forward: bool) {
        self.move_in(forward, self.matches().len());
    }
    pub fn move_in(&mut self, forward: bool, count: usize) {
        if count == 0 {
            self.selected = 0;
        } else if forward {
            self.selected = (self.selected + 1) % count;
        } else {
            self.selected = (self.selected + count - 1) % count;
        }
    }

    /// Index of the highlighted result.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// The highlighted command, if the search has a result.
    pub fn selected_command(&self) -> Option<Command> {
        self.matches().get(self.selected).copied()
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    #[test]
    fn search_selection_and_empty_results_are_safe() {
        let mut palette = CommandPalette::default();
        assert_eq!(palette.selected_command(), Some(Command::NarrowList));
        palette.move_selection(false);
        assert_eq!(palette.selected_command(), Some(Command::ConnectServer));
        palette.set_query("FILE narrow".into());
        assert_eq!(palette.selected_command(), Some(Command::NarrowList));
        palette.set_query("not present".into());
        palette.move_selection(true);
        assert_eq!(palette.selected_command(), None);
        palette.set_query(String::new());
        assert_eq!(palette.selected_command(), Some(Command::NarrowList));
    }
}
