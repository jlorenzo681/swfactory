//! The queue is pure over a temp directory: every assertion here is on file
//! content or on the records the module hands back.

use super::*;
use std::fs;
use std::sync::Arc;

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "swfactory-queue-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".swfactory/tasks")).expect("temp dir");
        Self(dir)
    }

    fn write(&self, id: &str, text: &str) {
        fs::write(self.0.join(format!(".swfactory/tasks/{id}.md")), text).expect("write task");
    }

    fn read(&self, id: &str) -> String {
        fs::read_to_string(self.0.join(format!(".swfactory/tasks/{id}.md"))).expect("read task")
    }

    fn queue(&self) -> Queue {
        Queue::open(&self.0, lock(&self.0).expect("lock is free"))
    }
}

static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

const TASK: &str = "## Goal\n\nAdd the toggle.\n\n## Done when\n\n- it renders\n";

const WITH_FRONT: &str = "---\ntitle: add dark mode\nstatus: pending\n---\n\n## Goal\n\nAdd the toggle.\n\n## Done when\n\n- it renders\n";

#[test]
fn a_bare_file_is_pending_with_the_heading_as_title() {
    let temp = Temp::new("bare");
    temp.write(
        "001-dark-mode",
        "# add dark mode\n\n## Goal\n\nx\n\n## Done when\n\n- y\n",
    );
    let tasks = list(&temp.0).expect("list");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].status, Status::Pending);
    assert_eq!(tasks[0].title, "add dark mode");
    assert!(tasks[0].is_valid(), "{:?}", tasks[0].refusals);
    assert_eq!(tasks[0].goal.as_deref(), Some("x"));
    assert_eq!(tasks[0].done_when.as_deref(), Some("- y"));
}

#[test]
fn frontmatter_fields_are_read_off_the_block() {
    let temp = Temp::new("frontmatter");
    temp.write("001-dark-mode", WITH_FRONT);
    let task = &list(&temp.0).expect("list")[0];
    assert_eq!(task.id, "001-dark-mode");
    assert_eq!(task.status, Status::Pending);
    assert_eq!(task.run, None);
    assert!(task.path.ends_with(".swfactory/tasks/001-dark-mode.md"));
    assert!(task.body.starts_with("\n## Goal"), "{:?}", task.body);
}

#[test]
fn the_frontmatter_title_wins_over_the_heading() {
    let temp = Temp::new("title");
    temp.write(
        "001",
        &format!("---\ntitle: from frontmatter\n---\n\n# from heading\n\n{TASK}"),
    );
    assert_eq!(list(&temp.0).expect("list")[0].title, "from frontmatter");
}

#[test]
fn with_no_title_anywhere_the_id_is_the_title() {
    let temp = Temp::new("no-title");
    temp.write("002-add-toggle", TASK);
    assert_eq!(list(&temp.0).expect("list")[0].title, "002-add-toggle");
}

#[test]
fn a_heading_inside_a_fence_is_not_the_title() {
    let temp = Temp::new("fenced-title");
    temp.write("001", &format!("```\n# not this\n```\n\n{TASK}"));
    assert_eq!(list(&temp.0).expect("list")[0].title, "001");
}

#[test]
fn tasks_are_listed_in_filename_order() {
    let temp = Temp::new("order");
    for id in ["030-c", "010-a", "020-b"] {
        temp.write(id, TASK);
    }
    let ids: Vec<String> = list(&temp.0)
        .expect("list")
        .into_iter()
        .map(|task| task.id)
        .collect();
    assert_eq!(ids, ["010-a", "020-b", "030-c"]);
}

#[test]
fn only_markdown_files_are_tasks() {
    let temp = Temp::new("only-md");
    temp.write("001", TASK);
    fs::write(temp.0.join(".swfactory/tasks/notes.txt"), "not a task").expect("scratch");
    fs::write(temp.0.join(".swfactory/tasks/002.md.tmp"), TASK).expect("a killed write");
    fs::create_dir_all(temp.0.join(".swfactory/tasks/sub")).expect("subdir");
    let ids: Vec<String> = list(&temp.0)
        .expect("list")
        .into_iter()
        .map(|task| task.id)
        .collect();
    assert_eq!(ids, ["001"]);
}

