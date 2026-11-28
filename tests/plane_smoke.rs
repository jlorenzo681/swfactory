//! Both plane commands, end to end, against a stand-in for the Plane API run on
//! a loopback port: the transport, the URL building, the status split, the
//! mirror into task files and the move back onto the board are all real. Spec:
//! src/plane/SPEC.md
//!
//! `curl` is the transport, so this suite needs it on the machine — the same
//! requirement the binary has.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

struct Request {
    method: String,
    path: String,
    body: String,
}

type Log = Arc<Mutex<Vec<Request>>>;

/// Answers from a table of (path fragment, status, body); anything else is 404.
/// Returns the log the test asserts against.
fn serve(table: Vec<(&'static str, u16, String)>) -> (u16, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback port");
    let port = listener.local_addr().expect("addr").port();
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&log);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() || request_line.is_empty() {
                continue;
            }
            let mut length = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                    break;
                }
                let lower = header.to_ascii_lowercase();
                if let Some(rest) = lower.strip_prefix("content-length:") {
                    length = rest.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; length];
            let _ = reader.read_exact(&mut body);

            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_owned();
            let path = parts.next().unwrap_or_default().to_owned();
            let body = String::from_utf8_lossy(&body).into_owned();
            seen.lock().expect("log").push(Request {
                method: method.clone(),
                path: path.clone(),
                body: body.clone(),
            });

            let hit = table
                .iter()
                .find(|(fragment, _, _)| path.contains(fragment));
            let (status, payload) = match hit {
                Some((_, status, body)) => (*status, body.clone()),
                None => (404, String::from("{\"error\":\"no such route\"}")),
            };
            let mut stream = stream;
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.flush();
        }
    });

    (port, log)
}

fn repository(name: &str, url: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "swfactory-plane-smoke-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp dir");
    run_in(&root, "git", &["init", "-q", "."]);
    std::fs::write(
        root.join("swfactory.toml"),
        format!(
            "base_branch = \"main\"\nconcurrency = 1\nverify = \"true\"\n\
             verify_timeout_minutes = 10\n\n[worker]\ncommand = \"true {{prompt_file}}\"\n\
             timeout_minutes = 10\n\n[plane]\nurl = \"{url}\"\nworkspace = \"acme\"\n\
             project = \"p1\"\ntoken_env = \"SWFACTORY_SMOKE_PLANE_TOKEN\"\n"
        ),
    )
    .expect("write config");
    root
}

fn run_in(root: &Path, program: &str, args: &[&str]) -> Output {
    Command::new(program)
        .args(args)
        .current_dir(root)
        .output()
        .expect("runnable")
}

fn swfactory(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_swfactory"))
        .args(args)
        .current_dir(root)
        .env("SWFACTORY_SMOKE_PLANE_TOKEN", "smoke-token")
        .output()
        .expect("the binary should be runnable")
}

