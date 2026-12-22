# Stopping a repeat and deleting its child thread

**Checked** 2026-12-22 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `289e6652c849ed76f5b3e2fed08f58cbc0b0f336` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main. These checks used
disposable stores and scripted reviewers. No live Model or account
took part.

## What survives Stop

I interrupted a reviewer, chose **Send again** and stopped the new
attempt while it was checking the reviewer. I tried stopping the
assignment and stopping its whole group. I also deleted a child thread
after a stopped or failed repeat while another assignment still needed
a decision. Each case ran with no reply, a short reply, several lines
and a long reply with multibyte characters. In some runs I blocked
one or two earlier attempts before sending.

On `755c6fedb` stopping the repeat removed the warning about the
first prompt and hid its progress. Deleting a failed or stopped child
could leave the parent without that warning when the other assignment
finished. All 16 cases missed at least one expected result.

On `289e6652c` both clients and the reopened group kept the warning.
For a stopped repeat with saved text, the drawer and terminal named
turn 1 as the source of the progress. With no text I saw the warning
alone. Deleting the child removed its link, text and source turn from
the updated record. The warning stayed.

All 16 cases passed. Each of the four group stops suppressed the
report. Each of the other 12 groups returned one report with the
warning and guidance to avoid repeating an uncertain action.
Restarting Lever brought back no repeat offer for the stopped or
failed attempt. The old decisions no longer worked.

I repeated the [eight failure checks](lever-assignment-recovery-repeat-2026-12-22.md)
and six checks of which attempt supplied the answer. Three long
fragments ended at a character boundary after 4,094 bytes. A repeat
that actually ran and finished supplied its own answer. I also read
a completed 21,617-byte answer in six pages twice after an interruption
and twice after losing a reviewer. Each copy matched the original.

## Upgrading a saved group

I ran the earlier build through the stop or failure and opened the
same store on the tested build, upgrading from schema 48 to 49.
All eight stopped repeats regained the warning and any earlier
progress. All four failed repeats kept theirs. Upgrading sent no
report. Deleting a child after the upgrade kept the warning and
removed the progress. Only the eight groups with another assignment
to resolve sent a report, one each. A child deleted before the
upgrade can leave too little information to tell whether the earlier
prompt went out. Lever cannot recover that information.

I also checked the direct upgrade from schema 47 with saved answers,
queue decisions, stopped groups and a return the parent had claimed.

## What the drawer and terminal showed

I opened 54 gallery captures in order. I used light and dark themes
in drawers 360 and 760 pixels wide and a 1,024-pixel window.
The stopped repeat showed **Last progress from turn 1**. The failed
repeat with a deleted thread showed **Child unavailable** and no
progress. I could read both warnings. The controls and feedback fit.
The wider views scrolled past the top of the conversation. Long
titles ended in ellipses.

I built three fresh desktops and opened all 17 captures in order.
They passed 19, 10 and 12 checks.

- I resumed the middle of three unsent assignments and then the
  other two. The saved answer stayed in view. One ordered report
  arrived on parent turn 3. In a second group, stopping the group
  from the terminal closed the drawer confirmation. After restart
  I could read the partial answer. No report went out.
- I approved **Send again** and made the tools check fail before
  the repeat could start. The drawer showed **Failed**. The terminal
  and drawer warned that an earlier prompt might have gone through.
  Both showed the partial answer from turn 1.
- I approved **Send again** and held the reviewer check. I stopped
  just the child from a second client. The running indicator gave
  way to **Stopped** with the same warning and the same source turn.
  The message fit on one line above the progress. Neither client
  offered another attempt.

In the last two runs I checked again after restarting Lever. Each
reviewer received just the original prompt. Each parent received one
report on turn 2 with the partial answer and the guidance to avoid
repeating an uncertain action.

## Health, destinations and concurrent decisions

I repeated the [quiet work and account checks](lever-assignment-recovery-checks-2026-12-21.md).
A command, a question and a partial answer stayed active through 62
observations over 105 seconds. The slowest status request took 3.58 ms.
When I stopped each process, only its assignment became interrupted.
That took 163.58–278.06 ms. The one report included the command and partial
answer. The question text stayed private.

Two account checks of 5.5 seconds each let all three prompts through
once. A nine-second stall after Resume left them unsent for a new
decision. Stop during a six-second check took 8.08 ms and prevented
the prompts and report. A changed Codex workspace or session folder
blocked the affected work. A simulated sign-in change within the
same Claude Code folder went undetected.

In [nine races](lever-assignment-recovery-stop-2026-12-21.md) between
eight clients, one decision succeeded each time. I also opened the
same warning on six terminals at once in 15 trials. Concurrent
approvals let one attempt through. Stop, archive or return closed
the warnings.
