---
id: swfactory-exec
type: module-design
title: exec module
status: active
parent: swfactory-architecture
---

# exec module

Runs one external command in a task's worktree and records it. It exists because the two things swfactory runs on a person's behalf — the agent and the verification command — are the same problem: a process of unknown length that can hang, spray output, leave children behind, and must be stoppable. One module means one kill path and one transcript, instead of two copies that drift.

## Boundary

- **Allowed:** `std::process::Command` and `libc` (`setsid`, `dup2`, `kill(-pgid)`), `std::fs`/`std::path` for the task's log. No `signal-hook`: it registers no handler and polls a cancel flag the run loop owns, so a running command is stopped by a boolean rather than by a second handler.
- **Forbidden:** choosing a command, parsing output for meaning, `git`, task files, and every other module. In: a shell script, a working directory, the caller's environment pairs, a timeout, a log section, and a cancel flag. Out: how the command ended, the last lines of its output, and the log path.
- **It renders no verdict.** `Outcome::succeeded()` is "exited zero" and nothing more. What a zero exit means — the task is verified, the agent did the work — is the caller's question, and the two callers answer it differently.

`what` is the one thing that is only a name: a noun phrase ("the agent command") used when a message has to mention the command. It is not a type parameter, because nothing here behaves differently for an agent than for a test runner.

## Running

`sh -c <script>` in the worktree, so a multi-line command is a shell script rather than one argv entry. What is written is what runs; the module never splits, trims or re-quotes it.

- **stdin is `/dev/null`** — an agent CLI that decides to read its prompt from stdin would otherwise wait for a terminal until the timeout.
- **The child is a session leader** (`setsid`), so its pid is also its process group and one `kill` reaches everything it starts.
- **stdout is a pipe, stderr is pointed at it** (`dup2(1, 2)`) after the standard library already aimed stdout at our pipe. Both streams therefore arrive as one sequence in the order they were written. The cost is honest: the module cannot say which stream a line came from, and nothing needs to.
- **The child is polled** (`try_wait` every 50 ms) rather than waited on, because a deadline and a cancel flag are only observable while someone is looking.
- **On exit, whatever is left in the group is `SIGKILL`ed.** A dev server or watcher the agent left behind would otherwise hold the output pipe open and outlive the task. A grandchild that calls `setsid` itself escapes that kill — the one way an invocation can still hang on a pipe nobody will close, and not worth a reader timeout in a tool this size.
- **A stop is gracious.** Timeout or abort sends `SIGTERM` to the group, waits 10 s, then sends `SIGKILL`: a stop should not cut a last write in half. The child is then reaped and the reader joined, so return means the pipe is closed.
- **A signal death is reported the way a shell reports it**, `128 + signal`.
- **`SpawnFailed` means only that `sh` could not start.** A missing binary is the shell's own complaint on the merged stream plus exit 127; detecting it beforehand would mean reading the script's first word and deciding it is a program name, which is interpretation.

## Output

Each line is stripped of escape sequences, prefixed with `[<task-id>]`, written to the task's log, and handed to the caller's sink. The prefix is always present, even at concurrency 1, so a copied terminal transcript is still attributable to a task.

- Escape sequences are removed before either sink: an agent running a colouring tool would otherwise fill the log with `ESC[31m` that no editor or diff can use. A hand-written state machine over CSI, OSC and two-byte escapes, not a regex.
- Lines are decoded leniently (`from_utf8_lossy`). Ending a transcript at the first stray byte would cut off exactly the compiler and progress-bar output a person needs.
- A line longer than any buffer still arrives whole, as does a last line with no newline.
- **Logging is best-effort.** A log that cannot be written warns once through the sink and is forgotten: failing a task over the record of it would trade the work for a note about the work. Streaming must never be able to stall a command.

## The transcript

One file per task, `.swfactory/logs/<task-id>.log`, shared by both agent turns and by verification — so a task is one story rather than three files whose order a person has to reconstruct.

`Section::First` truncates the file; `Section::After(separator)` appends under that separator. The separator's words belong to the caller (`--- fix turn ---`, `--- verify ---`), because which section this is, is the caller's decision. The tail returned is the last 50 lines (`TAIL_LINES`) **of this invocation only**, blanks kept — a traceback's blank lines are part of the shape of the failure. `tail_lines` is exported so a caller cutting text for a prompt cuts it by the same rule.

## Testing

A fake command — a shell script written into a temp repository by the tests — covers everything here, which is the point of the boundary: no real agent CLI or test runner is involved.

- **Streams:** stdout and stderr in the written order in one stream, a final line with no newline, colour codes stripped from both sinks, non-UTF-8 bytes survived, one test per escape-sequence family.
- **Ending:** a timeout on a child that exits on `SIGTERM`; a group that ignores `SIGTERM` reaching `SIGKILL` after the grace period (a test that really spends ten seconds); a cancel flag set from another thread aborting a running command; a leftover background child not holding the invocation open; death by signal as `128 + signal`; a missing binary as the shell's exit 127 with its own message.
- **Recording:** one log per task, the tail as the last 50 lines of a chatty command, a later section appended under its separator with the earlier output intact, and a log that cannot be written warning once while the command carries on.
