use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::*;

use std::os::unix::fs::PermissionsExt;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A throwaway repository root with a worktree path inside it, which is the
/// layout the paths this module writes depend on.
struct Fixture {
    root: PathBuf,
    worktree: PathBuf,
    cancel: Cancel,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("swfactory-exec-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let worktree = root.join(".swfactory/worktrees/PROJ-1");
        std::fs::create_dir_all(&worktree).expect("worktree");
        Fixture {
            root,
            worktree,
            cancel: Cancel::new(),
        }
    }

    fn invocation<'a>(&'a self, script: &'a str, section: Section<'a>) -> Invocation<'a> {
        Invocation {
            root: &self.root,
            task_id: "PROJ-1",
            worktree: &self.worktree,
            script,
            what: "the command",
            env: &[],
            timeout: Duration::from_secs(300),
            section,
            cancel: &self.cancel,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// A stand-in command: a shell script in the fixture, executable, so a script
/// can be nothing but its path. Every test here runs one, because the module's
/// whole job is what happens around a process it does not control.
fn program(fixture: &Fixture, body: &str) -> PathBuf {
    let path = fixture.root.join("script.sh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("write script");
    let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("chmod");
    path
}

/// Runs one invocation and collects what the sink saw.
fn run_with(
    fixture: &Fixture,
    script: &str,
    timeout_minutes: u64,
    cancel: &Cancel,
    section: Section<'_>,
) -> (Finished, Vec<String>) {
    let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sink = |line: &str| {
        lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(line.to_owned());
    };
    let mut invocation = fixture.invocation(script, section);
    invocation.timeout = Duration::from_secs(60 * timeout_minutes);
    invocation.cancel = cancel;
    let finished = run(&invocation, &sink);
    let lines = lines
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (finished, lines)
}

/// The common case: a fresh log, a five-minute timeout, a fresh cancel flag.
fn go(fixture: &Fixture, script: &str) -> (Finished, Vec<String>) {
    run_with(fixture, script, 5, &Cancel::new(), Section::First)
}

#[test]
fn standard_output_and_standard_error_are_one_stream_in_the_order_written() {
    let fixture = Fixture::new("merged");
    let script = program(
        &fixture,
        "echo one\necho two >&2\necho three\necho four >&2\n",
    );

    let (finished, lines) = go(&fixture, &script.display().to_string());

    assert_eq!(finished.outcome, Outcome::Exited(0));
    assert_eq!(
        lines,
        vec![
            "[PROJ-1] one",
            "[PROJ-1] two",
            "[PROJ-1] three",
            "[PROJ-1] four"
        ]
    );
    assert_eq!(finished.tail, "one\ntwo\nthree\nfour");
}

#[test]
fn a_final_line_without_a_newline_is_still_a_line() {
    let fixture = Fixture::new("no-newline");
    let script = program(&fixture, "printf 'half a line'\n");

    let (finished, lines) = go(&fixture, &script.display().to_string());

    assert_eq!(lines, vec!["[PROJ-1] half a line"]);
    assert_eq!(finished.tail, "half a line");
}

#[test]
fn the_tail_keeps_the_last_fifty_lines_of_a_chatty_command() {
    let fixture = Fixture::new("chatty");
    let script = program(
        &fixture,
        "i=1\nwhile [ $i -le 80 ]; do echo \"line $i\"; i=$((i+1)); done\n",
    );

    let (finished, lines) = go(&fixture, &script.display().to_string());

    assert_eq!(lines.len(), 80);
    assert_eq!(finished.tail.lines().count(), 50);
    assert!(finished.tail.starts_with("line 31"), "{}", finished.tail);
}

#[test]
fn a_command_that_runs_out_of_time_is_killed_and_says_so() {
    let fixture = Fixture::new("timeout");
    let script = program(&fixture, "echo working\nsleep 30\n");
    let started = Instant::now();

    let (finished, _) = run_with(
        &fixture,
        &script.display().to_string(),
        0,
        &Cancel::new(),
        Section::First,
    );

    assert_eq!(finished.outcome, Outcome::TimedOut);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the command exits on SIGTERM, so the grace period is not spent: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_group_that_ignores_sigterm_is_killed_once_the_grace_period_is_over() {
    let fixture = Fixture::new("stubborn");
    let cancel = Cancel::new();
    // Every process in the group ignores TERM and the loop keeps the shell
    // alive, so only the SIGKILL that follows the grace period ends this.
    let script = program(&fixture, "trap '' TERM\nwhile :; do sleep 0.1; done\n");
    let flag = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        flag.cancel();
    });
    let started = Instant::now();

    let (finished, _) = run_with(
        &fixture,
        &script.display().to_string(),
        5,
        &cancel,
        Section::First,
    );

    assert_eq!(finished.outcome, Outcome::Aborted);
    assert!(
        started.elapsed() >= Duration::from_secs(9),
        "the grace period is spent before the kill: {:?}",
        started.elapsed()
    );
}

#[test]
fn cancelling_a_running_command_aborts_it() {
    let fixture = Fixture::new("cancel");
    let cancel = Cancel::new();
    let script = program(&fixture, "sleep 30\n");
    let started = Instant::now();

    // The flag is what a second SIGINT sets; the invocation has to notice it
    // while the command is still running.
    let flag = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        flag.cancel();
    });
    let (finished, _) = run_with(
        &fixture,
        &script.display().to_string(),
        5,
        &cancel,
        Section::First,
    );

    assert_eq!(finished.outcome, Outcome::Aborted);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the grace period ends it: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_child_the_command_leaves_behind_does_not_hold_the_invocation_open() {
    let fixture = Fixture::new("leftover");
    // The background child inherits the output pipe, so without the process-group
    // kill the reader would wait thirty seconds for an EOF.
    let script = program(&fixture, "sleep 30 &\nexit 0\n");
    let started = Instant::now();

    let (finished, _) = go(&fixture, &script.display().to_string());

    assert_eq!(finished.outcome, Outcome::Exited(0));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the leftover was still in the group: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_zero_exit_succeeds_and_anything_else_does_not() {
    let fixture = Fixture::new("exit");

    let yes = program(&fixture, "exit 0\n");
    let (finished, _) = go(&fixture, &yes.display().to_string());
    assert_eq!(finished.outcome, Outcome::Exited(0));
    assert_eq!(finished.outcome.code(), Some(0));
    assert!(finished.outcome.succeeded());

    let no = program(&fixture, "echo 'I could not do it' >&2\nexit 7\n");
    let (finished, lines) = go(&fixture, &no.display().to_string());
    assert_eq!(finished.outcome, Outcome::Exited(7));
    assert_eq!(finished.outcome.code(), Some(7));
    assert!(!finished.outcome.succeeded());
    assert_eq!(lines, vec!["[PROJ-1] I could not do it"]);
}

#[test]
fn a_missing_binary_is_the_shells_own_complaint_and_its_exit_code() {
    let fixture = Fixture::new("missing");

    let (finished, lines) = go(&fixture, "/nonexistent/tool --flag");

    assert_eq!(finished.outcome, Outcome::Exited(127), "{}", finished.tail);
    assert_eq!(finished.outcome.code(), Some(127));
    assert!(
        lines
            .iter()
            .any(|line| line.contains("/nonexistent/tool: No such file or directory")),
        "{lines:?}"
    );
}

#[test]
fn a_process_killed_by_a_signal_is_reported_the_way_a_shell_reports_it() {
    let fixture = Fixture::new("signal");
    let script = program(&fixture, "kill -9 $$\n");

    let (finished, _) = go(&fixture, &script.display().to_string());

    assert_eq!(finished.outcome, Outcome::Exited(137));
}

#[test]
fn the_environment_a_caller_names_reaches_the_command() {
    let fixture = Fixture::new("env");
    let script = program(&fixture, "printf '%s\\n' \"$SWFACTORY_TASK\" > env.txt\n");
    let env = [("SWFACTORY_TASK", OsStr::new("PROJ-1"))];
    let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sink = |line: &str| {
        lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(line.to_owned());
    };
    let command = script.display().to_string();
    let mut invocation = fixture.invocation(&command, Section::First);
    invocation.env = &env;

    run(&invocation, &sink);

    assert_eq!(read(&fixture.worktree.join("env.txt")).trim(), "PROJ-1");
}

// ------------------------------------------------------------ the transcript

#[test]
fn the_transcript_is_one_file_per_task_and_the_invocation_names_it() {
    let fixture = Fixture::new("log");
    let script = program(&fixture, "echo first\necho second >&2\n");

    let (finished, _) = go(&fixture, &script.display().to_string());

    assert_eq!(
        finished.log,
        fixture.root.join(".swfactory/logs/PROJ-1.log")
    );
    assert_eq!(read(&finished.log), "first\nsecond\n");
}

#[test]
fn colour_codes_are_stripped_from_the_terminal_and_the_log() {
    let fixture = Fixture::new("ansi");
    let script = program(
        &fixture,
        "printf '\\033[31mred\\033[0m and \\033]0;a title\\007plain\\n'\n",
    );

    let (finished, lines) = go(&fixture, &script.display().to_string());

    assert_eq!(lines, vec!["[PROJ-1] red and plain"]);
    assert_eq!(read(&finished.log), "red and plain\n");
}

#[test]
fn a_later_section_appends_under_its_separator_and_keeps_the_earlier_output() {
    let fixture = Fixture::new("append");
    let script = program(&fixture, "echo working\n");
    let command = script.display().to_string();

    let (first, _) = go(&fixture, &command);
    let (second, _) = run_with(
        &fixture,
        &command,
        5,
        &Cancel::new(),
        Section::After("--- second ---"),
    );

    assert_eq!(second.log, first.log);
    assert_eq!(
        read(&second.log),
        "working\n\n--- second ---\nworking\n",
        "one task, one transcript, every section in order"
    );
}

#[test]
fn a_log_that_cannot_be_written_warns_once_and_the_command_still_runs() {
    let fixture = Fixture::new("log-broken");
    let script = program(&fixture, "echo one\necho two\necho three\n");
    // A file where the log directory should be: nothing can be created below it.
    std::fs::create_dir_all(fixture.root.join(".swfactory")).expect("dir");
    std::fs::write(fixture.root.join(".swfactory/logs"), "not a directory").expect("file");

    let (finished, lines) = go(&fixture, &script.display().to_string());

    assert_eq!(finished.outcome, Outcome::Exited(0));
    assert_eq!(finished.tail, "one\ntwo\nthree");
    assert_eq!(
        lines.len(),
        4,
        "three lines of output and one warning: {lines:?}"
    );
    assert!(
        lines[0].starts_with("[PROJ-1] could not write "),
        "{lines:?}"
    );
    assert_eq!(lines[1], "[PROJ-1] one");
}

#[test]
fn an_escape_sequence_is_removed_whole() {
    assert_eq!(ansi::strip("plain"), "plain");
    assert_eq!(ansi::strip("\u{1b}[1;32mgreen\u{1b}[0m text"), "green text");
    assert_eq!(ansi::strip("\u{1b}[2Kline"), "line");
    assert_eq!(ansi::strip("a\u{1b}]8;;http://x\u{7}b"), "ab");
    assert_eq!(ansi::strip("a\u{1b}]0;title\u{1b}\\b"), "ab");
    assert_eq!(ansi::strip("\u{1b}(Btext"), "text");
    assert_eq!(ansi::strip("trailing\u{1b}"), "trailing");
    assert_eq!(ansi::strip("trailing\u{1b}["), "trailing");
    assert_eq!(ansi::strip("[not an escape]"), "[not an escape]");
    assert_eq!(ansi::strip("é\u{1b}[0mé"), "éé");
}

#[test]
fn the_tail_keeps_the_last_lines_of_a_long_transcript() {
    let text: String = (1..=60).map(|line| format!("line {line}\n")).collect();

    let tail = tail_lines(&text, 50);

    assert_eq!(tail.lines().count(), 50);
    assert!(tail.starts_with("line 11"), "{tail}");
    assert!(tail.ends_with("line 60"), "{tail}");
    assert_eq!(tail_lines("only one line", 50), "only one line");
    assert_eq!(tail_lines("", 50), "");
}
