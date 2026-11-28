---
id: swfactory-cli
type: module-design
title: cli module
status: active
parent: swfactory-architecture
---

# cli module

The command surface and the run loop. It owns argument parsing, the order in which a run's steps happen, the terminal, and the exit code — and it is the only module that knows the whole sequence (architecture, *Modules*). Reading this file and the four lifecycle calls it makes is enough to understand a run.

## Boundary

- **Allowed:** every other module, `std::env`/`std::process`, and terminal output.
- **Forbidden:** `git`, `gh`, the agent command, task files, and file formats. Every effect is a call into `config`, `queue`, `worktree`, `worker`, `verify`, `publish`, or `report`; if the loop is ever reaching for `std::process::Command` itself, a module is missing something.
- **It holds no state.** The queue's files are the state; the loop keeps only in-memory slots for what is in flight.

## Commands

```
swfactory init         detect a verify command, write swfactory.toml and .swfactory/, repair .gitignore
swfactory run          drain the queue       [--once] [--retry <task-id>]
swfactory status       print the queue       (read-only, always exit 0)
swfactory plane pull   mirror the board's Todo group  [--force <task-id>]
swfactory plane push   move the board to match the queue
```

## `plane pull` and `plane push`

Both are thin: find the repository root, load the config, call
[swfactory-plane](../plane/SPEC.md), print the report's one-line summary to stderr and exit with its
code. All the work — and every decision about the board — belongs to that module; `cli` contributes only
the root and the option parsing (`--force` with no value and an unknown option are both exit 2).

They are **separate commands rather than steps of `run`** on purpose: `run` never links to `plane`, so a
Plane outage cannot stop a drain. A repository with no `[plane]` table gets
`swfactory.toml has no [plane] table, so there is nothing to connect to` and exit 2 — an answer about
this repository, not a broken configuration. Their exit codes are the ones below, read for a sync rather
than for a drain: `0` everything dealt with, `1` something refused or unmatched, `2` nothing attempted.

The root lookup both need belongs to [swfactory-worktree](../worktree/SPEC.md), which owns every `git`
call; `cli` reaches it through `worktree::repoRoot()` and never runs `git` itself.

That is the whole surface. Anything not listed is not a hidden flag: a new command is a product decision, and the goal doc's capabilities are the list.

## `status`

Read-only and always exit 0. It finds the root through `worktree.repoRoot()` — never by running `git` itself — then calls `queue.list(root)` and renders. It loads no config, takes no lock, and needs no `gh`; a repository that has never been initialised is an empty queue, because `queue.list` returns no tasks rather than an error.

One line per task, in `queue.list()` order (filename order), as `id  status  title`. The id and status columns are padded to the widest value in the queue, so a title with spaces always begins in the same column; the title is last because nothing follows it to align. Titles are never truncated. An empty queue prints nothing on stdout: zero lines is the answer, not a header and not a "no tasks" sentence. Status words are not coloured, so a terminal and a pipe see the same bytes. The elapsed time, PR link and report path a reader might want per status are not on this line: `status` renders the records `queue.list()` hands it and reaches into no other module's layout.

Refusals go to stderr, one line each, as `swfactory status: <task-id>: <reason>` — a task with two reasons gets two lines. They never appear on stdout and never change the exit code. A task directory that cannot be read is named on stderr the same way and still exits 0.

`status` takes no options: anything after the command word is exit 2, like `plane push`.

## `init`

Never overwrites: an existing `swfactory.toml` makes it stop with a message and exit 1. Otherwise it writes the file through `config.render()`, creates `.swfactory/tasks/` (with a `.gitkeep`, since git does not track empty directories), and appends the `.swfactory/` ignore block through `worktree.ensureIgnored()`.

Every key is written explicitly, because the config has no defaults: `base_branch` from `worktree.defaultBranch()`, `concurrency = 1` (a decision, not a detection — parallel agents collide on ports and databases), and the two timeouts at 10 and 30. The worker command is written **commented out**: `init` cannot know which agent you have, and every valid config requires one, so the first `run` refuses and names the line to uncomment. It never starts a run, so the exit codes below apply to it only as far as 0 and 1.

