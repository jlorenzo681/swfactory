//! The process half: build the shell line, put the agent in a session of its
//! own, read its output as it arrives, and end the turn at an exit, a timeout or
//! an abort.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{Cancel, Outcome};

/// How often the child is asked whether it has exited. Also the worst-case lag
/// between a timeout, an abort and the kill that answers it.
const POLL: Duration = Duration::from_millis(50);

/// How long a killed agent gets to exit on `SIGTERM` before `SIGKILL`.
const GRACE: Duration = Duration::from_secs(10);

/// One agent invocation.
pub(super) struct Turn<'a> {
    /// The command template with its placeholders already substituted.
    pub script: &'a str,
    pub worktree: &'a Path,
    pub task: &'a str,
    pub branch: &'a str,
    pub timeout: Duration,
    pub cancel: &'a Cancel,
    /// Called once per output line, with no prefix and no newline.
    pub on_line: &'a (dyn Fn(&str) + Sync),
}

/// Replaces the two placeholders with shell-quoted absolute paths. The template
/// is the user's own line and is never escaped; what goes into it always is, so
/// a worktree path with a space or a quote stays one argument.
pub(super) fn substitute(template: &str, prompt: &Path, worktree: &Path) -> String {
    template
        .replace("{prompt_file}", &quote(prompt))
        .replace("{worktree}", &quote(worktree))
}

fn quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

pub(super) fn turn(turn: &Turn) -> Outcome {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(turn.script)
        .current_dir(turn.worktree)
        .env("SWFACTORY_TASK", turn.task)
        .env("SWFACTORY_WORKTREE", turn.worktree)
        .env("SWFACTORY_BRANCH", turn.branch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    // SAFETY: both calls are async-signal-safe and touch only this child, which
    // no other thread can see yet. `setsid` makes the agent a session leader, so
    // its pid is also its process group and one kill reaches everything it
    // starts; `dup2` gives stderr the stdout pipe, so both streams reach us in
    // the order the agent wrote them.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::dup2(1, 2) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Outcome::SpawnFailed(format!(
                "could not run the agent command `{}`: {error}",
                turn.script
            ));
        }
    };
    let pipe = child.stdout.take().expect("stdout is piped");

    std::thread::scope(|scope| {
        scope.spawn(move || stream(pipe, turn.on_line));
        let outcome = wait(&mut child, turn.timeout, turn.cancel);
        // Whatever the agent left running shares its process group and may still
        // hold the output pipe open; the reader thread waits for an EOF that
        // only this kill can bring.
        kill_group(child.id(), libc::SIGKILL);
        outcome
    })
}

fn stream(mut pipe: impl Read, on_line: &(dyn Fn(&str) + Sync)) {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 4096];
    loop {
        match pipe.read(&mut byte) {
            Ok(0) => break,
            Ok(read) => {
                buffer.extend_from_slice(&byte[..read]);
                while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buffer.drain(..=end).collect();
                    on_line(&decode(&line));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => {
                on_line(&format!(
                    "swfactory: could not read the agent's output: {error}"
                ));
                break;
            }
        }
    }
    if !buffer.is_empty() {
        on_line(&decode(&buffer));
    }
}

/// Agents print arbitrary bytes, so a line is decoded leniently rather than
/// dropped for not being UTF-8.
fn decode(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    String::from_utf8_lossy(line).into_owned()
}

fn wait(child: &mut Child, timeout: Duration, cancel: &Cancel) -> Outcome {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Outcome::Exited(exit_code(status)),
            Ok(None) => {}
            Err(error) => {
                return Outcome::SpawnFailed(format!("could not wait for the agent: {error}"));
            }
        }
        if cancel.cancelled() || Instant::now() >= deadline {
            let outcome = if cancel.cancelled() {
                Outcome::Aborted
            } else {
                Outcome::TimedOut
            };
            end(child);
            return outcome;
        }
        std::thread::sleep(POLL);
    }
}

/// `SIGTERM`, a grace period, then `SIGKILL`. The grace is the point: a second
/// `SIGINT` is meant to stop the agent, not to cut its last write in half.
fn end(child: &mut Child) {
    kill_group(child.id(), libc::SIGTERM);
    let deadline = Instant::now() + GRACE;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => std::thread::sleep(POLL),
            Err(_) => break,
        }
    }
    kill_group(child.id(), libc::SIGKILL);
    let _ = child.wait();
}

/// A process that died from a signal has no exit code; it is reported the way a
/// shell reports it, so a reader sees `137` and knows what that means.
fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => code,
        (None, Some(signal)) => 128 + signal,
        (None, None) => -1,
    }
}

/// Signals the child's whole process group. An already-empty group is an error
/// the caller cannot act on, so it is ignored.
fn kill_group(pid: u32, signal: libc::c_int) {
    // SAFETY: `kill` with a negative pid signals a process group; no memory is
    // involved, and a stale pid is a failure we deliberately swallow.
    unsafe {
        libc::kill(-(pid as libc::pid_t), signal);
    }
}
