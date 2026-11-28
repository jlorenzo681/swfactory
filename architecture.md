---
id: swfactory-architecture
type: architecture-design
title: swfactory architecture
status: active
parent: swfactory
---

# swfactory architecture

One short-lived process that reads a task queue, drives external agent CLIs through git worktrees, and hands the results to a human as pull requests. Its shape is chosen to keep the whole tool auditable in one sitting (see [swfactory](goal-and-requirements.md)).

## Topology

swfactory is a single command-line process. It owns no service, opens no socket, and exits when the queue is empty. Everything it orchestrates is an external binary the user already has: `git`, `gh`, and whichever agent CLI the configuration names.

```
swfactory run
  ├── reads .swfactory/tasks/*.md            (queue)
  ├── claims pending tasks up to N           (queue)
  ├── git worktree add + branch per task     (worktree)
  ├── spawns the agent command per task      (worker)   → child process, black box
  ├── runs the verification command          (verify)   → child process in the worktree
  ├── commit → push → gh pr create           (publish)  → pull request
  └── on failure: writes a report            (report)
```

Two more commands sit outside that pipeline and touch nothing in it: `swfactory plane pull` mirrors a
Plane project's Todo group into `.swfactory/tasks/`, and `swfactory plane push` moves the board to match
the queue. They are a **source adapter, not a runtime dependency** — `run` does not link to `plane` at
all, so the module graph, rather than discipline, is what guarantees that a Plane outage cannot stop a
drain and that a run needs no network. Because the mirror is a directory of files, every sync is
reviewable in a `git diff` before anything runs, and the board is also the only dashboard there is.

Three external processes, no library bindings: a git library would be a runtime dependency and a second source of truth about the repository; `gh` carries the user's authentication so swfactory stores no tokens. Three third-party crates, each justified by a requirement rather than convenience — a TOML parser that keeps source spans (so an unknown key can be named with its line), a signal handler (the two-`SIGINT` contract is behaviour, and a hand-rolled `sigaction` is unsafe code where a mistake loses work), and `libc` for killing process groups. Only `cli` takes the signal handler: the modules that run a child process poll a cancel flag instead, so there is one place where a signal becomes a decision. Everything else is the standard library: threads for concurrency, hand-written argument parsing, no error framework and no async runtime. `plane` adds no crate either — Plane's JSON is four documented response shapes, so it is read by a hand-written parser, and HTTP is one `curl` process per request, a fourth external binary beside `git`, `gh` and the agent. The token lives in an environment variable the config names, reaches `curl` on stdin rather than `argv`, and is never written anywhere. `cargo build` produces one static binary and `cargo test` runs the suite.

## Task lifecycle

Every task file is a small state machine, stored in its own frontmatter. The `queue` module is the only writer of those files.

```
pending ──claim──▶ running ──verified, PR opened──▶ done
                       │
                       ├──verification red──▶ running (one fix turn)
                       │                          │
                       └──agent or fix failed─────┴──▶ failed  (+ report)
                       │
                       └──process died──▶ pending  (recovered on next run)
```

- **Claim is atomic and happens first.** `pending → running` is written before the worktree exists, so a task can never be started twice, and a crash always leaves evidence of what was in flight.
- **A failed task is parked, not retried.** `failed` tasks are skipped by `swfactory run`; `swfactory run --retry <id>` resets one to `pending`. The queue keeps draining through a failure.
- **A failure parks the attempt, not just the report.** Changes left in a failing worktree are committed as `wip: <task title>` on the task's own branch before the worktree is removed, so the work is inspectable with one `git diff`. A `wip:` commit is never pushed: only verification earns a push.
- **Recovery is a lock, not a journal.** A run holds an advisory exclusive `flock` on `.swfactory/lock` for its whole life, and the kernel drops it when the process dies. That single fact is the whole crash mechanism: a run that holds the lock knows no other run is active, so every task it finds in `running` was abandoned and goes back to `pending`. No pid check, no heartbeat, and no staleness heuristic that lies across containers and pid namespaces. This is the mechanism behind the goal doc's recoverability requirement: an interrupted task is abandoned, not judged, so it gets no report and no `wip:` commit. Its one blind spot is honest: a crash between pushing a branch and recording the PR leaves a pushed branch with no PR on the task, so the retry opens a second pull request and closing the superseded one is a human's call — the same call `publish` already asks for when a retry finds an earlier PR.
- **`status` reads the same files `run` writes** — it holds no state of its own, so it cannot disagree with a running factory.

