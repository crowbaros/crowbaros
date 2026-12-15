# Keyboard and pointer checks in Lever and Lever Settings

[Threads working together](lever-issues.md#1-threads-working-together) · 2026-12-15 UTC

I ran the native galleries at `0b203c7cf7c8bc9429290f758ad6c2803df753ca`
on main `ee830e95fae93519519374ea76181cfbc8c03dab` in an isolated
Wayland session. These checks extend the [gallery walkthrough](lever-workflows-2026-12-15.md).
The galleries use sample threads and in-memory settings. The checks cover
what the windows show and where input goes. No Model or guest ran.

## Choosing a Model

In the 360 × 480 drawer I searched for `sonnet` and pressed Tab twice.
[Each result](assets/lever-keyboard-2026-12-15/search.png) named its provider
and harness. The check stayed on Claude Sonnet 4.6 in Claude Code.
Focus moved to Claude Sonnet 5.5 in OpenCode. The note below the list and
the [pointer tooltip](assets/lever-keyboard-2026-12-15/tooltip.png) both
said the thread would move to OpenCode and **Accept edits** would become
**Ask first**.

## Keeping an unfinished answer

I opened **Detach** on a waiting review, clicked **Stop** and pressed
Escape. The draft returned. In a separate run I clicked **Make independent**
and typed ` again` without clicking the answer field. The text appeared
[at the end of the draft](assets/lever-keyboard-2026-12-15/draft.png).
The gallery does not acknowledge the request to detach.

One automated pair of clicks aimed at **Detach** and **Cancel** left the
first option marked **Submitting…**. There was no picture between clicks.
Clicking the second position alone on the question produced the same image.
All eight runs that captured the confirmation before clicking **Cancel**
kept the draft, as did eight repeats with the original timing in fresh
sessions. I could not establish what received the first click in that run.

## Moving a Model through a long list

In the 800 × 640 Settings window I tabbed to the down arrow on Claude
Sonnet 4 and pressed Space repeatedly. At the
[bottom of the list](assets/lever-keyboard-2026-12-15/last.png), focus
moved to its up arrow. I kept pressing Space. The name and identifier
stayed visible [on the way back](assets/lever-keyboard-2026-12-15/return.png).
At the [first position](assets/lever-keyboard-2026-12-15/first.png), the
down arrow had focus again.

I also opened the suggestions and compaction controls, switched to Setup
and returned to Models. The [controls stayed open](assets/lever-keyboard-2026-12-15/preferences.png)
for the same harness.
