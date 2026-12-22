# A repeat that fails before sending

**Checked** 2026-12-22 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `755c6fedb85d0d84f4102e64145defd1b58d41fd` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main. These checks used disposable stores,
scripted reviewers and synthetic assignments. No live account or Model
took part.

## What the parent receives

One reviewer finished. I interrupted the other and restarted Lever.
I chose **Send again**, then changed the second reviewer's Codex
workspace during startup or made the scripted harness fail while
preparing its tools. In some runs I also made account checks unavailable
on up to three earlier attempts. Each attempt required a new decision.

On `059cc74df` the original child still had its text. The terminal,
the drawer record and the report lost the earlier progress and the
uncertainty about the first prompt. In all eight runs the new attempt
failed before sending.

With the same eight inputs on `755c6fedb` I saw **Failed** and
“An earlier prompt may have been sent. This repeat wasn’t sent.”
Both clients and the report identified turn 1 as the source whenever
there was progress. The parent received the 19-byte answer fragment
or 29-byte multiline fragment in full. Three longer fragments ended
on a character boundary at 4,094 bytes and carried a truncation flag.
In two runs without text the warning remained and there was no
progress line.

Each run sent the two original prompts and one ordered report. The
completed answer stayed intact. The report warned the parent against
repeating an uncertain action. It made no claim that the person chose
to return results. After restart Lever rejected the old choice, the
original child text still matched and nothing ran again.

I repeated the [saved progress checks](lever-assignment-recovery-answers-2026-12-22.md)
with both an interrupted service and a lost reviewer. I read the six
pages of a completed 21,617-byte answer twice in each run and recovered
the exact bytes. When a new attempt actually ran and finished, only
its own answer went back for that assignment.

## Reading the warning

I opened 48 gallery captures in order. I checked light and dark themes
in drawers 360 and 760 pixels wide and in a 1,024-pixel window. In all
six views I could read the warning on a failed repeat with and without
earlier progress. The progress line wrapped in the larger drawer with
large text. The report named parent turn 3. The separate confirmation
for a new attempt showed **Cancel** and **Send again** together. Long
titles and previews ended in ellipses.

I ran the [desktop check](../../lab/void/scenarios/assignment_recovery.py)
on a fresh build. It passed all 19 checks. I opened all eight
captures in order. I resumed the middle reviewer, then the remaining
two. The saved middle answer stayed visible and the findings came
back in order on turn 3. I cancelled a repeat, reopened the warning
and chose **Stop group** from the terminal. The drawer closed the
warning and kept the interrupted reply. After restart I could still
see that no report would be sent.

I used another fresh build with one assignment to compare a failure
with Stop. I interrupted the reviewer after “Work left at part A”.
I chose **Send again** and confirmed it while the scripted tools
check was set to fail. Both clients showed **Failed**, the full
warning and “Last progress from turn 1”. The parent got one report
on turn 2 with the partial answer. Restarting Lever kept that report
and the original child text. The harness recorded one review prompt
in total. I saw no second recovery offer.

All ten checks passed in that run. I opened the four captures in
order. The confirmation offered **Cancel** and **Send again**. After
the failure the warning and progress fit on separate lines. The
report and the composer were both visible.

## Interruptions and concurrent choices

I repeated the [quiet work and account checks](lever-assignment-recovery-checks-2026-12-21.md).
A command, a question and a partial answer stayed active through 62
observations over 105 seconds. The slowest status request took 13.68 ms.
I stopped the reviewer processes one at a time. Only the affected
assignment became interrupted, within 503 ms each time. Returning
results sent one report with the command and partial answer. The
question text stayed private.

Two account checks of 5.5 seconds each allowed the three prompts
through once. A nine-second stall after Resume left them unsent until
a new decision. Stop during a six-second check took 14.25 ms and
prevented all three prompts and the report.

I repeated the [concurrency and upgrade checks](lever-assignment-recovery-stop-2026-12-21.md).
One of eight decisions succeeded in each of nine races. I opened six
terminal warnings at once in 15 trials. Concurrent approvals admitted
one attempt. Stop, archive or return closed the warnings. Upgrading
from schema 47 to 48 kept the saved work, prior queue decisions,
stopped groups and claimed returns.

In the [destination checks](lever-assignment-recovery-destinations-2026-12-21.md)
a changed Codex workspace or session folder blocked the affected work.
A simulated sign-in change inside the same Claude Code folder still
went undetected.
