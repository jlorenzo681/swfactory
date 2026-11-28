---
id: swfactory
type: goal-and-requirements
title: swfactory
status: active
---

# swfactory

A task queue in your repo, drained by coding agents that open pull requests.

## Overview

swfactory is a command-line tool that turns a repository's task queue into pull requests. You write task files under `.swfactory/tasks/`, each carrying a goal and its acceptance criteria. `swfactory run` takes the pending ones, gives each its own git worktree and branch, hands it to whichever coding agent CLI you have configured, verifies the result, and pushes it as a GitHub pull request. `swfactory status` shows where everything stands.

A team that already plans in Plane does not retype its tickets: `swfactory plane pull` turns a project's Todo group into task files, and `swfactory plane push` moves the board to match what happened, so the board is where the work is read without swfactory drawing anything.

It replaces the loop people currently do by hand around a coding agent: create a branch, prompt the agent, run the tests, commit, push, open the PR — one task at a time, with a person as the scheduler.

swfactory is deliberately small. The tool *is* the queue: no daemon, no dashboard, no containers, no service to keep running. Large neighbours exist (see Alternatives Considered) and are the right choice for a team running a pipeline; swfactory is for someone who wants to read the whole thing before letting it touch their repository.

## Problem Statement

A coding agent is genuinely useful, but the work around it is manual and strictly serial. It runs in your working copy, one conversation at a time, and only while you are sitting in front of it. Nothing owns your backlog: nothing queues a task, nothing isolates two tasks from each other, nothing verifies the result before you look, and nothing tells you what happened when a run quietly dies. So agents get used for the task you are on right now, and a backlog of small well-understood tasks — exactly what an agent is best at — stays a list instead of progressing.

Agent CLIs solve the conversation, not the backlog. They have no notion of branches, isolation, verification, or review artifacts, and they have no reason to.

## Target Users

- **The solo developer with a backlog.** Already uses a coding agent CLI daily; has a list of small, well-understood tasks and no interest in driving each one.
- **The small team lead.** Wants routine tasks to progress without a person scheduling each run, while all merges still pass a human review.
- **Not in this build:** teams that need hosted/cloud execution, or who do not use GitHub.

## Jobs to Be Done

- When I have a batch of small backlog tasks, I want to queue them and walk away, so the work happens without me scheduling each one.
- When an unattended run fails, I want a report of what was attempted, so a failure does not cost me a debugging session to reconstruct.
- When a task finishes, I want a pull request I can review, so I keep control of what lands on the main branch.

## Key User Story

Priya has four small tasks: a dark-mode toggle, a 500 on upload, a rename in the settings page, and a flaky test. She writes four task files, runs `swfactory run`, and goes to lunch. She comes back to three pull requests, each with its tests already green, and one failed task with a report saying the flaky test would not reproduce and what the agent tried. She reviews and merges the three, rewrites the fourth task file, and runs again.

## Goals

- **Queue to pull request without a human in the middle.** One `swfactory run` on a queue of five tasks ends with five pull requests or five failure reports, unattended.
- **Every task is verifiable.** A task cannot start without acceptance criteria, and a task cannot open a pull request without its verification passing.
- **Isolation is absolute.** No task's work touches another task's worktree, another task's branch, or the user's own working copy.
- **Vendor-neutral.** swfactory works with any agent CLI that can be driven non-interactively, configured by a command line rather than by code changes.
- **Ten minutes to first pull request.** A new user goes from install to an open pull request in under ten minutes.
- **Readable in one sitting.** The implementation stays small enough to audit before trusting it, and no feature may be added that requires a background daemon or a hosted service.

## Non-Goals

- **Hosted or cloud execution.** swfactory runs on the user's machine, with the user's credentials. There is no server component.
- **Code hosts beyond GitHub.** Other hosts are out of scope for this product build, not merely deferred.
- **A built-in agent.** swfactory never calls a model API itself; it drives an external agent CLI. Owning the edit loop is a different product.
- **A graphical interface.** swfactory draws no view of its own: `swfactory status` prints, and a board it mirrors is that board's interface, not swfactory's.
- **Multi-repo orchestration.** One repository and one configuration per running factory.
- **An always-on service.** swfactory runs when you invoke it and exits when the queue is empty. No daemon, no scheduler, no background process.
- **A post-pull-request pipeline.** No CI watching, no auto-fixing of failures, no handling of review comments, no auto-merge. The pull request is handed to a human and swfactory's job is over.

## Success Conditions

- A five-task queue drains to five pull requests (or reports) in one unattended `swfactory run`.
- Across a twenty-task run, no task modifies another task's worktree or the user's checkout.
- A failed task's report is enough on its own to decide the next move, without re-reading the agent's transcript.
- Install to first pull request takes under ten minutes on a repo with a working test command.

## Capabilities

Each capability exists because a goal above fails without it; nothing else is in the product.

