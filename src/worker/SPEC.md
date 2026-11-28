---
id: swfactory-worker
type: module-design
title: worker module
status: active
parent: swfactory-architecture
---

# worker module

Runs one coding agent, once, over one worktree, and reports only what can be observed from outside: an exit code, a transcript, and whether the tree changed. It is the module that makes swfactory vendor-neutral, and it stays vendor-neutral by refusing to understand any agent.

Running the process is not this module's work: [swfactory-exec](../exec/SPEC.md) holds the session, the merged stream, the timeout and the task log, shared with verification. What is left here is the part that is only true of an agent — the words it is addressed with, and the shell line that reaches it.

## Boundary

- **Allowed:** `std::fs`/`std::path` for the prompt file. No `std::process::Command`, no `libc`: this module never spawns or signals anything itself.
- **Forbidden:** parsing the agent's output for meaning, `git`, task files, and every other module but `exec`. In: command template, the task's facts (id, title, body, verify command, branch), worktree path, timeout, cancel flag, and on the fix turn the previous failure. Out: how the process ended, the tail of its output, log path. Whether the tree changed is deliberately **not** this module's question — the run loop asks the worktree module, which is where all git lives.
- **It never interprets.** No retries inside, no "looks like it gave up" heuristics, no summarising. One invocation, one result — which is exactly what keeps a new agent a configuration line.

## The invocation

The configured command is a shell template, run with `sh -c` **in the task's worktree**:

```toml
[worker]
command         = "claude -p {prompt_file}"    # {prompt_file} and {worktree} are substituted
timeout_minutes = 30
```

- `{prompt_file}` — absolute path to the generated prompt (see below).
- `{worktree}` — absolute path to the worktree; also the working directory of the child.
- The template is user-authored, so it is never shell-escaped; the substitutions are, so a path containing spaces or quotes stays one argument instead of becoming a shell injection. A prompt file whose path is quoted is the adapter author's only footgun left.
- The command inherits the environment with `SWFACTORY_TASK`, `SWFACTORY_WORKTREE` and `SWFACTORY_BRANCH` set, so an adapter script can branch on the task without parsing the prompt. Nothing is stripped and nothing is injected beyond that: the agent uses the user's own credentials, which is the whole security story (architecture, *Credentials*).

`timeout_minutes` bounds **one invocation**, so a task that needs a fix turn can take twice that: the configuration names a timeout for an agent run, and the fix turn is a full run. How the timeout is enforced — `setsid`, the process group, `SIGTERM` before `SIGKILL` — is `exec`'s, and is written down once, there.

## The prompt

Composed here, not by the caller: the run loop hands over facts, and the module decides the words. Otherwise the agent contract would live in the loop that orchestrates tasks, and a fix turn that restated things differently from a first turn would be a second contract. Written per turn at `.swfactory/prompts/<task-id>.md` — outside the worktree, so it can never appear in the diff — and it always contains:

1. the task body verbatim (goal, acceptance criteria, any `## Verify`),
2. the branch name and the worktree path it is already in,
3. the effective verification command, and the instruction to run it and make it pass,
4. **"Do not commit, do not push, do not open a pull request"** — swfactory does that, after it has seen the tree (architecture invariant 2),
5. a statement of the task's diff being the deliverable, so a chat-only answer is visibly not the job.

For the fix turn the same file is rewritten with the failure appended: the command that ran, its exit code, the last 50 lines of its output (cut by `exec::tail_lines`, the same rule as the tail the run loop reports), and a note that the work so far is in the worktree. The task is restated rather than only the error, because an agent that misread the goal is otherwise handed no chance to correct it. There is no session resumption: a fresh invocation is the only form every CLI supports.

## Outcome

`run(request, cancel, sink)` → `exec::Finished { outcome, tail, log }`: `outcome` is `Exited(code)`, `TimedOut`, `Aborted` or `SpawnFailed(message)`, `tail` is the last 50 lines of the turn, and `log` is where the transcript went — all of it `exec`'s vocabulary rather than a second copy of it. `sink` receives every line already prefixed `[<task-id>]`; it is a closure rather than a stream because the reading happens on another thread.

This module reports an exit code, an optional timeout or spawn failure, and the log path. The rows below show how the run loop composes those with the worktree module's view of the tree (`hasChanges`), which is the only place the diff is inspected.

| Observed | Result |
| --- | --- |
| exit 0, empty diff | `no-changes` — failed before verification, as its own reason; there is nothing to keep and nothing to verify |
| exit 0, non-empty diff | `changed` — the run loop verifies it |
| non-zero exit | `agent-failed` — even if the tree happens to pass |
| timeout | `agent-failed (timed out)` — `SIGTERM`, 10 s grace, then `SIGKILL` to the process group |
| aborted by a second `SIGINT` | released to `pending` — the same end state as a crash, so the next run's recovery covers it |
| spawn error | `agent-failed (spawn)` — only `sh` failing to start |

A bad template or a missing agent binary is *not* a spawn error: the shell starts, complains on the stream, and exits 127, and that is what the failure says. Detecting the missing binary before running would mean reading the template's first word and deciding it is a program name, which is the interpretation this module refuses to do.

The empty-diff check is not a formality: an agent that answers in prose leaves a tree identical to the base, verification trivially passes, and the factory would open an empty pull request. That case is a failure here so it can never reach `publish`.

## The log

The fix turn's output appends to the same file the first turn wrote, under a `--- fix turn ---` separator; verification appends to it too, under its own (see [swfactory-verify](../verify/SPEC.md)). One task, one log, whole story. The file, its truncation, its appending and its best-effort failure are `exec`'s mechanics; the separator is this module's word, because which section a turn is, is a fact about agents.

## Testing

A fake agent — a shell script written into a temp repository by the tests — covers everything here, which is the point of the contract: no real agent CLI is involved.

- **Invocation:** the worktree as the working directory, the three `SWFACTORY_*` variables, and a prompt file whose path holds a space and a quote arriving as one argument.
- **Prompt:** the five required sections present, the body verbatim even when it has a `## Verify` of its own, the fix turn naming the command, its code and the last lines of its output, and a fix tail cut to 50 lines.
- **Recording:** the fix turn appending to the same log under `--- fix turn ---`.

How the process ends — exit codes, signals, timeouts, the kill sequence, escape stripping — is tested in `exec`'s own suite rather than twice.
