# Resizing Lever with the keyboard

[Column controls](https://github.com/crowbaros/crowbaros/issues/1121) · 2026-12-14 UTC

I checked the bounds from the [column walkthrough](lever-columns-2026-12-14.md)
on a clean build of `1dc3cd26578884b47e0dd6db68619652602bb450`, based
on main at `7a746f0169e7e754c6c57ce3191ee69aa7bc71e6`. The same 1280 × 960
guest setup used scripted harnesses and a forwarding socket.

- At a [review width of 360](assets/lever-columns-2026-12-14/min.png),
  the Model, effort, access, Stop control and question fit. The thread list
  was 224 pixels wide. When I disconnected the shell from Lever, the
  [Offline badge](assets/lever-columns-2026-12-14/offline.png) fit beside
  Threads and the waiting count stayed on the thread. Reconnecting
  restored the parent and kept the unfinished answer.
- I widened the review to 494 pixels, popped the drawer out and docked it.
  The review fitted the window and returned to 494. The answer read
  `restart soon`. The parent still had its own draft.
- I dragged the list edge from 224 to 304. Escape before releasing the
  pointer put the edge back at 224. The saved widths were unchanged.
  I typed more in the parent without clicking back into the field.
- I tabbed to the edge. Right moved it 16 pixels and Shift+Left moved it
  back one. At [239 pixels](assets/lever-columns-2026-12-14/step.png) I
  could see which column had keyboard focus. Home and End took the list
  to 224 and 800. Enter reset the list, leaving the review at 494.
  Double-clicking the review edge reset the second width. The unfinished
  answer was still there.

The layout tests checked the numbers exposed to assistive technology.
I did not run a screen reader, sign in, use live inference, reboot the
guest or test hardware.
