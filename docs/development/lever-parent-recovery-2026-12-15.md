# A failed parent move with messages waiting

These [parent handoff checks](lever-issues.md#l10-move-a-parent-while-its-children-keep-working)
ran on December 15, 2026 UTC. Lever used temporary stores and scripted
Codex sessions. No hosted Model or graphical guest ran.

## Who can retry

A child finished as the receiving session opened. That session changed
access before the first prompt. The move failed, the session received
no prompt and the result stayed ready. A SQLite trigger counted every
time a queued message went to `going`. It counted zero until the person
retried, then one for the earlier message and one for the retry. The
report followed both. With an earlier message from another thread, the
person saw how to remove that message or return to the original harness.

Separate socket runs put three messages behind the failed move. A retry
sent them in order before the retry and the report. Cancelling sent all
three to the original session before the report. Stop dropped the queue
and suppressed the report. Two runs killed Lever after failure. Both
reopened with all three messages, the original session and a held report.
Cancelling sent the messages in order. Stop dropped them. Neither action
replayed the report.

## Which folder gets the work

In the [socket checks](../../lever/tests/suite/codex/groups/handoff.rs),
an assignment became independent during startup. After source deletion
its brief reached the original directory. Moving that directory aside
and creating a new one at the same path withheld the brief.

Both the person socket and the bridge refused a project change while an
independent child still owed a result. Once its answer arrived, the
person could change the folder. A ready report waiting on a harness
choice also held the folder through confirmation or cancellation.

A unit fixture gave the same device and inode two different creation
times. The identities differed. A file system without distinct creation
times can reuse an inode without Lever detecting the replacement.

## Repeat the automated checks

```sh
cargo build --locked --all-features -p crowbar-lever --examples &&
cargo test --locked --all-features -p crowbar-lever --lib -- a_recycled_directory_inode &&
cargo test --locked --all-features -p crowbar-lever --test suite -- codex::groups::handoff:: &&
cargo test --locked --all-features -p crowbar-lever --test in_process -- a_parent_move_cannot_authorize
```
