---
id: swfactory-report
type: module-design
title: report module
status: active
parent: swfactory-architecture
---

# report module

Writes the one thing a failed run leaves behind. Because every worktree is removed, the report is not a summary of the failure — it is the failure's remaining evidence, and it has to stand on its own without the agent's transcript.

## Boundary

- **Allowed:** `std::fs`/`std::path`. It renders and writes; it runs nothing.
- **Forbidden:** `git`, `gh`, the agent, task files, and every other module. Everything it prints arrives as a plain object: the task, the outcome, the branch, the verify command and its tail, the log path, and the diff stat and patch — fetched by the caller through `worktree.diff()`.
- **Depends on:** nothing. It is a pure function from a result object to a markdown file, which is what makes it testable with a golden file.

## Where it goes

`.swfactory/reports/<task-id>.md`, gitignored, atomic write, overwritten on each attempt. The attempt's branch name is inside the report, so a rewritten report never pretends to describe a different attempt.

It is also printed to the terminal at the moment of failure — the file is for later, the terminal is for now. The end-of-run summary lists report paths for every failed task (see `cli`).

## What a report must answer

The reader is you, ten minutes or ten hours later, in a bad mood. Every report answers these in order:

1. **What happened** — outcome (`agent-failed`, `no-changes`, `verify-failed`, `publish-failed`), the task's duration, and one line of cause.
2. **What the agent tried** — the last 50 lines of verification output (or the agent's, for `agent-failed`), blanks kept as the log keeps them, and the log path for the rest.
3. **Whether the work still exists** — the branch, whether it is kept locally (with its `wip:` commit) or was pushed, and the exact command to look at it (`git diff <base_branch>...factory/001-add-dark-mode`, with the run's real base branch substituted in, not a hardcoded `main`). When the attempt committed nothing there is no branch: the line says `none (nothing to keep)` and the inspect command is dropped rather than pointing at a branch that does not exist.
4. **What is left to do** — one line, chosen by outcome, not generated prose: for `verify-failed`, "the tests fail on this branch; inspect, fix by hand, or rewrite the task"; for `publish-failed`, the exact `gh` command to finish.

```markdown
# 001-add-dark-mode — verify-failed

Ran 12m41s. Verification failed after one fix turn.

- worktree: removed
- branch:   factory/001-add-dark-mode  (kept locally, unpushed, holds a wip commit)
- inspect:  `git diff main...factory/001-add-dark-mode`   (base branch as configured)
- verify:   `bun test` — exit 1
- log:      `.swfactory/logs/001-add-dark-mode.log`

## Verification output (last 50 lines)

theme.test.ts:
  Expected: "dark"
  Received: undefined

## Diff

    3 files changed, 84 insertions(+), 2 deletions(-)

    +export const theme = resolve(prefersDark() ? 'dark' : 'light')
```

## The diff

The patch is rendered as it arrives, cut or whole. The cut is not this module's decision: `worktree.diff()` owns `DIFF_LINES` and emits the truncation notice naming the branch, so the report has no second copy of the number and no second place to fall out of step with the diff a user sees in a terminal. The stat is always complete — beyond the cap, the kept branch holds the rest, which is why a failed attempt is committed before its worktree goes away. A report that silently omitted an 800-line diff would be worse than one that says it did.

With no branch and no diff (`no-changes`, or an agent that never started) the whole `## Diff` section is omitted, not written empty. An empty section reads as "the diff was too big to show", which would be a lie.

## Rules

- **Reports are never committed.** They live in the gitignored `.swfactory/` and contain a transcript that may include file contents and environment strings. The header says so, and `ensureIgnored` guarantees the directory cannot be accidentally staged.
- **No editorialising.** Sections are filled from the result object or omitted; the module never summarises an agent's reasoning, because it cannot read it (architecture invariant 5).
- **A report is written for every failed task, and only for a failed task.** An interrupted one (`SIGINT` abort, crash) returns to `pending` and runs again with a clean worktree, so it has nothing to report: the attempt was abandoned on purpose, not rejected by verification.

## Testing

Golden-file tests per outcome, plus: a truncated patch rendering with the notice it arrived with, an empty diff rendering no Diff section, the inspect command matching the branch that was kept, and the printed terminal form being the same content as the file rather than a second rendering path.
