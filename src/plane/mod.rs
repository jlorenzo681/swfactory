//! Spec: src/plane/SPEC.md — the only module that talks to a Plane instance.
//!
//! Nothing else links to it: `cli` calls it, and `run` never does, which is how
//! "a run does not need the network" is enforced rather than remembered.

pub mod client;
pub mod html;
pub mod json;

use std::fmt;
use std::io::{self, Write};
use std::path::Path;

use crate::config::Config;
use crate::queue::{self, Queue};
pub use client::Client;
use json::Value;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub enum Error {
    /// `swfactory.toml` has no `[plane]` table: this repository does not mirror
    /// a board, which is an answer, not a broken file.
    NoTable,
    TokenMissing(String),
    TokenUnquotable,
    Curl(String),
    Http {
        status: u16,
        message: String,
    },
    Json(json::Error),
    Queue(queue::Error),
    Io(io::Error),
    /// A response that is not the shape the API documents.
    Malformed(String),
    /// No state in the project belongs to the group a task has to move to.
    MissingState(&'static str),
    /// More than one does, and picking one would be a guess about someone's
    /// board.
    AmbiguousState {
        group: &'static str,
        names: Vec<String>,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTable => write!(
                f,
                "swfactory.toml has no [plane] table, so there is nothing to connect to"
            ),
            Self::TokenMissing(name) => write!(
                f,
                "Plane token is not set: environment variable \"{name}\" is empty or missing"
            ),
            Self::TokenUnquotable => write!(
                f,
                "the Plane token contains a quote, a backslash or a control character, \
                 so curl cannot be given it"
            ),
            Self::Curl(message) => write!(f, "curl: {message}"),
            Self::Http { status, message } => write!(f, "Plane said {status}: {message}"),
            Self::Json(error) => write!(f, "{error}"),
            Self::Queue(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Malformed(message) => write!(f, "unexpected Plane response: {message}"),
            Self::MissingState(group) => write!(
                f,
                "cannot move a task on the board: no state is in the \"{group}\" group"
            ),
            Self::AmbiguousState { group, names } => write!(
                f,
                "cannot move a task on the board: the \"{group}\" group holds {}; \
                 swfactory will not guess which one",
                quoted(names)
            ),
        }
    }
}

impl std::error::Error for Error {}

impl From<json::Error> for Error {
    fn from(error: json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<queue::Error> for Error {
    fn from(error: queue::Error) -> Self {
        Self::Queue(error)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// What one `pull` did, in whole-file terms. The per-item lines are the answer;
/// this is the count that decides the exit code.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub created: usize,
    pub replaced: usize,
    pub skipped: usize,
    pub refused: usize,
}

impl Report {
    /// `0` when every item was dealt with, `1` when one was refused: a ticket
    /// that cannot be imported is a person's problem to fix, not a crash.
    pub fn code(&self) -> u8 {
        u8::from(self.refused > 0)
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (count, what) in [
            (self.created, "created"),
            (self.replaced, "replaced"),
            (self.skipped, "skipped"),
            (self.refused, "refused"),
        ] {
            if count > 0 {
                parts.push(format!("{count} {what}"));
            }
        }
        if parts.is_empty() {
            "nothing to pull".to_owned()
        } else {
            parts.join(", ")
        }
    }
}

/// What one `push` did. `missing` is the count that decides the exit code: a
/// task file with no work item on the board is a person's problem, not a crash.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PushReport {
    pub moved: usize,
    pub unchanged: usize,
    pub missing: usize,
    pub skipped: usize,
}

impl PushReport {
    pub fn code(&self) -> u8 {
        u8::from(self.missing > 0)
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (count, what) in [
            (self.moved, "moved"),
            (self.unchanged, "already right"),
            (self.missing, "with no work item"),
            (self.skipped, "skipped"),
        ] {
            if count > 0 {
                parts.push(format!("{count} {what}"));
            }
        }
        if parts.is_empty() {
            "the queue is empty".to_owned()
        } else {
            parts.join(", ")
        }
    }
}

/// Moves the board to match the queue: `done` to the completed group, `failed`
/// back to the Todo group, `running` to the started group, each with one comment
/// when the item actually moves. A `pending` task is where `pull` put it, so it
/// is not touched.
///
/// No lock: nothing here writes to the repository, and a push that runs during a
/// drain sees `running` and says In Progress.
pub fn push(root: &Path, config: &Config, out: &mut dyn Write) -> Result<PushReport, Error> {
    let plane = config.plane.as_ref().ok_or(Error::NoTable)?;
    let token = match std::env::var(&plane.token_env) {
        Ok(token) if !token.trim().is_empty() => token,
        _ => return Err(Error::TokenMissing(plane.token_env.clone())),
    };
    let client = Client::new(plane, token);
    let states = states(&client)?;
    let tasks = queue::list(root)?;

    let mut report = PushReport::default();
    let width = tasks.iter().map(|task| task.id.len()).max().unwrap_or(0);

    for task in &tasks {
        let Some(intent) = intent(task) else {
            report.skipped += 1;
            continue;
        };
        if !queue::is_usable_id(&task.id) {
            writeln!(
                out,
                "{:<width$}  not a task id Plane can be asked about",
                task.id
            )?;
            report.missing += 1;
            continue;
        }

        // The board is checked before anything is asked about an item: a group
        // that cannot be mapped is the same problem for every task, and finding
        // it once is worth more than repeating it per item.
        let target = state_in(&states, intent.group)?;
        let item = match client.get(&client.workspace_url(&format!("work-items/{}/", task.id))) {
            Ok(item) => item,
            Err(Error::Http { status: 404, .. }) => {
                writeln!(out, "{:<width$}  no such work item on the board", task.id)?;
                report.missing += 1;
                continue;
            }
            Err(error) => return Err(error),
        };

        let current = item
            .get("state_id")
            .and_then(Value::as_str)
            .or_else(|| item.get("state").and_then(Value::as_str));
        if current == Some(target.id.as_str()) {
            writeln!(out, "{:<width$}  already {}", task.id, target.name)?;
            report.unchanged += 1;
            continue;
        }

        let pk = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Malformed(format!("work item {} has no `id`", task.id)))?;
        client.patch(
            &client.project_url(&format!("work-items/{pk}/")),
            &format!("{{\"state_id\": {}}}", json::quote(&target.id)),
        )?;
        if let Some(comment) = &intent.comment {
            client.post(
                &client.project_url(&format!("work-items/{pk}/comments/")),
                &format!(
                    "{{\"comment_html\": {}}}",
                    json::quote(&html::paragraph(comment))
                ),
            )?;
        }
        writeln!(
            out,
            "{:<width$}  {} → {}",
            task.id, intent.group, target.name
        )?;
        report.moved += 1;
    }

    Ok(report)
}

struct Intent {
    /// The state group the task's status maps to.
    group: &'static str,
    /// The one comment this move earns, if any.
    comment: Option<String>,
}

fn intent(task: &queue::Task) -> Option<Intent> {
    if !task.is_valid() {
        return None;
    }
    match task.status {
        // Where pull found it, and where a refusal leaves it.
        queue::Status::Pending | queue::Status::Unknown(_) => None,
        queue::Status::Running => Some(Intent {
            group: "started",
            comment: None,
        }),
        queue::Status::Done => Some(Intent {
            group: "completed",
            comment: Some(match &task.pr {
                Some(pr) => format!("swfactory opened a pull request: {pr}"),
                None => "swfactory finished this work item.".to_owned(),
            }),
        }),
        queue::Status::Failed => Some(Intent {
            group: "unstarted",
            comment: Some(match &task.branch {
                Some(branch) => format!(
                    "swfactory could not finish this work item; the attempt was kept on branch {branch}."
                ),
                None => "swfactory could not finish this work item.".to_owned(),
            }),
        }),
    }
}

#[derive(Debug, Clone)]
struct State {
    id: String,
    name: String,
    group: String,
}

/// The project's states, read once per command: mapping a group to a state needs
/// no configuration, and a project with one state per group needs no answer from
/// anyone.
fn states(client: &Client) -> Result<Vec<State>, Error> {
    let page = client.get(&client.project_url("states/"))?;
    let data = page
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Malformed("the state list has no `data` array".to_owned()))?;
    Ok(data
        .iter()
        .filter_map(|state| {
            Some(State {
                id: state.get("id").and_then(Value::as_str)?.to_owned(),
                name: state
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                group: state.get("group").and_then(Value::as_str)?.to_owned(),
            })
        })
        .collect())
}

/// The single state in a group. Zero and more-than-one are both refusals with
/// their reasons: a silent wrong move is worse than a task left where it is.
fn state_in<'a>(states: &'a [State], group: &'static str) -> Result<&'a State, Error> {
    let candidates: Vec<&State> = states.iter().filter(|state| state.group == group).collect();
    match candidates.as_slice() {
        [] => Err(Error::MissingState(group)),
        [only] => Ok(only),
        many => Err(Error::AmbiguousState {
            group,
            names: many.iter().map(|state| state.name.clone()).collect(),
        }),
    }
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Mirrors every work item in the project's Todo group into the task queue, in
/// `sequence_id` order. A task file that already exists is left alone unless it
/// is named by `force`, which re-imports that one title and body and keeps the
/// state a run put on it.
pub fn pull(
    root: &Path,
    config: &Config,
    force: Option<&str>,
    out: &mut dyn Write,
) -> Result<Report, Error> {
    let plane = config.plane.as_ref().ok_or(Error::NoTable)?;
    let token = match std::env::var(&plane.token_env) {
        Ok(token) if !token.trim().is_empty() => token,
        _ => return Err(Error::TokenMissing(plane.token_env.clone())),
    };
    let client = Client::new(plane, token);

    let items = match force {
        // One item, asked for by name: the workspace route resolves a
        // human-readable identifier without the project id.
        Some(id) => vec![client.get(&client.workspace_url(&format!("work-items/{id}/")))?],
        None => todo_group(&client)?,
    };

    // The lock is held for the whole write, so a drain cannot claim a task that
    // is being rewritten under it.
    let lock = queue::lock(root)?;
    let queue = Queue::open(root, lock);

    let mut report = Report::default();
    let width = items
        .iter()
        .filter_map(|item| item.get("identifier").and_then(Value::as_str))
        .map(str::len)
        .max()
        .unwrap_or(0);

    for item in &items {
        let Some(id) = item
            .get("identifier")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            writeln!(out, "a work item with no identifier was skipped")?;
            report.refused += 1;
            continue;
        };

        let title = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let description = match item.get("description_html") {
            Some(Value::String(description)) => description.clone(),
            // A list row without the description: ask for that one item rather
            // than importing every ticket with an empty body.
            None => client
                .get(&client.workspace_url(&format!("work-items/{id}/")))?
                .get("description_html")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            Some(_) => String::new(),
        };
        let ticket = Ticket {
            id: id.to_owned(),
            title: title.to_owned(),
            body: html::markdown(&description),
        };

        match import(&queue, &ticket, force.is_some()) {
            Ok(outcome) => {
                match outcome {
                    Outcome::Created => report.created += 1,
                    Outcome::Replaced => report.replaced += 1,
                    Outcome::Skipped => report.skipped += 1,
                }
                writeln!(out, "{id:<width$}  {}", outcome.describe())?;
            }
            // A ticket the queue refuses is the point of the command, not a
            // failure of it: it is reported by identifier and the pull goes on.
            Err(Error::Queue(error)) => {
                writeln!(out, "{id:<width$}  {error}")?;
                report.refused += 1;
            }
            Err(error) => return Err(error),
        }
    }

    Ok(report)
}

struct Ticket {
    id: String,
    title: String,
    body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Created,
    Replaced,
    Skipped,
}

impl Outcome {
    fn describe(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Replaced => "replaced",
            Self::Skipped => "skipped, already in the queue",
        }
    }
}