#[test]
fn an_unknown_status_is_a_refusal_not_a_pending_task() {
    let temp = Temp::new("blocked");
    temp.write("001", &format!("---\nstatus: blocked\n---\n{TASK}"));
    let task = &list(&temp.0).expect("list")[0];
    assert!(!task.is_valid());
    assert_eq!(
        task.refusals,
        vec![Refusal::UnknownStatus("blocked".to_owned())]
    );
    // The record reports what the file says, so `status` prints the word a
    // person wrote rather than "pending".
    assert_eq!(task.status, Status::Unknown("blocked".to_owned()));
    assert_eq!(task.status.to_string(), "blocked");
}

#[test]
fn a_task_without_goal_or_done_when_is_refused() {
    let temp = Temp::new("sections");
    temp.write("001", "## Goal\n\nonly half of it\n");
    let task = &list(&temp.0).expect("list")[0];
    assert_eq!(
        task.refusals,
        vec![Refusal::MissingSections(vec!["## Done when"])]
    );
    assert!(task.refusal_message().contains("## Done when"));
}

#[test]
fn claiming_marks_running_and_adds_the_block_to_a_bare_file() {
    let temp = Temp::new("claim");
    temp.write("001", TASK);
    let queue = temp.queue();
    let claimed = queue.claim_next().expect("claim").expect("some task");

    assert_eq!(claimed.status, Status::Running);
    let token = claimed.run.expect("claim token");
    assert!(
        token.ends_with(&format!("/{}", std::process::id())),
        "{token}"
    );
    assert_eq!(token.rsplit_once('/').expect("token").0.len(), 20);

    let text = temp.read("001");
    assert!(text.starts_with("---\nstatus: running\nrun: "), "{text:?}");
    assert!(text.ends_with(&format!("\n---\n\n{TASK}")), "{text:?}");
}

#[test]
fn claiming_walks_past_everything_that_is_not_a_runnable_pending_task() {
    let temp = Temp::new("walk");
    temp.write("001", &format!("---\nstatus: done\n---\n{TASK}"));
    temp.write("002", &format!("---\nstatus: failed\n---\n{TASK}"));
    temp.write("003", &format!("---\nstatus: parked\n---\n{TASK}"));
    temp.write("004", "## Goal\n\nno done-when\n");
    temp.write("005", TASK);

    let queue = temp.queue();
    let claimed = queue.claim_next().expect("claim").expect("some task");
    assert_eq!(claimed.id, "005");
    assert!(queue.claim_next().expect("claim").is_none());
}

#[test]
fn an_empty_queue_claims_nothing() {
    let temp = Temp::new("empty");
    assert!(temp.queue().claim_next().expect("claim").is_none());
    fs::remove_dir_all(temp.0.join(".swfactory/tasks")).expect("remove");
    assert!(temp.queue().claim_next().expect("claim").is_none());
}

#[test]
fn concurrent_claims_never_hand_out_the_same_task() {
    let temp = Temp::new("concurrent");
    for index in 0..24 {
        temp.write(&format!("{index:03}"), TASK);
    }
    let queue = Arc::new(temp.queue());

    let claimed: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..24)
            .map(|_| {
                let queue = Arc::clone(&queue);
                scope.spawn(move || queue.claim_next().expect("claim").map(|task| task.id))
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().expect("thread"))
            .collect()
    });

    let mut unique = claimed.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 24, "a task was handed out twice: {claimed:?}");
    assert_eq!(claimed.len(), 24);
    for task in list(&temp.0).expect("list") {
        assert_eq!(task.status, Status::Running);
    }
}

#[test]
fn completing_sets_branch_and_pr_and_clears_the_claim() {
    let temp = Temp::new("complete");
    temp.write("001", TASK);
    let queue = temp.queue();
    queue.claim_next().expect("claim").expect("task");

    let done = queue
        .complete("001", "factory/001", "https://github.com/acme/app/pull/7")
        .expect("complete");
    assert_eq!(done.status, Status::Done);
    assert_eq!(done.run, None);
    assert_eq!(done.branch.as_deref(), Some("factory/001"));
    assert_eq!(
        done.pr.as_deref(),
        Some("https://github.com/acme/app/pull/7")
    );

    // The body is the same bytes it started as.
    assert!(temp.read("001").ends_with(&format!("\n---\n\n{TASK}")));
}

