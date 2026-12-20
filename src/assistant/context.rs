//! Apply local limits independently of provider instructions.
use super::{Action, Date, Request};

impl Action {
    pub(super) fn change_for(question: &str) -> Option<Self> {
        let question = question.trim().to_lowercase();
        let direct = question.strip_prefix("please ").unwrap_or(&question);
        let mut words = direct
            .split(|c: char| !c.is_alphanumeric())
            .filter(|s| !s.is_empty());
        let action = match words.next()? {
            "rename" => Self::Rename,
            "delete" | "trash" | "remove" if cfg!(target_os = "macos") => Self::Delete,
            _ => return None,
        };
        if words.any(|w| {
            matches!(
                w,
                "never"
                    | "not"
                    | "except"
                    | "excluding"
                    | "without"
                    | "preview"
                    | "simulate"
                    | "don"
                    | "unless"
            )
        }) {
            return None;
        }
        Some(action)
    }
}

impl Request {
    pub(super) fn references_previous(question: &str) -> bool {
        let lower = question.to_lowercase();
        let source = lower
            .split_once(" to ")
            .map_or(lower.as_str(), |(source, _)| source);
        source.split(|c: char| !c.is_alphanumeric()).any(|word| {
            matches!(
                word,
                "them" | "those" | "these" | "listed" | "previous" | "above" | "same" | "results"
            )
        })
    }

    pub(super) fn in_context(
        mut self,
        question: &str,
        previous: Option<&Self>,
    ) -> Result<Self, String> {
        if self.changes_files() && Action::change_for(question) != Some(self.action) {
            return Err("That change is unavailable for this request.".into());
        }
        if matches!(self.action, Action::Help | Action::Refuse) {
            return Ok(self);
        }
        let lower = question.to_lowercase();
        let source = lower
            .split_once(" to ")
            .map_or(lower.as_str(), |(source, _)| source);
        let follow_up = Self::references_previous(question);
        if follow_up {
            let prior = previous.ok_or("List the files in this workspace first.")?;
            if prior.action == Action::Duplicates {
                return Err(
                    "Duplicate sets cannot be used as a file filter. Specify the files directly."
                        .into(),
                );
            }
            if self.media.is_some() && self.media != prior.media
                || self.extension.as_ref().is_some_and(|ext| {
                    !prior
                        .extension
                        .as_ref()
                        .is_some_and(|old| old.eq_ignore_ascii_case(ext))
                })
                || self.name.is_some() && self.name != prior.name
                || self.contains.is_some() && self.contains != prior.contains
                || self.selected && !prior.selected
                || self.recursive && !prior.recursive
                || self.period.is_some()
                || self.from.is_some() && self.from != prior.from
                || self.to.is_some() && self.to != prior.to
                || self.date != Date::Modified && self.date != prior.date
            {
                return Err(
                    "The filters differ from the previous scan. List the intended files again."
                        .into(),
                );
            }
            // Replaying only the original filters after a ranking or group
            // filter could silently widen a follow-up to the whole folder.
            if !prior.steps.is_empty() {
                if self.changes_files() {
                    return Err("List the intended files directly before changing them.".into());
                }
                if !self.steps.starts_with(&prior.steps) {
                    self.steps.splice(..0, prior.steps.iter().copied());
                }
            }
            if self.changes_files() && prior.listed.is_none() {
                return Err(
                    "List up to 200 matching files before changing previous results.".into(),
                );
            }
            self = Self {
                listed: self.changes_files().then(|| prior.listed.clone()).flatten(),
                action: self.action,
                steps: self.steps,
                template: self.template,
                style: self.style,
                topic: self.topic,
                ..prior.clone()
            };
        } else if self.changes_files() {
            let unfiltered = !self.has_list_filter()
                && !self.selected
                && self.name.is_none()
                && self.extension.is_none()
                && self.contains.is_none()
                && self.period.is_none()
                && self.from.is_none()
                && self.to.is_none();
            let direct = source
                .trim()
                .strip_prefix("please ")
                .unwrap_or(source.trim());
            if unfiltered
                && self.action == Action::Rename
                && !matches!(
                    direct,
                    "rename files" | "rename all files" | "rename all files in this folder"
                )
            {
                return Err("The model omitted the file filter. Specify a file type or list the files first.".into());
            }
        }
        if !follow_up
            && self.extension.as_ref().is_some_and(|ext| {
                let ext = ext.to_lowercase();
                !source
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| word == ext || word.strip_suffix('s') == Some(&ext))
            })
        {
            return Err(
                "The model proposed a file type you didn’t specify. Give the exact extension."
                    .into(),
            );
        }
        if self.action == Action::Rename
            && let Some(template) = &self.template
            && let Some((_, suffix)) = template.rsplit_once('.')
            && suffix.chars().all(char::is_alphanumeric)
            && !lower.contains(&format!(".{}", suffix.to_lowercase()))
        {
            return Err(
                "The proposed destination extension wasn’t requested. Use {ext} to preserve it."
                    .into(),
            );
        }
        Ok(self)
    }
}
