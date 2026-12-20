//! Compile ordered read tools before approval. Stream files into the first
//! reduction so neither grouping nor ranking depends on the list preview.
use super::{Action, Request, agent::Observation};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Group {
    Extension,
    Folder,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Metric {
    Bytes,
    Count,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "tool", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Tool {
    FilterSize { min_bytes: u64 },
    GroupBy { by: Group },
    FilterCount { min_count: usize },
    Top { by: Metric, limit: usize },
}

impl Tool {
    pub(super) fn description(self) -> String {
        match self {
            Self::FilterSize { min_bytes } => format!("at least {min_bytes} bytes"),
            Self::GroupBy {
                by: Group::Extension,
            } => "group by file type (extension)".into(),
            Self::GroupBy { by: Group::Folder } => "group by containing folder".into(),
            Self::FilterCount { min_count } => format!("at least {min_count} files per group"),
            Self::Top { by, limit } => format!(
                "top {limit} by {}",
                match by {
                    Metric::Bytes => "bytes",
                    Metric::Count => "file count",
                }
            ),
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Stats {
    count: usize,
    bytes: u128,
}

#[derive(Default)]
pub(super) struct Pipeline {
    file_min: Option<u64>,
    group: Option<Group>,
    group_min: Option<u64>,
    min_count: Option<usize>,
    top: Option<(Metric, usize)>,
    groups: BTreeMap<PathBuf, Stats>,
    ranked: BTreeSet<(Reverse<u128>, PathBuf, Stats)>,
}

impl Request {
    pub(super) fn pipeline(&self) -> Result<Pipeline, String> {
        let mut plan = Pipeline::default();
        if !self.steps.is_empty()
            && !(self.chained
                && self.listed.is_some()
                && matches!(self.steps.as_slice(), [Tool::FilterSize { .. }]))
            && !matches!(self.action, Action::List | Action::Count | Action::Size)
        {
            return Err("Analysis tools are only available for read-only scans.".into());
        }
        for &step in &self.steps {
            if plan.top.is_some() {
                return Err("Ranking must be the last step.".into());
            }
            match step {
                Tool::FilterSize { min_bytes }
                    if plan.group.is_none() && plan.file_min.is_none() =>
                {
                    plan.file_min = Some(min_bytes)
                }
                Tool::GroupBy { by } if plan.group.is_none() => plan.group = Some(by),
                Tool::FilterSize { min_bytes }
                    if plan.group.is_some() && plan.group_min.is_none() =>
                {
                    plan.group_min = Some(min_bytes)
                }
                Tool::FilterCount { min_count }
                    if plan.group.is_some() && plan.min_count.is_none() =>
                {
                    plan.min_count = Some(min_count)
                }
                Tool::Top {
                    by,
                    limit: limit @ 1..=200,
                } if by == Metric::Bytes || plan.group.is_some() => plan.top = Some((by, limit)),
                _ => {
                    return Err("Invalid tool sequence. Group once before filtering by count and rank up to 200 results.".into());
                }
            }
        }
        Ok(plan)
    }
}

impl Group {
    pub(super) fn key(self, relative: &Path) -> PathBuf {
        match self {
            Self::Extension => PathBuf::from(
                relative
                    .extension()
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            ),
            Self::Folder => relative.parent().unwrap_or(Path::new("")).to_owned(),
        }
    }
}

impl Pipeline {
    pub(super) fn accepts(&self, bytes: u64) -> bool {
        self.file_min.is_none_or(|min| bytes >= min)
    }

    pub(super) fn reduces(&self) -> bool {
        self.group.is_some() || self.top.is_some()
    }

    pub(super) fn push(&mut self, relative: &Path, bytes: u64) {
        let key = match self.group {
            Some(group) => group.key(relative),
            None => {
                self.rank(
                    relative.to_owned(),
                    Stats {
                        count: 1,
                        bytes: bytes.into(),
                    },
                );
                return;
            }
        };
        let stats = self.groups.entry(key).or_default();
        stats.count += 1;
        stats.bytes += u128::from(bytes);
    }

    fn rank(&mut self, key: PathBuf, stats: Stats) {
        let (metric, limit) = self.top.expect("ranking requested");
        let score = match metric {
            Metric::Bytes => stats.bytes,
            Metric::Count => stats.count as u128,
        };
        self.ranked.insert((Reverse(score), key, stats));
        if self.ranked.len() > limit {
            self.ranked.pop_last();
        }
    }

    pub(super) fn summary(mut self, action: Action, observation: &mut Observation) -> String {
        self.groups.retain(|_, s| {
            s.count >= self.min_count.unwrap_or_default()
                && s.bytes >= u128::from(self.group_min.unwrap_or_default())
        });
        let total = self.groups.len();
        let rows: Vec<_> = if self.top.is_some() {
            for (key, stats) in std::mem::take(&mut self.groups) {
                self.rank(key, stats);
            }
            self.ranked
                .into_iter()
                .map(|(_, key, stats)| (key, stats))
                .collect()
        } else {
            self.groups.into_iter().take(200).collect()
        };
        let noun = match self.group {
            Some(Group::Extension) => "file type",
            Some(Group::Folder) => "folder",
            None => "file",
        };
        let number = if self.group.is_some() {
            total
        } else {
            rows.len()
        };
        let mut result = format!("{number} {noun}{}", if number == 1 { "" } else { "s" });
        if number > rows.len() {
            result.push_str(&format!(" · showing {}", rows.len()));
        }
        observation.total_rows = number;
        for (key, stats) in rows {
            if observation.rows.len() < 20 {
                observation.rows.push((stats.count, stats.bytes));
                if let Some(group) = self.group {
                    observation.keys.push((group, key.clone()));
                }
            }
            let label = match self.group {
                Some(Group::Extension) if key.as_os_str().is_empty() => "(no extension)".into(),
                Some(Group::Extension) => match key.to_str() {
                    Some(s) if !s.contains(char::is_control) => format!(".{s}"),
                    _ => format!(".{key:?}"),
                },
                Some(Group::Folder) if key.as_os_str().is_empty() => "(this folder)".into(),
                _ => format!("{key:?}"),
            };
            result.push_str(&format!("\n{label}"));
            if self.group.is_some() {
                result.push_str(&format!(
                    " · {} file{}",
                    stats.count,
                    if stats.count == 1 { "" } else { "s" }
                ));
            }
            if action == Action::Size
                || self.group.is_none()
                || matches!(self.top, Some((Metric::Bytes, _)))
                || self.group_min.is_some()
            {
                result.push_str(&format!(
                    " · {} byte{}",
                    stats.bytes,
                    if stats.bytes == 1 { "" } else { "s" }
                ));
            }
        }
        result
    }
}
