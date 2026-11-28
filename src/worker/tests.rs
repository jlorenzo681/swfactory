use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

use crate::exec::Cancel;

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
            "swfactory-worker-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let worktree = root.join(".swfactory/worktrees/PROJ-1");
        std::fs::create_dir_all(&worktree).expect("worktree");
        Fixture { root, worktree }
    }

    fn request<'a>(&'a self, body: &'a str) -> Request<'a> {
        Request {
            root: &self.root,
            task_id: "PROJ-1",
            title: "Add a dark-mode toggle",
            body,
            verify: "cargo test",
            worktree: &self.worktree,
            branch: "factory/PROJ-1",
            command: "fake-agent {prompt_file}",
            timeout_minutes: 5,
            fix: None,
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

#[test]
fn the_prompt_says_where_it_is_what_to_do_and_what_not_to() {
    let fixture = Fixture::new("prompt");
    let request =
        fixture.request("Toggle the theme from settings.\n\nDone when the button works.\n");

    let text = prompt::text(&request);

    assert!(text.starts_with("# Add a dark-mode toggle\n"), "{text}");
    assert!(
        text.contains(&fixture.worktree.display().to_string()),
        "{text}"
    );
    assert!(text.contains("factory/PROJ-1"), "{text}");
    assert!(text.contains("```\ncargo test\n```"), "{text}");
    assert!(text.contains("Do not commit"), "{text}");
    assert!(text.contains("do not push"), "{text}");
    assert!(text.contains("do not open a pull request"), "{text}");
    assert!(
        text.contains("The diff on this branch is the deliverable"),
        "{text}"
    );
}

#[test]
fn the_task_body_travels_verbatim_even_with_a_verify_section_of_its_own() {
    let fixture = Fixture::new("verbatim");
    let body = "Rename the setting.\n\n## Verify\n\nbun test settings\n\n## Notes\n\nCareful.\n";

    let text = prompt::text(&fixture.request(body));

    assert!(text.contains(body.trim_end()), "{text}");
    assert_eq!(
        text.matches("## Verify").count(),
        2,
        "the task's own heading and this one: {text}"
    );
}

#[test]
fn the_prompt_is_written_outside_the_worktree() {
    let fixture = Fixture::new("written");
    let request = fixture.request("Do the thing.\n");

    let path = prompt::write(&request).expect("write");

    assert_eq!(path, fixture.root.join(".swfactory/prompts/PROJ-1.md"));
    assert!(
        !path.starts_with(&fixture.worktree),
        "a prompt inside the worktree would show up in the task's diff"
    );
    assert_eq!(read(&path), prompt::text(&request));
}

#[test]
fn the_fix_turn_names_the_command_its_code_and_the_last_lines() {
    let fixture = Fixture::new("fix");
    let fix = Fix {
        command: "cargo test".to_owned(),
        failure: Failure::Exited(101),
        tail: "thread 'main' panicked\nassertion failed\n".to_owned(),
    };
    let mut request = fixture.request("Do the thing.\n");
    request.fix = Some(&fix);

    let text = prompt::text(&request);

    assert!(text.contains("## The previous attempt"), "{text}");
    assert!(
        text.contains("`cargo test` exited with code 101."),
        "{text}"
    );
    assert!(text.contains("assertion failed"), "{text}");
    assert!(
        text.contains("The work so far is in this worktree"),
        "{text}"
    );
    assert!(
        text.contains("Do the thing."),
        "the task is restated, not just the error: {text}"
    );
}

#[test]
fn a_timed_out_fix_turn_says_it_ran_out_of_time() {
    let fixture = Fixture::new("fix-timeout");
    let fix = Fix {
        command: "cargo test".to_owned(),
        failure: Failure::TimedOut,
        tail: String::new(),
    };
    let mut request = fixture.request("Do the thing.\n");
    request.fix = Some(&fix);

    let text = prompt::text(&request);

    assert!(text.contains("ran out of time"), "{text}");
    assert!(
        !text.contains("```\n\n```"),
        "no empty output block: {text}"
    );
}

#[test]
fn a_fix_turn_tail_is_cut_to_the_last_fifty_lines() {
    let fixture = Fixture::new("fix-tail");
    let tail: String = (1..=80).map(|line| format!("output {line}\n")).collect();
    let fix = Fix {
        command: "cargo test".to_owned(),
        failure: Failure::Exited(1),
        tail,
    };
    let mut request = fixture.request("Do the thing.\n");
    request.fix = Some(&fix);

    let text = prompt::text(&request);

    assert!(text.contains("output 80"), "{text}");
    assert!(text.contains("output 31"), "{text}");
    assert!(
        !text.contains("output 30\n"),
        "the first 30 lines are cut: {text}"
    );
}

// ---------------------------------------------------------------- the process

use std::os::unix::fs::PermissionsExt;

/// A fake agent: a shell script in the fixture, executable, so a template can be
/// nothing but its path.
fn agent_script(fixture: &Fixture, body: &str) -> PathBuf {
    let path = fixture.root.join("agent.sh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("write script");
    let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("chmod");
    path
}

/// Runs one turn and collects what the sink said.
fn run_request(request: &Request) -> (exec::Finished, Vec<String>) {
    let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sink = |line: &str| {
        lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(line.to_owned());
    };
    let finished = run(request, &Cancel::new(), &sink).expect("run");
    let lines = lines
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (finished, lines)
}

/// Runs a turn with a template of `command` over the fixture's standard task.
fn turn_with(fixture: &Fixture, command: &str) -> (exec::Finished, Vec<String>) {
    run_request(&Request {
        command,
        ..fixture.request("Do the thing.\n")
    })
}

#[test]
fn the_agent_runs_in_the_worktree_under_the_tasks_name() {
    let fixture = Fixture::new("env");
    let script = agent_script(
        &fixture,
        "pwd > where.txt\nprintf '%s|%s|%s\\n' \"$SWFACTORY_TASK\" \"$SWFACTORY_BRANCH\" \
         \"$SWFACTORY_WORKTREE\" > env.txt\n",
    );

    let (finished, _) = turn_with(&fixture, &script.display().to_string());

    assert_eq!(finished.outcome, exec::Outcome::Exited(0));
    let where_from = read(&fixture.worktree.join("where.txt"));
    assert_eq!(
        std::fs::canonicalize(where_from.trim()).expect("canonical"),
        std::fs::canonicalize(&fixture.worktree).expect("canonical")
    );
    assert_eq!(
        read(&fixture.worktree.join("env.txt")).trim(),
        format!("PROJ-1|factory/PROJ-1|{}", fixture.worktree.display())
    );
}

#[test]
fn the_prompt_file_arrives_as_one_argument_even_when_the_path_has_a_quote_in_it() {
    let fixture = Fixture::new("it's a space");
    let script = agent_script(&fixture, "cat \"$1\" > received.txt\n");
    let command = format!("{} {{prompt_file}}", quote_for_test(&script));

    let (finished, _) = turn_with(&fixture, &command);

    assert_eq!(
        finished.outcome,
        exec::Outcome::Exited(0),
        "{}",
        finished.tail
    );
    let received = read(&fixture.worktree.join("received.txt"));
    assert!(
        received.starts_with("# Add a dark-mode toggle\n"),
        "{received}"
    );
    assert!(received.contains("The diff on this branch is the deliverable"));
}

fn quote_for_test(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

#[test]
fn the_fix_turn_appends_to_the_same_log_under_its_own_separator() {
    let fixture = Fixture::new("fix-log");
    let script = agent_script(&fixture, "echo working\n");
    let command = script.display().to_string();
    let fix = Fix {
        command: "cargo test".to_owned(),
        failure: Failure::Exited(1),
        tail: "it broke".to_owned(),
    };

    let (first, _) = turn_with(&fixture, &command);
    let (second, _) = run_request(&Request {
        command: &command,
        fix: Some(&fix),
        ..fixture.request("Do the thing.\n")
    });

    assert_eq!(second.log, first.log);
    assert_eq!(
        read(&second.log),
        "working\n\n--- fix turn ---\nworking\n",
        "one task, one transcript, both turns in order"
    );
}