#[test]
fn unknown_keys_and_their_position_survive_every_transition() {
    let temp = Temp::new("unknown-keys");
    temp.write(
        "001",
        &format!("---\nstatus: pending\nowner: ada\nrun: old/1\nsla: 3\n---\n\n{TASK}"),
    );
    let queue = temp.queue();
    queue.claim_next().expect("claim").expect("task");
    queue
        .complete("001", "factory/001", "url")
        .expect("complete");

    let text = temp.read("001");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "---");
    assert_eq!(lines[1], "status: done");
    assert_eq!(lines[2], "owner: ada");
    assert_eq!(lines[3], "sla: 3");
    assert_eq!(lines[4], "branch: factory/001");
    assert_eq!(lines[5], "pr: url");
    assert_eq!(lines[6], "---");
    assert!(!text.contains("run:"));
}

#[test]
fn failing_keeps_the_branch_only_when_there_is_one_to_keep() {
    let temp = Temp::new("fail");
    temp.write("001", TASK);
    temp.write("002", TASK);
    let queue = temp.queue();
    queue.claim_next().expect("claim");
    queue.claim_next().expect("claim");

    let kept = queue.fail("001", Some("factory/001")).expect("fail");
    assert_eq!(kept.status, Status::Failed);
    assert_eq!(kept.branch.as_deref(), Some("factory/001"));
    assert_eq!(kept.run, None);

    // A branch left on the file by an earlier attempt is cleared, not kept.
    temp.write(
        "003",
        &format!("---\nstatus: pending\nbranch: factory/003-old\n---\n{TASK}"),
    );
    queue.claim_next().expect("claim");

    let bare = queue.fail("002", None).expect("fail");
    assert_eq!(bare.branch, None);
    let cleared = queue.fail("003", None).expect("fail");
    assert_eq!(cleared.branch, None);
    assert!(!temp.read("003").contains("branch:"));
}

#[test]
fn a_failed_task_is_skipped_until_it_is_retried() {
    let temp = Temp::new("retry");
    temp.write(
        "001",
        &format!("---\nstatus: failed\nbranch: factory/001\npr: old\n---\n{TASK}"),
    );
    let queue = temp.queue();
    assert!(queue.claim_next().expect("claim").is_none());

    let retried = queue.retry("001").expect("retry");
    assert_eq!(retried.status, Status::Pending);
    assert_eq!(retried.branch, None);
    assert_eq!(retried.pr, None);
    assert_eq!(queue.claim_next().expect("claim").expect("task").id, "001");
}

#[test]
fn retrying_something_that_did_not_fail_is_an_error() {
    let temp = Temp::new("retry-wrong");
    temp.write("001", TASK);
    let error = temp.queue().retry("001").expect_err("not failed");
    assert_eq!(
        error.to_string(),
        "task \"001\" is pending, expected failed"
    );
}

#[test]
fn an_unknown_task_is_an_error_not_a_silent_no_op() {
    let temp = Temp::new("unknown-task");
    let error = temp.queue().release("999").expect_err("no such task");
    assert_eq!(error.to_string(), "no task \"999\"");
}

#[test]
fn release_returns_the_claim_to_pending() {
    let temp = Temp::new("release");
    temp.write("001", TASK);
    let queue = temp.queue();
    queue.claim_next().expect("claim").expect("task");

    let released = queue.release("001").expect("release");
    assert_eq!(released.status, Status::Pending);
    assert_eq!(released.run, None);
    assert!(!temp.read("001").contains("run:"));
}

#[test]
fn recovery_releases_every_running_task_and_nothing_else() {
    let temp = Temp::new("recover");
    temp.write(
        "001",
        &format!("---\nstatus: running\nrun: 2026-01-01T00:00:00Z/1\n---\n{TASK}"),
    );
    temp.write(
        "002",
        &format!("---\nstatus: running\nrun: 2026-01-01T00:00:00Z/1\n---\n{TASK}"),
    );
    temp.write("003", &format!("---\nstatus: done\n---\n{TASK}"));
    temp.write("004", &format!("---\nstatus: failed\n---\n{TASK}"));

    let released = temp.queue().recover().expect("recover");
    assert_eq!(released, ["001", "002"]);

    let statuses: Vec<Status> = list(&temp.0)
        .expect("list")
        .into_iter()
        .map(|task| task.status)
        .collect();
    assert_eq!(
        statuses,
        [
            Status::Pending,
            Status::Pending,
            Status::Done,
            Status::Failed
        ]
    );
    assert!(!temp.read("001").contains("run:"));
}

