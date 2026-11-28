---
id: swfactory-queue
type: module-design
title: queue module
status: active
parent: swfactory-architecture
---

# queue module

Owns the backlog: reading task files, deciding what is runnable and in what order, and performing every status transition. It is the only module that writes a task file, which is what lets `swfactory status` and a running `swfactory run` never disagree.

## Boundary

- **Allowed:** `std::fs`, `std::path`, and the advisory lock on `.swfactory/lock` — files on disk are the whole domain.
- **Forbidden:** `std::process::Command`, git, `gh`, and every other module. The queue does not know a worktree, an agent, or a pull request exists; it knows names, statuses, and a branch/PR string it was handed.
- **Direction:** called by the run loop and by `status`. It calls nothing upward, and takes its directory and configuration as parameters rather than reading them.

## The task file

One markdown file per task in `.swfactory/tasks/`, flat (subdirectories are not searched), `*.md` only. The task id is the filename without the extension, so it is also the branch suffix.

```markdown
---
title: add dark mode
status: running
run: 2026-05-04T10:12:03Z/48121
branch: factory/001-add-dark-mode
pr: https://github.com/acme/app/pull/142
---

## Goal

Settings gains a light/dark toggle, persisted per user.

## Done when

- the toggle renders in settings
- the choice survives a reload
```

