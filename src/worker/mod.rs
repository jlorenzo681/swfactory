//! Runs one coding agent, once, over one worktree, and reports only what can be
//! observed from outside: how the process ended, the tail of its output, and the
//! log it wrote. It never reads the agent's prose for meaning, so a new agent is
//! a configuration line rather than a code change.

pub mod prompt;

use std::fmt;
use std::path::{Path, PathBuf};

/// Where a task's prompt is written, relative to the repository root. Outside
/// the worktree on purpose: a prompt inside it would appear in the task's own
/// diff.
pub const PROMPTS: &str = ".swfactory/prompts";

/// Where a task's transcript is written, relative to the repository root. One
/// file per task, shared by both agent turns and by verification.
pub const LOGS: &str = ".swfactory/logs";

/// How many lines of output the fix turn and the failure report are shown.
pub const TAIL_LINES: usize = 50;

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
    /// [`TAIL_LINES`] so a caller that forgot cannot flood the prompt.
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

/// How an agent turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    /// Killed at the configured timeout.
    TimedOut,
    /// Killed because the run was interrupted with a second `SIGINT`.
    Aborted,
    /// The command template could not be started at all.
    SpawnFailed(String),
}

impl Outcome {
    /// Whether the agent claims to have done the job. Says nothing about the
    /// tree: whether anything changed is the worktree module's question.
    pub fn succeeded(&self) -> bool {
        matches!(self, Outcome::Exited(0))
    }
}

/// What one agent turn produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub outcome: Outcome,
    /// The last [`TAIL_LINES`] lines of output, ANSI-stripped.
    pub tail: String,
    pub log: PathBuf,
}

/// The run's "stop now" flag, set by the interrupt handler. Polled while the
/// agent runs, so the module registers no signal handler of its own.
#[derive(Debug, Clone, Default)]
pub struct Cancel(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Cancel {
    pub fn new() -> Cancel {
        Cancel::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The last `max` lines of `text`, with no trailing newline. Shared by the tail
/// this module captures and the one a caller hands to the fix turn.
pub fn tail_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max);
    lines[start..].join("\n")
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

pub fn prompt_path(root: &Path, task_id: &str) -> PathBuf {
    root.join(PROMPTS).join(format!("{task_id}.md"))
}

pub fn log_path(root: &Path, task_id: &str) -> PathBuf {
    root.join(LOGS).join(format!("{task_id}.log"))
}

#[cfg(test)]
mod tests;
