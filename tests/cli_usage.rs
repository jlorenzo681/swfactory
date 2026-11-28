// The binary's surface: usage, the commands that still refuse, and `status`
// driven against real temp roots. Spec: src/cli/SPEC.md
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_swfactory"))
        .args(args)
        .output()
        .expect("the binary should be runnable")
}

fn run_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_swfactory"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("the binary should be runnable")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A temporary directory, optionally a git worktree, so `status` can be driven
/// against the roots it will really meet.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "swfactory-cli-usage-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn git(name: &str) -> Self {
        let dir = Self::new(name);
        let output = Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&dir.0)
            .output()
            .expect("git should be runnable");
        assert!(
            output.status.success(),
            "git init: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        dir
    }

    fn task(&self, id: &str, status: &str, title: &str) {
        let tasks = self.0.join(".swfactory/tasks");
        fs::create_dir_all(&tasks).expect("queue dir");
        fs::write(
            tasks.join(format!("{id}.md")),
            format!(
                "---\ntitle: {title}\nstatus: {status}\n---\n\n## Goal\n\nDo it.\n\n## Done when\n\n- it is done\n"
            ),
        )
        .expect("write task");
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_binary_exits_2_with_usage_on_stderr_and_nothing_on_stdout() {
    let output = run(&[]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "stdout must stay empty");
    let err = stderr(&output);
    assert!(err.contains("usage: swfactory <command>"), "got: {err}");
    for command in ["init", "run", "status"] {
        assert!(err.contains(command), "{command} missing from usage");
    }
}

#[test]
fn a_known_command_is_not_implemented_yet() {
    for command in ["init", "run"] {
        let output = run(&[command]);

        assert_eq!(output.status.code(), Some(2), "{command}");
        assert!(output.stdout.is_empty(), "{command}");
        assert!(
            stderr(&output).contains(&format!("swfactory {command}: not implemented yet")),
            "{command}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn status_lists_the_queue_on_stdout_and_exits_0() {
    let dir = Dir::git("status-tasks");
    for (id, status, title) in [
        ("001-add-dark-mode", "pending", "Add dark mode"),
        ("010-fix-login", "done", "Fix the login redirect"),
        ("011-flaky", "failed", "Try the flaky test"),
        ("2", "running", "Wire the theme"),
    ] {
        dir.task(id, status, title);
    }

    let output = run_in(&dir.0, &["status"]);

    assert_eq!(output.status.code(), Some(0));
    let out = stdout(&output);
    assert_eq!(out.lines().count(), 4, "one line per task: {out}");
    for expected in [
        "001-add-dark-mode  pending  Add dark mode",
        "010-fix-login      done     Fix the login redirect",
        "011-flaky          failed   Try the flaky test",
        "2                  running  Wire the theme",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in {out:?}");
    }
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn status_reports_an_unknown_status_on_stderr_and_still_exits_0() {
    let dir = Dir::git("status-unknown");
    dir.task("003-blocked", "blocked", "Parked by hand");

    let output = run_in(&dir.0, &["status"]);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "003-blocked  blocked  Parked by hand\n");
    assert_eq!(
        stderr(&output),
        "swfactory status: 003-blocked: unknown status \"blocked\" (expected pending, running, done or failed)\n"
    );
}

#[test]
fn status_in_a_repository_with_no_queue_prints_nothing_and_exits_0() {
    let dir = Dir::git("status-empty");

    let output = run_in(&dir.0, &["status"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "{}", stdout(&output));
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn status_outside_a_git_worktree_names_the_reason_and_exits_0() {
    let dir = Dir::new("status-no-git");

    let output = run_in(&dir.0, &["status"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty(), "{}", stdout(&output));
    let err = stderr(&output);
    assert!(err.contains("not inside a git worktree"), "got: {err}");
    assert!(err.contains("no queue to show"), "got: {err}");
}

#[test]
fn status_takes_no_options() {
    let output = run(&["status", "--now"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        stderr(&output).contains("takes no options"),
        "got: {}",
        stderr(&output)
    );
}

#[test]
fn an_unknown_command_prints_usage_never_a_panic() {
    let output = run(&["deploy"]);

    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(err.contains("usage: swfactory <command>"), "got: {err}");
    assert!(!err.contains("panicked"), "got: {err}");
}

#[test]
fn plane_alone_prints_usage_and_never_runs_a_command() {
    let output = run(&["plane"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let err = stderr(&output);
    assert!(err.contains("plane pull"), "got: {err}");
}

#[test]
fn plane_pull_reports_a_missing_option_value_and_a_bad_option() {
    for (args, expected) in [
        (vec!["plane", "pull", "--force"], "--force needs a task id"),
        (vec!["plane", "pull", "--now"], "unknown option `--now`"),
    ] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            stderr(&output).contains(expected),
            "{args:?}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn plane_pull_without_a_swfactory_toml_says_how_to_get_one() {
    // The test's working directory is the crate root, which is a git repository
    // and has no swfactory.toml.
    let output = run(&["plane", "pull"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        stderr(&output).contains("no swfactory.toml"),
        "got: {}",
        stderr(&output)
    );
}

#[test]
fn plane_push_takes_no_options_and_reports_a_missing_toml_the_same_way() {
    let output = run(&["plane", "push", "--now"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("takes no options"),
        "got: {}",
        stderr(&output)
    );

    let output = run(&["plane", "push"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        stderr(&output).contains("no swfactory.toml"),
        "got: {}",
        stderr(&output)
    );
}
