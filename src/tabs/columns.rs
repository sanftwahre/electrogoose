//! Per-workspace list preferences, independent of the current pane width.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileColumn {
    Name,
    Modified,
    Size,
    Rights,
    Owner,
    Group,
}

impl FileColumn {
    pub const ALL: [Self; 6] = [
        Self::Name,
        Self::Modified,
        Self::Size,
        Self::Rights,
        Self::Owner,
        Self::Group,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Preference {
    column: FileColumn,
    visible: bool,
    width: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileColumns([Preference; FileColumn::ALL.len()]);

impl Default for FileColumns {
    fn default() -> Self {
        Self(FileColumn::ALL.map(|column| Preference {
            column,
            visible: matches!(
                column,
                FileColumn::Name | FileColumn::Modified | FileColumn::Size
            ),
            width: None,
        }))
    }
}

impl FileColumns {
    pub(super) fn valid(&self) -> bool {
        self.enabled(FileColumn::Name)
            && FileColumn::ALL
                .iter()
                .all(|&c| self.0.iter().any(|p| p.column == c))
    }

    pub fn visible(&self) -> impl Iterator<Item = (FileColumn, Option<u16>)> + '_ {
        self.0
            .iter()
            .filter(|p| p.visible)
            .map(|p| (p.column, p.width))
    }

    pub fn enabled(&self, column: FileColumn) -> bool {
        self.visible().any(|(c, _)| c == column)
    }

    pub fn toggle(&mut self, column: FileColumn) {
        if column != FileColumn::Name
            && let Some(p) = self.0.iter_mut().find(|p| p.column == column)
        {
            p.visible = !p.visible;
        }
    }

    /// Name takes up the remaining space, including when the pane is resized.
    pub fn resize(&mut self, column: FileColumn, width: u16) {
        if column != FileColumn::Name
            && let Some(p) = self.0.iter_mut().find(|p| p.column == column)
        {
            p.width = Some(width);
        }
    }

    /// Insert at the chosen edge of a visible column, preserving hidden preferences.
    pub fn move_to(&mut self, source: FileColumn, target: FileColumn, after: bool) {
        let index = |column| self.0.iter().position(|p| p.visible && p.column == column);
        let (Some(from), Some(to)) = (index(source), index(target)) else {
            return;
        };
        if from < to {
            self.0[from..to + usize::from(after)].rotate_left(1);
        } else if from > to {
            self.0[to + usize::from(after)..=from].rotate_right(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FileColumn::*, FileColumns};

    #[test]
    fn toggling_preserves_order_width_and_name() {
        let mut columns = FileColumns::default();
        columns.toggle(Name);
        columns.toggle(Rights);
        columns.resize(Rights, 128);
        columns.move_to(Rights, Name, false);
        columns.toggle(Rights);
        columns.move_to(Rights, Size, true);
        columns.move_to(Name, Size, true);
        columns.toggle(Rights);
        assert_eq!(
            columns.visible().collect::<Vec<_>>(),
            [
                (Rights, Some(128)),
                (Modified, None),
                (Size, None),
                (Name, None)
            ]
        );
    }
}
