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

- **Allowed:** `std::process::Command` and `libc` for process groups, `std::fs`/`std::path` for the prompt file and the log. No `signal-hook`: this module registers no signal handler — it polls a cancel flag the run loop owns, so a running agent is stopped by a boolean rather than by a second handler.
- **Forbidden:** parsing the agent's output for meaning, `git`, task files, and every other module. In: command template, the task's facts (id, title, body, verify command, branch), worktree path, timeout, cancel flag, and on the fix turn the previous failure. Out: how the process ended, the tail of its output, log path. Whether the tree changed is deliberately **not** this module's question — the run loop asks the worktree module, which is where all git lives.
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

It runs with stdin on `/dev/null` — an agent CLI that decides to take its prompt from stdin would otherwise wait for a terminal until the timeout — and in **a session of its own** (`setsid`), so its pid is also its process group and one signal reaches everything it starts. When the agent exits, anything still in that group is killed: a dev server or a watcher it left behind would otherwise hold the output pipe open and outlive the task. A grandchild that calls `setsid` itself escapes that kill — the one way a turn can still hang on a pipe nobody will close, and not worth a timeout on the reader in a tool this size.

`timeout_minutes` bounds **one invocation**, so a task that needs a fix turn can take twice that: the configuration names a timeout for an agent run, and the fix turn is a full run.

## The prompt

Composed here, not by the caller: the run loop hands over facts, and the module decides the words. Otherwise the agent contract would live in the loop that orchestrates tasks, and a fix turn that restated things differently from a first turn would be a second contract. Written per turn at `.swfactory/prompts/<task-id>.md` — outside the worktree, so it can never appear in the diff — and it always contains:

1. the task body verbatim (goal, acceptance criteria, any `## Verify`),
2. the branch name and the worktree path it is already in,
3. the effective verification command, and the instruction to run it and make it pass,
4. **"Do not commit, do not push, do not open a pull request"** — swfactory does that, after it has seen the tree (architecture invariant 2),
5. a statement of the task's diff being the deliverable, so a chat-only answer is visibly not the job.

For the fix turn the same file is rewritten with the failure appended: the command that ran, its exit code, the last ~50 lines of its output, and a note that the work so far is in the worktree. The task is restated rather than only the error, because an agent that misread the goal is otherwise handed no chance to correct it. There is no session resumption: a fresh invocation is the only form every CLI supports.

## Outcome

`run(request, cancel, sink)` → `Run { outcome, tail, log }`: `outcome` is `Exited(code)`, `TimedOut`, `Aborted` or `SpawnFailed(message)`, `tail` is the last 50 lines of the turn, and `log` is where the transcript went. `sink` receives every line already prefixed `[<task-id>]`, so the module decides the prefix and the run loop only prints; it is a closure rather than a stream because the reading happens on its own thread.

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

## Streaming and logs

The child's stderr is pointed at its stdout before it runs, so both streams arrive as **one** sequence, in the order they were written — the module cannot say which stream a line came from, and nothing needs to. Two readers would interleave at a mutex and put the log in a different order from the terminal. Each line goes to the log at `.swfactory/logs/<task-id>.log` and to the sink, and a line longer than any buffer still arrives whole, as does a last line with no newline.

- The prefix is always present, even at concurrency 1, so a copied terminal transcript is still attributable to a task.
- Escape sequences are stripped before either sink: an agent running a colouring tool would otherwise fill the log with `ESC[31m` that no editor or diff can use.
- The log is truncated fresh per attempt, and the fix turn appends under a `--- fix turn ---` separator; verification appends to the same file under its own separator (see [swfactory-verify](../verify/SPEC.md)). One task, one log, whole story.
- Streaming is best-effort and must never be able to stall a task: if the write to disk fails, the run warns once and continues.
- Bytes that are not UTF-8 are decoded leniently. Ending the transcript at the first stray byte would cut off exactly the compiler and progress-bar output a person needs.

## Testing

A fake agent — a shell script written into a temp repository by the tests — covers everything here, which is the point of the contract: no real agent CLI is involved.

- **Invocation:** the worktree as the working directory, the three `SWFACTORY_*` variables, a prompt file whose path holds a space and a quote arriving as one argument, a zero exit, exit 7, death by signal reported as 128 + the signal, a missing binary surfacing as the shell's exit 127 with its own message.
- **Streams:** stdout and stderr in the written order in one stream, a final line with no newline, colour codes stripped from both sinks, non-UTF-8 bytes survived.
- **Ending:** a timeout on a child that exits on `SIGTERM`; a group that ignores `SIGTERM` reaching `SIGKILL` after the grace period; a cancel flag set from another thread aborting a running agent; a leftover background child not holding the turn open.
- **Recording:** one log per task, the tail as the last 50 lines of a chatty agent, a second turn appended under `--- fix turn ---`, and a log that cannot be written warning once while the turn carries on.
- **Prompt:** the five required sections present, the body verbatim even when it has a `## Verify` of its own, and the fix turn naming the command, its code and the last lines of its output.