/// Asks the queue to write the task. Importability is the queue's own rule —
/// `create` refuses a body without the sections a run needs, and says why — so
/// there is no second parser here to drift from it.
fn import(queue: &Queue, ticket: &Ticket, force: bool) -> Result<Outcome, Error> {
    if force {
        return match queue.replace(&ticket.id, &ticket.title, &ticket.body) {
            Ok(_) => Ok(Outcome::Replaced),
            // Forcing a ticket that is not in the queue yet creates it.
            Err(queue::Error::UnknownTask(_)) => create(queue, ticket),
            Err(error) => Err(error.into()),
        };
    }
    match create(queue, ticket) {
        Ok(outcome) => Ok(outcome),
        Err(Error::Queue(queue::Error::Exists(_))) => Ok(Outcome::Skipped),
        Err(error) => Err(error),
    }
}

fn create(queue: &Queue, ticket: &Ticket) -> Result<Outcome, Error> {
    queue
        .create(&ticket.id, &ticket.title, &ticket.body)
        .map(|_| Outcome::Created)
        .map_err(Error::Queue)
}

/// Every work item in the Todo (`unstarted`) group, in `sequence_id` order,
/// following the API's paging until it stops offering a next page.
fn todo_group(client: &Client) -> Result<Vec<Value>, Error> {
    let base =
        client.project_url("work-items/?state_group=unstarted&order_by=sequence_id&per_page=100");
    let mut items = Vec::new();
    let mut page_url = base.clone();
    // A repeat would page forever, and an unnoticed one would look like a
    // complete pull.
    let mut seen: Vec<String> = vec![page_url.clone()];

    loop {
        let page = client.get(&page_url)?;
        let data = page
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::Malformed("the work item list has no `data` array".to_owned()))?;
        items.extend_from_slice(data);

        // `next` is an offset in the documented API and a full URL in some
        // builds; either way it names the next page, and null ends the walk.
        let next = match page.get("next") {
            Some(next) if !next.is_null() => next,
            _ => return Ok(items),
        };
        let next_url = match next.as_u64() {
            Some(offset) => format!("{base}&offset={offset}"),
            None => match next.as_str() {
                Some(url) if url.starts_with("http") => url.to_owned(),
                _ => return Ok(items),
            },
        };
        if seen.contains(&next_url) {
            return Err(Error::Malformed(format!(
                "the paging cursor came back to `{next_url}`"
            )));
        }
        seen.push(next_url.clone());
        page_url = next_url;
    }
}
