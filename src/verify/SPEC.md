---
id: swfactory-verify
type: module-design
title: verify module
status: active
parent: swfactory-architecture
---

# verify module

Runs the task's verification command and reports one bit: did it exit zero. It is the gate between "an agent wrote something" and "a pull request exists" (architecture invariant 2), and it is deliberately the least clever module in the codebase.

Everything about *running* a process — the session, the merged stream, the timeout, the kill sequence, the log — is [swfactory-exec](../exec/SPEC.md)'s, shared with the agent. What is left here is the gate: which command, where it runs, and which section of the task's log it fills.

## Boundary

- **Allowed:** `exec`, and `std::path` for the two paths it hands over. No `std::process`, no `libc`, no `std::fs`: this module spawns nothing and writes nothing directly.
- **Forbidden:** parsing the output for meaning, choosing a command, `git`, `gh`, the agent, task files, and every other module but `exec`. In: worktree path, command string, timeout, cancel flag, sink. Out: exit code, timeout flag, the last lines of output, the log path — `exec`'s result, unwrapped.
- **It does not decide anything.** Whether a red verification earns one fix turn, and what a red one means for the task, belong to the run loop. The module has no retry, no fallback command, and no verdict beyond `succeeded()`.

## The command

The command arrives already resolved: the run loop picks the task's `## Verify` section if present, otherwise `verify` from `swfactory.toml`, and hands the same string to this module and to `worker`. Precedence is decided in one place for that reason — a prompt telling the agent to run one command while verification runs another is a failure nobody could reproduce. `config` has no defaults, so `verify_timeout_minutes` is a written value too; this module never invents a fallback for it.

Whatever arrives is used **verbatim** as a shell script — not its first line, not a bullet list, not re-joined. A task may therefore carry a multi-line check (`bun test src/settings && bun run lint`) without needing a second feature, and there is exactly one rule to remember: what is written there is what runs.

It is run as `sh -c <command>` with the worktree as the working directory and the user's environment, plus `SWFACTORY_TASK` and `SWFACTORY_WORKTREE` (the agent gets a third, `SWFACTORY_BRANCH`, which a test command has no use for). Output appends to the task's single log, `.swfactory/logs/<task-id>.log`, under a `--- verify ---` separator and streams to the terminal with the same `[<task-id>]` prefix as the agent's. Because it always appends, a verification that runs on a task no agent has touched opens its log with the heading — one line of noise for a rule with no exception.

## Outcome

`run(request, cancel, sink)` → `exec::Finished { outcome, tail, log }`. `outcome.succeeded()` is what "passed" means here; `outcome.code()` is the exit code when there was one, `tail` is the last 50 lines (blanks kept, so a traceback keeps its shape), and `log` is where the whole record went.

| Observed | Result |
| --- | --- |
| exit 0 | passed |
| non-zero exit | failed, with the exit code and the last 50 lines |
| timeout (`verify_timeout_minutes`) | failed as timed out; `SIGTERM` to the process group, 10 s grace, then `SIGKILL` |
| aborted by a second `SIGINT` | not a verdict: the run loop releases the task to `pending` |

Exit code is the whole signal. There is no "looks like the tests didn't run" heuristic: a command that finds no tests and exits 0 is a passing verification, and the defence against that is the detected command in `swfactory.toml` being a real test runner, not a parser guessing from output.

## Known limit

Verification is only as good as the command. A project whose test script is `echo ok` passes everything, and swfactory cannot tell — it has no notion of what a test is, and adding one would mean parsing every framework's output. This is stated here so nobody adds a heuristic later believing the module simply forgot one.

## Testing

Fake commands in a temp repository, no real test runner required — the suite runs the module through `exec` and checks the gate, not the process harness, which has tests of its own.

- **The verdict:** exit 0; exit 1 with the lines that explain it; an empty tail when the command says nothing, which is not a failure.
- **The command:** a multi-line command with shell metacharacters running as written rather than being split on whitespace.
- **Ending:** a timeout on a command that outlives it.
- **Recording:** the worktree as the working directory with the task in the environment; the output landing in the task's one log under `--- verify ---` with an agent's earlier output intact; the tail as the last 50 lines of a noisy command.
- **A missing test runner** surfacing as the shell's own complaint and exit 127, not a crash.