Status values are exactly `pending`, `running`, `failed`, and `done`. Opening the pull request is the last step inside `running`, not a state of its own — a task that stops before a PR exists can only be `failed` or back to `pending`.

## Invariants

1. **The user's checkout is never touched — except for `.swfactory/tasks/` and one additive `.gitignore` repair.** No commit, checkout, reset, or staging in the main working tree; no writes to source files. The writes are the atomic frontmatter transitions on task files (write temp file, rename) and appending the factory's ignored paths to `.gitignore` when they are missing (never reordering or reformatting what is there, never committing the result). Uncommitted work in the main checkout is irrelevant to the factory, because worktrees are created from the base branch's commit, not from the working tree.
2. **Only verified work reaches a pull request.** Commit, push, and `gh pr create` happen only after the task's verification command exits zero in its worktree.
3. **Nothing is pushed to the base branch, and nothing is force-pushed.** A task owns exactly one branch, `factory/<task-id>`, created from the base branch.
4. **A task's work lives in its worktree or its branch, never in the main checkout.** The worktree is removed on every exit path. A failed attempt survives as a `wip:` commit on an unpushed branch; a successful one as a pushed branch and a pull request.
5. **The worker is opaque.** swfactory hands the task's facts and a worktree to the agent, and reads only the exit code and the worktree's diff — never the agent's prose. This is what keeps it vendor-neutral.
6. **Git mutations are serialized.** Every `git` call goes through one mutex, so a run has at most one `git` in flight. Git already isolates most of this — a worktree carries its own index, and concurrent `worktree add`s were measured to succeed unserialized — so the lock is not a correctness claim about git: it guards the parts git shares (`FETCH_HEAD`, ref updates, `worktree prune`) and makes a failure attributable to the call that caused it rather than to a race. Concurrency is over tasks, not over git — and the same holds for the queue: claiming a task and choosing it are one atomic operation, so two slots never pick the same one.

## Human in the loop

The factory has exactly one checkpoint: the pull request. You write the task file, the run is unattended, and you review the diff afterwards. Nothing in the process waits for a person — no plan approval, no approve-before-push, no mid-task question channel.

This is a deliberate boundary, not a gap. A pause would force swfactory to hold a resumable session (kept worktrees, an unanswered-question state, a way to reattach a terminal) which is a daemon by another name, and would make `swfactory run` useless as a thing you start and leave. The failure path is the answer to uncertainty instead: when the agent cannot do the task, the task parks with a report and you decide after the fact.

## Modules

Single crate, one binary. Each module is a directory `src/<name>/` holding a `mod.rs` and its own `SPEC.md`; `src/main.rs` is the only executable and does nothing but call `cli::main` and set the exit code, so argument parsing has exactly one home. A module's unit tests live inline in it as `#[cfg(test)] mod tests`, and behaviour that crosses modules lives in `tests/` as integration tests driving the compiled binary — a module is done when its Testing section exists as code. `cargo build` produces the binary and `cargo test` builds and runs both suites; there is no separate transpile step, no bundler, and nothing to install beyond the toolchain.

| Module | Owns | Depends on |
| --- | --- | --- |
| `cli` | Argument surface (`init`, `run`, `status`, `plane pull`, `plane push`), exit codes, signal handling | everything below |
| `config` | Reading, validating and rendering `swfactory.toml` | — |
| `queue` | Task file discovery, parsing, validation, ordering, and every status transition | — |
| `worktree` | `git worktree` lifecycle, branch naming, cleanup, the git mutex, and the repository root | — |
| `exec` | The process harness both children run through: a session of its own, one merged output stream, the timeout, the kill sequence, and the task's log | — |
| `worker` | Prompt file assembly, the command template, and what a turn's outcome means | `exec` |
| `verify` | Running the effective verification command in a worktree, and its log section | `exec` |
| `publish` | Commit, push, `gh pr create` | worktree |
| `report` | Failure reports | — |
| `plane` | Mirroring a Plane project into the queue and back onto the board; the JSON reader and the HTML-to-markdown projection | `config`, `queue` |

