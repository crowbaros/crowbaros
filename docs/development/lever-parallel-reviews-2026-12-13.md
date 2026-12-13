# Three reviews through the Crowbar bridge

On December 13, 2026 UTC, Lever at `30a6536fd` ran the
[parallel review](../../lever/README.md#reviews-through-the-crowbar-bridge)
check twice, once with OpenCode 2.4.5 as the parent and once with Codex
CLI 0.177.1. In each run, three independent Codex requests overlapped.
Lever delivered one report to the parent in the order it asked.

## Setup

Bubblewrap gave each run an empty home, a fresh Lever store, a writable
sample project and an isolated network. The installed harnesses used
scripted providers on loopback. There was no sign-in or external request.

The terminal started the parent. Its provider asked for the available
reviewers, submitted three assignments in one `delegate` call and repeated
the call with the same key. Each assignment selected `gpt-6.2-sol` on
the same Codex instance. The three briefs had distinct markers.

## Observations

- The reviewers' provider waited for all three requests before answering
  any. Each contained its own marker and none of the other two, the
  parent question or another reviewer's answer. The requests specified
  `low`, `high` and `xhigh` effort respectively. None offered Crowbar
  tools or native collaboration.
- The provider finished the requests in order 3, 2, 1. The parent received
  the answers as untrusted evidence in order 1, 2, 3. Its scripted
  synthesis appeared once.
- SQLite contained one delivered group, three tasks with distinct child
  threads and one completed `task-result` turn, turn 2 of the parent.
  The repeated submission launched no additional work.
- The Codex parent also read the second answer through `task_result`.
  The result omitted the brief.

## Limits

This checks the installed harnesses against scripted replies. It does
not establish how a hosted Model reviews a change, qualify another
reviewer harness or demonstrate a council of three different providers.
No graphical guest ran. The [socket tests](../../lever/tests/suite/codex/groups.rs)
cover partial failure, refusals, capacity, transaction rollback and Stop.
The [shared account limits](../architecture.md#what-is-not-separated) apply.
