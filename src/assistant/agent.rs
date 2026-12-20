//! Ordinary observations are anonymous. Only an approved rename sends basenames.
use super::{
    Action, Config, Plan, Report, Request,
    tools::{Group, Tool},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, Default, Serialize)]
pub(super) struct Observation {
    files: usize,
    bytes: u128,
    pub(super) total_rows: usize,
    pub(super) rows: Vec<(usize, u128)>,
    pub(super) duplicate_bytes: Option<u128>,
    #[serde(skip)]
    pub(super) keys: Vec<(Group, PathBuf)>,
}

impl Observation {
    pub(super) fn new(files: usize, bytes: u128) -> Self {
        Self {
            files,
            bytes,
            ..Self::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Control {
    Finish {
        results: Vec<usize>,
    },
    Propose {
        source: usize,
    },
    Refine {
        source: usize,
        row: Option<usize>,
        output: Action,
        #[serde(default)]
        steps: Vec<Tool>,
    },
}

#[derive(Default)]
pub struct Turn {
    question: String,
    prior: Option<Request>,
    reads: Vec<Report>,
    events: Vec<Value>,
    approved_names: Option<Request>,
    calls: usize,
    failures: usize,
}

impl Turn {
    pub fn new(question: String, prior: Option<Request>) -> Self {
        Self {
            question,
            prior,
            ..Self::default()
        }
    }

    pub fn uses_selection(&self) -> bool {
        self.approved_names
            .as_ref()
            .is_some_and(Request::uses_selection)
            || self.prior.as_ref().is_some_and(Request::uses_selection)
            || self.reads.iter().any(|r| r.request.uses_selection())
    }

    pub fn observe(&mut self, report: Report) {
        assert!(!report.request.changes_files());
        let mut args = json!(report.request);
        if let Some(fields) = args.as_object_mut() {
            fields.retain(|_, v| !v.is_null() && v != false);
        }
        self.events
            .push(json!({"id":self.reads.len()+1,"request":args,
            "observation":report.request.observation.as_deref()}));
        self.reads.push(report);
    }

    pub fn scan_failed(&mut self, request: &Request) {
        self.events.push(json!({"failed_request":request}));
        self.failure("Scan failed. Try a different filter or use an earlier successful result.");
    }

    fn failure(&mut self, reason: &str) {
        self.failures += 1;
        self.events.push(json!({"error":reason}));
    }

    fn finish(&self, ids: &[usize]) -> Result<Plan, String> {
        let mut output = Vec::new();
        let mut last = None;
        for (i, &id) in ids.iter().enumerate() {
            if ids[..i].contains(&id) {
                return Err("Repeated result ID.".into());
            }
            let report = id
                .checked_sub(1)
                .and_then(|i| self.reads.get(i))
                .ok_or("Unknown result ID.")?;
            if ids.len() == 1 {
                output.push(report.summary.clone());
            } else {
                output.push(format!(
                    "{}\n{}",
                    report.request.description(),
                    report.summary
                ));
            }
            last = Some(report.request.clone());
        }
        Ok(Plan::Finished(
            output.join("\n\n"),
            last.ok_or("Finish needs a successful result.")?,
        ))
    }

    pub(super) fn decode(&self, text: &str) -> Result<Plan, String> {
        let request = match serde_json::from_str::<Control>(text) {
            Ok(Control::Finish { results }) => return self.finish(&results),
            Ok(Control::Propose { source }) => {
                let action = Action::change_for(&self.question)
                    .ok_or("No explicit file change requested.")?;
                if Request::references_previous(&self.question) {
                    return Err("Use the original listed files for a follow-up change.".into());
                }
                let base = source
                    .checked_sub(1)
                    .and_then(|i| self.reads.get(i))
                    .map(|r| &r.request)
                    .filter(|r| r.action == Action::List && r.listed.is_some() && !r.recursive)
                    .ok_or("First list up to 200 files directly in this folder.")?;
                let mut next = base.clone();
                next.action = action;
                next.observation = None;
                next.chained = true;
                next.in_context(&self.question, None)?
            }
            Ok(Control::Refine {
                source,
                row,
                output,
                steps,
            }) => {
                if !matches!(
                    output,
                    Action::Count | Action::List | Action::Size | Action::Duplicates
                ) {
                    return Err("Refine only supports reads.".into());
                }
                let base = if source == 0 {
                    self.prior.as_ref()
                } else {
                    self.reads.get(source - 1).map(|r| &r.request)
                }
                .ok_or("Unknown source ID.")?;
                if base.action == Action::Duplicates {
                    return Err("Duplicate sets cannot be refined.".into());
                }
                let mut next = base.clone();
                next.action = output;
                next.listed = None;
                next.observation = None;
                if let Some(index) = row {
                    let key = index
                        .checked_sub(1)
                        .and_then(|i| base.observation.as_ref()?.keys.get(i))
                        .ok_or("Choose a visible group row starting at 1.")?;
                    next.scope.push(key.clone());
                    next.steps.truncate(
                        next.steps
                            .iter()
                            .position(|t| matches!(t, Tool::GroupBy { .. }))
                            .unwrap_or(0),
                    );
                }
                next.steps.extend(steps);
                next
            }
            Err(_) => {
                let request: Request = serde_json::from_str(text)
                    .map_err(|_| "Invalid tool JSON or arguments. Use the tool definitions.")?;
                if request.changes_files() && self.calls > 1 {
                    return Err("A read or retry cannot transition into a file change.".into());
                }
                request.in_context(&self.question, self.prior.as_ref())?
            }
        };
        request.prepare(&self.question)
    }

    pub fn approve_names(&mut self, request: Request) {
        self.approved_names = Some(request);
    }

    pub async fn next(&mut self, config: &Config) -> Result<Plan, String> {
        if let Some(request) = self.approved_names.take() {
            return request
                .propose_names(config, &self.question)
                .await
                .map(Plan::Scan);
        }
        let mut error = if self.failures >= 3 {
            "Too many failed tools."
        } else {
            "Tool call limit reached."
        }
        .to_owned();
        while self.calls < 8 && self.failures < 3 {
            self.calls += 1;
            let previous = self.prior.as_ref().filter(|_| {
                Request::references_previous(&self.question)
                    || Action::change_for(&self.question).is_none()
            });
            let response = match config
                .complete(&self.question, previous, &self.events)
                .await
            {
                Ok(text) => text,
                Err(e) => {
                    error = e;
                    break;
                }
            };
            match self.decode(&response) {
                Ok(Plan::Scan(request))
                    if self.reads.iter().any(|r| {
                        r.request.scope == request.scope && json!(r.request) == json!(request)
                    }) =>
                {
                    error =
                        "Repeated scan. Finish with an existing result or choose a different tool."
                            .into();
                }
                Ok(plan) => return Ok(plan),
                Err(e) => error = e,
            }
            if Action::change_for(&self.question).is_some() {
                break;
            }
            self.failure(&error);
        }
        if let Some(report) = self.reads.last() {
            return Ok(Plan::Finished(
                format!("Partial result · {error}\n{}", report.summary),
                report.request.clone(),
            ));
        }
        Err(error)
    }
}
