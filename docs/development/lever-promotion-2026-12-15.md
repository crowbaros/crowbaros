# Making an attached branch independent

[Lever L09](lever-issues.md#l09-make-an-attached-branch-independent) · 2026-12-15 UTC

The tests ran Lever, its SQLite store and the terminal client locally.
Scripted programs spoke the four review harness protocols. The drawer
checks exercised the controller, rows and surface connection. This run
used no live inference, graphical guest or desktop captures.

## Control and delivery

The [Codex checks](../../lever/tests/suite/codex/promotion.rs) held a
child in its first turn while the person made it independent. Stop on
the source turn and Stop on the parent both left the child working.
The child finished with `Finding 1`. After restarting Lever, the tests
read the same source on the child and the same task on the parent.
The former parent's Stop left a personal follow-up running. Stop on the
child and global Stop each stopped a later follow-up.

- Restarting Lever during the assignment marked it interrupted. The
  brief ran once. A new personal message continued in the independent
  thread without changing the interrupted outcome.
- Promoting before delivery and promoting after delivery each left
  exactly one result turn on the parent after restart. The parent's
  `task_result` still read the assigned answer. The personal reply stayed
  in the child. The parent's `cancel_task` could no longer stop it.
- In a [group of three](../../lever/tests/suite/codex/groups.rs), the
  first result stayed intact. Stop on the parent spared the promoted
  second child, stopped the third and suppressed the group's return.
- With three children working, the parent could start one more only
  after promotion. A surface watching the list saw the child marked
  independent and still working before the new assignment started.
- A failed write left the child attached. Promotion could not pass a
  Stop awaiting a retry or undo a saved Stop. With the task table
  temporarily unavailable, Lever's cached Stop still spared the
  independent child.

## Confirmation and access

The terminal showed the source and explained what would continue.
End of input, `no`, `y` and `yes please` left the child attached. Only
`yes` confirmed. A [thread caller](../../lever/tests/in_process/service_in_process/bridge_reviews.rs)
could not promote through either client socket.
The [terminal](../../lever/tests/terminal_client.rs) sent the documented
request. [Lever](../../lever/tests/suite/turns_and_sessions.rs) accepted
it for both review and research assignments.

The [drawer](../../apps/shell/src/agent/controller_tests.rs) sent one
command for the confirmed assignment, kept an unfinished answer and
gave the independent thread its own row. Closing the drawer, losing
the connection or changing the assignment invalidated the confirmation.
The [surface](../../apps/shell/src/agent/tests.rs) kept the selected
thread after a late reply. A stale [task event](../../libs/crowbar-protocol/src/lever/tests.rs)
could not reattach a finished task.

Deleting the former parent left the child's source identifiers and
read-only limits intact after restart. A project restriction imposed
before the first research prompt kept the brief from the harness.
[Claude Code](../../lever/tests/suite/claude_code.rs) resumed a follow-up
in the same session. Lever withheld another when the script offered
`Write`. [OpenCode](../../lever/tests/suite/codex/opencode.rs) received
a queued question once and kept its private home until the child was
deleted. [Antigravity](../../lever/tests/suite/codex/antigravity.rs)
kept working through the former parent's Stop. Stopping the child
discarded a late answer.

## Deeper branches

The [store fixtures](../../lever/src/store/tests/promotion.rs) linked a
branch, child and leaf below a parent with a second child. Stop on the
promoted branch reached the child and leaf, stopping at a second
independent thread. Reopening the store preserved both boundaries.
Archive held only attached waits. Global Stop reached every root. A
ready return remained ready through promotion, and a mismatched saved
target prevented promotion. Nested assignments remain future work.

## Repeating the checks

From the workspace root, prepare the [shell](../../apps/shell/README.md)
and run the affected packages and the architecture checks.

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
cargo test --locked --all-features -p crowbar-lever -p crowbar-agent \
  -p crowbar-protocol -p crowbaros-shell -p crowbaros-lever-settings
cargo test --locked -p xtask
```
