---
id: swfactory-worktree
type: module-design
title: worktree module
status: active
parent: swfactory-architecture
---

# worktree module

Owns every `git` command the factory runs: resolving the base commit, creating and retiring a task's worktree and branch, and serializing those calls. It is the only module that mutates a repository, and it also exports the commit step `publish` uses — one git mutex, one place where index locks can contend.

## Boundary

- **Allowed:** `node:child_process` to run `git`, and `node:fs`/`node:path` for the worktree directory.
- **Forbidden:** `gh`, the agent command, task files, and the other modules. It knows a task by id and a base by commit sha, nothing more.
- **It never touches the main working tree.** No `checkout`, `reset`, `stash`, `clean`, or `add` outside a worktree. Fetching is the one operation on the main checkout's refs, and it moves nothing the user is working on.

## Base resolution

Once per run, before any task starts:

1. `git fetch <remote> <base_branch>`.
2. Resolve `origin/<base_branch>` (the configured remote, `origin` by default) to a sha.
3. That sha is pinned for the run and every task branches from it.

One base per run, not per task, so a run's PRs never disagree about where they started and a mid-run fetch can't move the ground under a queue. A fetch that fails — no network, no such remote, no such branch — aborts the run before any task is claimed, with the git error verbatim. Proceeding on a stale local base is the failure this design exists to prevent, so it is never the fallback.

## Branch names

`factory/<task-id>`, and on each retry `factory/<task-id>-2`, `-3`, … The attempt number is the lowest suffix whose branch does not already exist locally *and* whose remote counterpart does not exist.

Fresh names are not cosmetic: an earlier attempt's branch was pushed, a pull request may be open against it, and the factory never force-pushes (architecture invariant 3). Reusing the name would either need a force-push or be rejected as non-fast-forward on the second push, so the retry gets a new name and a new PR, and the superseded PR is closed by the user.

## Lifecycle

| Call | Effect |
| --- | --- |
| `prepareBase(remote, baseBranch)` | Fetch and resolve; returns the pinned sha. Called once per run. |
| `ensureIgnored()` | Guarantees `.swfactory/worktrees/`, `reports/` and `logs/` are ignored, appending the missing lines to `.gitignore`. Called once per run, before `prepareBase`. |
| `create(taskId, baseSha)` | `git worktree add .swfactory/worktrees/<task-id> -b factory/<task-id>-<attempt> <baseSha>`; returns the worktree path and branch. |
| `commit(worktree, message)` | Stage everything in that worktree and commit. Returns the commit sha; the only commit path in the codebase. |
| `remove(worktree, {keepBranch})` | `git worktree remove --force`, then delete the local branch unless it was pushed or `keepBranch` is set (a failed task keeps its branch — its edits were never pushed and would otherwise be lost). |
| `push(branch)` | `git push -u origin <branch>`. Never forced; a rejection is returned as-is. |
| `hasChanges(worktree)` | `git status --porcelain` → boolean. The run's only view of "did the agent change anything", used to fail an empty task before verification. |
| `pushedBranches()` | Local branches with an upstream, used to decide attempt numbers. |

Worktrees live under `.swfactory/worktrees/<task-id>` and are removed on every exit path — success, failure, interruption. Nothing keeps a failed worktree: the report carries the diff and the output, so a half-built tree would add disk and a cleanup state without adding evidence.

`.swfactory/worktrees/` must be ignored by git. Rather than refusing to run, `ensureIgnored()` repairs it: a missing entry is appended to `.gitignore` in one atomic write, keeping the file's existing content and line endings and appending a small `.swfactory/` block at the end. It never reorders, deduplicates or reformats what is already there, and it does not commit the change — the diff waits for the user, like every other write outside a worktree. `swfactory init` writes the same block, so most runs find nothing to repair.

The one case it cannot repair is a worktree path that is *already tracked* — force-added or committed by an earlier mistake. `git ls-files` on that path is then non-empty, and `create` fails with the paths it found, because un-tracking someone's committed files is not a decision a queue runner gets to make.

## Serialization

Every call in this module runs through one process-wide mutex held for the duration of the `git` invocation. Concurrent worktree creation, commits and removal in a single repository contend on `index.lock` and fail with an opaque error; serializing them is cheaper than retrying, and the factory's concurrency is over tasks rather than over git. Concurrency is otherwise unaffected: agents and verification commands run outside the mutex, so N tasks still execute in parallel.

## Failure surface

- A `git` non-zero exit is returned with its stderr intact; the module classifies nothing. The run loop decides whether that is a task failure (`create`, `commit`) or a run abort (`prepareBase`).
- `remove` is best-effort and idempotent: a missing worktree or branch is success, because it runs on cleanup paths where the process may already have been interrupted.
- `ensureIgnored` is the only write this module makes outside a worktree, and it is additive: a file it cannot write, or one where a `.swfactory/` path is already tracked, is an error naming the path — never a silent run with worktrees visible to git.
- No partial state is left behind by a failed `create`: a worktree directory and branch created before the failure are removed before the error is returned.

## Testing

Against a temporary repository with a bare remote: base resolution and pinning, the fetch-failure abort, attempt numbering across existing local and remote branches, worktree creation from the pinned sha, cleanup on each exit path, `.gitignore` repair (missing entry, existing entry, trailing-newline preserved, already-tracked path rejected), and — for serialization — two concurrent `create` calls that both succeed where an unserialized run would hit `index.lock`.
