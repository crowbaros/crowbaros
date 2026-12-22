# Checking who receives a recovered assignment

**Checked** 2026-12-21 for [#1061](https://github.com/crowbaros/crowbaros/issues/1061)
on `02638c0e9c9ebb9fbdb7475f67947686377290a8` over
`0341a0983a4dc60b789c1dfa606b803e31fd9a67` on main. I used the
production service and terminal, disposable stores and scripted Codex
and Claude Code processes. No live account or Model took part.

## A different reviewer at the same name

I interrupted three Codex reviews in each of three states. In the
first case the children had no session IDs yet. In the second they had
session IDs but no prompts had gone out. In the third the prompts
might already have reached the Model. I asked to resume all three in
the first two cases and to repeat just one in the third.

| Change before continuing | What reached the reviewers in each case |
| --- | --- |
| No change | Each selected prompt arrived once. The other uncertain prompts stayed on hold. |
| Switch workspace in the same store | Lever refused the decision. No prompt arrived. |
| Set a new session folder for the same workspace | Lever refused the decision. No prompt arrived. |
| Switch workspace while the accepted work is starting | The selected attempts failed before any prompt arrived. |

I also put the middle assignment in a different store from its
siblings. I changed the siblings’ workspace, signed them out or made
the account check fail. Lever refused both the group and each affected
assignment. I could resume the middle one alone. After it finished I
changed its workspace too, restored the siblings’ workspace and resumed
the remaining pair. The middle answer stayed intact. There were three
prompts and one report in assignment order, even after a restart.

In another run I held a reviewer’s account check open. Twelve status
requests and **Stop group** each took at most 3.94 ms. The pending
decision was refused. There was no prompt or report.

## A Claude Code session folder

I stopped Lever while Claude Code was starting a review, before the
first prompt. After restart the original folder and a second name for
that folder both worked. Each run produced one prompt and one report.

Selecting a different folder or pointing the existing path at another
folder blocked recovery. I restored the original and resumed once.
Switching the path after I chose Resume, during startup, produced one
report of a failed attempt. The reviewer never received the prompt.
An older assignment with no recorded folder could return progress
without sending the brief again.

**Limit.** I replaced the scripted sign-in inside the same folder.
The prompt still went through. This adapter verifies the session
folder and has no stable account ID for detecting that change.
[Check the sign-in before continuing](../../lever/README.md#recover-tasks).

## The parent and the drawer

I repeated the [parent checks](lever-assignment-recovery-parent-2026-12-21.md).
Lever refused all 48 choices against another workspace. In nine runs
with the parent opening, the children waited for its session. The
slowest status request took 3.13 ms. In 30 more runs I changed, delayed
or failed the account check without first refreshing the list of
accounts. A change before dispatch kept the prompts back. A change
before delivery held the report. Status and Stop took at most 7.66 ms.

I ran the [assignment recovery check](../../lab/void/scenarios/assignment_recovery.py)
on a fresh build. The desktop log and results recorded 19 passes and
no failures. I opened all eight captures in order.

- **01–04.** Three prompts were unsent. I resumed the middle one
  and then the pair. The middle answer stayed visible. All three
  findings appeared in order with one report on parent turn 3.
- **05–06.** I opened the repeat warning, cancelled and opened it
  again. The warning and both actions fit above the composer. The
  scripted parent’s receipt was also visible in the thread.
- **07–08.** Stop group from the terminal closed the warning. The
  drawer kept focus. The partial answer and **No report will be sent**
  survived a restart. I did not approve a repeat in this guest run.

I repeated the [concurrent decisions and upgrades](lever-assignment-recovery-stop-2026-12-21.md).
Each of nine races had one winner among eight choices. In 15 runs I
opened the same repeat warning in six terminals. Confirming together
started one attempt. Stop, archive and return closed the warnings.
The upgrade from schema 47 to 48 kept saved answers, partial work,
stopped groups and claimed reports. Both queue checks kept a later
message queued. An earlier message stayed dropped after the person
stopped the group and stayed queued when the parent stopped it.
