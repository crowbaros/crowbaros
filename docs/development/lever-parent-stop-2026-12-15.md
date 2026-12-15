# Stop and queued input across a parent move

On December 15, 2026 UTC, the [parent move checks](lever-issues.md#l10-move-a-parent-while-its-children-keep-working)
used temporary stores and scripted harnesses. No hosted Model or
graphical guest ran.

## Stop with a queue waiting

The receiving session changed access before the first prompt. The parent
had a message waiting and a group ready to report. Global Stop dropped
the message, notified the subscriber and suppressed the report. Returning
to the original harness sent only the next message. The same check passed
after restarting Lever. A separate run made the queue unreadable. Lever
reported a storage error and refused new input until it could drop the
waiting message.

Stopping a newer parent turn suppressed an earlier group’s report while
two children kept working. After the move, the destination saw progress,
a question and the third child’s answer. It could see that the report
was suppressed. Finishing the group started no extra turn. A mismatch
with the group’s saved folder withheld the handoff.

## Cancelling after an upgrade

In two separate runs, a version 24 binary delivered a group report and
began a move. Three messages queued while the destination opened.
Lever was interrupted before it sent a prompt to the destination. Version
25 reopened the store. A SQLite trigger counted every message claimed for
delivery.

- Cancelling the move claimed no messages. A new message from the person
  let the original session confirm access. The three earlier messages
  went first, in order, followed by the new one.
- Global Stop before cancellation dropped all three messages. Only the
  new message reached the original session.

Both stores retained one historical report. Neither destination received
a prompt. SQLite integrity and foreign key checks passed.

## Repeating the socket checks

The [recovery tests](../../lever/tests/suite/codex/groups/handoff/recovery.rs)
include a version 24 fixture with a pending report and messages from
either the person or another thread. The two-binary runs above were
separate checks.

```sh
cargo build --locked --all-features -p crowbar-lever --examples &&
cargo test --locked --all-features -p crowbar-lever --test suite -- codex::groups::handoff::recovery::
```
