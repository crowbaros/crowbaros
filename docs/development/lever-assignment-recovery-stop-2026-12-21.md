# Stopping a held group during confirmation

**Checked** 2026-12-21 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `201cd89b303a4bd50a8d1758d76b3dd2713128fe` over
`260a21cad6544ad852d92fb1c43f43113831413d` on main. I used
synthetic assignments and a scripted Codex app server. No live Model or
account was involved in these checks.

## The drawer and terminal

I ran [the assignment recovery scenario](../../lab/void/scenarios/assignment_recovery.py)
on a fresh build in a disposable guest. The shell, Fulcrum, Lever,
terminal client and launcher service matched the build. The desktop
log and results recorded 19 passes and no failures. I opened the eight
captures in order.

| Frame | Input and result |
| --- | --- |
| 01 | I interrupted Lever while the harness checked an assignment. Three rows said **Prompt not sent**. Each had **Resume**. The group offered **Resume 3 unsent**, **Report and close group** and **Stop group**. The terminal listed the same choices. |
| 02 | I resumed the middle assignment. Only its prompt reached the harness. Both clients showed Finding 2. The drawer offered to resume the other two. |
| 03 | I resumed the other two together. Their rows showed elapsed time. Finding 2 stayed marked **Answer saved**. |
| 04 | I released the third answer, then the first. The parent received one report on turn 3. The drawer showed Finding 1, Finding 2 and Finding 3 in order. |
| 05 | I interrupted a separate assignment as it began to reply. The drawer kept its last progress and said **Prompt may have been sent**. The terminal offered a repeat or a report. |
| 06 | I chose **Send again…**. The warning and both actions fit above the composer. I chose **Cancel** and reopened the same warning. |
| 07 | I ran `crowbar-agent stop-group` in the terminal. The warning closed. **Group stopped** and **No report will be sent** appeared. The three saved answers from the other group remained visible. |
| 08 | I restarted Lever. Both clients still showed the Stop. No recovery choice returned. The interrupted child kept its partial answer. |

I could read the progress, warning and controls in full. The scripted
parent printed its raw assignment receipt in the transcript. Across
the run the harness received each of the four prompts once, and only
the completed group sent a report.

## Reading the recovery choices