- **`swfactory init`** writes `.swfactory/` and `swfactory.toml` holding the worker command, the test command, the concurrency limit, the base branch, and the timeouts.
- **Task files** are markdown under `.swfactory/tasks/`, one per task, and must contain a `## Goal` and a `## Done when` section. A task missing either is refused with a message naming what is absent.
- **`swfactory run`** drains the pending queue, up to the configured concurrency, and gives each task its own worktree and branch.
- **The worker contract** is prompt in, code out: the task file and the repository go to the configured agent command, and the edits it makes in the worktree are the result.
- **Verification before review.** The configured test command runs in the task's worktree; only a task that passes is committed, pushed, and turned into a pull request.
- **Failure reports.** A task that fails verification, or whose agent fails or times out, becomes `failed` with a report at `.swfactory/reports/<task>.md`, and `swfactory run --retry <id>` puts it back in the queue; the drain itself keeps going.
- **A failed attempt is preserved, never published.** Whatever the agent changed is committed as `wip: <task title>` on the task's branch and left unpushed, so the work can be inspected and no failed task silently disappears.
- **`swfactory status`** prints pending, running, failed, and done tasks with their elapsed time, pull request link, or report path.
- **A board mirror.** `swfactory plane pull` turns every work item in a Plane project's Todo group into a task file, and `swfactory plane push` moves the board to match the queue — finished items to Done with their pull request link, failed ones back to Todo. It is a source adapter, not a dependency: `run` never talks to Plane, so a sync is reviewable as a `git diff` and an outage at the board cannot stop a drain. A ticket is imported only when its description carries the same `Goal` and `Done when` sections a task file does; anything else is reported and left alone.

## Non-Functional Requirements

- **Safety.** swfactory never commits to the base branch and never force-pushes. A task's edits exist only in its own worktree and branch.
- **Credentials.** It uses the user's existing git, `gh`, and agent CLI authentication, and stores no secrets of its own.
- **Recoverability.** A run interrupted mid-task leaves nothing half-committed: the worktree is discarded and the task returns to pending, where the next run picks it up.
- **Portability.** macOS and Linux, as one static binary per target — nothing to install first, and no end-of-life runtime claimed. Building from source needs a Rust toolchain, which is the only version floor in the project.

## Technology

| Aspect | Choice | Rationale |
| --- | --- | --- |
| Language / runtime | Rust, compiled to a static binary | No runtime to install and no version floor for users; three crates chosen against a written-down budget instead of a framework stack. Installs from a release artifact, `cargo install`, or a package manager. |
| Isolation | `git worktree`, one per task | Cheap real isolation with no containers or daemons. |
| Pull requests | `gh` CLI | Uses the user's existing authentication; no app registration or token handling. |
| Configuration | `swfactory.toml` | Hand-editable, reviewable in a diff, and adequate for six settings plus an optional four for the board. |
| Agent integration | A command template, e.g. `claude -p {prompt_file}` | Vendor-neutral by construction: a new agent is a config line, not a code change. |
| Concurrency default | 1, raised in config | Parallel agents can collide on ports and databases, so the default is serial and opting in is the user's decision. |
| Board | Plane's REST v2 API, through `curl` | One adapter rather than an integration platform: the token comes from an environment variable the config names, the JSON is read by hand, and no crate was added for either. |
| Tests | `cargo test`; no test framework | Unit tests live inline beside the code and cross-module behaviour drives the compiled binary against a temporary git repository with a fake agent, and against a stand-in Plane on a loopback port. The standard library is the only test dependency. |

## Alternatives Considered

Reviewed while writing this doc; each solves part of the same problem with a larger surface.

- **[auto-claude](https://github.com/creativoma/auto-claude)** — a bash loop: task files → worktree → verify command → PR. Closest in shape; a script rather than an installable tool, with no concurrency setting and no status view.
- **[shep](https://github.com/shep-ai/shep)** — parallel agent CLIs, each in a worktree, with spec gates, CI watching and draft PRs. Much more product than a four-task backlog needs.
- **[spec-kitty](https://github.com/spec-kitty/spec-kitty)** — a repo-native spec → plan → tasks → review → merge pipeline with its own methodology. Adopting it means adopting the workflow.
- **[optio](https://github.com/niiku/optio)** — tickets from GitHub/Linear/Jira/Notion through to merged PRs, with auto-fix and auto-merge. Team-scale pipeline, not a local queue.
- **[night-orch](https://github.com/shllg/night-orch)** — a self-hosted daemon watching GitHub/Forgejo issues and dispatching worker CLIs. Issue-driven and always-on.
- **[deputy](https://github.com/tonychen15/deputy)** — backlog triage with cross-LLM review and quota-aware failover. An opinionated multi-agent review pipeline.
- **[relay queue](https://relayevals.com/docs/queue)** — backlog to verified branches and PRs, as one part of a larger agent harness.

None of them is a small, readable, install-and-audit queue — which is the only position this doc claims.
