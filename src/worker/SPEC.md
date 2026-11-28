---
id: swfactory-worker
type: module-design
title: worker module
status: active
parent: swfactory-architecture
---

# worker module

Runs one coding agent, once, over one worktree, and reports only what can be observed from outside: an exit code, a transcript, and whether the tree changed. It is the module that makes swfactory vendor-neutral, and it stays vendor-neutral by refusing to understand any agent.

## Boundary

- **Allowed:** `std::process::Command` and `libc` for process groups, `signal-hook` for the timeout, `std::fs`/`std::path` for the prompt file and the log.
- **Forbidden:** parsing the agent's output for meaning, `git`, task files, and every other module. In: command template, prompt file, worktree path, timeout. Out: exit code, timeout or spawn status, log path. Whether the tree changed is deliberately **not** this module's question — the run loop asks the worktree module, which is where all git lives.
- **It never interprets.** No retries inside, no "looks like it gave up" heuristics, no summarising. One invocation, one result — which is exactly what keeps a new agent a configuration line.

## The invocation

The configured command is a shell template, spawned with `sh -c` **in the task's worktree**:

```toml
[worker]
command         = "claude -p {prompt_file}"    # {prompt_file} and {worktree} are substituted
timeout_minutes = 30
```

- `{prompt_file}` — absolute path to the generated prompt (see below).
- `{worktree}` — absolute path to the worktree; also the working directory of the child.
- The template is user-authored, so it is never shell-escaped; the substitutions are. A path containing spaces or quotes must not become a shell injection, and a prompt file whose path is quoted is the adapter author's only footgun left.

The child inherits the environment, with `SWFACTORY_TASK`, `SWFACTORY_WORKTREE`, `SWFACTORY_BRANCH` set, so an adapter script can branch on the task without parsing the prompt. Nothing is stripped and nothing is injected beyond that: the agent uses the user's own credentials, which is the whole security story (architecture, *Credentials*).

## The prompt

Generated per attempt at `.swfactory/prompts/<task-id>.md` — outside the worktree, so it can never appear in the diff — and it always contains:

1. the task body verbatim (goal, acceptance criteria, any `## Verify`),
2. the branch name and the worktree path it is already in,
3. the effective verification command, and the instruction to run it and make it pass,
4. **"Do not commit, do not push, do not open a pull request"** — swfactory does that, after it has seen the tree (architecture invariant 2),
5. a statement of the task's diff being the deliverable, so a chat-only answer is visibly not the job.

For the fix turn the same file is rewritten with the failure appended: the command that ran, its exit code, the last ~50 lines of its output, and a note that the work so far is in the worktree. The task is restated rather than only the error, because an agent that misread the goal is otherwise handed no chance to correct it. There is no session resumption: a fresh invocation is the only form every CLI supports.

## Outcome

`run({ taskId, worktreePath, prompt, command, timeoutMinutes })` → `{ outcome, exitCode, tail, logPath }`.

This module reports an exit code, an optional timeout or spawn failure, and the log path. The rows below show how the run loop composes those with the worktree module's view of the tree (`hasChanges`), which is the only place the diff is inspected.

| Observed | Result |
| --- | --- |
| exit 0, empty diff | `no-changes` — failed before verification, as its own reason; there is nothing to keep and nothing to verify |
| exit 0, non-empty diff | `changed` — the run loop verifies it |
| non-zero exit | `agent-failed` — even if the tree happens to pass |
| timeout | `agent-failed (timed out)` — `SIGTERM`, 10 s grace, then `SIGKILL` to the process group |
| spawn error (bad template, missing binary) | `agent-failed (spawn)` — the message names the template |

The empty-diff check is not a formality: an agent that answers in prose leaves a tree identical to the base, verification trivially passes, and the factory would open an empty pull request. That case is a failure here so it can never reach `publish`.

## Streaming and logs

The child's stdout and stderr are read line by line, written to `.swfactory/logs/<task-id>.log` verbatim, and re-emitted to the terminal prefixed with `[<task-id>]`. Every line goes to both wherever it came from, so a quiet terminal is never a quiet log.

- The prefix is always present, even at concurrency 1, so a copied terminal transcript is still attributable to a task.
- ANSI colour is stripped for the log and kept for the terminal.
- The log is truncated fresh per attempt, and the fix turn appends under a `--- fix turn ---` separator; verification appends to the same file under its own separator (see [swfactory-verify](../verify/SPEC.md)). One task, one log, whole story.
- Streaming is best-effort and must never be able to stall a task: if the write to disk fails, the run warns once and continues.

## Testing

A fake agent (a tiny script that reads its arguments, writes files, prints, and exits with a chosen code) covers: template substitution with spaces and quotes in paths, empty diff vs changed tree, non-zero exit, timeout kill including a child that ignores `SIGTERM`, spawn failure, log writing and prefixing, and the fix-turn prompt containing the previous failure. No real agent CLI is required to test this module — that is the point of the contract.
