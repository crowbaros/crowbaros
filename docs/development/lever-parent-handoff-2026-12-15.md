# Moving a parent while its children work

On December 15, 2026 UTC, Lever at `1746aeb21` ran the
[parent handoff checks](lever-issues.md#l10-move-a-parent-while-its-children-keep-working).
The parent thread kept its children through a change of harness. The new
session received their current work after it confirmed compatible access.

## Setup

The [socket tests](../../lever/tests/suite/codex/groups/handoff.rs)
started Lever with temporary stores and scripted Codex and ACP processes.
They used the person and surface sockets, the terminal client and the
Crowbar bridge. The checks compared the messages each process received
with the thread records and the task groups in SQLite.

## Observations

- A parent assigned three reviews. One child was working, one had a
  question and one had answered. A Model change on the same instance
  left them in place. After a move, the first ordinary message carried
  the task and child IDs, purposes, progress, question and available
  answer as untrusted evidence. The group was still `collecting`.
- The person answered in the child that asked and stopped the working
  child. The parent received one `task-result` turn with all three
  outcomes in assignment order. The group became `delivered`.
  A thread could neither choose the destination nor answer a child's
  question on the person's behalf.
- The terminal changed Model, selected another harness, chose access
  and sent a message while a research task ran. Repeating the original
  task key returned the same receipt. The child received its brief once
  and the parent received one report.
- A group that finished during selection waited for the person to
  continue or cancel. Two groups that finished during session startup
  returned after the person's queued message, each in its own turn.
  A pending wait could not start the move.
- The [shared session check](../../lever/tests/suite/thread_moves.rs)
  continued the same OpenCode session across instances. A slash command
  went through alone. The next message carried current progress once
  without repeating the thread history.

## Refusals and recovery

An incompatible mode, a late access change, a different or linked
folder, a helper session, a session owned elsewhere and a rejected
database write all kept the task prompt from the destination. The
bridge also withheld an answer after the project path became a
symbolic link. Long progress, answers and questions were marked as
shortened. The handoff left out briefs, choices and personal follow-ups.

Stop during session startup, mode selection or the final access check
stopped the attached work and suppressed the return. Restart before
confirmation preserved the source session and held the unclaimed
report. Restart after the move kept the destination and the original
parent and child turns. Parent Stop still reached the resumed child.
The [in-process checks](../../lever/tests/in_process/service_in_process/review_returns.rs)
also withheld a claimed report when its receiving session became a
helper. Lever did not replay it.

## Repeating the checks

All 52 handoff and thread move tests and all 19 in-process result
tests passed with these commands from the repository root.

```sh
export RUST_TEST_THREADS=5
cargo build --locked --all-features -p crowbar-lever --examples
cargo test --locked --all-features -p crowbar-lever --test suite -- codex::groups::handoff:: thread_moves::
cargo test --locked --all-features -p crowbar-lever --test in_process -- review_returns::
```

One process-exit wait timed out in the first full run. It passed alone
and in a full rerun with five test threads. All 1,301 Lever tests passed
in that rerun. Formatting, strict Clippy and the 157 `xtask` checks passed.

## Limits

These checks exercised Lever and the adapters with scripted replies.
No live inference, graphical guest or capture ran. They do not establish
how a hosted Model uses the evidence. The
[shared account limits](../architecture.md#what-is-not-separated) apply.
