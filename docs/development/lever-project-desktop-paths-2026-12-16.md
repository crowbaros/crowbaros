# Checking folder actions and quoted filenames

I repeated the [desktop walkthrough](lever-project-desktop-2026-12-16.md)
and the [source review](lever-project-desktop-review-2026-12-16.md)
on 2026-12-16 UTC. Both guest builds used main
`d7b7cb8d2c2d032925460d334682e6ebb2257910` as their base. I read
`results.json` and `desktop.log` and inspected the numbered captures in
order. The guest ran OpenCode with a local scripted Model.

## Folder actions

At `46b4d8f6fb2db153ce598ab6f7b41ed1e422ace4`,
`lab/void/desktop_check.py --only drawer` passed 80 checks with 31
captures. I opened Manuscript, added Drawings and reopened the project
after restarting Lever. In 01d and 01g both folders had a Files action
and a terminal action. All four paths and the keyboard hints fit. The
focus ring stayed on **Add folder**. The drawer showed the same five
projects after restart. Clone cancellation, retry, an empty checkout
draft and four separate first messages all passed.

## Quote review

At `c41e564372cc8d5108fdb0ded3b97c9d48084871`,
`lab/void/desktop_check.py --only project-desktop` passed 30 checks
with 20 captures. I found Atlas by name and by its additional folder.
Files and both terminals opened at the selected locations. I checked
the two terminal paths with `pwd`.

The Editor file had two spaces in `field  notes.txt`. At
`d9dcd70866678d58ac9a368b404a47b1d64eb1ac`, the path wrapped between
those words in 09a and 10a. At `c41e56437` the path had its own
line under **From Editor**. I could read the whole filename and the
line number together in each capture. The scripted requests preserved
both spaces. The first selection went to a new Beacon thread and the
second went to **River crossing review** in Atlas. Neither review sent
anything until I chose **Send**.

I declined the terminal request. The Model received a refusal and no
private terminal text, unselected file contents or unsent draft.
Return reached the same Editor on workspace two. I reopened the
original Beacon draft with the text intact and no extra quote.

The guest used one 1280 × 960 display in Dark with default text size.
The two-window focus change ran in a headless Shell test. I did not
exercise a second display, physical hardware or live inference.
