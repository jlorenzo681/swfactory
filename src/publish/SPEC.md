---
id: swfactory-publish
type: module-design
title: publish module
status: active
parent: swfactory-architecture
---

# publish module

Turns a verified worktree into a pull request. Everything irreversible in a run happens here, so its rules are the strictest: no force, no overwrite, no PR without green verification.

## Boundary

- **Allowed:** `worktree` (for `commit`, `push`, and the git mutex), `node:child_process` for `gh`, `node:fs` for a temp body file.
- **Forbidden:** running `git` directly — every git write goes through the worktree module, which owns the repository and the mutex — and task files, the agent, verify, and the queue. It receives a worktree path, a branch, the base branch, and the task's text as plain values.
- **Depends on:** `worktree`.

## Callable

`preflight()` → `commit()` → `push()` → `openPr()`. Four separate calls because the run loop decides when a task is ready to ship: `preflight` runs once per run, the other three once per task, and `openPr` returns the PR URL `queue.complete` records.

## Sequence

1. **Preflight** — once per run, before the first claim but not at startup: `gh --version` and `gh auth status`. Missing CLI or no auth stops the run with exit 2 and the command to run (`gh auth login`), because discovering it after an agent has spent twenty minutes is the worst possible time — and a `run --retry` that finds nothing to drain never needs it.
2. **Commit** — `worktree.commit()` with a message composed here: subject is the task title (frontmatter `title`, else the `#` heading, else the task id); body is one line, `Task: .swfactory/tasks/<task-id>.md`. No generated noise, no attribution trailer — the commit should read like something you would have written. This is the only commit that ships; the `wip:` commit a failed attempt leaves is composed by the run loop and never reaches this module.
3. **Push** — `worktree.push(branch)` → `git push -u origin <branch>`. Never `--force`, never `--force-with-lease` (architecture invariant 3). A non-fast-forward rejection fails the task with git's message: it means a human pushed to that branch name, and that is not the factory's argument to win.
4. **Open** — `gh pr create --base <base_branch> --head <branch> --title <title> --body-file <tmp>`, the body written under `os.tmpdir()` — never inside the worktree, where a stray file could be picked up by a later commit or appear in the task's own diff.

The PR opens **ready for review**, never as a draft. The body is the task's markdown verbatim (goal, acceptance criteria), followed by a short footer:

```markdown
---
Opened by swfactory from `.swfactory/tasks/001-add-dark-mode.md`
Verified with `bun test` — green at <sha>
```

The footer is the provenance: it says a machine wrote this and what was actually checked, so a reviewer knows what the green check does and does not cover.

## Rules

- **A PR exists only for verified work.** `openPr` is unreachable from any path that did not pass `verify`; the module has no "open anyway" call.
- **One branch, one PR.** Attempt branches are unique per attempt (worktree module), so a retry never reuses a PR and never needs to close one — the superseded PR is closed by a human.
- **The body is data, not a template.** It is written to a temp file under `os.tmpdir()` and passed with `--body-file`: task text contains backticks, quotes and `$`, and none of it should pass through a shell. The file is removed whatever `gh` returns.
- **A failure is a task failure, not a run abort.** A rejected push or a `gh` error parks the task with a report; the queue keeps draining.

## Failure surface

| Failure | Result |
| --- | --- |
| `gh` missing or unauthenticated at preflight | run aborts, exit 2, message names the fix |
| commit fails (hooks reject) | task fails; the report carries git's stderr and the kept branch |
| push rejected | task fails; report names the likely cause (someone else pushed) |
| `gh pr create` errors | task fails **after** the branch is pushed — the report says the branch exists and gives the exact `gh` command to run by hand |

That last row is the one that matters in practice: work is never lost because GitHub said no, because the branch is already on the remote and the report carries the command to finish the job.

## Testing

Against a temp repo with a stub `gh` on `PATH`: message composition for each title source, body file contents including markdown full of shell metacharacters, footer with the verify command and sha, push rejection handled as a task failure, `gh` missing handled as preflight abort, `gh` failing after push producing the manual command, and an assertion that no code path reaches `gh pr create` without a prior successful verification.
