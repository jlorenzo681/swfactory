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