#[test]
fn a_second_lock_is_refused_and_the_pid_is_the_holder() {
    let temp = Temp::new("lock");
    let held = lock(&temp.0).expect("first lock");
    let error = lock(&temp.0).expect_err("second lock");
    assert_eq!(
        error.to_string(),
        format!("already running, pid {}", std::process::id())
    );
    drop(held);

    let again = lock(&temp.0).expect("released lock");
    drop(again);
}

#[test]
fn an_unterminated_block_is_body_text_not_frontmatter() {
    let temp = Temp::new("unterminated");
    temp.write("001", &format!("---\nstatus: done\n\n{TASK}"));
    let task = &list(&temp.0).expect("list")[0];
    assert_eq!(task.status, Status::Pending);
    assert_eq!(task.title, "001");
}

#[test]
fn a_verify_section_is_a_command_without_its_fences() {
    let temp = Temp::new("verify");
    temp.write(
        "001",
        &format!("{TASK}\n## Verify\n\n```sh\ncargo test --lib\n```\n"),
    );
    assert_eq!(
        list(&temp.0).expect("list")[0].verify.as_deref(),
        Some("cargo test --lib")
    );
    assert_eq!(
        list(&temp.0).expect("list")[0].done_when.as_deref(),
        Some("- it renders")
    );
}

#[test]
fn no_write_leaves_a_temp_file_behind() {
    let temp = Temp::new("temp-file");
    temp.write("001", TASK);
    let queue = temp.queue();
    queue.claim_next().expect("claim");
    queue
        .complete("001", "factory/001", "url")
        .expect("complete");

    let leftovers: Vec<String> = fs::read_dir(temp.0.join(".swfactory/tasks"))
        .expect("read dir")
        .filter_map(|entry| Some(entry.ok()?.file_name().to_string_lossy().into_owned()))
        .filter(|name| name.contains("tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn a_crash_between_write_and_rename_cannot_corrupt_the_task() {
    let temp = Temp::new("crash");
    temp.write(
        "001",
        &format!("---\nstatus: running\nrun: old/1\n---\n{TASK}"),
    );
    // What a killed writer leaves: the new text in the temp file, the old text
    // still in place.
    fs::write(
        temp.0.join(".swfactory/tasks/001.md.tmp"),
        "---\nstatus: pending\n---\nhalf written",
    )
    .expect("temp");

    let tasks = list(&temp.0).expect("list");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].status, Status::Running);
    assert_eq!(
        temp.queue().recover().expect("recover"),
        ["001"],
        "recovery reads the task, not the partial write"
    );
    assert!(temp.read("001").ends_with(TASK));
}

#[test]
fn status_is_readable_while_a_run_holds_the_lock() {
    let temp = Temp::new("status-while-running");
    temp.write("001", TASK);
    let _queue = temp.queue();
    assert_eq!(list(&temp.0).expect("list")[0].status, Status::Pending);
}

#[test]
fn a_body_with_headings_under_a_section_keeps_them_in_it() {
    let temp = Temp::new("nested-headings");
    temp.write(
        "001",
        "## Goal\n\nShip it.\n\n### Notes\n\nnot a section\n\n## Done when\n\n- yes\n",
    );
    let task = &list(&temp.0).expect("list")[0];
    assert_eq!(
        task.goal.as_deref(),
        Some("Ship it.\n\n### Notes\n\nnot a section")
    );
}

#[test]
fn claim_tokens_are_sortable_iso8601_utc() {
    let epoch = UNIX_EPOCH;
    assert_eq!(iso8601_utc(epoch), "1970-01-01T00:00:00Z");
    let later = epoch + std::time::Duration::from_secs(1_700_000_000);
    assert_eq!(iso8601_utc(later), "2023-11-14T22:13:20Z");
    // A leap day, so the civil conversion is exercised where it usually breaks.
    let leap = epoch + std::time::Duration::from_secs(1_709_164_800);
    assert_eq!(iso8601_utc(leap), "2024-02-29T00:00:00Z");
}

const CREATED: &str = "## Goal\n\nMirror the board.\n\n## Done when\n\n- tasks appear\n";