The verify command is detected from the project's own files, first match wins: `package.json` script `test`, `bun.lockb`/`bun.lock` → `bun test`, `Cargo.toml` → `cargo test`, `go.mod` → `go test ./...`, `pyproject.toml` → `pytest`. Nothing found writes the setting as a commented placeholder, and the first `run` then refuses with the line to fill in — a wrong guess that silently runs nothing is worse than an obvious hole.

## The run sequence

The order is the contract; each step exists because running it later breaks something.

1. **Root and config.** `worktree.repoRoot()` → `git rev-parse --show-toplevel`; every path in the run is rooted there, so a run from a subdirectory acts on the whole repository, and a directory outside a git worktree is exit **2**. Then `config` validates `<root>/swfactory.toml`. Invalid → exit **2**, naming the file and the key.
2. **Lock.** `queue` takes an advisory exclusive lock on `.swfactory/lock`; already held → exit **2** ("already running"). The kernel drops the lock when the process dies, so there is no stale lock to detect and nothing to reclaim.
3. **Retry, if asked.** `--retry <id>` calls `queue.retry(id)` — `failed → pending` — and nothing else. An unknown or non-failed id → exit 2. It runs *inside* the lock: a retry is a task-file write, and the lock is what makes the queue the single writer.
4. **Ignore repair.** `worktree.ensureIgnored()`.
5. **Base.** `worktree.prepareBase()` → one fetch, one pinned sha. Failure → exit **2** with git's stderr verbatim, before anything is claimed.
6. **Recover.** Every task still in `running` goes back to `pending`. Holding the lock *is* the proof that no other run is active, so nothing is needed beyond the status itself — no pid check, no heartbeat. This is the crash recovery, and it happens after the lock so two runs cannot recover each other's claims.
7. **Drain.** Before the first claim, `publish.preflight()` checks `gh` — not at startup, because a `run --retry` that finds nothing to drain must not need a pull-request tool. Then, while a slot is free, `queue.claimNext()` returns a task already claimed, and the loop runs the task pipeline below. `--once` stops after the first claim.
8. **Summary and exit.** Release the lock, print the summary, exit with the code below.

Nothing is claimed before step 6, so a run never inherits a phantom claim; nothing is fetched after step 5, so every task in a run shares one base.

### Task pipeline

```
queue.claimNext → worktree.create → worker.run → worktree.hasChanges
               → verify.run → [one fix turn: worker.run → verify.run]
               → worktree.commit → publish.push → publish.openPr → queue.complete
               → worktree.remove                        (always, on every path)
```

The effective verification command is resolved **once, here** — the task's `## Verify` section, else `config.verify` — and the same string goes to `worker` (for the prompt) and to `verify`. Neither module decides precedence, so they cannot disagree about what "the tests" means. `worker.run` is handed those facts — never a prompt — and composes the prompt itself; the loop prints the lines the worker gives it and nothing of its own between them.

- `no-changes` or `agent-failed` from the worker, a red verification after the fix turn, or a publish failure → park the attempt, in this order: `worktree.hasChanges` → `worktree.commit('wip: <title>')` → `worktree.diff` → report (written and printed) → `queue.fail` → `worktree.remove(path, branch, keepBranch)`. The diff is taken *after* the commit, which is the only reason it shows anything; with nothing to commit the order collapses to report → `fail` → remove. The slot frees and the queue keeps draining (architecture invariant: a failure never stalls a run).
- `worktree.remove` is in a `finally`, so a throw anywhere still cleans up. The caller states the branch and `keepBranch`, since only it knows whether the branch was pushed; `keepBranch` is set when the branch holds the `wip:` commit or reached the remote. A failure in `remove` itself is logged and does not change the task's outcome.
- The pipelines share exactly two things: the slot counter, and the queue — whose `claimNext()` serializes itself, so two slots never take the same task even at concurrency above one.

