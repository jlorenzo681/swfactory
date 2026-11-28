//! The gate: runs the task's verification command in its worktree and reports
//! one bit — did it exit zero.
//!
//! It is the least clever module on purpose. It does not choose the command, fix
//! anything, read the output for meaning, or decide what a red result means; all
//! of that belongs to the run loop. Everything mechanical about running a
//! process belongs to [swfactory-exec](../exec/SPEC.md), which verification
//! shares with the agent so there is one kill path and one task log.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use crate::exec;

/// The heading a verification's output is appended under, so one task stays one
/// log.
pub const SEPARATOR: &str = "--- verify ---";

/// One verification, ready to run.
pub struct Request<'a> {
    /// The repository root, where `.swfactory/logs/` lives — not the worktree.
    pub root: &'a Path,
    pub task_id: &'a str,
    /// The directory the command runs in: the task's own worktree.
    pub worktree: &'a Path,
    /// The effective command, already resolved by the caller.
    pub command: &'a str,
    pub timeout_minutes: u32,
}

/// Runs the verification command as a shell script in the worktree.
///
/// Output goes to the task's log under [`SEPARATOR`] and to `sink`, prefixed
/// with the task id. The result carries the exit code, whether it timed out,
/// the last lines of output and the log's path — and no verdict beyond
/// [`exec::Outcome::succeeded`], because whether a red verification earns a fix
/// turn is not this module's question.
pub fn run(
    request: &Request<'_>,
    cancel: &exec::Cancel,
    sink: &(dyn Fn(&str) + Sync),
) -> exec::Finished {
    let env = [
        ("SWFACTORY_TASK", OsStr::new(request.task_id)),
        ("SWFACTORY_WORKTREE", request.worktree.as_os_str()),
    ];
    exec::run(
        &exec::Invocation {
            root: request.root,
            task_id: request.task_id,
            worktree: request.worktree,
            script: request.command,
            what: "the verification command",
            env: &env,
            timeout: Duration::from_secs(60 * u64::from(request.timeout_minutes)),
            section: exec::Section::After(SEPARATOR),
            cancel,
        },
        sink,
    )
}

#[cfg(test)]
mod tests;
