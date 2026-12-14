# Following three reviews on the CrowbarOS desktop

[Lever L11](lever-issues.md#l11-check-the-review-drawer-on-a-running-desktop) · 2026-12-14 UTC

I built Base from clean main at
[`189c5a6ee`](https://github.com/crowbaros/crowbaros/commit/189c5a6ee434232e5f9c4456b7b0a79f830cd864)
and opened the Agent on a 1280 × 960 graphical guest. The shell, Fulcrum,
Lever, task records and bridge ran in the guest. Two scripted programs spoke
the Codex app-server and OpenCode ACP protocols. All prompts, work and
Model names in the pictures are fixture data.

In a sample project, turn 2 of **Review the retry limit** used the bridge to
start three reviews. OpenCode finished **Check the attempt limit**. Codex
kept **Trace restart recovery** running and asked which failure to check in
**Review test coverage**. While the third review waited, Lever still recorded
it as working. Its outstanding request is what the drawer calls **Waiting
for you**.

## Main

- [The group](assets/lever-drawer-2026-12-14/main.png) showed the purpose,
  two harness marks, Models, effort, read-only access, progress and elapsed
  times. I opened the question from above the conversation and from beside
  the second reviewer. Both visits opened the third child.
- I typed `timeout`, closed and reopened the drawer, then appended `s`.
  I also broke the shell's connection with `restart` in the answer field.
  I could append `s` after reconnecting. A forwarding socket in the
  disposable guest closed just that connection. The shell and Lever stayed
  up through the disconnect.
- I checked the 360-pixel drawer, a wider drawer and the separate window.
  The parent draft survived **Back**, but the first characters typed after
  clicking it did not reach the composer. At minimum width I could barely
  see the Model picker. [The narrow child](assets/lever-drawer-2026-12-14/main-child.png)
  offered controls outside its assignment.
- Stopping the second child left the third working. Stopping the parent
  stopped the third child and left the first done. The parent still had
  two turns. I folded and reopened the group. After scrolling up through
  a longer reply, I opened the first review and returned to the same row
  at y = 275.
- In a second parent I added ten turns with seven large acts each. The
  latest page began at turn 4 and carried three earlier tasks. **Show
  earlier turns** restored turns 1–3 with the group on turn 2. The
  separate earlier-task list cleared. The waiting shortcut and **Back**
  returned to the same page with the first row at y = 375.

## Drawer walkthrough

I repeated the exercise on a clean build of
`0e00b12d3d2e58d517c6e5b5d5359549683a9b2b` from the same main revision.
I used the pointer and keyboard in the guest, checked which controls the
shell reported and read the saved turns and task states back from Lever.

1. In a 427-pixel drawer I typed `check` in the parent and chose
   **Waiting for you**. I typed `restart` in the third review, closed the
   drawer, opened it again and typed `s`. I disconnected the shell from
   Lever, waited for the next connection and typed ` first`. The field
   read [`restarts first`](assets/lever-drawer-2026-12-14/reconnected.png).
   I never clicked back in the text field.
2. I chose **Back** and typed ` again`. The [360-pixel drawer](assets/lever-drawer-2026-12-14/minimum.png)
   showed `check again`, the Model, effort and access. I opened the
   second review, typed `log` and widened the drawer to
   [960 pixels](assets/lever-drawer-2026-12-14/beside.png). **Hide review**
   returned to the parent. The second and third reviews were still working.
3. I reopened the second review and found `log`. **Waiting for you** above
   the parent opened the third review beside it. I typed ` please`, used
   Ctrl+O to open the [separate window](assets/lever-drawer-2026-12-14/window.png),
   typed ` today` and pressed Ctrl+O again. The answer still read
   `restarts first please today`.
4. I switched to the second review, checked its draft and chose **Stop
   review**. Lever reported done, stopped and working in request order.
   I returned to the parent and chose **Stop parent**. The [third review
   stopped](assets/lever-drawer-2026-12-14/stopped.png). No return started
   and the parent still had two turns. I folded the group, checked that
   the rows disappeared, opened it and typed ` now` in the parent.
5. I sent a follow-up that produced a long reply, scrolled up, opened
   the first review and went back. Its row stayed at y = 260. In another
   thread I repeated the ten-turn exercise from main. The first page
   began at turn 4. **Show earlier turns** restored turn 1 and moved the
   group out of the earlier-task list. I visited the waiting child and
   [returned to turn 2](assets/lever-drawer-2026-12-14/history-back.png).
   The first review stayed at y = 416.
6. I opened the question again and pressed Alt+2. Lever recorded
   `Network loss` on the third child. With that child still in front I
   chose **Stop parent** in the other pane. Both active reviews stopped,
   the first stayed done and the third stayed in front.

## Partial results

I made the second reviewer report a failed turn in two more groups.
In one, **Submit answer** sent `restart after the second attempt` to
the third child. It finished. The parent received two answers, one failure
and a third turn for the combined result. In the other group I stopped
the parent while the question was open. [Read partial result](assets/lever-drawer-2026-12-14/interrupted.png)
opened the only completed review. I went back and opened the failed one.
Its diagnostic appeared without an action to resend the Agent's brief as
a personal message.

## Coverage

The guest ran the dark desktop. The native [drawer gallery](../../apps/shell/README.md)
also showed the [three columns in light appearance](assets/lever-drawer-2026-12-14/light.png)
and a [folded success](assets/lever-drawer-2026-12-14/complete.png) with
synthetic records. The gallery checks layout. It does not run the harnesses.

This exercise did not use live inference, test provider authentication,
restart the machine with an unfinished answer or run on hardware. The
[provider trials](lever-council-isolation-2026-12-14.md) cover live reviews
separately.
