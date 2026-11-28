---
id: swfactory-config
type: module-design
title: config module
status: active
parent: swfactory-architecture
---

# config module

Owns `swfactory.toml`: reading it, validating it, and rendering it. One file format, one owner — the same arrangement `queue` has with task files, and for the same reason: a reader and a writer in two places drift until a file one of them wrote is invalid to the other.

## Boundary

- **Allowed:** `std::fs`/`std::path`, and `toml_edit` — one of the project's three dependencies. It is chosen because it keeps source spans: the messages below name a line for an unknown key and for a syntax error, and a parser that reported only "unknown field" could not.
- **Forbidden:** `git`, `gh`, the agent, task files, and every other module. It never inspects the repository to fill in a value: what the file says is what the run gets. `swfactory init` asks `worktree`/`cli` for the detected values and hands them to `render()`.
- **Read-only at run time.** `load()` reads and validates; nothing in a run writes the file. `render()` exists for `init` and is called by nothing else.

## The file

One file, `swfactory.toml`, at the repository root — and the root is git's own answer (`git rev-parse --show-toplevel`, via `worktree.repoRoot()`), so a run from a subdirectory reads the same file a run from the root does. No directory walk, no `~/.config`, no environment-variable overrides: a run is fully described by the repository it runs in, so a clone reproduces the same behaviour.

```toml
base_branch            = "main"
concurrency            = 2
verify                 = "bun test"
verify_timeout_minutes = 10

[worker]
command         = "claude -p {prompt_file}"
timeout_minutes = 30

[plane]                          # optional: the board this repository mirrors
url       = "https://api.plane.so"
workspace = "acme"
project   = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"
token_env = "PLANE_API_KEY"
```

| Key | Type | Rule |
| --- | --- | --- |
| `base_branch` | string | non-empty, a bare branch name (`main`, never `origin/main` — the remote is `origin` and is not a setting), no leading `-` |
| `concurrency` | integer | ≥ 1; no upper cap, because the safe ceiling depends on the machine and picking one would be a number invented here |
| `verify` | string | non-empty; whitespace alone is not a command; run verbatim as a shell script (see [swfactory-verify](../verify/SPEC.md)) |
| `verify_timeout_minutes` | integer | ≥ 1 |
| `worker.command` | string | non-empty, and must contain `{prompt_file}` or `{worktree}` — a template with neither runs the same command for every task, and the agent would never learn what to do |
| `worker.timeout_minutes` | integer | ≥ 1 |
| `plane.url` | string | `http(s)://`, no whitespace, **no trailing `/`** — request paths are built by appending, so the `//api` a trailing slash produces is refused at load time rather than debugged at request time |
| `plane.workspace` | string | one path segment: the workspace slug as it appears in the API path |
| `plane.project` | string | one path segment: the project id or slug |
| `plane.token_env` | string | an environment-variable name (`[A-Za-z_][A-Za-z0-9_]*`) — the name, never the token: the file is committed, and the standing promise is that swfactory stores no secrets of its own |

**All six top-level keys are required.** There are no defaults: a missing `base_branch` guessed as `main` is wrong in every repo on `master`, and a guessed `concurrency` is a number nobody chose. `swfactory init` writes all six, detecting `base_branch` from `origin/HEAD` and `verify` from the project's own files; where it cannot detect one it writes a commented placeholder, which makes the file invalid on purpose so the first `run` says exactly which line to fill in.

`render()` writes the six keys and then a **commented-out** `[plane]` block, so the board settings are discoverable in the file that would use them without being required by the ones that do not.

The `[plane]` table is **optional as a whole and complete within**: a repository without it gets no missing-key errors, and one with it gets all four at once if any is absent. A `plane` key that is not a table is one problem, not five — the wrong type is reported once and the four missing keys are not piled on top of it.

## Strictness

An unknown key is an **error**, not a warning — including a misspelling (`concurency`), an unknown table (`[workerr]`), and a known key in the wrong place (`command` at the top level). Silently ignoring the first means discovering the wrong concurrency long after the run that used it.

Every validation error is collected and reported at once, each with the file, the line, the key, and what was expected:

```
swfactory.toml: line 3: unknown key "concurency" (did you mean "concurrency"?)
swfactory.toml: line 7: worker.timeout_minutes must be an integer, got string
swfactory.toml: missing required key "base_branch"
```

One run of one command should surface a whole hand-edit, not one line of it.

A suggestion is offered only when it is close: within one edit for a short name, two for a longer one. A bare name also matches a nested key's last segment, which is how a `command` written at the top level points at `worker.command` rather than being merely unknown — while a key with no near neighbour (`colour`) gets no guess at all, because a wrong "did you mean" costs more than none.

A missing file is its own message and its own fix: "no swfactory.toml — run `swfactory init`".

## What callers get back

A plain struct, and the file's names already match the ones Rust wants, so nothing is renamed at this boundary: `Config { base_branch, concurrency, verify, verify_timeout_minutes, worker: Worker { command, timeout_minutes }, plane: Option<Plane> }`, with `Plane { url, workspace, project, token_env }` optional as a whole. It is handed out by value and never mutated, so a run's configuration cannot change under it.

`cli` loads it once at the start of a run and passes it down as a value; no module reads a configuration file, which is what keeps `worktree`, `worker` and `verify` testable without one. A module that does need the board — only [swfactory-plane](../plane/SPEC.md) does — receives it in this value like everything else.

## Failure surface

Every failure is one outcome — exit 2, before anything is claimed: invalid TOML, unknown key, wrong type, missing key, missing file. `load()` returns a single error carrying the collected messages, so `cli` prints them and exits; there is no partial configuration and no degraded run.

## Testing

Table-driven over inline TOML strings: each rule above passing and failing, both spellings of the worker table (`[worker]` and `worker = { … }`), the collected-message error showing every problem from one file in source order followed by the missing keys, the unknown-key suggestion for each of the six keys and the absence of one for an unrelated key, a wrong-type message naming expected and actual, `render()` output re-loading to the same object, a `render()` of a not-detected value producing the commented placeholder that `load()` then rejects, and the `[plane]` table both ways: absent (a valid file, `plane: None`), present and complete, present but incomplete (all four named at once), not a table (one message, no cascade), a trailing slash in `url`, and a `token_env` that is not an environment-variable name.
