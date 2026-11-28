//! Every assertion here is on a string: the reader and the projection are pure,
//! so the plane module is testable without a network, a token or a repository.

use super::html;
use super::json::{self, Value};
use super::*;
use crate::config;
use crate::plane::Error;

fn parsed(text: &str) -> Value {
    json::parse(text).expect("valid JSON")
}

fn error(text: &str) -> json::Error {
    json::parse(text).expect_err("should be rejected")
}

#[test]
fn a_work_item_row_reads_back_field_by_field() {
    let value =
        parsed(r#"{"id":"u-1","identifier":"PROJ-118","name":"Add dark mode","state_id":"s-1"}"#);
    assert_eq!(
        value.get("identifier").and_then(Value::as_str),
        Some("PROJ-118")
    );
    assert_eq!(
        value.get("name").and_then(Value::as_str),
        Some("Add dark mode")
    );
    assert_eq!(value.get("missing"), None);
}

#[test]
fn a_paged_list_exposes_its_items_and_its_next_page() {
    let value = parsed(r#"{"data":[{"a":1},{"b":2}],"next":100,"total_count":2}"#);
    let items = value.get("data").and_then(Value::as_array).expect("array");
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].get("b").and_then(Value::as_u64), Some(2));
    assert_eq!(value.get("next").and_then(Value::as_u64), Some(100));
}

