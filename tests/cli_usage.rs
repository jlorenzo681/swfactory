// Proves the wiring rather than the behaviour: the binary runs, stderr carries
// the message and stdout stays empty. Behaviour of each command is tested as
// each command lands. Spec: src/cli/SPEC.md
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_swfactory"))
        .args(args)
        .output()
        .expect("the binary should be runnable")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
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
    let output = run(&["status"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(stderr(&output).contains("swfactory status: not implemented yet"));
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