`config` is parsed once by `cli` and passed down as a plain value; no module reads files for configuration. `plane` is the one module that is deliberately not on the run path: `cli` calls it for the two `plane` subcommands and nothing calls it during a drain. `worktree` and `publish` share git, `worker` and `verify` share `exec`, and nothing else has edges into another leaf. `exec` exists precisely because of that sharing: the agent and the verification command are the same problem — a process of unknown length that can hang, spray output and leave children behind — so there is one copy of the kill path and one writer of a task's log instead of two that drift. The run loop lives in `cli` and is the only module that knows the whole sequence — it is deliberately the one place to read to understand a run.

This tree, a run's pipeline and a task's lifecycle are drawn in [`docs/`](docs/README.md). The diagrams are orientation aids; this file and the module specs are the record.

## Directories

Every path below is relative to the repository's git toplevel (`git rev-parse --show-toplevel`), so where you happen to run the command does not change what it acts on.

```
.swfactory/
  tasks/<id>.md     committed — the queue, one state machine per file
  worktrees/<id>/   gitignored — one per running task
  prompts/<id>.md   gitignored — the prompt for the last turn
  reports/<id>.md   gitignored — failure reports
  logs/<id>.log     gitignored — agent and verification output, escape sequences removed
  lock              gitignored — the advisory lock held by the run in progress
```

The ignored paths are covered by one block rather than a line per file — `.swfactory/*` with `!.swfactory/tasks/` — so a file added to the directory later cannot silently leak into a commit.

Committing `tasks/` is the point: the backlog and its history live in the repository and travel with it. The rest is disposable and must survive deletion — a report's content is also printed to the terminal at failure time.

## Worker contract

The configuration names a command template; swfactory substitutes two placeholders and spawns it with `sh -c` in the task's worktree:

```toml
base_branch            = "main"
concurrency            = 1
verify                 = "bun test"   # a task's `## Verify` section overrides it
verify_timeout_minutes = 10

[worker]
command         = "claude -p {prompt_file}"   # or codex, pi, your own script
timeout_minutes = 30

[plane]                                       # optional, only for `plane pull`/`plane push`
url       = "https://api.plane.so"            # or your self-hosted instance
workspace = "acme"
project   = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"
token_env = "PLANE_API_KEY"                   # the variable's name, never the token
```

`{prompt_file}` and `{worktree}` are the only substitutions. The prompt itself is composed by [swfactory-worker](src/worker/SPEC.md) from the task's facts, so the statements every agent gets — the worktree it is already in, the command to make pass, and the three things not to do — live in one place rather than in the loop that orchestrates tasks.

The prompt travels as a file rather than as an argument: task bodies are long, and quoting arbitrary markdown through a shell template is a bug factory.

## Configuration

`swfactory.toml` is committed alongside `tasks/`, so a clone knows how to run itself. Nothing a run needs lives in a `[plane]` table, which is why the table is optional and a repository without a board never sees a word about it. `swfactory init` writes it with a detected verify command and a commented worker block; an existing file is never overwritten.

## Concurrency

`init` writes `concurrency = 1` and the config has no defaults, so the serial default is a written value you can see and change rather than an invisible fallback. Parallel tasks are real but collide on ports, dev databases, and CPU, so opting in is the user's decision. The pool is a fixed set of in-flight tasks; a slot frees on completion, failure, or crash.

`SIGINT` stops claiming and lets in-flight tasks finish — verified, committed, PR opened — while a second `SIGINT` aborts them: the task is released to `pending` and its worktree is removed, which is the same end state as a crash plus the next run's recovery. Whatever is running first has its process group killed — `SIGTERM`, ten seconds of grace, then `SIGKILL`, because a stop should not cut a last write in half — and it is the same sequence for an agent and for a verification, since both run through `exec`. The exception is the one step that cannot be interrupted safely: a task already inside `commit`, `push` or `gh pr create` finishes that step first, because killing `git` mid-write leaves an `index.lock` no later run can repair. A third `SIGINT` exits at once, for a `push` stuck on a dead network.
