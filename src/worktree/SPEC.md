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

- **Allowed:** `std::process::Command` to run `git`, and `std::fs`/`std::path` for the worktree directory.
- **Forbidden:** `gh`, the agent command, task files, and the other modules. It knows a task by id and a base by commit sha, nothing more.
- **It never touches the main working tree.** No `checkout`, `reset`, `stash`, `clean`, or `add` outside a worktree. Fetching is the one operation on the main checkout's refs, and it moves nothing the user is working on.

## Base resolution

Once per run, before any task starts:

1. `git fetch origin <base_branch>`.
2. Resolve `origin/<base_branch>` to a sha.
3. That sha is pinned for the run and every task branches from it.

One base per run, not per task, so a run's PRs never disagree about where they started and a mid-run fetch can't move the ground under a queue. A fetch that fails — no network, no such remote, no such branch — aborts the run before any task is claimed, with the git error verbatim. Proceeding on a stale local base is the failure this design exists to prevent, so it is never the fallback.

The remote is always `origin` and is not a config key. `base_branch` is a bare branch name (`main`, never `origin/main`) because that same value goes to `gh pr create --base`; a second setting to keep in step with the first would only ever be a way to get them out of step.

## Branch names

`factory/<task-id>`, and on each retry `factory/<task-id>-2`, `-3`, … The attempt number is the lowest suffix whose branch does not already exist locally *and* whose remote counterpart does not exist.

Fresh names are not cosmetic: an earlier attempt's branch was pushed, a pull request may be open against it, and the factory never force-pushes (architecture invariant 3). Reusing the name would either need a force-push or be rejected as non-fast-forward on the second push, so the retry gets a new name and a new PR, and the superseded PR is closed by the user.

## Lifecycle

| Call | Effect |
| --- | --- |
| `repoRoot()` | `git rev-parse --show-toplevel`. The anchor for every path in a run — `.swfactory/`, `swfactory.toml`, `.gitignore` — so running `swfactory status` in a subdirectory acts on the whole repository. Outside a git worktree this is the run's first and cheapest failure. |
| `defaultBranch()` | `git symbolic-ref --short refs/remotes/origin/HEAD`, falling back to the current branch, then to `main`; used by `init` to write `base_branch`. A read only — this module still never resolves a base for a run. |
| `prepareBase(baseBranch)` | Fetch and resolve; returns the pinned sha. Called once per run. |
| `ensureIgnored()` | Guarantees the `.swfactory/` paths are ignored, appending the missing block to `.gitignore`. Called once per run, before `prepareBase`. |
| `create(taskId, baseSha)` | `git worktree add .swfactory/worktrees/<task-id> -b factory/<task-id>-<attempt> <baseSha>`; returns the worktree path and branch. |
| `commit(worktree, message)` | Stage everything in that worktree and commit. Returns the commit sha; the only commit path in the codebase, used both for a verified task's commit and for the `wip:` commit that parks a failure. |
| `diff(branch, baseSha, {maxLines})` | `git diff --stat` plus the patch between the base and the branch, truncated at `maxLines` with a notice. The only way any caller sees a diff — the report module renders it, it does not obtain it. |
| `remove(worktree, {keepBranch})` | `git worktree remove --force`, then delete the local branch too, unless it was pushed or `keepBranch` is set — an attempt that left a `wip:` commit is kept, since deleting it would destroy the only copy of the edits. |
| `push(branch)` | `git push -u origin <branch>`. Never forced; a rejection is returned as-is. |
| `hasChanges(worktree)` | `git status --porcelain` → boolean. The run's only view of "did the agent change anything", used to fail an empty task before verification. |
| `pushedBranches()` | Local branches with an upstream, used to decide attempt numbers. |

Worktrees live under `.swfactory/worktrees/<task-id>` and are removed on every exit path — success, failure, interruption. Nothing keeps a failed worktree: a half-built tree adds disk and a cleanup state without adding evidence, because the attempt has already been committed to its branch (below) and the report carries the output.

## Parking a failed attempt

The run loop commits whatever a failing worktree still holds — message `wip: <task title>` — before removing it, then calls `remove(worktree, {keepBranch: true})`. Verification never ran green, so the branch is never pushed; it exists so that `git diff <base>...factory/<task-id>` shows the work and `swfactory run --retry` starts from a clean slate instead of from a lost attempt. A task that leaves no changes (`no-changes`, or an agent that only talked) has no commit to keep, and its empty branch is deleted with the worktree.

The commit itself is a plain `commit()`: this module has one commit path, and a `wip:` commit differs from a shipped one only in who pushes it (nobody).

`.swfactory/worktrees/` must be ignored by git. Rather than refusing to run, `ensureIgnored()` repairs it: a missing entry is appended to `.gitignore` in one atomic write, keeping the file's existing content and line endings and appending this block at the end:

```gitignore
.swfactory/*
!.swfactory/tasks/
```

Two lines rather than five: the wildcard covers whatever the directory grows later (`lock`, `prompts/`) and the single negation keeps the queue tracked, which is the one thing that must be committed. A missing `.gitignore` is created. It never reorders, deduplicates or reformats what is already there, and it does not commit the change — the diff waits for the user, like every other write outside a worktree. `swfactory init` writes the same block, so most runs find nothing to repair.

The one case it cannot repair is a `.swfactory/` path outside `tasks/` that is *already tracked* — force-added or committed by an earlier mistake. `git ls-files` on that path is then non-empty, and the run fails naming the paths it found, because un-tracking someone's committed files is not a decision a queue runner gets to make.

## Serialization

Every call in this module runs through one process-wide mutex held for the duration of the `git` invocation. Concurrent worktree creation, commits and removal in a single repository contend on `index.lock` and fail with an opaque error; serializing them is cheaper than retrying, and the factory's concurrency is over tasks rather than over git. Concurrency is otherwise unaffected: agents and verification commands run outside the mutex, so N tasks still execute in parallel.

## Failure surface

- A `git` non-zero exit is returned with its stderr intact; the module classifies nothing. The run loop decides whether that is a task failure (`create`, `commit`) or a run abort (`prepareBase`).
- `remove` is best-effort and idempotent: a missing worktree or branch is success, because it runs on cleanup paths where the process may already have been interrupted.
- `ensureIgnored` is the only write this module makes outside a worktree, and it is additive: a file it cannot write, or one where a `.swfactory/` path is already tracked, is an error naming the path — never a silent run with worktrees visible to git.
- No partial state is left behind by a failed `create`: a worktree directory and branch created before the failure are removed before the error is returned.

## Testing

Against a temporary repository with a bare remote: base resolution and pinning, the fetch-failure abort, attempt numbering across existing local and remote branches, worktree creation from the pinned sha, cleanup on each exit path with and without `keepBranch`, `.gitignore` block repair (missing block, existing block, trailing-newline preserved, already-tracked path rejected), diff stat and truncation, and — for serialization — two concurrent `create` calls that both succeed where an unserialized run would hit `index.lock`.
