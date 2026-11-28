//! Spec: src/cli/SPEC.md — the command surface and, later, the run loop.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::config;
use crate::plane;
use crate::queue;
use crate::worktree;

pub const USAGE: &str = "\
usage: swfactory <command> [options]

  init        detect a verify command, write swfactory.toml and .swfactory/
  run         drain the queue                 [--once] [--retry <task-id>]
  status      print the queue                 (read-only, always exit 0)
  plane pull  mirror the board's Todo group   [--force <task-id>]
  plane push  move the board to match the queue";

const COMMANDS: [&str; 3] = ["init", "run", "status"];

/// Returns the process exit code. Results go to stdout and everything else to
/// stderr, so a command can be piped without its own noise.
pub fn main(argv: &[String]) -> u8 {
    match argv.first().map(String::as_str) {
        Some("plane") => plane_command(&argv[1..]),
        Some("status") => status(&argv[1..]),
        Some(command) if COMMANDS.contains(&command) => {
            eprintln!("swfactory {command}: not implemented yet");
            2
        }
        _ => usage(),
    }
}

/// Prints the queue and always returns 0: this command reports state, it does
/// not judge it. It needs no config, no lock and no `gh` — only the root, which
/// `worktree` owns.
fn status(args: &[String]) -> u8 {
    if let Some(option) = args.first() {
        return complain(&format!(
            "swfactory status: takes no options, got `{option}`"
        ));
    }

    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    match worktree::repo_root() {
        Ok(root) => {
            let _ = print_status(&root, &mut out, &mut err);
        }
        // The one place the "always exit 0" contract and the root lookup
        // collide: with no repository there is no queue to show, and a status
        // that failed here would break every pipeline that only wanted to read
        // the queue. The reason is still named on stderr.
        Err(error) => {
            let _ = writeln!(err, "swfactory status: {error}; no queue to show");
        }
    }
    let _ = out.flush();
    let _ = err.flush();
    0
}

/// One line per task, in queue order, as `id  status  title` with the first two
/// columns padded to their widest value. Refusals go to stderr, one line each,
/// and never change the exit code.
fn print_status(root: &Path, out: &mut impl Write, err: &mut impl Write) -> std::io::Result<()> {
    let tasks = match queue::list(root) {
        Ok(tasks) => tasks,
        Err(error) => {
            writeln!(err, "swfactory status: {error}")?;
            return Ok(());
        }
    };

    let id_width = tasks
        .iter()
        .map(|task| task.id.chars().count())
        .max()
        .unwrap_or(0);
    let status_width = tasks
        .iter()
        .map(|task| task.status.as_str().chars().count())
        .max()
        .unwrap_or(0);

    for task in &tasks {
        writeln!(
            out,
            "{:<id_width$}  {:<status_width$}  {}",
            task.id,
            task.status.as_str(),
            task.title
        )?;
        for refusal in &task.refusals {
            writeln!(err, "swfactory status: {}: {refusal}", task.id)?;
        }
    }
    Ok(())
}

fn plane_command(args: &[String]) -> u8 {
    match args.first().map(String::as_str) {
        Some("pull") => pull(&args[1..]),
        Some("push") if args.len() == 1 => push(),
        Some("push") => complain(&format!(
            "swfactory plane push: takes no options, got `{}`",
            args[1]
        )),
        _ => usage(),
    }
}

fn pull(args: &[String]) -> u8 {
    let mut force: Option<String> = None;
    let mut rest = args.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--force" => match rest.next() {
                Some(id) => force = Some(id.clone()),
                None => return complain("swfactory plane pull: --force needs a task id"),
            },
            other => {
                return complain(&format!("swfactory plane pull: unknown option `{other}`"));
            }
        }
    }

    let Some(root) = repository_root() else {
        return complain("swfactory plane pull: not inside a git repository");
    };
    let config = match config::load(&root) {
        Ok(config) => config,
        Err(error) => {
            for message in error.messages() {
                eprintln!("{message}");
            }
            return 2;
        }
    };

    let mut out = std::io::stdout().lock();
    match plane::pull(&root, &config, force.as_deref(), &mut out) {
        Ok(report) => {
            let _ = out.flush();
            eprintln!("swfactory plane pull: {}", report.summary());
            report.code()
        }
        Err(error) => {
            let _ = out.flush();
            eprintln!("swfactory plane pull: {error}");
            2
        }
    }
}

fn push() -> u8 {
    let Some(root) = repository_root() else {
        return complain("swfactory plane push: not inside a git repository");
    };
    let config = match config::load(&root) {
        Ok(config) => config,
        Err(error) => {
            for message in error.messages() {
                eprintln!("{message}");
            }
            return 2;
        }
    };

    let mut out = std::io::stdout().lock();
    match plane::push(&root, &config, &mut out) {
        Ok(report) => {
            let _ = out.flush();
            eprintln!("swfactory plane push: {}", report.summary());
            report.code()
        }
        Err(error) => {
            let _ = out.flush();
            eprintln!("swfactory plane push: {error}");
            2
        }
    }
}

fn usage() -> u8 {
    eprintln!("{USAGE}");
    2
}

fn complain(message: &str) -> u8 {
    eprintln!("{message}");
    2
}

/// The repository root, because `swfactory.toml` lives there: a command must not
/// depend on which directory it was called from. The `worktree` module will own
/// this lookup once it lands; until then the commands that need only a root ask
/// git themselves.
/// The repository lookup lives in `worktree`, which owns every git call; this
/// is only the `Option` shape the command arms want.
fn repository_root() -> Option<PathBuf> {
    worktree::repo_root().ok()
}

#[cfg(test)]
mod tests;
