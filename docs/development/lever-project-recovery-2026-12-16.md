# Project choices and folder recovery

[Opening a project](https://github.com/crowbaros/crowbaros/issues/1319) · [Walkthrough and timings](lever-projects-2026-12-16.md) · 2026-12-16 UTC

## When a folder cannot be used

I built two fresh 1280 × 960 guests on main
`55928d9e45aafe93befcf707e7723a06166f5aea`. The installed programs
matched their builds. Both runs used scripted data and a stub Model.

The [drawer check](../../lab/void/README.md#review-a-drawer-change) at
`8c65fe0502bdf114bea25d7f3df04e2ae809d2f8` passed all 38 checks.
I inspected the 16 numbered frames. Ctrl+P focused **Open folder**.
The repository suggestion was separate from the current directory.
Two Manuscript entries showed distinct paths. I could read the extra
folder and the creation destination. Opening and creating projects
started no harness. A two-line draft survived closing the drawer.
The first ordinary question ran at home and the thread said **No project**.

At `75c2b3fca4540d14ee813370d2df345f561e717e` I used the
[two-project fixture](../../lab/void/project-timing.md) with 20 threads
and a draft. I checked the list and Ctrl+P at 360, 744, 792, 984 and
1,032 pixels, then in a separate window. I switched from Dark to Light
and repeated those steps in reverse order. At 360 pixels I set high
contrast and Large interface and monospace text in both themes.
The settings readback confirmed both sizes. This checks how the drawer
looks with those preferences. It does not measure the size of each glyph.

- The narrower layouts showed one list. Starting at 792 pixels the
  thread area appeared alongside it. The draft and both saved projects
  stayed available. Escape returned to the list in each layout.
- The focus outline stood out against both high-contrast palettes.
  Two long project names ended in ellipses, with their paths wrapped
  in full. Up focused the last one and Enter showed its primary folder.
- I entered a missing absolute path and pressed Enter. The error named
  the path. The last listing stayed visible and Ctrl+Enter saved nothing.
  Typing `/tmp` showed a [clickable destination](assets/lever-projects-2026-12-16/retry.png).
  Enter cleared the error and showed the new directory and its children.
  The project count stayed at four. Each key and its action stayed together.

All 36 checks passed in `results.json`. I inspected the 14 list and 19
picker captures. The harness start count was unchanged after setup and
the stub received no prompt. I did not test a live Model or multiple displays.

## Record and service checks

- A closed client received no reply. Its confirmed new folder appeared
  once in the saved list and the service broadcast the change.
  A simulated deadline produced one notice and retained the worker's
  result. A result already waiting at the deadline reached the client.
- A missing path, a file and a traversal through a missing component
  all failed explicit browsing. Only the initial suggestion used an
  existing parent. Home, its alias and the filesystem root were refused
  as project folders.
- Making a matched or ambiguous subfolder its own project assigned
  that thread to the new folder. Other overlapping threads kept a
  choice. Replacing a folder invalidated that candidate. A person could
  still pick a verified enclosing project without automatic reassignment.