I opened all 42 captures of [the seven scenes](../../apps/shell/README.md#assignment-recovery-scenes)
in order. I checked light and dark themes in a 360-pixel drawer with
default text, a 760-pixel drawer with large text and a 1,024-pixel
window with large text.

The drawer offered **Resume** for each unsent prompt and **Resume 2
unsent** for both. The warning about repeating an action or charge
wrapped above **Cancel** and **Send again**. Neither action overlapped
the composer. Some long titles and answer previews ended in ellipses.
I could read the full warning, the last progress and each action even
at the narrowest width.

I could distinguish a running command from a request marked **Waiting
for you**. The saved answers offered one return. The interrupted parent
pointed to turn 3 and said the report would not be sent again. The
stopped group kept the saved answer and offered no recovery. These
captures show the layout. The guest run exercised the controls.

## Two clients can see the same decision

I interrupted Lever before any of three prompts reached the harness.
After restarting, I read the three task IDs and the group's revision.
I opened four drawer connections and four person connections, then
released all eight requests together. Each request carried that same
revision.

I ran each of these cases three times.

| Requests | Result |
| --- | --- |
| Eight choices for the remaining group | One started all three assignments. |
| Eight choices for individual assignments | One started one assignment. |
| Individual and group choices together | One won. I saw both kinds of choice take effect in separate runs. |

In each of the nine runs Lever refused the other seven requests. It
also refused the same requests again after the winner finished. If
one assignment had started, I read the new revision and resumed the
remaining two together. Each prompt reached the harness once. Every
child retained its interrupted first turn and answered on its second.
The parent received one report with all three answers in assignment
order. After a second interruption the report, task IDs, original
turns and prompt counts were unchanged.

## Six terminals showing the same warning

I interrupted an assignment after the harness began to answer. Six
terminal clients ran `crowbar-agent recover` with `--send-again` for
the same task. I waited for all six warnings before making a choice.
Each client asked for confirmation and explained that another attempt
could repeat an action or charge. I ran each case three times.

| Action | What reached the harness |
| --- | --- |
| Confirm in all six terminals | Exactly one new attempt. A further interruption required a new decision. |
| Stop the parent | No new attempt or report. |
| Stop only the group | No new attempt or report. The group stayed stopped. |
| Archive and restore the child | No new attempt or report. The saved partial answer stayed visible. |
| Return progress to the parent | No new attempt. One report identified the child turn and included its partial answer. |

In the last four cases all six prompts closed before I typed an answer.
Each terminal said the group had changed. Across all 15 runs I checked
the original partial answer and tried the old decision after another
restart. The original turn was unchanged, the old decision failed and
Lever replayed nothing.

## Upgrading a saved group

I started the service from `260a21cad` with schema 47, interrupted it
at each boundary and opened the same stores with schema 48. I checked
database integrity and foreign keys. Both versions used the scripted
harness from the earlier revision. For the claimed report I added a
pause to that script when the parent received the report.

- I stopped a group with one saved answer while an assignment in
  another group was working. I exercised Stop from the person and
  separately from the owning parent. Another parent could not stop it.
  Repeating Stop was safe. The answer remained readable. The other
  group needed a decision. I stopped it too, restarted, and verified
  that neither group sent another prompt or report.
- I interrupted the parent after it claimed a report. Both restarts
  pointed to the interrupted second turn. There was one parent report.
- I also stopped the service before the harness got a prompt. Schema
  47 lacks the record that proves the prompt stayed unsent. Both
  restarts required a decision and refused a group continuation.
- In three more stores I interrupted a group with one completed answer
  and one partial reply. A separate group was already stopped. I used
  `crowbar-agent tasks` and `recover --return` after the upgrade. The
  parent received one ordered report. It marked both entries as
  untrusted evidence and identified the partial reply and possible
  earlier send. The completed and partial turns stayed unchanged.
  Neither the upgrade nor a subsequent restart sent another assignment.
  I could not use an older decision to repeat a prompt or the report.

I checked the saved queue separately. The harness declined to steer
a queued message and the interruption had yet to finish. After Stop,
I stopped the service and inserted a later queue entry into the test
store. That entry was synthetic because this harness could not accept
a second send before stopping. Through the upgrade and two restarts,
the person's group Stop dropped only the first message. The parent's
cancellation left both messages queued. The
[group Stop tests](../../lever/tests/in_process/service_in_process/review_returns/group_stop.rs)
exercise the arrival of a follow-up through the service.

## Approving a second attempt and archiving the child

On `8d5f9122f` over `8a73adf43` on main I ran the assignment recovery
scenario with extra steps after the first warning. I used a fresh build,
a disposable guest and a scripted harness. All 29 checks passed. I
inspected all eleven captures in order. The first six followed the
[original walkthrough](lever-assignment-recovery-2026-12-21.md).

I chose **Cancel** and opened the warning again. The harness still had
only the original prompt. I confirmed **Send again** once.

| Frame | Drawer and terminal |
| --- | --- |
| 06a | The reviewer was working and the group said **Group resumed**. The child had two attempts. Its first turn was unchanged. |
| 06b | I interrupted Lever again. The same last progress and **Prompt may have been sent** reappeared. The decision had a new revision. Both clients required a fresh choice. |
| 06c | I opened the warning and archived the child. The warning closed. The last progress stayed visible and neither client offered another attempt. |
| 06d | The restored child still contained its partial answer. Its assignment stayed stopped. Only **Report and close group** remained available. |
| 07 | I stopped the parent. Both clients kept the three answers from the first group and offered no recovery. |

My first check expected **Send again** to reappear when the thread was
restored. That check timed out. Archiving stops the assignment, so I
checked the restored thread and the assignment separately. The thread
was visible and unarchived, the assignment stayed stopped
and the terminal offered only the report. The harness logged exactly
two attempts for the one prompt I chose to repeat.
