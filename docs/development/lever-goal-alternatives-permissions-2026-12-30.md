# Withdrawing permission before a project write

These checks for [issue #2028](https://github.com/crowbaros/crowbaros/issues/2028)
ran on December 30, 2026 UTC. The base on main was
`06ff11fb402c31e0b3658791b329f2fc2ae58ef3`. The files and messages
were synthetic.

## An edit while Lever waits for permission

The [recovery tests](../../lever/src/project/recovery/integration/tests/alternatives.rs)
chose two versions of `chapter` and kept the opening from the first.
They wrote “A late edit.” to `note` in either copy while granting
permission. The tests count only requests without a recovery point.
Permit 2 precedes the scan of both copies. Permit 3 follows it.

With the tests at `f289de0be` and production code at `43d542d0d`,
the permit 2 case passed. An edit in the second copy at permit 3
still let Lever write `chapter`. The receipt said `applied`.

At `6acfc1a1af24d7d72354f5297d3367f63c57f92f`, Lever checked both
copies again after permit 3. At either permit, editing either copy
left the original chapter and the late edit intact. The receipt said
`unchanged`, with no writes and `chapter` left to apply. In the
[four-write case](lever-goal-alternatives-rechecks-2026-12-30.md#four-writes-from-a-pair-of-copies)
Lever still read the untouched file once across the four writes.

## A change after the service grants permission

The [service tests](../../lever/tests/in_process/service_in_process/thread_actions/work/order/waiting/goal_returns/alternatives/applying.rs)
held the service’s last approval before delivering it to the worker.
At `6d04d19e3`, Stop, Correct and Edit each returned revision 2 while
the project still held the original text. Releasing the approval then
wrote `text` from revision 1 in all three cases. At `73baa8fc2`,
closing the requesting connection during the same interval also
allowed a write.

At `6acfc1a1a` all four cases left the project untouched and the receipt
said `unchanged`. The worker checks for withdrawal after the final
file checks. These tests control the order of events up to that point.
Another process can still change a file after the last check.

## Checks and desktop walkthrough

The library filter `recovery::integration::tests::alternatives::` and
the in-process filter `goal_returns::alternatives::applying::` passed
all 200 executions across 20 one-core runs per binary at `6acfc1a1a`.
The wider filters `recovery::integration::tests::` and `goal_returns::`
passed all 241 tests.

A fresh disposable guest from the same clean revision repeated the
[desktop walkthrough](lever-goal-alternatives-rechecks-2026-12-30.md#the-two-writes-on-the-desktop).
Both `desktop.log` and `results.json` recorded 62 passes and no failures.
Inspecting all 24 captures in order showed that revising Quiet left
the other endings alone. After a goal correction, a fresh choice kept
Quiet turn 2 and Practical turn 1. **Apply selection** wrote the tide
ending and the ticket note. The receipt said **Applied · no project
check**. Enter on **Run check** ran **Check the guide** in the project.
The drawer and terminal then said **Verified in project** for revision 2.
At 360 pixels **Deselect** had focus. Some unfocused content continued
below the scroll boundary. Focused controls and the footer stayed
readable.

At `276f0772bdadce5720facfe6cfcee7f70f9a3589` only the assertion in
the test helper differed. The 200 focused executions, workspace
formatting, both Lever Clippy configurations and the architecture
checks passed. The [full crate checks](lever-goal-alternatives-revision-2026-12-30.md#full-checks)
cover the earlier revision `14014c6c5`.