## Ctrl-C

The first `SIGINT` stops claiming and lets in-flight tasks finish normally — verified, committed, PR opened — then exits. An agent run costs tokens and time; discarding one to save a few seconds of waiting is a bad trade, and the tasks behind it are not going anywhere.

A second `SIGINT` aborts the in-flight tasks, except the one step it cannot safely interrupt. The agent's and verification's process groups are killed, each affected task is released to `pending`, its worktree is removed, and the run exits 130 — the same end state a crash produces, which is why the recovery in step 6 is enough to cover both. A task already past the agent, inside `commit`, `push` or `gh pr create`, finishes that step first: killing `git` mid-commit leaves an `index.lock` and a repository no later run can repair, and `publish` has no timeout to wait out. A third `SIGINT` exits immediately with 130, leaving whatever git left behind to be cleaned up by hand — the escape hatch for a `push` wedged on a dead network.

## Terminal

Two streams, one rule: **stdout carries the answer, stderr carries the noise.** Task output, progress, warnings and refusals go to stderr; `status` output and the end-of-run summary go to stdout. So `swfactory status | grep done` works without a flag, and `swfactory run > out.txt` captures the result while the agent's transcript stays on screen.

- Task output arrives pre-prefixed from `worker` as `[<task-id>] …`; the loop adds only its own status lines and never interleaves a partial line.
- `status` prints one line per task, in `queue.list()` order: `id  status  title`, with the first two columns padded to the widest value in the queue. Nothing else is on the line (see `status` above); an empty queue prints nothing. Refusals go to stderr, one per line, and never change the exit code.
- `plane pull`/`plane push` print one line per item to stdout (`PROJ-118  created`) and the count to
  stderr, so the per-item answer is pipeable and the summary is not part of it.
- The summary is one block: counts (`done`, `failed`, refused), a line per pull request, and a path per failure report. The refusal list names the file and what was missing.
- Colour is not emitted yet; when it is, it will be used only for status words and disabled when stdout is not a TTY or `NO_COLOR` is set.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Every task that was run ended `done` (or there was nothing to do). |
| `1` | At least one task `failed` **or** at least one task file was refused. The run finished; the work did not all succeed. |
| `2` | Nothing was claimed and no task ran: not in a git repository, bad config, `--retry` of an unknown task, lock held, fetch failed, `gh` missing or unauthenticated. |
| `130` | Interrupted and aborted by a second `SIGINT`. |

`status` always exits 0: it reports state, it does not judge it. It needs no config, no lock and no `gh` — it calls `queue.list()` and renders — and a repository that has never been initialised is an empty queue, not an error. Outside a git worktree there is no root to read and `worktree.repoRoot()` fails; the always-0 promise wins, so `status` prints `swfactory status: not inside a git worktree…; no queue to show` to stderr, leaves stdout empty, and exits **0**. That is the one collision between the two contracts, decided in favour of the pipe: a status that refused would break a script that only wanted to read a queue, and there is no queue to report either way. The only exit 2 left for `status` is argument misuse — it takes no options.

## Testing

End to end against a temporary repository with a fake agent, which is the only way to test the order that matters: config error before lock, lock before retry, retry before fetch, fetch before claim, recovery before claim, a run from a subdirectory acting on the repository root, `--once` stopping after one task, a failing task not stopping the drain, a failed attempt leaving a `wip:` commit on a kept branch, cleanup on every pipeline exit, stdout holding only the summary, first-`SIGINT` letting a task finish, second-`SIGINT` releasing it, and each exit code above. Run with `cargo test`, which builds the binary and drives it.

`status` is tested on its own: table-driven rendering over a temp directory, and the binary driven inside a temp git repository and outside one — the empty queue, all four known statuses, an unknown status (warning on stderr, exit 0), a missing section, and the git-less exit 0.
