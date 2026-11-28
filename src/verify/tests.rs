use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A throwaway repository root with a worktree path inside it, which is the
/// layout the paths this module writes depend on.
struct Fixture {
    root: PathBuf,
    worktree: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "swfactory-verify-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let worktree = root.join(".swfactory/worktrees/PROJ-1");
        std::fs::create_dir_all(&worktree).expect("worktree");
        Fixture { root, worktree }
    }

    fn request<'a>(&'a self, command: &'a str, timeout_minutes: u32) -> Request<'a> {
        Request {
            root: &self.root,
            task_id: "PROJ-1",
            worktree: &self.worktree,
            command,
            timeout_minutes,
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

/// Runs one verification and collects what the sink said.
fn go(fixture: &Fixture, command: &str, timeout_minutes: u32) -> (exec::Finished, Vec<String>) {
    let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sink = |line: &str| {
        lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(line.to_owned());
    };
    let finished = run(
        &fixture.request(command, timeout_minutes),
        &exec::Cancel::new(),
        &sink,
    );
    let lines = lines
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (finished, lines)
}

#[test]
fn a_green_command_passes_and_its_output_is_the_record() {
    let fixture = Fixture::new("green");

    let (finished, lines) = go(&fixture, "echo ok", 10);

    assert_eq!(finished.outcome, exec::Outcome::Exited(0));
    assert!(finished.outcome.succeeded());
    assert_eq!(lines, vec!["[PROJ-1] ok"]);
    assert_eq!(
        finished.log,
        fixture.root.join(".swfactory/logs/PROJ-1.log")
    );
    assert_eq!(
        read(&finished.log),
        "\n--- verify ---\nok\n",
        "a verification is a section of the task's log, so it opens with its own heading"
    );
}

#[test]
fn a_red_command_fails_with_its_exit_code_and_the_lines_that_explain_it() {
    let fixture = Fixture::new("red");

    let (finished, lines) = go(&fixture, "echo boom >&2; exit 1", 10);

    assert_eq!(finished.outcome, exec::Outcome::Exited(1));
    assert_eq!(finished.outcome.code(), Some(1));
    assert!(!finished.outcome.succeeded());
    assert_eq!(finished.tail, "boom");
    assert_eq!(lines, vec!["[PROJ-1] boom"]);
}

#[test]
fn the_command_runs_as_written_because_it_is_a_script_and_not_a_list() {
    let fixture = Fixture::new("script");
    let command =
        "set -e\nexport CFLAGS=x\nfor name in a b; do echo \"ran $name with $CFLAGS\"; done";

    let (finished, lines) = go(&fixture, command, 10);

    assert_eq!(
        finished.outcome,
        exec::Outcome::Exited(0),
        "{}",
        finished.tail
    );
    assert_eq!(
        lines,
        vec!["[PROJ-1] ran a with x", "[PROJ-1] ran b with x"],
        "a multi-line command is a shell script, not one argv entry"
    );
}

#[test]
fn a_command_that_runs_too_long_is_killed_and_reported() {
    let fixture = Fixture::new("timeout");

    let (finished, _) = go(&fixture, "echo working\nsleep 30", 0);

    assert_eq!(finished.outcome, exec::Outcome::TimedOut);
    assert_eq!(finished.outcome.code(), None);
    assert!(!finished.outcome.succeeded());
}

#[test]
fn verification_appends_under_its_own_separator_after_the_agents_output() {
    let fixture = Fixture::new("append");
    std::fs::create_dir_all(fixture.root.join(".swfactory/logs")).expect("logs");
    std::fs::write(
        fixture.root.join(".swfactory/logs/PROJ-1.log"),
        "the agent wrote this\n",
    )
    .expect("seed log");

    let (finished, _) = go(&fixture, "echo from the gate", 10);

    assert_eq!(
        read(&finished.log),
        "the agent wrote this\n\n--- verify ---\nfrom the gate\n",
        "one task, one log: the verification is a section of it, not a second file"
    );
}

#[test]
fn the_tail_is_the_last_fifty_lines_of_a_noisy_command() {
    let fixture = Fixture::new("noisy");
    let command = "i=1\nwhile [ $i -le 80 ]; do echo \"line $i\"; i=$((i+1)); done";

    let (finished, _) = go(&fixture, command, 10);

    assert_eq!(finished.tail.lines().count(), 50);
    assert!(finished.tail.starts_with("line 31"), "{}", finished.tail);
}

#[test]
fn a_command_that_says_nothing_leaves_an_empty_tail() {
    let fixture = Fixture::new("quiet");

    let (finished, lines) = go(&fixture, "true", 10);

    assert_eq!(finished.outcome, exec::Outcome::Exited(0));
    assert_eq!(finished.tail, "");
    assert!(lines.is_empty());
    assert_eq!(read(&finished.log), "\n--- verify ---\n");
}

#[test]
fn the_worktree_is_where_it_runs_and_the_task_is_in_the_environment() {
    let fixture = Fixture::new("where");
    let command = "pwd > where.txt\nprintf '%s\\n' \"$SWFACTORY_TASK\" > task.txt";

    let (finished, _) = go(&fixture, command, 10);

    assert_eq!(finished.outcome, exec::Outcome::Exited(0));
    assert_eq!(
        std::fs::canonicalize(read(&fixture.worktree.join("where.txt")).trim()).expect("canonical"),
        std::fs::canonicalize(&fixture.worktree).expect("canonical")
    );
    assert_eq!(read(&fixture.worktree.join("task.txt")).trim(), "PROJ-1");
}

#[test]
fn a_missing_test_runner_is_the_shells_complaint_not_a_crash() {
    let fixture = Fixture::new("missing-runner");

    let (finished, lines) = go(&fixture, "/nonexistent/bun test", 10);

    assert_eq!(finished.outcome, exec::Outcome::Exited(127));
    assert!(
        lines
            .iter()
            .any(|line| line.contains("/nonexistent/bun: No such file or directory")),
        "the shell's own message, not ours: {lines:?}"
    );
}
