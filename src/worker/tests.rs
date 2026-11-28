use std::path::{Path, PathBuf};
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
