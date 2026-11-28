//! The process half: put the command in a session of its own, read its output as
//! it arrives, and end it at an exit, a timeout or an abort.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{Cancel, Invocation, Outcome};

/// How often the child is asked whether it has exited. Also the worst-case lag
/// between a timeout, an abort and the kill that answers it.
const POLL: Duration = Duration::from_millis(50);

/// How long a killed command gets to exit on `SIGTERM` before `SIGKILL`.
const GRACE: Duration = Duration::from_secs(10);

pub(super) fn run(invocation: &Invocation<'_>, on_line: &(dyn Fn(&str) + Sync)) -> Outcome {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(invocation.script)
        .current_dir(invocation.worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    for (name, value) in invocation.env {
        command.env(name, value);
    }
    // SAFETY: both calls are async-signal-safe and touch only this child, which
    // no other thread can see yet. `setsid` makes the command a session leader,
    // so its pid is also its process group and one kill reaches everything it
    // starts; `dup2` gives stderr the stdout pipe, so both streams reach us in
    // the order they were written.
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
                "could not run {} `{}`: {error}",
                invocation.what, invocation.script
            ));
        }
    };
    let pipe = child.stdout.take().expect("stdout is piped");
    let what = invocation.what;

    std::thread::scope(|scope| {
        scope.spawn(move || stream(pipe, on_line, what));
        let outcome = wait(&mut child, invocation.timeout, invocation.cancel, what);
        // Whatever the command left running shares its process group and may
        // still hold the output pipe open; the reader thread waits for an EOF
        // that only this kill can bring.
        kill_group(child.id(), libc::SIGKILL);
        outcome
    })
}

fn stream(mut pipe: impl Read, on_line: &(dyn Fn(&str) + Sync), what: &str) {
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
                    "swfactory: could not read the output of {what}: {error}"
                ));
                break;
            }
        }
    }
    if !buffer.is_empty() {
        on_line(&decode(&buffer));
    }
}

/// Anything can print arbitrary bytes, so a line is decoded leniently rather
/// than dropped for not being UTF-8.
fn decode(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    String::from_utf8_lossy(line).into_owned()
}

fn wait(child: &mut Child, timeout: Duration, cancel: &Cancel, what: &str) -> Outcome {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Outcome::Exited(exit_code(status)),
            Ok(None) => {}
            Err(error) => {
                return Outcome::SpawnFailed(format!("could not wait for {what}: {error}"));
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
/// `SIGINT` is meant to stop the command, not to cut its last write in half.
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
