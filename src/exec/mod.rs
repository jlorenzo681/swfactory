//! Runs one command in a task's worktree and records it: a session of its own,
//! one merged output stream, a polled timeout, and the task's log.
//!
//! Both things swfactory runs on a person's behalf — the agent and the
//! verification command — are external processes that can hang, spray output,
//! leave children behind, and have to be stopped when the run is interrupted.
//! That is one problem, not two, so it lives here once: there is a single copy
//! of the kill path and a single writer of a task's transcript.

mod ansi;
mod log;
mod process;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where a task's transcript is written, relative to the repository root. One
/// file per task, shared by both agent turns and by verification.
pub const LOGS: &str = ".swfactory/logs";

/// How many lines of output a failure is shown.
pub const TAIL_LINES: usize = 50;

/// One command, ready to run.
pub struct Invocation<'a> {
    /// The repository root, where `.swfactory/logs/` lives — not the worktree.
    pub root: &'a Path,
    pub task_id: &'a str,
    /// The directory the command runs in.
    pub worktree: &'a Path,
    /// A shell script, run with `sh -c` exactly as written.
    pub script: &'a str,
    /// Names the command in an error message, e.g. "the agent command".
    pub what: &'a str,
    pub env: &'a [(&'a str, &'a OsStr)],
    pub timeout: Duration,
    /// Which part of the task's log this output belongs to.
    pub section: Section<'a>,
    pub cancel: &'a Cancel,
}

/// Which part of a task's single log an invocation writes.
#[derive(Clone, Copy)]
pub enum Section<'a> {
    /// The first writer of this attempt: the file is truncated.
    First,
    /// Appended after `separator`, so one task stays one file.
    After(&'a str),
}

/// How a command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Exited(i32),
    /// Killed at the configured timeout.
    TimedOut,
    /// Killed because the run was interrupted with a second `SIGINT`.
    Aborted,
    /// The shell could not be started at all.
    SpawnFailed(String),
}

impl Outcome {
    /// Whether the command exited zero. Says nothing about the tree: whether
    /// anything changed is the worktree module's question.
    pub fn succeeded(&self) -> bool {
        matches!(self, Outcome::Exited(0))
    }

    /// The exit code, when the command produced one.
    pub fn code(&self) -> Option<i32> {
        match self {
            Outcome::Exited(code) => Some(*code),
            _ => None,
        }
    }
}

/// What one invocation produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub outcome: Outcome,
    /// The last [`TAIL_LINES`] lines of output, ANSI-stripped.
    pub tail: String,
    pub log: PathBuf,
}

/// The run's "stop now" flag, set by the interrupt handler. Polled while a
/// command runs, so nothing below `cli` registers a signal handler of its own.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Cancel {
        Cancel::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The last `max` lines of `text`, with no trailing newline. Shared by the tail
/// this module captures and the one a caller hands to the fix turn.
pub fn tail_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max);
    lines[start..].join("\n")
}

pub fn log_path(root: &Path, task_id: &str) -> PathBuf {
    root.join(LOGS).join(format!("{task_id}.log"))
}

/// Runs one command and returns how it ended, with the tail of its output.
///
/// Output goes to the sink line by line, prefixed with the task id and stripped
/// of escape sequences, and to the task's log. Writing the log is best-effort:
/// a log that cannot be written warns once and the command still runs, because
/// failing a task over its record would trade the work for a note about it.
pub fn run(invocation: &Invocation<'_>, sink: &(dyn Fn(&str) + Sync)) -> Finished {
    let prefix = format!("[{}] ", invocation.task_id);
    let transcript = Mutex::new(log::Transcript::open(
        invocation.root,
        invocation.task_id,
        invocation.section,
    ));

    let on_line = |raw: &str| {
        let line = ansi::strip(raw);
        let warning = {
            let mut transcript = transcript
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            transcript.push(&line)
        };
        if let Some(warning) = warning {
            sink(&format!("{prefix}{warning}"));
        }
        sink(&format!("{prefix}{line}"));
    };

    let outcome = process::run(invocation, &on_line);
    let tail = transcript
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .tail();
    Finished {
        outcome,
        tail,
        log: log_path(invocation.root, invocation.task_id),
    }
}

#[cfg(test)]
mod tests;
