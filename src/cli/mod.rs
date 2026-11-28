//! Spec: src/cli/SPEC.md — the command surface and, later, the run loop.

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

use crate::config;
use crate::plane;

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
        Some(command) if COMMANDS.contains(&command) => {
            eprintln!("swfactory {command}: not implemented yet");
            2
        }
        _ => usage(),
    }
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
fn repository_root() -> Option<PathBuf> {
    let output = Command::new("git")
        .arg("rev-parse")
        .arg("--show-toplevel")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then(|| PathBuf::from(text))
}
