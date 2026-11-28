# swfactory

A task queue in your repo, drained by coding agents that open pull requests.

You write small markdown task files under `.swfactory/tasks/`, each with a goal and its acceptance criteria.
`swfactory run` gives every pending task its own git worktree and branch, hands it to whichever coding agent
CLI you have configured, runs your test command in that worktree, and — only if it passes — commits, pushes,
and opens a pull request.

It does not talk to a model itself. The agent is a command line in a config file, so a new one is a
configuration change rather than a code change.

## Status: not usable yet

This is an early build. The foundations are in; the thing you would actually run is not.

| | |
| --- | --- |
| **Works today** | `swfactory status` prints the queue; `swfactory plane pull` / `plane push` — mirror a Plane project's Todo group into the task queue, and move the board to match what happened |
| **Refuses politely** | `swfactory init` and `run` print `not implemented yet` and exit 2 |
| **Built under them** | `config`, `queue`, `worktree`, `exec`, `worker`, `verify`, `plane` — each with its spec and its tests — 183 tests passing |

There is no release yet: no binaries, no `cargo install`, nothing to download. Everything below describes the
design the code is being built against, not a product you can use this afternoon.

## What a run will do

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

A task that fails verification gets one fix turn with the failure in front of the agent. If that fails too,
the task parks as `failed` with a report, and whatever the agent changed survives as an unpushed `wip:`
commit on its own branch — so nothing it attempted disappears, and nothing unverified reaches a pull request.

## The two files you write

A task is a markdown file named after its id (which is also its branch suffix):

```markdown
---
title: add dark mode
status: pending
---

## Goal

Settings gains a light/dark toggle, persisted per user.

## Done when

- the toggle renders in settings
- the choice survives a reload
```

`status`, and the `run` / `branch` / `pr` fields swfactory fills in, are ordinary frontmatter it rewrites in
place; everything else in the file is yours and stays byte-for-byte. `## Goal` and `## Done when` are the only
required sections, and a task missing either is refused by name.

The configuration is one `swfactory.toml` at the repository root:

```toml
base_branch            = "main"
concurrency            = 1
verify                 = "cargo test"          # a task's `## Verify` section overrides it
verify_timeout_minutes = 10

[worker]
command         = "claude -p {prompt_file}"    # or codex, pi, your own script
timeout_minutes = 30

[plane]                                        # optional, only for plane pull/push
url       = "https://api.plane.so"
workspace = "acme"
project   = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"
token_env = "PLANE_API_KEY"                    # the variable's name, never the token
```

Every key is required — there are no defaults to be surprised by — and an unknown key is an error naming its
line and, when it is close enough to a real one, the key you meant.

## The constraints it is built to keep

These are the point of the project, not implementation details; each is recorded in a spec with its
reasoning.

- **Your checkout is never touched** — beyond `.swfactory/tasks/` and one additive `.gitignore` repair. Every
  task's work lives in its own worktree and branch.
- **Only verified work reaches a pull request.** Commit, push and `gh pr create` happen after your test
  command exits zero, never before.
- **Nothing is force-pushed, and nothing is committed to the base branch.**
- **No secrets.** `gh`, `git` and the agent use your own authentication; swfactory stores nothing, and Plane's
  token travels from an environment variable to `curl` on stdin, never through a file or `argv`.
- **Small enough to audit.** Three third-party crates, each with a written justification: a TOML parser that
  keeps line numbers, a signal handler for the two-`Ctrl-C` contract, and `libc` for process groups. No
  `serde`, no `clap`, no `tokio`, no error framework, no HTTP crate — Plane's JSON and HTML are read by hand
  and HTTP is a `curl` process. One static binary; no daemon, no dashboard, no container.
- **A crash is not a mess.** A run holds an advisory `flock` for its whole life, so an interrupted run leaves
  tasks that the next one knows were abandoned, and returns them to `pending` without judging them.

Not in scope, by decision: hosted or cloud execution, code hosts other than GitHub, a built-in agent, a GUI,
multi-repo orchestration, an always-on service, and anything after the pull request (no CI watching, no
auto-merge).

## Read it before you run it

The design lives in the repository as a spec graph, and the specs — not this README — are the ground truth.

- [goal-and-requirements.md](goal-and-requirements.md) — what it is for, who it is for, what it refuses to be.
- [architecture.md](architecture.md) — topology, invariants, the module graph, on-disk layout, the worker contract.
- Module specs, beside the code they describe: [`cli`](src/cli/SPEC.md) · [`config`](src/config/SPEC.md) ·
  [`queue`](src/queue/SPEC.md) · [`worktree`](src/worktree/SPEC.md) · [`exec`](src/exec/SPEC.md) ·
  [`worker`](src/worker/SPEC.md) · [`verify`](src/verify/SPEC.md) · [`publish`](src/publish/SPEC.md) ·
  [`report`](src/report/SPEC.md) ·
  [`plane`](src/plane/SPEC.md)
- [docs/](docs/README.md) — three diagrams: the spec graph, a run's pipeline, and one task's lifecycle.

## Building

Needs a Rust toolchain, 1.89 or newer (edition 2024) — the only version floor in the project. `git` is needed
to run anything; `gh` for pull requests; `curl` for the Plane adapter.

```sh
cargo build --release      # target/release/swfactory
cargo test                 # ~10 s, no network, no agent CLI required
```

The suite runs against real things rather than mocks where it can: `git` with a bare remote in a temp
repository, shell-script fake agents for the worker, and a stand-in Plane on a loopback port.

Releases are planned as prebuilt binaries for `x86_64`/`aarch64` across Linux (`musl`) and macOS, plus
`cargo install swfactory`. macOS and Linux only.

## License

MIT — see [LICENSE](LICENSE).
