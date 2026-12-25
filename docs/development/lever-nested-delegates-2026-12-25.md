# Delegates that delegate, on real programs

On December 25, 2026 UTC I ran a branch of delegates on the real Codex,
OpenCode and Claude Code programs. Each was offline with a scripted Model, a
throwaway home and no account. Lever, its bridge and the harness processes were
real.

## Three levels

A parent with Full access gave one task. Every delegate ran a command that
added a line to a file, then tried to give the rest of the work on with
`access: "parent"`, as far as Lever let it.

| | Codex | OpenCode | Claude Code |
| --- | --- | --- | --- |
| Versions | 0.177.0, 0.180.0 | 2.4.5, 2.6.7 | 2.1.354 |
| Levels that started | 3 | 3 | 3 |
| Access of each | Full access | Full access | Full access |
| Fourth level | Not started | Not started | Not started |
| Turns | 2, 2 and 1 from the top down | The same | The same |

The two upper delegates each took their delegate's result in a second turn, and
that turn's answer went to the thread above. The parent woke once. The last
delegate's own try started nothing.

The first two delegates were offered `delegate` and the third was not. None was
offered `launch_thread`. OpenCode's Model sees that in its list of tools, and
Codex's in code mode. Claude Code lists Lever's tools only when its Model
searches for them, so its Model searched for both. At the third level Claude
Code answered that no tool matched. Codex also ran with plain tool calls. It
lists no Lever tools in advance there, so that run shows only that the last
call started nothing.

## A delegate that only reads

| | Codex | OpenCode |
| --- | --- | --- |
| Lever's tools in the session | The four task tools and the two for messages | The same |
| What it gave on | A delegate that only reads | A delegate that only reads |
| Its result | Came back in a second turn, and the parent got that turn's answer | The same |

Both programs reported exactly those six Lever tools, which Lever checks before
it sends the brief. A Claude Code delegate that only reads has no tool server.
Its guide says that it can't give work on.

## Results

| Program | Versions | Passed on each |
| --- | --- | --- |
| Codex | 0.177.0, 0.180.0 | 27 of 27 tests |
| OpenCode | 2.4.5, 2.6.7 | 7 of 7 |
| Claude Code | 2.1.354 | 9 of 9 |

The [suite](../../lever/tests/suite/codex/nested.rs) runs the same branch with
a scripted Codex. It also stops a delegate in the middle, cancels a task from
the parent, makes the middle independent, stops everything, crashes a delegate
that has given work, and has two delegates ask at once for the last place.

## An order under a delegate

A delegate on each real program gave [an order](../../lever/README.md#starting-after-other-tasks)
of three tasks: two at once and a third after both. Two levels and four
delegates were allowed, so the waiting task held the last place.

| | Codex | OpenCode | Claude Code |
| --- | --- | --- | --- |
| Versions | 0.177.0, 0.180.0 | 2.4.5, 2.6.7 | 2.1.354 |
| Third task | Started after both had ended | The same | The same |
| Access of each | Full access | Full access | Full access |
| Report to the delegate | One, with all three in order | The same | The same |
| Report to the parent | One, with the delegate's second answer | The same | The same |

No task in the order could give work on, since it was at the last level.

The suite runs orders inside a branch with a scripted Codex:

- Lever was killed when both tasks before the last one had ended. After the
  restart the last one started by itself. The delegate got one report with all
  three in order only after **Report and close group** was chosen there. Its
  answer reached the parent only after the same choice in the parent.
- With four delegates allowed at once, two orders at two levels took all four
  places. A fifth task was refused. The waiting tasks still started, and the one
  that came after the delegate waited for the delegate's last answer.
- With a task ready to start two levels down, each of these ended it before it
  started: Stop on the parent, Stop on the delegate, `cancel_task` from the
  parent and Stop all. Writing to the parent afterwards started nothing.
- The harness of a delegate stopped after it had given an order. The task that
  was ready waited, and the terminal said **Decide about this thread’s
  unfinished task or this group to go on.** Closing the group ended that task and
  brought the finished one back to the delegate.
- A delegate that can only read gave two readings in order and answered with both.
- A delegate made independent took its order along. A Stop on its former parent
  left it running.

The pictures show an order [in progress](assets/lever-nested-delegates-2026-12-25/order.jpg)
and [on hold](assets/lever-nested-delegates-2026-12-25/order-held.jpg) after its
delegate was interrupted, each beside the parent.

## What an event costs

I timed how long Lever takes to read one event of a delegate, save it and look
for work that is due. This was a release build with a harness in the test. Each
figure is the median of five runs of 600 events.

| Branch | No event | Text | An edited file |
| --- | --- | --- | --- |
| One delegate at work | 0.6 ms | 0.9 ms | 0.9 ms |
| Eight at work on two levels | 1.7 ms | 2.0 ms | 2.8 ms |
| Five at work and three that wait, on two levels | 1.2 ms | 1.5 ms | 2.0 ms |

A task that waits costs no more than one at work. That was not so at first. An
edit under a waiting task took 4.4 to 4.9 ms with two delegates at work, against
2.6 ms with no task waiting. Lever kept only 16 prepared database queries, and
the ones an edit needs pushed out those for work that waits. It now keeps 128,
and the same edit takes 1.2 ms.

For comparison I timed one parent on the last revision without delegates of
delegates:

| Under one parent | Text before | Text now | Edit before | Edit now |
| --- | --- | --- | --- | --- |
| Three at work | 7.5 ms | 1.1 ms | 5.9 ms | 1.3 ms |
| Two at work and one that waits | 4.9 ms | 1.0 ms | 5.3 ms | 1.2 ms |

The computer was busy with other work, so read these as upper bounds.

## What this leaves out

No hosted Model decided by itself to give work on. No branch mixed real
programs of different harnesses: the tests that mix them use scripted ones.
Antigravity did not run.

The [pictures](assets/lever-nested-delegates-2026-12-25/) come from the
drawer's and Lever Settings' sample scenes on a headless Fulcrum with software
drawing. I did not open them in a guest or on real hardware. Lever Settings
opens in a window too short for the whole **Threads** page:
[as opened](assets/lever-nested-delegates-2026-12-25/settings-as-opened.jpg),
it cuts off at **Levels of delegates**, and **Delegates at once** needs
scrolling. The [other picture](assets/lever-nested-delegates-2026-12-25/settings.jpg)
is the same build with the window maximized on a 984 by 914 display. A window
that tall also has more space between its rows.
