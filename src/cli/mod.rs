//! Spec: src/cli/SPEC.md — the command surface and, later, the run loop.

pub const USAGE: &str = "\
usage: swfactory <command> [options]

  init      detect a verify command, write swfactory.toml and .swfactory/
  run       drain the queue                 [--once] [--retry <task-id>]
  status    print the queue                 (read-only, always exit 0)";

const COMMANDS: [&str; 3] = ["init", "run", "status"];

/// Returns the process exit code. Everything this prints goes to stderr:
/// stdout is reserved for results, and no command produces one yet.
pub fn main(argv: &[String]) -> u8 {
    match argv.first().map(String::as_str) {
        Some(command) if COMMANDS.contains(&command) => {
            eprintln!("swfactory {command}: not implemented yet");
            2
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}
