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

// ---------------------------------------------------------------- the process

use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A fake agent: a shell script in the fixture, executable, so a template can be
/// nothing but its path. Every test here runs one, because the module's whole job
/// is what happens around a process it does not control.
fn agent_script(fixture: &Fixture, body: &str) -> PathBuf {
    let path = fixture.root.join("agent.sh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("write script");
    let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("chmod");
    path
}

/// Runs a turn with a template of `template` and collects what the sink and the
/// result said.
fn turn_with<'a>(
    fixture: &'a Fixture,
    command: &'a str,
    timeout_minutes: u32,
    cancel: &'a Cancel,
) -> (Run, Vec<String>) {
    let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sink = |line: &str| {
        lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(line.to_owned());
    };
    let request = Request {
        command,
        timeout_minutes,
        ..fixture.request("Do the thing.\n")
    };
    let run = run(&request, cancel, &sink).expect("run");
    let lines = lines
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (run, lines)
}

#[test]
fn the_agent_runs_in_the_worktree_under_the_tasks_name() {
    let fixture = Fixture::new("env");
    let script = agent_script(
        &fixture,
        "pwd > where.txt\nprintf '%s|%s|%s\\n' \"$SWFACTORY_TASK\" \"$SWFACTORY_BRANCH\" \
         \"$SWFACTORY_WORKTREE\" > env.txt\n",
    );
    let cancel = Cancel::new();

    let (run, _) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.outcome, Outcome::Exited(0));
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
    let cancel = Cancel::new();
    let command = format!("{} {{prompt_file}}", quote_for_test(&script));

    let (run, _) = turn_with(&fixture, &command, 5, &cancel);

    assert_eq!(run.outcome, Outcome::Exited(0), "{}", run.tail);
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
fn a_zero_exit_is_the_agent_saying_it_finished_and_anything_else_is_not() {
    let fixture = Fixture::new("exit");
    let cancel = Cancel::new();

    let yes = agent_script(&fixture, "exit 0\n");
    let (run, _) = turn_with(&fixture, &yes.display().to_string(), 5, &cancel);
    assert_eq!(run.outcome, Outcome::Exited(0));
    assert!(run.outcome.succeeded());

    let no = agent_script(&fixture, "echo 'I could not do it' >&2\nexit 7\n");
    let (run, lines) = turn_with(&fixture, &no.display().to_string(), 5, &cancel);
    assert_eq!(run.outcome, Outcome::Exited(7));
    assert!(!run.outcome.succeeded());
    assert_eq!(lines, vec!["[PROJ-1] I could not do it"]);
}

#[test]
fn a_missing_agent_is_the_shells_own_complaint_and_its_exit_code() {
    let fixture = Fixture::new("missing");
    let cancel = Cancel::new();

    let (run, lines) = turn_with(&fixture, "/nonexistent/agent {prompt_file}", 5, &cancel);

    assert_eq!(run.outcome, Outcome::Exited(127), "{}", run.tail);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("/nonexistent/agent: No such file or directory")),
        "{lines:?}"
    );
}

#[test]
fn a_process_killed_by_a_signal_is_reported_the_way_a_shell_reports_it() {
    let fixture = Fixture::new("signal");
    let cancel = Cancel::new();
    let script = agent_script(&fixture, "kill -9 $$\n");

    let (run, _) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.outcome, Outcome::Exited(137));
}

#[test]
fn standard_output_and_standard_error_are_one_stream_in_the_order_written() {
    let fixture = Fixture::new("merged");
    let cancel = Cancel::new();
    let script = agent_script(
        &fixture,
        "echo one\necho two >&2\necho three\necho four >&2\n",
    );

    let (run, lines) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.outcome, Outcome::Exited(0));
    assert_eq!(
        lines,
        vec![
            "[PROJ-1] one",
            "[PROJ-1] two",
            "[PROJ-1] three",
            "[PROJ-1] four"
        ]
    );
    assert_eq!(run.tail, "one\ntwo\nthree\nfour");
}

#[test]
fn a_final_line_without_a_newline_is_still_a_line() {
    let fixture = Fixture::new("no-newline");
    let cancel = Cancel::new();
    let script = agent_script(&fixture, "printf 'half a line'\n");

    let (run, lines) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(lines, vec!["[PROJ-1] half a line"]);
    assert_eq!(run.tail, "half a line");
}

#[test]
fn the_tail_keeps_the_last_fifty_lines_of_a_chatty_agent() {
    let fixture = Fixture::new("chatty");
    let cancel = Cancel::new();
    let script = agent_script(
        &fixture,
        "i=1\nwhile [ $i -le 80 ]; do echo \"line $i\"; i=$((i+1)); done\n",
    );

    let (run, lines) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(lines.len(), 80);
    assert_eq!(run.tail.lines().count(), 50);
    assert!(run.tail.starts_with("line 31"), "{}", run.tail);
}