#[test]
fn a_null_next_page_is_not_a_number() {
    let value = parsed(r#"{"data":[],"next":null}"#);
    assert!(value.get("next").expect("present").is_null());
    assert_eq!(value.get("next").and_then(Value::as_u64), None);
}

#[test]
fn strings_carry_every_escape_json_allows() {
    let value = parsed(r#""a\"b\\c\/d\ne\tf\u00e9\u20ac""#);
    assert_eq!(value.as_str(), Some("a\"b\\c/d\ne\tf\u{e9}\u{20ac}"));
}

#[test]
fn a_non_bmp_character_arrives_as_a_surrogate_pair() {
    let value = parsed(r#""\ud83d\ude80 launch""#);
    assert_eq!(value.as_str(), Some("\u{1F680} launch"));
}

#[test]
fn raw_multibyte_text_survives_byte_wise_scanning() {
    let value = parsed(r#"{"name":"café ☕ — ok"}"#);
    assert_eq!(
        value.get("name").and_then(Value::as_str),
        Some("café ☕ — ok")
    );
}

#[test]
fn numbers_keep_their_literal_text_so_no_id_loses_precision() {
    let value = parsed(r#"{"big":12345678901234567890,"small":-1.5e3}"#);
    assert_eq!(
        value.get("big").and_then(Value::as_u64),
        Some(12_345_678_901_234_567_890)
    );
    assert_eq!(
        value.get("small"),
        Some(&Value::Number("-1.5e3".to_owned()))
    );
}

#[test]
fn a_quoted_number_is_still_a_number_to_the_caller() {
    // Some self-hosted builds quote `next`; reading it as one type either way
    // keeps the paging loop free of special cases.
    let value = parsed(r#"{"next":"100"}"#);
    assert_eq!(value.get("next").and_then(Value::as_u64), Some(100));
}

#[test]
fn truncated_or_malformed_responses_name_the_byte_they_stopped_at() {
    for (text, expected) in [
        (r#"{"a":"#, "unexpected end of input"),
        (r#"{"a":1"#, "expected `,` or `}`"),
        (r#"[1,]"#, "expected a value"),
        (r#""unterminated"#, "unterminated string"),
        (r#""\q""#, "unknown escape"),
        (r#"{"a":1} trailing"#, "trailing characters"),
        (r#""\ud83d""#, "high surrogate"),
        (r#"tru"#, "expected `true`"),
    ] {
        let found = error(text);
        assert!(
            found.message.contains(expected),
            "{text}: expected {expected:?}, got {found}"
        );
    }
}

#[test]
fn an_error_points_at_the_offset_not_just_the_line() {
    let found = error(r#"{"ok":1,"bad":oops}"#);
    assert_eq!(found.offset, 14);
    assert!(
        found.to_string().starts_with("invalid JSON at byte 14: "),
        "{found}"
    );
}

#[test]
fn a_deeply_nested_response_is_refused_instead_of_overflowing_the_stack() {
    let text = format!("{}{}", "[".repeat(64), "]".repeat(64));
    assert!(error(&text).message.contains("nested too deeply"));
}

const DESCRIPTION: &str = "<h2>Goal</h2><p>Let people pick a theme.</p>\
<ul><li>a toggle</li><li>remembered per user</li></ul>\
<h2>Done when</h2><p>Both themes render.</p>";

#[test]
fn a_ticket_projects_to_the_two_sections_the_queue_reads() {
    assert_eq!(
        html::markdown(DESCRIPTION),
        "## Goal\n\nLet people pick a theme.\n\n- a toggle\n- remembered per user\n\n\
         ## Done when\n\nBoth themes render.\n"
    );
}

#[test]
fn headings_are_matched_whatever_the_level_case_or_trailing_colon() {
    for heading in ["<h2>Goal</h2>", "<h3>goal</h3>", "<h3>DONE WHEN:</h3>"] {
        let text = html::markdown(&format!("<h3>Goal:</h3><p>x</p>{heading}<p>y</p>"));
        assert!(text.starts_with("## Goal\n\nx\n\n## "), "{heading}: {text}");
    }
    // Any level the queue would treat as a section boundary, or one under it:
    // a `#`-level `Goal` is still a Goal.
    let text = html::markdown("<h1>Goal</h1><p>x</p>");
    assert!(text.starts_with("## Goal"), "{text}");
    // A level-4 heading is a detail, not a section.
    let text = html::markdown("<h4>Goal</h4><p>x</p>");
    assert!(text.starts_with("#### Goal"), "{text}");
}

#[test]
fn a_subheading_stays_inside_the_section_it_belongs_to() {
    let text = html::markdown(
        "<h2>Goal</h2><p>Ship it.</p><h3>Notes</h3><p>careful</p><h2>Done when</h2><p>y</p>",
    );
    assert_eq!(
        text,
        "## Goal\n\nShip it.\n\n### Notes\n\ncareful\n\n## Done when\n\ny\n"
    );
    // And the queue agrees about where the section ends.
    assert_eq!(
        crate::queue::Sections::parse(&text).section(crate::queue::GOAL),
        Some("Ship it.\n\n### Notes\n\ncareful".to_owned())
    );
}

#[test]
fn entities_and_editor_whitespace_are_decoded_and_folded() {
    let text = html::markdown(
        "<h2>Goal</h2><p>\n   a &amp; b&#39;s&nbsp;&lt;tag&gt; &hellip; caf&eacute;  </p>",
    );
    assert_eq!(
        text, "## Goal\n\na & b's <tag> … caf&eacute;\n",
        "an unknown entity is left as text"
    );
}

#[test]
fn inline_tags_are_dropped_and_their_text_kept() {
    let text = html::markdown(
        "<h2>Goal</h2><p><strong>bold</strong> and <em>_x_</em> and <a href=\"u\">link</a></p>",
    );
    assert_eq!(text, "## Goal\n\nbold and _x_ and link\n");
}

#[test]
fn a_line_break_splits_a_paragraph_and_a_stray_angle_bracket_is_text() {
    let text = html::markdown("<h2>Goal</h2><p>one<br>two</p><p>1 &lt; 2</p>");
    assert_eq!(text, "## Goal\n\none\ntwo\n\n1 < 2\n");
}

#[test]
fn an_empty_description_is_an_empty_body() {
    assert_eq!(html::markdown(""), "");
    assert_eq!(html::markdown("<p>   </p>"), "");
    assert_eq!(html::markdown("<!-- nothing -->"), "");
}

#[test]
fn a_paragraph_inside_a_list_item_does_not_split_it() {
    let text = html::markdown("<h2>Done when</h2><ul><li><p>first</p></li><li>second</li></ul>");
    assert_eq!(text, "## Done when\n\n- first\n- second\n");
}

fn temp(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("swfactory-plane-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

fn config_with(url: &str, plane: Option<config::Plane>) -> config::Config {
    config::Config {
        base_branch: "main".to_owned(),
        concurrency: 1,
        verify: "true".to_owned(),
        verify_timeout_minutes: 10,
        worker: config::Worker {
            command: "true".to_owned(),
            timeout_minutes: 10,
        },
        plane: plane.map(|mut plane| {
            plane.url = url.to_owned();
            plane
        }),
    }
}

fn planed() -> config::Plane {
    config::Plane {
        url: "https://api.plane.so".to_owned(),
        workspace: "acme".to_owned(),
        project: "11111111-2222".to_owned(),
        token_env: "SWFACTORY_TEST_UNSET_TOKEN".to_owned(),
    }
}

const GOOD_BODY: &str = "## Goal\n\nLet people pick a theme.\n\n## Done when\n\n- it works\n";

#[test]
fn a_ticket_is_imported_as_a_task_a_drain_can_pick_up() {
    let root = temp("import");
    let queue = {
        let lock = crate::queue::lock(&root).expect("lock");
        crate::queue::Queue::open(&root, lock)
    };
    let ticket = Ticket {
        id: "PROJ-118".to_owned(),
        title: "add dark mode".to_owned(),
        body: GOOD_BODY.to_owned(),
    };

    assert_eq!(
        import(&queue, &ticket, false).expect("import"),
        Outcome::Created
    );
    let task = &crate::queue::list(&root).expect("list")[0];
    assert_eq!(task.id, "PROJ-118");
    assert_eq!(task.title, "add dark mode");
    assert_eq!(task.status, crate::queue::Status::Pending);
    assert_eq!(task.goal.as_deref(), Some("Let people pick a theme."));
    assert!(task.is_valid(), "{:?}", task.refusals);

    // Running the same pull again leaves the file alone, which is what makes
    // pull safe to run before every drain.
    assert_eq!(
        import(&queue, &ticket, false).expect("import"),
        Outcome::Skipped
    );
    let replaced = Ticket {
        title: "a new title".to_owned(),
        body: GOOD_BODY.replace("pick a theme", "pick a colour"),
        ..ticket
    };
    assert_eq!(
        import(&queue, &replaced, true).expect("import"),
        Outcome::Replaced
    );
    assert_eq!(
        crate::queue::list(&root).expect("list")[0].title,
        "a new title"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_ticket_the_queue_would_refuse_is_written_nowhere() {
    let root = temp("import-refused");
    let queue = {
        let lock = crate::queue::lock(&root).expect("lock");
        crate::queue::Queue::open(&root, lock)
    };
    let ticket = Ticket {
        id: "PROJ-119".to_owned(),
        title: "half a brief".to_owned(),
        body: "## Goal\n\nno done-when\n".to_owned(),
    };

    let error = import(&queue, &ticket, false).expect_err("refused");
    assert!(
        error.to_string().contains("missing ## Done when section"),
        "{error}"
    );
    assert!(crate::queue::list(&root).expect("list").is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn forcing_an_id_that_is_not_in_the_queue_creates_it() {
    let root = temp("force-missing");
    let queue = {
        let lock = crate::queue::lock(&root).expect("lock");
        crate::queue::Queue::open(&root, lock)
    };
    let ticket = Ticket {
        id: "PROJ-120".to_owned(),
        title: "new".to_owned(),
        body: GOOD_BODY.to_owned(),
    };

    assert_eq!(
        import(&queue, &ticket, true).expect("import"),
        Outcome::Created
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_report_counts_and_the_exit_code_come_from_the_items() {
    assert_eq!(Report::default().summary(), "nothing to pull");
    assert_eq!(Report::default().code(), 0);
    let report = Report {
        created: 3,
        replaced: 1,
        skipped: 0,
        refused: 1,
    };
    assert_eq!(report.summary(), "3 created, 1 replaced, 1 refused");
    assert_eq!(report.code(), 1, "a refused ticket is somebody's problem");
}

#[test]
fn a_repository_without_a_plane_table_has_no_plane_commands() {
    let root = temp("no-table");
    let mut out = Vec::new();
    let error = super::pull(
        &root,
        &config_with("https://api.plane.so", None),
        None,
        &mut out,
    )
    .expect_err("no table");
    assert!(matches!(error, Error::NoTable), "{error}");
    assert!(out.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_missing_token_names_the_environment_variable_and_never_leaves_the_machine() {
    let root = temp("no-token");
    let error = super::pull(
        &root,
        &config_with("https://api.plane.so", Some(planed())),
        None,
        &mut Vec::new(),
    )
    .expect_err("no token");
    assert!(
        error
            .to_string()
            .contains("environment variable \"SWFACTORY_TEST_UNSET_TOKEN\""),
        "{error}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_token_curl_could_not_quote_is_refused_before_any_request() {
    let client = super::Client::new(&planed(), "a\"b".to_owned());
    let error = client
        .get("http://127.0.0.1:9/never-reached")
        .expect_err("unquotable");
    assert!(matches!(error, Error::TokenUnquotable), "{error}");
}

#[test]
fn a_token_line_is_quoted_once_and_never_split_into_two_headers() {
    let client = super::Client::new(&planed(), "abc123".to_owned());
    assert_eq!(
        client.header().expect("quotable"),
        "header = \"X-Api-Key: abc123\"\n"
    );
    let empty = super::Client::new(&planed(), String::new());
    assert!(matches!(empty.header(), Err(Error::TokenMissing(_))));
}

#[test]
fn a_status_maps_to_a_state_group_and_at_most_one_comment() {
    let task =
        |status: crate::queue::Status, pr: Option<&str>, branch: Option<&str>| crate::queue::Task {
            id: "PROJ-118".to_owned(),
            path: std::path::PathBuf::from("PROJ-118.md"),
            title: "t".to_owned(),
            status,
            run: None,
            branch: branch.map(str::to_owned),
            pr: pr.map(str::to_owned),
            body: GOOD_BODY.to_owned(),
            goal: Some("g".to_owned()),
            done_when: Some("d".to_owned()),
            verify: None,
            refusals: Vec::new(),
        };
    use crate::queue::Status;

    // Where pull found it, and where a refusal leaves it: nothing to move.
    assert!(intent(&task(Status::Pending, None, None)).is_none());
    assert!(intent(&task(Status::Unknown("blocked".to_owned()), None, None)).is_none());

    let running = intent(&task(Status::Running, None, None)).expect("running");
    assert_eq!(running.group, "started");
    assert_eq!(running.comment, None, "a start is not worth a comment");

    let done = intent(&task(
        Status::Done,
        Some("https://x/1"),
        Some("factory/PROJ-118"),
    ))
    .expect("done");
    assert_eq!(done.group, "completed");
    assert_eq!(
        done.comment.as_deref(),
        Some("swfactory opened a pull request: https://x/1")
    );
    let done_no_pr = intent(&task(Status::Done, None, None)).expect("done");
    assert_eq!(
        done_no_pr.comment.as_deref(),
        Some("swfactory finished this work item.")
    );

    let failed = intent(&task(Status::Failed, None, Some("factory/PROJ-118-2"))).expect("failed");
    assert_eq!(failed.group, "unstarted");
    assert_eq!(
        failed.comment.as_deref(),
        Some(
            "swfactory could not finish this work item; the attempt was kept on branch \
             factory/PROJ-118-2."
        )
    );
    let failed_no_branch = intent(&task(Status::Failed, None, None)).expect("failed");
    assert_eq!(
        failed_no_branch.comment.as_deref(),
        Some("swfactory could not finish this work item.")
    );
}

fn states_of(entries: &[(&str, &str, &str)]) -> Vec<State> {
    entries
        .iter()
        .map(|(id, name, group)| State {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            group: (*group).to_owned(),
        })
        .collect()
}

#[test]
fn one_state_per_group_is_found_without_asking_anyone() {
    let states = states_of(&[
        ("s-1", "Backlog", "backlog"),
        ("s-2", "Todo", "unstarted"),
        ("s-3", "In Progress", "started"),
        ("s-4", "Done", "completed"),
    ]);
    assert_eq!(state_in(&states, "completed").expect("one").name, "Done");
    assert_eq!(state_in(&states, "unstarted").expect("one").name, "Todo");
    assert_eq!(
        state_in(&states, "started").expect("one").name,
        "In Progress"
    );
}

#[test]
fn an_empty_or_ambiguous_group_is_refused_with_its_reason() {
    let states = states_of(&[
        ("s-1", "Todo", "unstarted"),
        ("s-2", "Inbox", "unstarted"),
        ("s-3", "Doing", "started"),
    ]);

    let error = state_in(&states, "unstarted").expect_err("ambiguous");
    assert_eq!(
        error.to_string(),
        "cannot move a task on the board: the \"unstarted\" group holds \"Todo\" and \"Inbox\"; \
         swfactory will not guess which one"
    );

    let error = state_in(&states, "completed").expect_err("missing");
    assert_eq!(
        error.to_string(),
        "cannot move a task on the board: no state is in the \"completed\" group"
    );
}

#[test]
fn a_push_report_counts_the_items_a_person_has_to_look_at() {
    assert_eq!(PushReport::default().summary(), "the queue is empty");
    assert_eq!(PushReport::default().code(), 0);
    let report = PushReport {
        moved: 2,
        unchanged: 1,
        missing: 1,
        skipped: 3,
    };
    assert_eq!(
        report.summary(),
        "2 moved, 1 already right, 1 with no work item, 3 skipped"
    );
    assert_eq!(report.code(), 1);
}

#[test]
fn a_string_is_written_as_json_so_a_branch_or_a_url_cannot_break_the_body() {
    let text = "a \"b\" \\c\n\td\u{1}";
    assert_eq!(json::quote(text), "\"a \\\"b\\\" \\\\c\\n\\td\\u0001\"");
    // And the reader agrees with the writer, which is the property that matters.
    assert_eq!(parsed(&json::quote(text)).as_str(), Some(text));
}

#[test]
fn a_comment_is_one_html_paragraph_so_no_branch_name_can_inject_a_tag() {
    assert_eq!(
        html::paragraph("branch <factory/PROJ-118> & co"),
        "<p>branch &lt;factory/PROJ-118&gt; &amp; co</p>"
    );
}

#[test]
fn push_without_a_plane_table_says_so_before_reading_the_queue() {
    let root = temp("push-no-table");
    let error = super::push(
        &root,
        &config_with("https://api.plane.so", None),
        &mut Vec::new(),
    )
    .expect_err("no table");
    assert!(matches!(error, Error::NoTable), "{error}");
    let _ = std::fs::remove_dir_all(&root);
}
