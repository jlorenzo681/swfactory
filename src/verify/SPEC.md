---
id: swfactory-verify
type: module-design
title: verify module
status: active
parent: swfactory-architecture
---

# verify module

Runs the task's verification command and reports one bit: did it exit zero. It is the gate between "an agent wrote something" and "a pull request exists" (architecture invariant 2), and it is deliberately the least clever module in the codebase.

## Boundary

- **Allowed:** `std::process::Command` and `libc` for the process group, `std::fs`/`std::path` for its log.
- **Forbidden:** parsing the output for meaning, choosing a command, `git`, `gh`, the agent, task files, and every other module. In: worktree path, command string, timeout. Out: exit code, timeout flag, the last lines of output, the log path.
- **It does not decide anything.** Whether a red verification earns one fix turn, and what a red one means for the task, belong to the run loop.

## The command

The command arrives already resolved: the run loop picks the task's `## Verify` section if present, otherwise `verify` from `swfactory.toml`, and hands the same string to this module and to `worker`. Precedence is decided in one place for that reason — a prompt telling the agent to run one command while verification runs another is a failure nobody could reproduce.

Whatever arrives is used **verbatim** as a shell script — not its first line, not a bullet list, not re-joined. A task may therefore carry a multi-line check (`bun test src/settings && bun run lint`) without needing a second feature, and there is exactly one rule to remember: what is written there is what runs.

Invoked as `sh -c <command>` with the worktree as the working directory and the user's environment, plus `SWFACTORY_TASK` and `SWFACTORY_WORKTREE`. Output appends to the task's single log, `.swfactory/logs/<task-id>.log`, under a `--- verify ---` separator (see [swfactory-worker](../worker/SPEC.md)) and streams to the terminal with the same `[<task-id>]` prefix as the agent's.

## Outcome

`run({ taskId, worktreePath, command, timeoutMinutes })` → `{ passed, exitCode, timedOut, tail, logPath }`, where `tail` is the last 50 non-empty lines.

| Observed | Result |
| --- | --- |
| exit 0 | `passed` |
| non-zero exit | `failed` with the exit code and the last 50 non-empty lines |
| timeout (`verify_timeout_minutes`, default 10) | `failed (timed out)`; `SIGTERM` to the process group, 10 s grace, then `SIGKILL` |

Exit code is the whole signal. There is no "looks like the tests didn't run" heuristic: a command that finds no tests and exits 0 is a passing verification, and the defence against that is the detected command in `swfactory.toml` being a real test runner, not a parser guessing from output.

## Known limit

Verification is only as good as the command. A project whose test script is `echo ok` passes everything, and swfactory cannot tell — it has no notion of what a test is, and adding one would mean parsing every framework's output. This is stated here so nobody adds a heuristic later believing the module simply forgot one.

## Testing

Fake commands in a temp directory, no real test runner required: exit 0 and exit 1, a command that prints and exits non-zero, timeout with a child that ignores `SIGTERM`, output captured and tailed correctly when it exceeds 50 lines, appending to the attempt's log under its own separator, and a multi-line command containing shell metacharacters running as written rather than being split on whitespace.
