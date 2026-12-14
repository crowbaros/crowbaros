# Resizing the thread list and the review

[Lever L11](lever-issues.md#l11-check-the-review-drawer-on-a-running-desktop) · 2026-12-14 UTC

I used a 1280 × 960 desktop guest with Fulcrum, the shell, the bridge and
Lever. Scripted Codex and OpenCode harnesses ran the same review of a
retry policy. The pictures show fixture data.

## Review navigation on main

I repeated the [review walkthrough](lever-drawer-answers-2026-12-14.md)
on a clean build of main at `7a746f0169e7e754c6c57ce3191ee69aa7bc71e6`.
I closed and reopened the drawer, disconnected and reconnected the shell,
switched reviewers and moved the answer to a window and back. The field
kept `restarts first please today`. I stopped the second reviewer and
checked the third was still active before stopping the parent.
Opening a review and going back kept the row at y = 219 in a long reply
and [y = 416 on an earlier page](assets/lever-columns-2026-12-14/history.png)
after ten more turns. Alt+2 sent `Network loss`. **Stop parent** stopped
the two active reviewers and kept the open one in front. In another group
I submitted a custom answer and got two results and a failure. With one
result, one failure and one stopped review, the partial result opened the
[completed review](assets/lever-columns-2026-12-14/result.png).

## Moving the columns

I used a clean build of `3dd49cf6b15e6219820703d9a55cbf64992e81fb`
on that main revision. All widths below are in logical pixels.

1. With a draft in the parent, I widened the drawer to 1,160 and dragged
   the list from 288 to 336. I kept typing, opened the working reviewer,
   started a second draft and narrowed the list to 256.
   [Dragging the review edge](assets/lever-columns-2026-12-14/drag.png)
   widened the review to 512.
2. I opened the waiting reviewer, started a custom answer, narrowed the
   review to 436 and kept typing. I shrank the drawer to two columns,
   then one. The answer and both chosen widths came back when I widened
   the drawer and when I closed it and opened it again.
3. In the [separate window](assets/lever-columns-2026-12-14/window.png)
   I set the list to 232 and the review to 388. Back in the drawer the
   widths matched. I could read `restart later please` in the answer,
   `draft note` in the working review and `check the limit` in the parent.
4. I tabbed to the [list edge](assets/lever-columns-2026-12-14/focus.png).
   Right moved it 16 pixels, Shift+Left moved it back one. Home and End
   reached 224 and 800. With [360 pixels left for the conversation](assets/lever-columns-2026-12-14/title.png)
   the title stayed readable and the actions shared a menu. Enter reset
   the list only. Double-clicking the other edge reset the review.
5. I chose 256 and 468, then opened Lever Settings, chose **Wide (48%)**
   and switched to **Popped-out window**. The window fitted the review
   into 424 pixels. Docking showed the answer on its own. Widening the
   drawer [restored both choices](assets/lever-columns-2026-12-14/restored.png).
   The saved widths stayed at 256 and 468 throughout.

I did not exercise a reboot, live inference, account sign-in or physical
hardware.
