---
id: swfactory-plane
type: module-design
title: plane module
status: active
parent: swfactory-architecture
depends-on: [swfactory-config, swfactory-queue]
---

# plane module

Mirrors a Plane project into the task queue and the queue back onto the board. It exists because a
team that plans in Plane should not retype its tickets as markdown, and should not copy pull request
links back by hand.

It is a **source adapter, not a runtime dependency**: `cli` calls it, and `run` never does, so a Plane
outage cannot stop a drain and `run` cannot acquire a network edge by accident. Because the mirror is
a directory of files, every sync is visible in a `git diff` before anything is run.

## Boundary

- **Allowed:** `std::process::Command` for `curl` — a fourth external binary beside `git`, `gh` and
  the agent, all of them tools the user already has — plus `config` and `queue`. Its own three
  submodules split the work: `client` speaks HTTP through `curl`, `json` reads responses, `html`
  projects a ticket description into markdown.
- **Forbidden:** writing a task file itself. `pull` builds a body and hands it to
  `queue::create`/`replace`; `push` only reads `queue::list`. The queue stays the single writer, so
  importability is the queue's own rule instead of a second parser that drifts from it.
- **Forbidden:** git, `gh`, the configuration file, and any state of its own. There is no cache, no
  marker file and no record of what was already synchronised: `push` decides from the board itself.
- **No crate was added.** The wire format is four documented response shapes, so the JSON reader is
  hand-written in `src/plane/json.rs` with a strict parser, a depth cap and the same unit-test
  treatment as the queue's frontmatter.

## `pull`

`swfactory plane pull [--force <task-id>]` turns every work item in the project's `unstarted` group —
`Todo` in a default project — into `.swfactory/tasks/<identifier>.md`, in `sequence_id` order, holding
`status: pending`. From then on `swfactory run` drains it with no network at all.

- **The identifier is the task id.** `PROJ-118.md`, id `PROJ-118`, branch `factory/PROJ-118`. No case
  mapping and no side-channel field. The consequence is recorded rather than papered over: a drain
  goes in filename order, so `PROJ-100` runs before `PROJ-99`.
- **The description is HTML and has to become markdown.** `html` scans it into blocks — headings,
  paragraphs, list items, `<br>` — decodes named and numeric entities, and re-emits markdown, which
  becomes the task body verbatim. `Goal` and `Done when` are matched as a heading of level 2 or 3, in
  any case, with a trailing colon ignored, so a `### Done When:` counts. Anything else in the
  description is context and travels with the task.
- **A ticket the queue would refuse is written nowhere.** `create` renders the file, parses it back
  and refuses, quoting the queue's message, so nothing half-valid lands in the queue; the item is named
  by identifier and the pull continues. An item with no identifier is refused the same way, because the
  identifier is the whole of the file name.
- **Pulling twice is safe**, which is what makes it runnable before every drain: an identifier that
  already has a file is skipped, so neither a hand edit nor a run's own bookkeeping is overwritten.
  `--force <id>` re-imports exactly one title and body and keeps the frontmatter state (`status`,
  `run`, `branch`, `pr`); forcing an id that is not there yet creates it. Forcing an id the board does
  not have is an error, not a new ticket.
- **Paging is followed, not assumed.** `next` may be an offset or a full URL; a cursor that comes back
  to a page already read is an error, not an endless walk. A list row that omits `description_html`
  costs one extra `GET` for that item rather than an empty body.

The lock is taken before the first file is written and held to the last, so a drain cannot claim a task
that is being rewritten under it. The board is read *before* the lock: a pull is a writer, and what it
holds the lock for is the writing.

## `push`

`swfactory plane push` moves the board to match the queue. It takes no lock and writes nothing in the
repository, so it is safe to run during a drain.

| task status | state group | comment |
| --- | --- | --- |
| `pending` | — | none: this is where `pull` found it |
| `running` | `started` | none |
| `done` | `completed` | `swfactory opened a pull request: <pr>`, or `swfactory finished this work item.` without one |
| `failed` | `unstarted` | `swfactory could not finish this work item; the attempt was kept on branch <branch>.`, or the same sentence without the branch clause |

The project's states are read once, so mapping a group to a state needs no configuration: a project
with one state per group needs no answer from anyone. A group with no state, or with several, is a
**refusal naming the candidates** — a silent wrong move is worse than a task left where it is, and two
unstarted states (`Todo`, `Inbox`) are a real board's normal shape.

A task file the queue itself refuses is **skipped, not mapped**: its own refusal is the answer, and
moving the board on the strength of a file nobody could read would be a lie. An id that is not a usable
file name is counted as missing rather than sent, since Plane cannot be asked about it.

Movement decides the comment: an item already in the target state is left alone and uncounted as a
move, so a second `push` is quiet. This is why no marker file is needed — the board is the record.

## Failure surface

Exit `0` when everything was dealt with, `1` when an individual item could not be dealt with — an
unimportable ticket, a task with no work item on the board — and `2` when the command could not run at
all: no `[plane]` table, an empty token variable, a transport failure, an HTTP status ≥ 400, or a state
group that is empty or ambiguous. The split is per item against the whole command: one bad ticket costs
one line and a `1`, while a group that cannot be mapped stops the push at the first task that would move
— the same problem repeated per item is one error, not a hundred. A queue with nothing to move never
reaches it, which is why a push over an empty queue stays quiet on a board nobody finished setting up.

Two more details make that honest:

- **Plane's own words.** An HTTP body is quoted rather than the status alone — Plane explains itself
  there, and `401` on its own has never told anyone which key was wrong. `curl` is bounded to 10 s to
  connect and 60 s in total, so a board that hangs fails this command rather than hanging it.
- **The token never reaches `argv`.** `swfactory.toml` names the environment variable and the module
  reads it; `curl --config -` receives the `header` line on stdin, so `ps` shows a URL and nothing
  else. A token curl could not quote (a control character, `"`, `\`) is refused before any request.
- **No secret is stored.** Nothing is written to disk by this module at all.

*(Unconfirmed — no live Plane instance has been contacted. The request shapes rest on the published
API documentation and on the stand-in server in `tests/plane_smoke.rs`: that a state is moved with
`PATCH …/work-items/{pk}/` and `{"state_id": …}`, that a comment is `POST …/work-items/{pk}/comments/`
with `{"comment_html": …}`, that a project's states list entries carry `id` and `group`, and that a
self-hosted instance uses the same `/api/v2/` prefix. The first run against a real workspace should
confirm them, and the fake server should follow whatever it teaches rather than the other way round.)*

## Testing

`json` and `html` are pure, so their tests are strings: every escape, a surrogate pair, a 20-digit
number keeping its literal text, byte offsets in eight malformed inputs, the depth cap, and the
heading/entity/whitespace projection cross-checked against `queue::Sections` so the body a pull writes
is one the queue reads back. Import is tested against a temporary repository rather than a fake queue: a
created file a drain can claim, a forced re-import that keeps what a run decided, a refused ticket that
leaves nothing on disk. `push`'s decisions are tested without a network by calling `intent()` and
`state_in()` directly — each status, an empty group, an ambiguous one — and the front door
(`NoTable`, a missing token, an unquotable one) is exercised by calling `pull`/`push` and expecting a
failure before any request. `tests/plane_smoke.rs` then runs both commands from the compiled binary
against a stand-in Plane on a loopback port written in the standard library: the token header, the
paging filter, the refusal of an unimportable ticket, the PATCH and the single comment, an ambiguous
group's refusal, and a 401 quoted from its body. `curl` is the transport, so that suite needs it on the
machine — the same requirement the binary has.
