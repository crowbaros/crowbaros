# Which turn needs a recheck?

[Trace a finding](https://github.com/crowbaros/crowbaros/issues/1059) · 2026-12-14 UTC

I ran the shell and Lever in a 1280 × 960 guest from a clean build of
`8b75e6bd58f3f22cd6a1c2c269f832e10622e05f`, based on main
`7a777fff7592625daad7dcce00b00855f796d98c`. A scripted Codex harness
produced three different outcomes in the same review. These captures
show the review pane. The [earlier walkthrough](lever-recheck-2026-12-14.md)
covers sending, reconnecting and preserving the original answer.

## Only the follow-up differs

I added a temporary file after the first answer, refreshed and sent a
recheck. I closed the drawer, removed the file and reopened it. The
folder matched the original comparison again. The warning named turn 2
and the draft quoted its answer. I checked the stored turn count,
original answer and group return before clearing the draft.

![Warning and draft for the second turn](assets/lever-follow-up-2026-12-14/follow-draft.png)

## The first page ends before the last act

The reviewer gave a progress report, ran a command at byte 70,033 and
finished with a recommendation. The turn contained 70,120 bytes of text.
The partial answer offered **Read more**. The draft referred to turn 1
without quoting the progress report. I cleared it, loaded the rest and
prepared another draft. This one quoted the recommendation. Neither
draft started a second turn.

![First page with a draft that names the turn](assets/lever-follow-up-2026-12-14/first.png)
![The conclusion after Read more](assets/lever-follow-up-2026-12-14/conclusion.png)

On a run at `7e3530985`, the composer clipped the start of a draft until
the pointer moved. **Clear** moved up by a line or two with the text.
On this build, I recorded its bounds before and after moving the pointer
in all three drafts above. They matched each time. A click at the
original centre cleared each draft.

## A reviewer stopped without answering

Turn 1 stopped with zero bytes of answer. I added a file and chose
**Refresh**. The comparison said **Files changed since turn 1**. The
draft asked for a review of the original assignment. I sent it and
checked the stored second answer. The pane kept the stopped turn,
showed the answer on turn 2 and named that turn in the comparison.

![A retry of the unanswered assignment](assets/lever-follow-up-2026-12-14/retry-brief.png)
![The answer in its own turn](assets/lever-follow-up-2026-12-14/retried.png)

I used no live Model, provider account, real Share, screen reader or
physical hardware. The scripted command and test reports demonstrate
how Lever presents a record. They do not validate the sample program.
