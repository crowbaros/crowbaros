# Checking the parent before an assignment resumes

**Checked** 2026-12-21 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `3dbce0b9b8b34f01f25d8c65015c97e9f0b65b50` over
`260a21cad6544ad852d92fb1c43f43113831413d` on main. These
checks used disposable stores and a scripted Codex app server. They
made no requests to a live Model or account.

## Changing the workspace

I stopped Lever while the harness checked three assignments, before
any of their prompts had been sent. After restarting Lever, I changed
the workspace the harness reported at the same folder and asked Lever
to check the account again.

I tried to resume one assignment, resume all three and report the
progress already saved. I did that from both the terminal and drawer
sockets, restoring the original workspace between sets. Across eight
runs Lever refused all 48 requests. The tasks and decision revision
stayed the same. The parent had no report and the harness had no
assignment prompts.

With the original workspace restored I resumed the group.

- In four runs I kept the same workspace through completion.
- In four runs I switched it again after all three prompts reached the
  harness. The answers stayed on the assignments. Lever held the report
  and refused an explicit return. I restored the original workspace
  and sent the report from the drawer socket.

In all eight runs each prompt reached the harness once. The parent
received one report, with the three answers in assignment order.
Another restart left those counts unchanged.

## A question while the parent is opening

I resumed three unsent assignments and sent a question to their parent.
I held the parent's session open request while the three children got
their session IDs. They showed as working, but no assignment prompt
reached the harness during the hold. In nine runs I made 135 status
requests during the hold. The slowest took 3.76 ms.

| What happened before the parent finished opening | Result in three runs each |
| --- | --- |
| The harness accepted the parent's session | The children each received one prompt. I released answers 3, 1 and 2. The parent received one report in order 1, 2, 3. |
| I stopped the group | All three assignments stopped. There was no prompt or report. |
| The harness reported an active writer for the session | All three assignments failed. There was no prompt or report. |

I restarted Lever again after each run. The original decision could
not be used again. No prompt or report repeated.

## The drawer and terminal

I ran [the assignment recovery check](../../lab/void/scenarios/assignment_recovery.py)
on a fresh build in a disposable guest. The desktop log and results
recorded 19 passes and no failures. I opened the eight captures in order.

| Frames | Input and visible result |
| --- | --- |
| 01–02 | After an interruption, all three assignments said **Prompt not sent**. I resumed the middle one. It showed **Finding 2** and **Answer saved**. The group offered **Resume 2 unsent**. |
| 03–04 | I resumed the remaining pair. Their timers ran while the middle answer stayed visible. The drawer showed all three findings in order and one report saved on parent turn 3. |
| 05–06 | I interrupted a fourth assignment during a reply. **Prompt may have been sent** led to a warning about repeating work. I cancelled and opened it again. **Cancel** and **Send again** both fit above the composer. |
| 07–08 | I stopped that group from the terminal. The warning closed and **No report will be sent** stayed visible after restart. The earlier group kept its answers and the interrupted child kept its partial reply. |

The drawer kept keyboard focus and I could read the warning and
actions without clipping. The scripted parent printed its assignment
receipt in the conversation. I did not approve a repeat in this run.
A [separate check](lever-assignment-recovery-stop-2026-12-21.md#approving-a-second-attempt-and-archiving-the-child)
covers that choice.

I repeated the [competing decisions and upgrade checks](lever-assignment-recovery-stop-2026-12-21.md#two-clients-can-see-the-same-decision).
In nine races only one of eight choices won. In 15 trials with six
terminals waiting on the same warning, confirming in all six started
one new attempt. Stopping the parent or group, archiving the child or
returning progress closed the warnings. The upgrade from schema 47 to
48 preserved stopped groups, claimed reports and queued work.
