# Answering a review and stopping attached work

[Lever L11](lever-issues.md#l11-check-the-review-drawer-on-a-running-desktop) · 2026-12-14 UTC

The [desktop walkthrough](lever-drawer-2026-12-14.md) records a baseline
on main at `189c5a6ee434232e5f9c4456b7b0a79f830cd864` in `main.png` and
`main-child.png`. Its other pictures are from branch build `0e00b12d3`.
The disconnect came from a forwarding socket while text was in the answer
field. The last Stop in the walkthrough used the second parent, the one
with ten additional turns.

I repeated the exercise on a clean branch build of
`f54750a1368d834c7952e4e204b5cd0fb6fd64dd` based on the same main commit.
The 1280 × 960 guest ran Lever, Fulcrum, the shell and the bridge with
scripted Codex and OpenCode harnesses. The captures contain fixture data.

- In the [360-pixel drawer](assets/lever-drawer-2026-12-14/stop-all.png)
  I could see the Model and type into the parent draft as soon as I
  returned. The child offered file references without attachments or
  permission changes.
- I chose **Waiting for you** from the parent and beside another review.
  Both opened the third reviewer. I kept typing after closing and reopening,
  a shell disconnect, switching reviewers and moving to the separate
  window and back. The answer read `restarts first please today`.
- I stopped the second reviewer and checked that the third was working.
  **Stop all** left [one result available](assets/lever-drawer-2026-12-14/stopped-result.png).
  The parent still had two turns. After folding and opening the group,
  I could type in the draft. With a longer reply, visiting a reviewer and
  returning left its row at y = 219.
- In the second parent I loaded the earlier page and opened the question.
  Back restored the same row at y = 416. Alt+2 sent `Network loss` to the
  child. **Stop parent** left it open and stopped both active reviewers.
- With a scripted failure I submitted `restart after the second attempt`.
  Two answers and a failure returned to the parent. In a separate stopped
  group, **Read partial result** opened the sole successful reviewer.
  Opening the failed reviewer offered no way to resend the Agent’s brief
  as a personal message.

A native layout test also exercised nine choices and ten lines of custom
text. Previous and Next kept both answers, and the buttons fit at 420 × 480.
The guest did not exercise live inference, sign-in, a reboot with a draft
or physical hardware.