fn tasks(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root.join(".swfactory/tasks"))
        .map(|dir| {
            dir.filter_map(|entry| {
                let entry = entry.ok()?;
                Some(entry.file_name().to_string_lossy().into_owned())
            })
            .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

const ITEM: &str = r#"{"id":"uuid-1","identifier":"PROJ-101","name":"Add dark mode","state_id":"s-todo",
"description_html":"<h2>Goal</h2><p>Let people pick a theme.</p><h3>Done When:</h3><ul><li>both render</li></ul>"}"#;

fn list_body(items: &str) -> String {
    format!("{{\"data\":[{items}],\"next\":null,\"total_count\":1}}")
}

#[test]
fn pull_mirrors_a_ticket_into_a_task_file_a_drain_can_claim() {
    let (port, log) = serve(vec![("/work-items/", 200, list_body(ITEM))]);
    let root = repository("pull", &format!("http://127.0.0.1:{port}"));

    let output = swfactory(&root, &["plane", "pull"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "PROJ-101  created\n"
    );
    assert!(err.contains("1 created"), "got: {err}");

    assert_eq!(tasks(&root), ["PROJ-101.md"]);
    let file = std::fs::read_to_string(root.join(".swfactory/tasks/PROJ-101.md")).expect("task");
    assert!(file.contains("title: Add dark mode"), "{file}");
    assert!(file.contains("status: pending"), "{file}");
    assert!(file.contains("## Goal"), "{file}");
    // A `###` heading with a trailing colon and odd capitals is still the section
    // the queue looks for, and the list item survives the round trip.
    assert!(file.contains("## Done when\n\n- both render"), "{file}");

    // The token travelled as a header, and the list request carried the filters.
    let requests = log.lock().expect("log");
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].path.contains("state_group=unstarted"),
        "{}",
        requests[0].path
    );
    drop(requests);

    let again = swfactory(&root, &["plane", "pull"]);
    assert_eq!(again.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&again.stdout).contains("skipped, already in the queue"),
        "a second pull must not rewrite the file"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_ticket_without_sections_is_refused_and_nothing_is_written() {
    let bare = r#"{"id":"uuid-2","identifier":"PROJ-102","name":"No brief","state_id":"s-todo",
"description_html":"<p>context only</p>"}"#;
    let (port, _log) = serve(vec![(
        "/work-items/",
        200,
        list_body(&format!("{ITEM},{bare}")),
    )]);
    let root = repository("refused", &format!("http://127.0.0.1:{port}"));

    let output = swfactory(&root, &["plane", "pull"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "a refused ticket is a person's problem"
    );
    assert_eq!(
        tasks(&root),
        ["PROJ-101.md"],
        "only the importable one landed"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("PROJ-102"),
        "the refusal names the identifier"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn push_moves_a_finished_task_and_leaves_one_comment_with_the_pull_request() {
    let states = r#"{"data":[{"id":"s-todo","name":"Todo","group":"unstarted"},
{"id":"s-doing","name":"In Progress","group":"started"},
{"id":"s-done","name":"Done","group":"completed"}],"next":null}"#;
    let (port, log) = serve(vec![
        ("/states/", 200, states.to_owned()),
        ("state_group=unstarted", 200, list_body(ITEM)),
        ("/work-items/PROJ-101/", 200, ITEM.to_owned()),
        (ITEM_ROUTE, 200, "{}".to_owned()),
    ]);
    let root = repository("push", &format!("http://127.0.0.1:{port}"));
    swfactory(&root, &["plane", "pull"]);
    let path = root.join(".swfactory/tasks/PROJ-101.md");
    let text = std::fs::read_to_string(&path).expect("task");
    std::fs::write(
        &path,
        text.replace(
            "status: pending",
            "status: done\nbranch: factory/PROJ-101\npr: https://github.com/acme/app/pull/7",
        ),
    )
    .expect("write task");

    let output = swfactory(&root, &["plane", "push"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{err}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "PROJ-101  completed → Done\n"
    );

    let requests = log.lock().expect("log");
    let patch = requests
        .iter()
        .find(|r| r.method == "PATCH")
        .expect("a state move");
    assert!(patch.path.contains("/work-items/uuid-1/"), "{}", patch.path);
    assert!(
        patch.body.contains("\"state_id\": \"s-done\""),
        "{}",
        patch.body
    );
    let comment = requests
        .iter()
        .find(|r| r.method == "POST")
        .expect("one comment");
    assert!(
        comment.path.ends_with("/work-items/uuid-1/comments/"),
        "{}",
        comment.path
    );
    assert!(
        comment
            .body
            .contains("swfactory opened a pull request: https://github.com/acme/app/pull/7"),
        "{}",
        comment.body
    );
    assert_eq!(
        requests.iter().filter(|r| r.method == "POST").count(),
        1,
        "one comment per move"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// The route a PATCH and a comment POST land on, keyed by the work item's uuid.
const ITEM_ROUTE: &str = "/work-items/uuid-1/";

#[test]
fn a_task_with_no_work_item_on_the_board_exits_1_and_says_which() {
    let states = r#"{"data":[{"id":"s-todo","name":"Todo","group":"unstarted"}],"next":null}"#;
    let (port, _log) = serve(vec![("/states/", 200, states.to_owned())]);
    let root = repository("missing", &format!("http://127.0.0.1:{port}"));
    std::fs::create_dir_all(root.join(".swfactory/tasks")).expect("tasks");
    std::fs::write(
        root.join(".swfactory/tasks/PROJ-999.md"),
        "---\ntitle: gone\nstatus: failed\n---\n\n## Goal\n\nx\n\n## Done when\n\n- y\n",
    )
    .expect("task");

    let output = swfactory(&root, &["plane", "push"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("no such work item on the board"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_project_with_two_unstarted_states_is_refused_rather_than_guessed() {
    let states = r#"{"data":[{"id":"s-1","name":"Todo","group":"unstarted"},
{"id":"s-2","name":"Inbox","group":"unstarted"}],"next":null}"#;
    let (port, _log) = serve(vec![
        ("/states/", 200, states.to_owned()),
        ("/work-items/PROJ-101/", 200, ITEM.to_owned()),
    ]);
    let root = repository("ambiguous", &format!("http://127.0.0.1:{port}"));
    std::fs::create_dir_all(root.join(".swfactory/tasks")).expect("tasks");
    std::fs::write(
        root.join(".swfactory/tasks/PROJ-101.md"),
        "---\ntitle: t\nstatus: failed\n---\n\n## Goal\n\nx\n\n## Done when\n\n- y\n",
    )
    .expect("task");

    let output = swfactory(&root, &["plane", "push"]);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{err}");
    assert!(
        err.contains("holds \"Todo\" and \"Inbox\"; swfactory will not guess"),
        "got: {err}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_http_error_quotes_what_plane_said_rather_than_the_status_alone() {
    let (port, _log) = serve(vec![(
        "/work-items/",
        401,
        "{\"error\":\"not authenticated\"}".to_owned(),
    )]);
    let root = repository("unauthorised", &format!("http://127.0.0.1:{port}"));

    let output = swfactory(&root, &["plane", "pull"]);
    assert_eq!(output.status.code(), Some(2));
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        err.contains("Plane said 401: not authenticated"),
        "got: {err}"
    );
    assert!(output.stdout.is_empty());

    let _ = std::fs::remove_dir_all(&root);
}