#[test]
fn create_writes_a_pending_task_a_person_could_have_written() {
    let temp = Temp::new("create");
    let created = temp
        .queue()
        .create("PROJ-118", "mirror the board", CREATED)
        .expect("create");

    assert_eq!(created.status, Status::Pending);
    assert_eq!(created.title, "mirror the board");
    assert_eq!(
        temp.read("PROJ-118"),
        format!("---\ntitle: mirror the board\nstatus: pending\n---\n\n{CREATED}")
    );

    // What a run sees is what was written.
    let listed = &list(&temp.0).expect("list")[0];
    assert_eq!(listed.id, "PROJ-118");
    assert_eq!(listed.goal.as_deref(), Some("Mirror the board."));
    assert!(listed.is_valid(), "{:?}", listed.refusals);
}

#[test]
fn create_never_overwrites_a_task_that_is_already_there() {
    let temp = Temp::new("create-exists");
    temp.write("PROJ-118", TASK);

    let error = temp
        .queue()
        .create("PROJ-118", "another", CREATED)
        .expect_err("refused");
    assert!(
        matches!(error, Error::Exists(ref id) if id == "PROJ-118"),
        "{error}"
    );
    assert_eq!(error.to_string(), "task \"PROJ-118\" already exists");
    assert_eq!(temp.read("PROJ-118"), TASK);
}

#[test]
fn create_refuses_a_body_the_queue_would_refuse_and_writes_nothing() {
    let temp = Temp::new("create-refused");
    let body = "## Goal\n\nhalf a brief\n";

    let error = temp
        .queue()
        .create("PROJ-119", "half a brief", body)
        .expect_err("refused");
    assert!(
        matches!(error, Error::Refused { ref message, .. } if message == "missing ## Done when section"),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "task \"PROJ-119\" cannot be created: missing ## Done when section"
    );
    assert!(
        !temp.0.join(".swfactory/tasks/PROJ-119.md").exists(),
        "nothing was written"
    );
}

#[test]
fn an_id_that_could_not_be_a_file_name_is_refused() {
    let temp = Temp::new("bad-id");
    let queue = temp.queue();
    for id in ["", "../escape", "a/b", ".hidden", "with space"] {
        let error = queue.create(id, "x", CREATED).expect_err("refused");
        assert!(matches!(error, Error::BadId(_)), "{id}: {error}");
    }
}

#[test]
fn replace_swaps_the_brief_and_keeps_what_the_run_decided() {
    let temp = Temp::new("replace");
    temp.write(
        "PROJ-118",
        "---\ntitle: old title\nstatus: done\nrun: 2024-01-01T00:00:00Z/1\nbranch: factory/PROJ-118\npr: https://x/1\n---\n\n## Goal\n\nold\n\n## Done when\n\n- old\n",
    );
    let fresh = "## Goal\n\nnew brief\n\n## Done when\n\n- new\n";

    let replaced = temp
        .queue()
        .replace("PROJ-118", "new title", fresh)
        .expect("replace");

    assert_eq!(replaced.title, "new title");
    assert_eq!(replaced.status, Status::Done);
    assert_eq!(replaced.pr.as_deref(), Some("https://x/1"));
    assert_eq!(
        temp.read("PROJ-118"),
        "---\ntitle: new title\nstatus: done\nrun: 2024-01-01T00:00:00Z/1\nbranch: factory/PROJ-118\npr: https://x/1\n---\n\n## Goal\n\nnew brief\n\n## Done when\n\n- new\n"
    );
}

#[test]
fn replace_says_so_when_there_is_no_task_and_writes_nothing_when_the_brief_is_bad() {
    let temp = Temp::new("replace-refused");
    let queue = temp.queue();

    let error = queue.replace("nope", "x", CREATED).expect_err("missing");
    assert!(matches!(error, Error::UnknownTask(_)), "{error}");
    assert_eq!(error.to_string(), "no task \"nope\"");

    temp.write("PROJ-118", TASK);
    let error = queue
        .replace("PROJ-118", "x", "## Goal\n\nonly half\n")
        .expect_err("refused");
    assert!(matches!(error, Error::Refused { .. }), "{error}");
    assert_eq!(temp.read("PROJ-118"), TASK);
}

#[test]
fn create_makes_the_queue_directory_in_a_repository_that_has_none() {
    let temp = Temp::new("create-first");
    fs::remove_dir_all(temp.0.join(".swfactory/tasks")).expect("remove the empty queue");

    temp.queue()
        .create("001", "the first task", CREATED)
        .expect("create");
    assert!(temp.0.join(".swfactory/tasks/001.md").is_file());
}
