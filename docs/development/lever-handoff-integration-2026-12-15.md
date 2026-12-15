# Moving a parent with reused and independent children

On December 15, 2026 UTC, the [parent handoff checks](lever-parent-handoff-2026-12-15.md)
ran with [child reuse and promotion](lever-issues.md#1-threads-working-together).
Lever used temporary stores and scripted harnesses. These checks cover
what Lever sent, saved and returned. They used no hosted Models or graphical
guest.

## What the receiving session saw

In a [three-child group](../../lever/tests/suite/codex/groups/handoff.rs),
one child kept working and another became independent while waiting for a
decision. The third finished, took a personal follow-up on turn 2, then
received a research task on turn 3. The parent changed harness.

The handoff showed the working child, the third child's answer from turn 1
and its new question from turn 3. The earlier assignment had no question.
The personal follow-up and the independent child's question stayed out.
Retrying the research request returned the same receipt. Stop on the parent
left the independent question open. Only the person could answer it, even
[after the former parent was deleted](../../lever/tests/in_process/service_in_process/review_returns.rs).

A separate socket check gave eleven children one question each, making the
first ten independent as they asked. After the move the destination saw
only the attached question. Answering the eleven questions in reverse
order produced one result turn per group. The store passed SQLite integrity
and foreign key checks. In a mixed group the final report included the
independent child's original answer in assignment order.

## Reopening an older store

A version 24 binary created two assignments in one child and made that
child independent. Version 25 reopened the store with both results, the
source link and the second request's receipt intact. The parent could
give no new assignment until its session confirmed access on an ordinary
turn. The independent child kept read-only access and could not be
reassigned. The version 24 binary refused to open the upgraded store.

## Repeating the automated checks

The store fixtures cover the version 24 access record and the limit on
groups in a handoff. The socket and in-process tests cover moves, assigned
turns, a version 22 upgrade, cancellation, restart, Stop and result delivery.
The eleven-child run and the two-binary upgrade above were separate local
checks.

```sh
export RUST_TEST_THREADS=5
cargo build --locked --all-features -p crowbar-lever --examples &&
cargo test --locked --all-features -p crowbar-lever --lib -- upgrading_a_v24_parent only_groups_with_an_active_attached_member &&
cargo test --locked --all-features -p crowbar-lever --test suite -- codex::groups::handoff:: thread_moves:: codex::research:: &&
cargo test --locked --all-features -p crowbar-lever --test in_process -- review_returns:: bridge_reviews::
```
