---
id: swfactory-worktree
type: module-design
title: worktree module
status: active
parent: swfactory-architecture
---

# worktree module

Owns every `git` command the factory runs: resolving the base commit, creating and retiring a task's worktree and branch, and serializing those calls. It is the only module that mutates a repository, and it also exports the commit and diff steps `publish` and `report` use. Every `git` call it makes goes through one mutex.

## Boundary

- **Allowed:** `std::process::Command` to run `git`, and `std::fs`/`std::path` for the worktree directory.
- **Forbidden:** `gh`, the agent command, task files, and the other modules. It knows a task by id and a base by commit sha, nothing more.
- **It never touches the main working tree.** No `checkout`, `reset`, `stash`, `clean`, or `add` outside a worktree. Fetching is the one operation on the main checkout's refs, and it moves nothing the user is working on.

## Base resolution

Once per run, before any task starts:

1. `git fetch origin <base_branch>`.
2. `git rev-parse --verify FETCH_HEAD^{commit}`.
3. That sha is pinned for the run and every task branches from it.

The sha is read from `FETCH_HEAD`, never from `origin/<base_branch>`. What a fetch maps into `refs/remotes/` is the clone's refspec, not git's promise: a `--single-branch` clone, a shallow one, or a hand-edited remote leaves `origin/<base_branch>` stale or absent while the fetch that just ran has the commit. It is verified to be hex before it is pinned, so a resolution that produced a message instead of a sha cannot become a base. `ls-remote` was the alternative and is wrong for the same reason in reverse — it reports the remote without updating anything local.

One base per run, not per task, so a run's PRs never disagree about where they started and a mid-run fetch can't move the ground under a queue. A fetch that fails — no network, no such remote, no such branch — aborts the run before any task is claimed, with the git error verbatim. Proceeding on a stale local base is the failure this design exists to prevent, so it is never the fallback.

The remote is always `origin` and is not a config key. `base_branch` is a bare branch name (`main`, never `origin/main`) because that same value goes to `gh pr create --base`; a second setting to keep in step with the first would only ever be a way to get them out of step.

## Branch names

