//! `status` is a pure render over a temp directory: every assertion is on the
//! two streams it writes.

use super::*;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "swfactory-cli-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn task(&self, id: &str, status: &str, title: &str) {
        self.with_body(
            id,
            status,
            title,
            "## Goal\n\nDo it.\n\n## Done when\n\n- it is done\n",
        );
    }

    fn with_body(&self, id: &str, status: &str, title: &str, body: &str) {
        let dir = self.0.join(".swfactory/tasks");
        fs::create_dir_all(&dir).expect("queue dir");
        fs::write(
            dir.join(format!("{id}.md")),
            format!("---\ntitle: {title}\nstatus: {status}\n---\n\n{body}"),
        )
        .expect("write task");
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rendered(root: &Path) -> (String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    print_status(root, &mut out, &mut err).expect("renders");
    (
        String::from_utf8(out).expect("stdout is utf-8"),
        String::from_utf8(err).expect("stderr is utf-8"),
    )
}

#[test]
fn a_repository_with_no_swfactory_is_an_empty_queue() {
    let temp = Temp::new("empty");

    assert_eq!(rendered(&temp.0), (String::new(), String::new()));
}

#[test]
fn every_known_status_is_one_aligned_line_in_queue_order() {
    let temp = Temp::new("known");
    for (id, status, title) in [
        ("001-add-dark-mode", "pending", "Add dark mode"),
        ("010-fix-login", "done", "Fix the login redirect"),
        ("011-flaky", "failed", "Try the flaky test"),
        ("2", "running", "Wire the theme"),
    ] {
        temp.task(id, status, title);
    }

    let (out, err) = rendered(&temp.0);

    assert_eq!(
        out,
        "\
001-add-dark-mode  pending  Add dark mode
010-fix-login      done     Fix the login redirect
011-flaky          failed   Try the flaky test
2                  running  Wire the theme
"
    );
    assert_eq!(err, "");
}

#[test]
fn an_unknown_status_is_printed_and_named_on_stderr_without_failing() {
    let temp = Temp::new("unknown");
    temp.task("003-blocked", "blocked", "Parked by hand");

    let (out, err) = rendered(&temp.0);

    assert_eq!(out, "003-blocked  blocked  Parked by hand\n");
    assert_eq!(
        err,
        "swfactory status: 003-blocked: unknown status \"blocked\" (expected pending, running, done or failed)\n"
    );
}

#[test]
fn a_missing_section_is_named_on_stderr_and_the_line_is_still_printed() {
    let temp = Temp::new("missing-section");
    temp.with_body(
        "004-half",
        "pending",
        "Only half a task",
        "## Goal\n\ndo it\n",
    );

    let (out, err) = rendered(&temp.0);

    assert_eq!(out, "004-half  pending  Only half a task\n");
    assert_eq!(
        err,
        "swfactory status: 004-half: missing ## Done when section\n"
    );
}

#[test]
fn each_refusal_gets_its_own_warning_line() {
    let temp = Temp::new("two-refusals");
    temp.with_body("005-parked", "blocked", "Parked", "## Goal\n\nx\n");

    let (_, err) = rendered(&temp.0);

    assert_eq!(
        err,
        "\
swfactory status: 005-parked: unknown status \"blocked\" (expected pending, running, done or failed)
swfactory status: 005-parked: missing ## Done when section
"
    );
}
