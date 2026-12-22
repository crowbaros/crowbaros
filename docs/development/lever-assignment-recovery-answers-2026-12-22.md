# Reading what survived an interrupted assignment

**Checked** 2026-12-22 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `059cc74df8eb30c37611f41a5e434a37f59c7e63` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main. These checks used
disposable stores, scripted reviewers and synthetic work. No live account
or Model took part.

## When the next attempt never starts

I gave one reviewer a short assignment and interrupted another after it
wrote “Work left at part A”. I restarted Lever, chose **Send again** and
made the account check fail before the prompt could go out. I repeated
this with three blocked attempts. On `2115085e4`, both runs kept the text
in the child but lost it from the terminal, the drawer's record and the
report to the parent.

On `059cc74df` the terminal and drawer record kept the original progress.
The task and the report identified turn 1 as its source, even when the
latest attempt was turn 4. Returning results delivered the 19 bytes
once. The two original prompts were the only ones the reviewers received.
Old choices failed after a new decision and restarting Lever replayed
nothing.

With a longer unfinished reply, the report on `2115085e4` gave the first
line with the truncation flag set to false. With the same input on
`059cc74df` the report carried the first 4,094 bytes, ending on a
character boundary, and marked the fragment as truncated. The full text
stayed in the child. This held with zero and two blocked attempts. In
another run I approved a new attempt after two failed checks. The parent
received only the new answer for that assignment.

## A completed answer and unfinished work

I saved a 21,617-byte answer with multiple paragraphs and interrupted
another reviewer. In one run I killed the service. In the other I stopped
the second reviewer process before restarting the service. In each run
the parent received a single report after I chose to return results. I
restarted Lever again and asked for each page twice through
`task_result`. The six pages reconstructed the original bytes. Each
page belonged to the same assignment and turn. No prompt or report
repeated.

A scripted Codex reviewer that tried to start its own helper failed the
read-only check. I exercised loss of a helper and loss of a continuation
with the [service tests](../../lever/tests/in_process/service_in_process/catalog/lookup/project_sends/reviews.rs).
Both kept the completed answer available page by page and marked the
remaining work as interrupted. The
[socket tests](../../lever/tests/suite/codex/groups/recovery/stores.rs)
also disconnected a working parent while an approved child was starting.
The child received no prompt. A changed workspace still blocked delivery.

## Reading the warning

I opened 42 gallery captures in order, seven states in light and dark
themes at drawer widths of 360 and 760 pixels and in a 1,024-pixel
window. I compared the uncertain assignment at each size with the
[earlier gallery](lever-assignment-recovery-2026-12-21.md#reading-the-choices).
“Last progress from turn 1” identified where to look. The line wrapped
in the wider drawer with large text. The warning, **Cancel** and
**Send again** fit in all six views. Long titles and previews ended in
ellipses.

I ran the assignment recovery check in a fresh desktop guest. All
19 checks passed. I opened the eight numbered captures in order and
compared them with the run on `2115085e4`. Both clients offered three
unsent assignments. I resumed the middle one, then the remaining two.
The saved answer stayed visible. The parent received all three findings
in order on turn 3.

For a second group I opened the warning for an uncertain prompt. I could
read the full warning and both choices. Stopping this group from the
terminal closed the warning. The partial reply and “No report will be
sent” stayed visible after restart. Nothing repeated. I did not approve
a repeat in this guest. The
[earlier desktop check](lever-assignment-recovery-stop-2026-12-21.md#approving-a-second-attempt-and-archiving-the-child)
covers that choice.

## Quiet work and concurrent decisions

I repeated the [slow account and quiet work checks](lever-assignment-recovery-checks-2026-12-21.md).
Two checks of 5.5 seconds each allowed the three prompts through. A
nine-second stall after Resume left all three unsent until another
decision. Stopping during a six-second check took 6.33 ms and prevented
both the prompts and the report.

A command, a question and a partial answer stayed active through 62
observations over 105 seconds. The slowest status request took 4.06 ms.
I stopped each reviewer in turn. Only the affected assignment became
interrupted, within 404 ms each time. Returning the results sent one
report with the command and partial answer. It omitted the question text.

In the [concurrency and upgrade checks](lever-assignment-recovery-stop-2026-12-21.md)
one of eight decisions succeeded in each of nine races. In 15 runs with
six terminals at the warning, simultaneous approvals started one attempt.
Stop, archive or return closed the warnings. The upgrade from schema 47
to 48 kept the answers, stopped groups, queue decisions and claimed
returns.

I repeated the [destination checks](lever-assignment-recovery-destinations-2026-12-21.md).
A changed Codex workspace or a different session folder blocked the
affected work. The simulated sign-in change within the same Claude Code
folder still went undetected.