- `## Goal` and `## Done when` are required, matched as exact level-two headings. A task missing either is **refused**: it is named in a warning, skipped for this run, and the rest of the queue keeps draining. The run's exit code is non-zero — refused tasks are always visible, never silently dropped.
- A section runs to the next `#` or `##` heading. Deeper headings (`###`) belong to the section they sit in, so a `### Notes` under `## Goal` cannot truncate the goal the agent is handed.
- `## Verify` is optional and overrides the configured command for this task (see [swfactory architecture](../../architecture.md)). Its section text *is* the command: a fenced block is unwrapped here, so a ```` ```sh ```` around `cargo test` reaches `verify` as `cargo test` rather than as a syntax error.
- **Known status values** are `pending`, `running`, `done`, `failed`. Any other value — `blocked`, a typo, a status from a newer version — is a **refusal**, like a missing section: never claimed, named in the warning, non-zero exit. Silently reading it as `pending` would start an agent on a task someone deliberately parked, which is the one mistake a status field exists to prevent.
- Ordering is filename order, lexicographically. Zero-prefixed names are the queue order; reordering the backlog is renaming a file. There is no priority field and no timestamp ordering, so the order a reader sees in a directory listing is the order it runs in.

## Creating a file

`swfactory plane pull` writes task files, so the queue needs a way in that is not a transition: a file
that does not exist yet has no state to move from.

- `create(id, title, body)` — refuses `task "<id>" already exists` rather than overwriting, renders a
  bare frontmatter block plus the body, and creates `.swfactory/tasks/` if the repository has never
  held a task. This is what makes a pull safe to run before every drain.
- `replace(id, title, body)` — swaps the title and the body and **keeps the rest of the frontmatter**, so
  `status`, `run`, `branch` and `pr` survive a re-import and a forced re-import of a task in flight does
  not pretend it is pending again.

Both **validate before writing**: the file is rendered, parsed back, and a rendered file that would
carry a refusal is returned as `task "<id>" cannot be created: <message>` with nothing written to disk.
So importability is this module's rule and there is no second parser to drift from it. An empty title
is dropped rather than written, because a blank `title:` in frontmatter would blank the heading and
the commit subject of a task that already had one.

The id rule — letters, digits, `.`, `_`, `-`, and no leading `.` — is public as `is_usable_id`, because
it is also the rule for a filename and for a branch suffix, and [swfactory-plane](../plane/SPEC.md)
sends the same identifier back in a URL. One predicate, so the three cannot disagree about what an
identifier is.

## Frontmatter

A leading `---` line, `key: value` lines, a closing `---` line. Flat, no nesting, no quoting, one line per value — parsed and written by this module, never by a YAML library. The format is deliberately poorer than YAML so that rewriting it can never reformat a file a person hand-edited.

- **Known keys:** `title`, `status`, `run`, `branch`, `pr`. `pr` holds the pull request URL exactly as `gh` printed it — not a number, so `status` never has to reconstruct a repository URL it does not know.
- **Unknown keys are preserved** verbatim and in place. A future field written by a newer swfactory survives a run by an older one.
- **A file with no frontmatter is `pending`.** An opening `---` that is never closed is not frontmatter either: the whole file is body text and stays that way, because a rewrite must never mangle a file this module failed to understand. Writing a bare heading-and-body task file is valid; the first transition adds the block.
- **Writes touch only the frontmatter.** The body is carried through byte for byte, the write is atomic (temp file in the same directory, then rename), and there is exactly one write per transition. The temp file is `<id>.md.tmp`, which `*.md` does not match: a writer killed between write and rename leaves debris that `list()` cannot mistake for a task.

## Transitions

| From | To | When |
| --- | --- | --- |
| `pending` | `running` | Claimed, before a worktree or an agent exists. Sets `run`. |
| `running` | `done` | Verification passed and the PR exists. Sets `branch` and `pr`, clears `run`. |
| `running` | `failed` | Agent failed, fix turn failed, or publish failed. Clears `run`; keeps `branch` when the attempt left commits on it or pushed it. |
| `running` | `pending` | Release: interrupted run, `SIGINT`, or an abandoned claim recovered at the start of a run. Clears `run`. |
| `failed` | `pending` | Only by explicit `swfactory run --retry <id>`. |

The fix turn is not a transition. A task whose verification fails and which gets one more agent run is still the same claim, so `run` keeps the token it was given at claim time: the token marks when the attempt started, not when the agent was last invoked.

`run` is the claim token, `<iso8601>/<pid>`. It is written before any other effect, so a crash always leaves evidence of which task was in flight — the pid is there to be *read by a human* opening the file, not to decide anything. Liveness is the lock: a run holding it knows no other run is active, so a `running` task it finds is abandoned by definition and returns to `pending`. That is why there is no staleness test here to get wrong on a container, a pid namespace, or a recycled pid.

`failed` is a parking state, not a retry queue: `swfactory run` skips it, and only `--retry` brings one back. A retry also clears `branch` and `pr`: the next attempt gets its own branch name, and a stale `pr` would make `status` point at a superseded pull request.

## One process per repository

Claiming is atomic *because* this module holds an advisory exclusive lock on `.swfactory/lock` for the whole run and refuses to start when it is already held. The kernel releases it when the holder dies, so there is no stale lock and nothing to reclaim — the failure mode that needs a heuristic is designed out rather than detected. This is what makes "a task can never start twice" true across two terminals, and it is the queue's job rather than the run loop's, since the queue is the module that could be corrupted by a second writer.

The lock covers processes; `claim_next()`'s mutex covers the tasks inside one. Concurrency above one means several pipelines ask for work at the same moment, and the lock says nothing about two of them in the same process — which is why the transition and the choice of task are one operation rather than two calls a caller could interleave.

The guard is a value, not a convention: `lock(root)` takes it and `Queue::open(root, lock)` consumes it, so a writer cannot exist without one. Reading takes no lock at all — `swfactory status` has to work while a run is in progress.

## What callers get back

Plain data, never file handles or paths to internals:

- `list(root)` → every task, parsed: id, path, title, status, `run` token, branch, pr, the body, the `## Goal` / `## Done when` / `## Verify` sections, and the refusals when invalid. `title` is resolved here — frontmatter `title`, else the body's first `#` heading, else the task id — so the commit subject, the report heading and the terminal line never disagree and no caller re-implements the fallback. A missing task directory is an empty queue, not an error.
- `claim_next()` → **atomically** finds the next `pending` valid task in filename order and marks it `running`, returning it; `None` when the queue is empty. Atomic because concurrency is over tasks: two slots calling it at once must never receive the same task, so the search and the write happen under one in-process mutex. A separate `next()` + `claim()` pair would be exactly that race, so there is no such pair.
- `complete(id, branch, pr)`, `fail(id, branch)`, `release(id)`, `retry(id)` — each returns the task as it now stands, or an error when the task does not exist or is not in the state the transition starts from, so a caller cannot skip a state by accident.
- `recover()` → ids of the `running` tasks it returned to `pending`, called once at the start of a run.
- `create(id, title, body)` and `replace(id, title, body)` → the task as written; see *Creating a file*.
- `Sections::parse(body)` / `section(name)` — public because a source adapter asserts what this module
  will read out of a body it just wrote, instead of owning a copy of the splitter.
- The refusal list lives on each task (`refusals`, and `refusal_message()` for the one-line summary), so nothing has to be collected in parallel with the records.

Callers never open a task file: the body and its sections travel in these records, which is how `worker` gets a prompt to write and `verify` gets its command without either module knowing the format.

`list(root)` is also the whole implementation of `swfactory status`: rendering is the CLI's business, not the queue's.

## Testing

The module is pure over a temp directory: transitions are assertions on file content, including body-preservation, unknown-key survival and their position across a transition, unknown-status refusal, the title fallbacks, section boundaries around a nested `###`, fence unwrapping, atomicity under a simulated crash (the partial temp file is invisible and recovery reads the real file), lock contention (a second opener is refused and names the holder, and a released one is not), release of an abandoned claim, and — for concurrency — twenty-four `claim_next()` calls in flight returning twenty-four distinct tasks, the same one never twice. Claim tokens are checked against known instants (epoch, a leap day) rather than against the clock.
`create` and `replace` are tested through the file they leave: a created task a drain could claim, an
existing file never overwritten, a body this module would refuse written nowhere and reported with its
own message, an id that could not be a file name (`""`, `../escape`, `a/b`, `.hidden`, `with space`),
and a `replace` that keeps what a run decided (status, branch, pr) while swapping title and body.
