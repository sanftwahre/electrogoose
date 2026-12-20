//! File assistant. Model output is data, never executable commands or paths.
mod agent;
mod context;
mod duplicates;
pub use agent::Turn;
mod model;
mod scan;
#[cfg(test)]
mod tests;
mod tools;

use chrono::{Datelike, Local, Months, NaiveDate};
pub use model::Config;
pub use scan::{Folder, Report};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Count,
    List,
    Size,
    Duplicates,
    Rename,
    Delete,
    Help,
    Refuse,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Date {
    #[default]
    Modified,
    Created,
    Either,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Period {
    LastMonth,
    ThisMonth,
    Today,
    Yesterday,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Style {
    SnakeCase,
    #[serde(rename = "kebab-case")]
    KebabCase,
    Lowercase,
    Uppercase,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub action: Action,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steps: Vec<tools::Tool>,
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    recursive: bool,
    media: Option<Media>,
    extension: Option<String>,
    contains: Option<String>,
    name: Option<String>,
    #[serde(default)]
    date: Date,
    period: Option<Period>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    template: Option<String>,
    style: Option<Style>,
    topic: Option<String>,
    #[serde(skip)]
    chained: bool,
    #[serde(skip)]
    observation: Option<std::sync::Arc<agent::Observation>>,
    #[serde(skip)]
    scope: Vec<(tools::Group, std::path::PathBuf)>,
    #[serde(skip)]
    listed: Option<std::sync::Arc<scan::ListedFiles>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Media {
    Video,
    Photo,
}

pub enum Plan {
    Finished(String, Request),
    Answer(&'static str),
    Scan(Request),
}

impl Request {
    pub fn prepare(self, question: &str) -> Result<Plan, String> {
        self.prepare_on(question, Local::now().date_naive())
    }

    fn prepare_on(mut self, question: &str, today: NaiveDate) -> Result<Plan, String> {
        self.pipeline()?;
        match self.action {
            Action::Refuse => {
                return Ok(Plan::Answer(
                    "I can only help with Electro Goose and files in this folder. Try a count, list, size, rename or date filter.",
                ));
            }
            Action::Help => {
                return Ok(Plan::Answer(match self.topic.as_deref() {
                    Some("shortcuts") => {
                        "Open Settings → Keyboard shortcuts to find, assign or reset a command."
                    }
                    Some("settings") => {
                        "Open Settings → AI providers to choose a local or remote model."
                    }
                    Some("history") => {
                        "Use Operation History in the command palette for completed changes. Click the activity ring to see running operations and recent results."
                    }
                    Some("search") => {
                        "Choose Find Files and Folders in the command palette, or ask me to list files by name, extension or date."
                    }
                    Some("rename") => {
                        "Select one file and press F2, or ask me to rename files with a pattern like Trip_{nnn}{ext}."
                    }
                    Some("delete") => {
                        "Select files and choose Delete in the context menu. AI deletions use the macOS Trash."
                    }
                    _ => {
                        "Ask about files in this local folder. I can count, list, group by extension or folder, rank by size or count, rename by pattern or move matches to Trash. Specify dates, an extension or the current selection."
                    }
                }));
            }
            _ => {}
        }
        if self.changes_files() && !self.chained && (self.media.is_some() || !self.scope.is_empty())
        {
            return Err(
                "Use an explicit file list before changing a media or group result.".into(),
            );
        }
        if self.selected && self.recursive {
            return Err("Choose either selected files or a recursive search.".into());
        }
        if self.topic.is_some()
            || (self.action != Action::Rename && (self.template.is_some() || self.style.is_some()))
        {
            return Err("Please ask for one file operation at a time.".into());
        }
        for value in [&self.name, &self.contains, &self.extension, &self.template]
            .into_iter()
            .flatten()
        {
            if value.trim().is_empty()
                || value.contains(['/', '\\'])
                || value.contains(char::is_control)
                || value.len() > 255
            {
                return Err(
                    "Use a filename or pattern without paths or control characters.".into(),
                );
            }
        }
        let period = self.period;
        if let Some(period) = self.period.take() {
            if self.from.is_some() || self.to.is_some() {
                return Err("Use a date range or a relative period.".into());
            }
            let first = today.with_day(1).ok_or("Invalid calendar date.")?;
            (self.from, self.to) = match period {
                Period::Today => (Some(today), Some(today)),
                Period::Yesterday => (today.pred_opt(), today.pred_opt()),
                Period::LastMonth => (first.checked_sub_months(Months::new(1)), first.pred_opt()),
                Period::ThisMonth => (
                    Some(first),
                    first
                        .checked_add_months(Months::new(1))
                        .and_then(|d| d.pred_opt()),
                ),
            };
        }
        if matches!((self.from,self.to), (Some(a),Some(b)) if a > b) {
            return Err("The start date must be on or before the end date.".into());
        }
        if self.changes_files() {
            self.validate_change(question, period)?;
        }
        Ok(Plan::Scan(self))
    }

    fn validate_change(&self, question: &str, period: Option<Period>) -> Result<(), String> {
        if self.recursive {
            return Err("Changes are limited to files directly in this folder.".into());
        }
        if self.action == Action::Delete && !cfg!(target_os = "macos") {
            return Err("AI deletion requires macOS Trash support.".into());
        }
        if self.action == Action::Rename && self.template.is_none() && self.style.is_none() {
            return Err("Give a rename pattern such as Trip_{nnn}{ext}.".into());
        }
        // Provider output cannot turn a question or a negated instruction into a write.
        let question = question.trim().to_lowercase();
        let direct = question.strip_prefix("please ").unwrap_or(&question);
        let words: Vec<_> = direct
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect();
        if Action::change_for(&question) != Some(self.action) {
            return Err(
                "Start a change with “Rename” or “Delete” and specify which files to include."
                    .into(),
            );
        }
        let dates: Vec<_> = question
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .filter(|s| s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-')
            .map(|s| {
                s.parse::<NaiveDate>()
                    .map_err(|_| "Invalid date. Use YYYY-MM-DD.")
            })
            .collect::<Result<_, _>>()?;
        let wrong_dates = match dates.as_slice() {
            [] => false,
            [date] => self.from != Some(*date) && self.to != Some(*date),
            [start, end] => self.from != Some(*start) || self.to != Some(*end),
            _ => true,
        };
        if wrong_dates
            || words.contains(&"selected") && !self.selected
            || question.contains("last month") && period != Some(Period::LastMonth)
            || (words.contains(&"between") && (self.from.is_none() || self.to.is_none()))
            || (words.contains(&"created") && self.date == Date::Modified)
            || (words.contains(&"modified") && self.date == Date::Created)
            || (words.contains(&"created") || words.contains(&"modified"))
                && self.from.is_none()
                && self.to.is_none()
        {
            return Err("The proposed filters did not match your request. Try explicit dates and file types.".into());
        }
        if self.action == Action::Delete
            && !self.selected
            && self.from.is_none()
            && self.to.is_none()
            && !self.has_list_filter()
            && self.name.is_none()
            && self.extension.is_none()
            && self.contains.is_none()
            && !matches!(
                direct.trim_end_matches('.'),
                "delete all files" | "delete all files in this folder" | "trash all files"
            )
        {
            return Err(
                "Specify which files to delete by name, extension, selection or date.".into(),
            );
        }
        Ok(())
    }

    fn has_list_filter(&self) -> bool {
        self.chained
            && self.listed.is_some()
            && (self.media.is_some() || !self.scope.is_empty() || !self.steps.is_empty())
    }

    pub fn requires_review(&self) -> bool {
        self.chained
    }

    pub fn changes_files(&self) -> bool {
        matches!(self.action, Action::Delete | Action::Rename)
    }

    pub fn uses_selection(&self) -> bool {
        self.selected
    }

    pub fn description(&self) -> String {
        let mut parts = vec![
            match self.action {
                Action::Duplicates => "Read file contents locally to find exact duplicates",
                _ if !self.steps.is_empty() && !self.changes_files() => "Analyze files",
                Action::List => "List files",
                Action::Size => "Total file sizes",
                Action::Delete => "Find files to move to Trash",
                Action::Rename => "Find files to rename",
                _ => "Count files",
            }
            .to_string(),
        ];
        parts.push(
            if self.selected {
                "selection only"
            } else if self.recursive {
                "including subfolders"
            } else {
                "this folder only"
            }
            .into(),
        );
        if let Some(media) = self.media {
            parts.push(format!("{media:?} files"));
        }
        for (group, key) in &self.scope {
            parts.push(format!("{group:?} {key:?}"));
        }
        for (key, item) in [
            ("extension", &self.extension),
            ("name includes", &self.contains),
            ("name", &self.name),
            ("pattern", &self.template),
        ] {
            if let Some(item) = item {
                parts.push(format!("{key} {item:?}"));
            }
        }
        if let Some(style) = self.style {
            parts.push(format!("{style:?}"));
        }
        if self.from.is_some() || self.to.is_some() {
            let date = match self.date {
                Date::Either => "created or modified",
                Date::Modified => "modified",
                Date::Created => "created",
            };
            let from = self.from.map_or("any date".into(), |d| d.to_string());
            let to = self.to.map_or("any date".into(), |d| d.to_string());
            parts.push(format!("{date} from {from} through {to} (local time)"));
        }
        parts.extend(self.steps.iter().map(|step| step.description()));
        parts.join(" · ")
    }
}
