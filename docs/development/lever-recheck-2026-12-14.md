# Checking a finding in a separate turn

[Trace a finding](https://github.com/crowbaros/crowbaros/issues/1059) · 2026-12-14 UTC

I repeated the [desktop walkthrough](lever-evidence-2026-12-14.md)
on a clean build of `8e9b064778038d300fc58788583e38f58f2d9320`.
The base was main at `7a777fff7592625daad7dcce00b00855f796d98c`.
The 1280 × 960 guest ran the shell and Lever with scripted Codex and
OpenCode harnesses. The captures show the window and the review pane.

## Sending a recheck

I edited the file, refreshed, followed the assignment and returned to
the parent. I committed the edit, touched the settings file and refreshed
again. Lever showed all three changes. I prepared a recheck, opened the
[window](assets/lever-recheck-2026-12-14/window.png) and returned to the
drawer. The draft stayed with the reviewer. Clearing it and preparing it
again left one turn. I edited the text, closed and reopened the drawer,
interrupted the connection to Lever and sent the message after reconnecting.

The [two answers](assets/lever-recheck-2026-12-14/rechecked.png) had
separate comparisons. The warning named turn 1. I compared the saved
turns. The first answer and the group's return to the parent were intact.
Turn 2 held exactly the text I sent. The parent still had its draft.
In a folder without Git, **Read more** restored all 69,323 bytes of the
answer. An edit showed up on refresh. After deletion the task had no
child link.

## Comparing files and following the work

In the native gallery at `021f1630ace6a3ab7fb251daa61b3878039a1b27`
on the same base, the [work links](assets/lever-recheck-2026-12-14/related.png)
show a path both harnesses reported. That overlap gives the person a
place to look. Lever cannot tell which file changed from the comparison.
The [prepared draft](assets/lever-recheck-2026-12-14/draft.png) names
the reviewer and leaves those links in reach. The [420 × 480 view](assets/lever-recheck-2026-12-14/edge.png)
has a direct way back to the full answer.

Separate automated tests covered two groups on one parent turn,
switching reviewers while a check was running, a competing message
before submission, delivered and undelivered captures, and new text
after reconnecting with a partial answer. The gallery uses fixed data.
I did not use live inference, a provider account, a real Share, a screen
reader or physical hardware.
