# One task file's lifecycle

Four states, six transitions. Every transition is a frontmatter write on a markdown file — there is no database and no journal, so the file *is* the state machine. [`src/queue/SPEC.md`](../src/queue/SPEC.md) owns the rules.

| State | `status` | `run` | `branch` / `pr` |
| --- | --- | --- | --- |
| pending | absent, or `pending` | absent | from an earlier attempt, or absent |
| running | `running` | `<iso8601>/<pid>` | absent on attempt 1, the previous attempt's on a retry |
| done | `done` | cleared | branch + PR URL |
| failed | `failed` | cleared | kept if the attempt left commits or was pushed |

`done` is terminal — the factory never moves a done task again. `failed` only looks terminal: it is a parking space whose one exit is `swfactory run --retry`. The two edges back to `pending` differ in what they keep: `release` preserves `branch` and `pr` because the attempt was never judged, while `--retry` clears both, since the next attempt gets `factory/<id>-2` and a stale PR would point `status` at a superseded one.

```mermaid
stateDiagram-v2
  direction LR

  state "pending<br/>runnable" as pending
  state "running<br/>claimed" as running
  state "done<br/>PR open" as done
  state "failed<br/>parked, has a report" as failed

  [*] --> pending : created by hand · no frontmatter, or no status key

  pending --> running : queue.claimNext · run: 2026-05-04T10:12:03Z/48121
  running --> running : fix turn · run token replaced, same task
  running --> done : queue.complete · branch and pr set, run cleared
  running --> failed : queue.fail · run cleared, branch kept if it holds commits
  running --> pending : queue.release · interrupted, or stale pid swept at next run
  failed --> pending : swfactory run --retry · branch and pr cleared

  note right of failed
    Parking, not a retry queue.
    A drain skips failed tasks;
    only --retry brings one back,
    and it gets a fresh attempt
    branch factory/id-2.
  end note

  note right of done
    Terminal. The factory never
    moves a done task again —
    reopening one means editing
    or deleting the file.
  end note
```
