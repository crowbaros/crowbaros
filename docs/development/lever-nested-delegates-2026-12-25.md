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
| Codex | 0.177.0, 0.180.0 | 25 of 25 tests |
| OpenCode | 2.4.5, 2.6.7 | 6 of 6 |
| Claude Code | 2.1.354 | 8 of 8 |

The [suite](../../lever/tests/suite/codex/nested.rs) runs the same branch with
a scripted Codex. It also stops a delegate in the middle, cancels a task from
the parent, makes the middle independent, stops everything, crashes a delegate
that has given work, and has two delegates ask at once for the last place.

## An order under a delegate

The same suite runs [an order](../../lever/README.md#starting-after-other-tasks)
that a delegate gave, with a scripted Codex:

- Lever was killed when both tasks before the last one had ended. After the
  restart the last one started by itself. The delegate got one report with all
  three in order only after **Report and close group** was chosen there. Its
  answer reached the parent only after the same choice in the parent.
- With four delegates allowed at once, two orders at two levels took all four
  places. A fifth task was refused. The waiting tasks still started, and the one
  that came after the delegate waited for the delegate's last answer.

The real Codex ran an order at the top level only.
[This picture](assets/lever-nested-delegates-2026-12-25/order.jpg) of the sample
scene shows an order in a delegate beside its parent.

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