`factory/<task-id>`, and on each retry `factory/<task-id>-2`, `-3`, … The attempt number is the lowest suffix whose branch exists neither locally nor on the remote. The two are read differently: local branches come from `git for-each-ref refs/heads/factory` on every `create`, because the run itself creates and deletes them as it goes, while the remote's are listed once per run and cached — `git ls-remote --heads origin 'refs/heads/factory/*'`, asked lazily on the first `create`. A run takes minutes and another machine's branches will not appear mid-run, so one listing is the answer for the whole run; `ls-remote` rather than a fetch because what matters is which names are taken, not the objects behind them, and a fetch would write refs this module never reads.

Fresh names are not cosmetic: an earlier attempt's branch was pushed, a pull request may be open against it, and the factory never force-pushes (architecture invariant 3). Reusing the name would either need a force-push or be rejected as non-fast-forward on the second push, so the retry gets a new name and a new PR, and the superseded PR is closed by the user.

## Lifecycle

| Call | Effect |
| --- | --- |
| `repoRoot()` | `git rev-parse --show-toplevel`. The anchor for every path in a run — `.swfactory/`, `swfactory.toml`, `.gitignore` — so running `swfactory status` in a subdirectory acts on the whole repository. Outside a git worktree this is the run's first and cheapest failure. |
| `defaultBranch()` | `git symbolic-ref --short refs/remotes/origin/HEAD`, then — because that answers with the symref's target whether or not the target exists — `git rev-parse --verify --quiet refs/remotes/origin/<branch>`. A dangling `origin/HEAD` therefore falls through to the current branch, and to `main` last. Used by `init` to write `base_branch`; a read only. |
| `prepareBase(baseBranch)` | Fetch and resolve; returns the pinned sha. Called once per run. |
| `ensureIgnored()` | Guarantees the `.swfactory/` paths are ignored, appending the missing block to `.gitignore`. Called once per run, before `prepareBase`. |
| `create(taskId, baseSha)` | Repairs anything a killed run left at the path, then `git worktree add .swfactory/worktrees/<task-id> -b factory/<task-id>-<attempt> <baseSha>`. Returns `{ path, branch, recovered }`. |
| `commit(worktree, message)` | Stage everything in that worktree and commit. Returns the commit sha; the only commit path in the codebase, used both for a verified task's commit and for the `wip:` commit that parks a failure. |
| `diff(branch, baseSha, maxLines)` | `git diff --stat` plus the patch between the base and the branch, cut at `maxLines` (the exported `DIFF_LINES`, 400) with a notice naming the command that shows the rest. The stat is never cut. The only way any caller sees a diff — `report` renders it, it does not obtain it. |
| `remove(worktree, branch, keepBranch)` | `git worktree remove --force`, then `git worktree prune`, then delete the local branch unless `keepBranch` is set. |
| `push(branch)` | `git push --set-upstream origin <branch>`. Never forced; a rejection is returned as-is. |
| `hasChanges(worktree)` | `git status --porcelain` → boolean. The run's only view of "did the agent change anything", used to fail an empty task before verification. |

`remove` takes the branch and a `keepBranch` flag rather than deciding for itself: only the caller knows whether the branch was pushed and whether it is parking a `wip:` attempt whose branch holds the only copy of the edits. Deleting a branch that is already gone is success, because `remove` runs on cleanup paths.

The diff is read from the branch, not from the worktree: a report is read after the worktree is gone, and the branch is what a person can still inspect. The cut is a line count, not a size — a 400-line patch is what a terminal shows without a pager, and the notice names `git diff <base>..<branch>` for the rest.

Worktrees live under `.swfactory/worktrees/<task-id>` and are removed on every exit path — success, failure, interruption. Nothing keeps a failed worktree: a half-built tree adds disk and a cleanup state without adding evidence, because the attempt has already been committed to its branch (below) and the report carries the output.

A worktree a killed process left behind is repaired by the next attempt rather than refused. The path is one directory this module owns and deletes on every other exit path, so a `SIGKILL` should not leave the queue blocked on a `git worktree prune` a person has to look up: `create` removes the tree if git still has it registered, deletes the directory if one survived, prunes, and reports `recovered` so the run can say the edits went with it. Those edits are destroyed on purpose — a half-written tree is not an attempt, and promoting it to a `wip:` commit would give it a branch that also takes the retry's attempt number. The task id is re-checked before it becomes a directory, because this module must not depend on `queue` and a `..` here would put a worktree outside `.swfactory/worktrees/`.

## Parking a failed attempt

The run loop commits whatever a failing worktree still holds — message `wip: <task title>` — before removing it, then calls `remove(worktree, {keepBranch: true})`. Verification never ran green, so the branch is never pushed; it exists so that `git diff <base>...factory/<task-id>` shows the work and `swfactory run --retry` starts from a clean slate instead of from a lost attempt. A task that leaves no changes (`no-changes`, or an agent that only talked) has no commit to keep, and its empty branch is deleted with the worktree.

The commit itself is a plain `commit()`: this module has one commit path, and a `wip:` commit differs from a shipped one only in who pushes it (nobody).

`.swfactory/worktrees/` must be ignored by git. Rather than refusing to run, `ensureIgnored()` repairs it: when git does not ignore the paths, this block is appended to `.gitignore` in one atomic write (a temporary file in the same directory, then a rename), keeping the file's existing content and line endings and adding a newline first if the file did not end with one. The predicate is asked of git — `git check-ignore --quiet` on `worktrees`, `lock` and `prompts` — rather than matched against the file's text, and all three are probed, so a `.gitignore` that covers only some of them is still repaired. The appended block:

```gitignore
.swfactory/*
!.swfactory/tasks/
```

Two lines rather than five: the wildcard covers whatever the directory grows later (`lock`, `prompts/`) and the single negation keeps the queue tracked, which is the one thing that must be committed. A missing `.gitignore` is created. It never reorders, deduplicates or reformats what is already there, and it does not commit the change — the diff waits for the user, like every other write outside a worktree. `swfactory init` writes the same block, so most runs find nothing to repair.

The one case it cannot repair is a `.swfactory/` path outside `tasks/` that is *already tracked* — force-added or committed by an earlier mistake. `git ls-files` on that path is then non-empty, and the run fails naming the paths it found, because un-tracking someone's committed files is not a decision a queue runner gets to make.

## Serialization

Every call in this module runs through one process-wide mutex held for the duration of the `git` invocation, so one `git` runs at a time per process. The mutex is not what makes concurrent tasks safe — git already isolates most of this, and it was measured: with the lock removed, 24 concurrent `create` calls from six threads and eight concurrent fetches all succeeded, because `worktree add` never touches the index and each worktree carries its own. The mutex stays for the parts git does not isolate — `FETCH_HEAD`, the ref updates a fetch and a branch creation share, and `worktree prune`, which can delete another task's registration — and because one `git` at a time makes a failure attributable to the call that produced it instead of to a race. It is poison-proof: a panic inside one `git` call recovers the lock rather than wedging the run. Concurrency is otherwise unaffected: agents and verification commands run outside the mutex, so N tasks still execute in parallel.

## Failure surface

- A `git` non-zero exit is returned with its stderr intact; the module classifies nothing. The run loop decides whether that is a task failure (`create`, `commit`) or a run abort (`prepareBase`).
- `remove` is best-effort and idempotent against git: a missing worktree or branch is success, because it runs on cleanup paths where the process may already have been interrupted. A directory the filesystem will not delete is reported, because silence there would leave a tree the next `create` has to repair again.
- `ensureIgnored` is the only write this module makes outside a worktree, and it is additive: a file it cannot write, or one where a `.swfactory/` path is already tracked, is an error naming the path — never a silent run with worktrees visible to git.
- A task id that could name a directory outside `.swfactory/worktrees/` — empty, `..`, a leading `.`, a slash — is refused before any `git` call.
- No partial state is left behind by a failed `create`: a worktree directory and branch created before the failure are removed before the error is returned.

## Testing

Against a temporary repository with a real bare remote, whose base is advanced from a second clone so "the remote's tip" is a fact rather than the local checkout's `HEAD`: base resolution from `FETCH_HEAD` and pinning across two fetches, the fetch-failure abort, the default branch from `origin/HEAD` and its dangling-target fallback, attempt numbering over local branches, over a branch only the remote has, and over a cached listing (the remote is removed and a second `create` still succeeds), worktree creation at the pinned sha, the killed run's tree repaired and reported, an unregistered directory repaired too, cleanup with and without `keepBranch`, cleanup twice, `has_changes` before and after an edit, `commit` returning the sha it made and failing on a clean tree, the diff of a change, of nothing, and cut at a limit, push reaching the remote and a rejection returned as git said it, and a `.gitignore` repair across missing block, existing block, missing trailing newline, CRLF, an already-ignored path, and an already-tracked path refused by name.

Serialization is tested as a property, not as a lock: 24 concurrent `create` calls from six threads all succeed and leave 24 worktrees and 24 branches. An `index.lock` failure is not reachable here — see Serialization — so a test that claimed to catch one would be testing git's own locks.
