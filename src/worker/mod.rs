//! Runs one coding agent, once, over one worktree, and reports only what can be
//! observed from outside: how the process ended, the tail of its output, and the
//! log it wrote. It never reads the agent's prose for meaning, so a new agent is
//! a configuration line rather than a code change.
//!
//! Running the process is [swfactory-exec](../exec/SPEC.md)'s job, shared with
//! verification. What is left here is the part that is only true of an agent:
//! the words it is addressed with, and the shell line that reaches it.

pub mod prompt;

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::exec;

/// Where a task's prompt is written, relative to the repository root. Outside
/// the worktree on purpose: a prompt inside it would appear in the task's own
/// diff.
pub const PROMPTS: &str = ".swfactory/prompts";

/// The separator the fix turn appends its output under, so one task stays one
/// log.
const FIX_SEPARATOR: &str = "--- fix turn ---";

/// Everything the caller knows and the module needs. Facts only: the words the
/// agent is addressed with belong to this module.
pub struct Request<'a> {
    /// The repository root, where `.swfactory/` lives — not the worktree.
    pub root: &'a Path,
    pub task_id: &'a str,
    pub title: &'a str,
    /// The task file's body, verbatim.
    pub body: &'a str,
    /// The effective verification command, resolved by the caller.
    pub verify: &'a str,
    pub worktree: &'a Path,
    pub branch: &'a str,
    /// The configured command template.
    pub command: &'a str,
    pub timeout_minutes: u32,
    /// The previous turn's failure, when this is the fix turn.
    pub fix: Option<&'a Fix>,
}

/// The failed verification the fix turn is answering.
pub struct Fix {
    /// The command that ran.
    pub command: String,
    pub failure: Failure,
    /// Its output, already cut by the caller; the prompt cuts it again at
    /// [`exec::TAIL_LINES`] so a caller that forgot cannot flood the prompt.
    pub tail: String,
}

/// How a command ended, when it did not succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Exited(i32),
    TimedOut,
}

impl Failure {
    fn sentence(&self) -> String {
        match self {
            Failure::Exited(code) => format!("exited with code {code}"),
            Failure::TimedOut => "was killed when it ran out of time".to_owned(),
        }
    }
}

#[derive(Debug)]
pub enum Error {
    /// The prompt could not be written, so there is nothing to hand the agent.
    Prompt {
        path: PathBuf,
        error: std::io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Prompt { path, error } => {
                write!(
                    f,
                    "could not write the prompt to {}: {error}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for Error {}

/// Runs one agent turn over one worktree.
///
/// Writes the prompt, spawns the configured command in the worktree, streams its
/// output line by line to `sink` prefixed with the task id, and returns how the
/// turn ended. Whether the tree changed is not this module's question.
pub fn run(
    request: &Request,
    cancel: &exec::Cancel,
    sink: &(dyn Fn(&str) + Sync),
) -> Result<exec::Finished, Error> {
    let prompt = prompt::write(request)?;
    let script = substitute(request.command, &prompt, request.worktree);
    let env = [
        ("SWFACTORY_TASK", OsStr::new(request.task_id)),
        ("SWFACTORY_WORKTREE", request.worktree.as_os_str()),
        ("SWFACTORY_BRANCH", OsStr::new(request.branch)),
    ];
    let section = match request.fix {
        Some(_) => exec::Section::After(FIX_SEPARATOR),
        None => exec::Section::First,
    };
    Ok(exec::run(
        &exec::Invocation {
            root: request.root,
            task_id: request.task_id,
            worktree: request.worktree,
            script: &script,
            what: "the agent command",
            env: &env,
            timeout: Duration::from_secs(60 * u64::from(request.timeout_minutes)),
            section,
            cancel,
        },
        sink,
    ))
}

/// Replaces the two placeholders with shell-quoted absolute paths. The template
/// is the user's own line and is never escaped; what goes into it always is, so
/// a worktree path with a space or a quote stays one argument.
fn substitute(template: &str, prompt: &Path, worktree: &Path) -> String {
    template
        .replace("{prompt_file}", &quote(prompt))
        .replace("{worktree}", &quote(worktree))
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

pub fn prompt_path(root: &Path, task_id: &str) -> PathBuf {
    root.join(PROMPTS).join(format!("{task_id}.md"))
}

#[cfg(test)]
mod tests;
