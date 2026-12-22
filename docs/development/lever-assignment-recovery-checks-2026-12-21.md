# Waiting for a reviewer and checking where work will go

**Checked** 2026-12-21 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `2115085e442609986c626065893f98c926f83563` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main. I used the
production service and terminal with disposable stores and scripted
reviewers. No live account or Model took part.

## A slow check before the prompt

I interrupted a group of three before any reviewer received a prompt.
With `53c5eece5`, a healthy account check that took six seconds
outlasted the five seconds allowed for the whole check. After I chose
Resume, all three assignments failed and the parent received a failure
report. I could no longer resume the unsent work.

I repeated that case on `2115085e4` and varied when the checks
ran. For two accounts I held each answer separately. The elapsed time
ends when the reviewers received the prompts or Lever held the work.

| After choosing Resume | Elapsed | Result |
| --- | ---: | --- |
| One check took 6 seconds | 6.20 s | Three prompts, one ordered report |
| Two checks took 3.15 seconds each | 6.61 s | Three prompts, one ordered report |
| Two checks took 5.5 seconds each | 11.29 s | Three prompts, one ordered report |
| The account service stalled for 9 seconds | 8.51 s | Three interrupted, unsent assignments and no report |

In the last case I let the account service recover. Nothing went out
until I chose Resume again. Each prompt arrived once and the parent
got one report. In a separate run I changed the workspace during the
check. No prompt went to the new workspace. Lever reported the failed
assignments once. **Stop group** during a six-second check took
5.3 ms and prevented all three prompts and the report.

I also delayed the check while Lever was deciding whether to accept
Resume. Two answers at 3.15 seconds each let the group continue.
A nine-second stall left all three prompts unsent and available for a
new decision. For a first assignment, Lever accepted both delays of
six and nine seconds. The latter used the last known account on first
use. [Checks on the destination](lever-assignment-recovery-destinations-2026-12-21.md)
still apply, including the limit on detecting a new Claude Code sign-in
in the same session folder.

## Quiet work and a lost process

I left a command, a question and a partial answer quiet for 105 seconds.
All three stayed active across 63 status checks. The slowest response
took 2.66 ms. I stopped the reviewer processes one at a time. Each time
only the affected assignment changed to interrupted. It took 179, 140
and 109 ms respectively. No prompt repeated. I chose to return progress.
The one report contained the command and the partial answer and omitted
the question text. Restarting Lever sent nothing.

A separate service test opened a question on the third turn of a review
after a helper finished. The service showed a wait in both the task
list and the parent’s history until the answer arrived. The terminal
and drawer tests checked
**Waiting for you**. A store test kept questions after a personal
follow-up out of the assignment.

## Checking the drawer against the terminal

I ran the [recovery scenario](../../lab/void/scenarios/assignment_recovery.py)
on a fresh build. The desktop log and results recorded 19 passes and no
failures. I opened all eight captures in order and compared them with
the [earlier run](lever-assignment-recovery-destinations-2026-12-21.md#the-parent-and-the-drawer).

- **01–04.** Both clients showed three unsent assignments. I resumed
  the middle one, then the other two. The middle answer stayed visible.
  The findings appeared in assignment order on parent turn 3.
- **05–08.** I opened the repeat warning for an uncertain prompt and
  stopped that group from the terminal. The warning closed. The partial
  answer and **No report will be sent** survived a restart. The drawer
  kept keyboard focus and its controls and text fit. I did not approve
  a repeat in this run.

I repeated the [concurrency and upgrade checks](lever-assignment-recovery-stop-2026-12-21.md).
One of eight competing decisions succeeded in each of nine races.
In 15 runs with six terminal warnings open, concurrent approval started
one attempt and a competing Stop, archive or return closed the warnings.
Upgrading from schema 47 to 48 kept the saved answers, stopped groups,
queue decisions and claimed returns.