#[test]
fn a_turn_that_runs_out_of_time_is_killed_and_says_so() {
    let fixture = Fixture::new("timeout");
    let cancel = Cancel::new();
    let script = agent_script(&fixture, "echo working\nsleep 30\n");
    let started = Instant::now();

    let (run, _) = turn_with(&fixture, &script.display().to_string(), 0, &cancel);

    assert_eq!(run.outcome, Outcome::TimedOut);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the agent exits on SIGTERM, so the grace period is not spent: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_group_that_ignores_sigterm_is_killed_once_the_grace_period_is_over() {
    let fixture = Fixture::new("stubborn");
    let cancel = Cancel::new();
    // Every process in the group ignores TERM and the loop keeps the shell
    // alive, so only the SIGKILL that follows the grace period ends this.
    let script = agent_script(&fixture, "trap '' TERM\nwhile :; do sleep 0.1; done\n");
    let flag = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        flag.cancel();
    });
    let started = Instant::now();

    let (run, _) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.outcome, Outcome::Aborted);
    assert!(
        started.elapsed() >= Duration::from_secs(9),
        "the grace period is spent before the kill: {:?}",
        started.elapsed()
    );
}

#[test]
fn cancelling_a_running_turn_aborts_it() {
    let fixture = Fixture::new("cancel");
    let cancel = Cancel::new();
    let script = agent_script(&fixture, "sleep 30\n");
    let started = Instant::now();

    // The flag is what a second SIGINT sets; the turn has to notice it while the
    // agent is still running.
    let flag = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        flag.cancel();
    });
    let (run, _) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.outcome, Outcome::Aborted);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the grace period ends it: {:?}",
        started.elapsed()
    );
}

#[test]
fn a_child_the_agent_leaves_behind_does_not_hold_the_turn_open() {
    let fixture = Fixture::new("leftover");
    let cancel = Cancel::new();
    // The background child inherits the output pipe, so without the process-group
    // kill the reader would wait thirty seconds for an EOF.
    let script = agent_script(&fixture, "sleep 30 &\nexit 0\n");
    let started = Instant::now();

    let (run, _) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.outcome, Outcome::Exited(0));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the leftover was still in the group: {:?}",
        started.elapsed()
    );
}

// ------------------------------------------------------------ the transcript

/// Runs one turn with a fixed request and returns the lines the sink saw.
fn transcript_turn(request: &Request, cancel: &Cancel) -> (Run, Vec<String>) {
    let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sink = |line: &str| {
        lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(line.to_owned());
    };
    let run = run(request, cancel, &sink).expect("run");
    let lines = lines
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (run, lines)
}

#[test]
fn the_transcript_is_one_file_per_task_and_the_run_names_it() {
    let fixture = Fixture::new("log");
    let cancel = Cancel::new();
    let script = agent_script(&fixture, "echo first\necho second >&2\n");

    let (run, _) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.log, fixture.root.join(".swfactory/logs/PROJ-1.log"));
    assert_eq!(read(&run.log), "first\nsecond\n");
}

#[test]
fn colour_codes_are_stripped_from_the_terminal_and_the_log() {
    let fixture = Fixture::new("ansi");
    let cancel = Cancel::new();
    let script = agent_script(
        &fixture,
        "printf '\\033[31mred\\033[0m and \\033]0;a title\\007plain\\n'\n",
    );

    let (run, lines) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(lines, vec!["[PROJ-1] red and plain"]);
    assert_eq!(read(&run.log), "red and plain\n");
}

#[test]
fn a_second_turn_appends_under_a_separator_and_keeps_the_first() {
    let fixture = Fixture::new("fix-log");
    let cancel = Cancel::new();
    let script = agent_script(&fixture, "echo working\n");
    let command = script.display().to_string();

    let (first, _) = turn_with(&fixture, &command, 5, &cancel);
    let fix = Fix {
        command: "cargo test".to_owned(),
        failure: Failure::Exited(1),
        tail: "it broke".to_owned(),
    };
    let request = Request {
        command: &command,
        fix: Some(&fix),
        ..fixture.request("Do the thing.\n")
    };
    let (second, _) = transcript_turn(&request, &cancel);

    assert_eq!(second.log, first.log);
    let transcript = read(&second.log);
    assert_eq!(
        transcript, "working\n\n--- fix turn ---\nworking\n",
        "one task, one transcript, both turns in order"
    );
}

#[test]
fn a_log_that_cannot_be_written_warns_once_and_the_turn_still_runs() {
    let fixture = Fixture::new("log-broken");
    let cancel = Cancel::new();
    let script = agent_script(&fixture, "echo one\necho two\necho three\n");
    // A file where the log directory should be: nothing can be created below it.
    std::fs::create_dir_all(fixture.root.join(".swfactory")).expect("dir");
    std::fs::write(fixture.root.join(".swfactory/logs"), "not a directory").expect("file");

    let (run, lines) = turn_with(&fixture, &script.display().to_string(), 5, &cancel);

    assert_eq!(run.outcome, Outcome::Exited(0));
    assert_eq!(run.tail, "one\ntwo\nthree");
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
