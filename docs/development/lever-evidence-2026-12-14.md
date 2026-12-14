# Checking a review against the current folder

[Trace a finding](https://github.com/crowbaros/crowbaros/issues/1059) · 2026-12-14 UTC

I used a clean build of `ddeabc0ac1752cd1a3cd45ae902f15ae31f0f73b` on main at
`7a777fff7592625daad7dcce00b00855f796d98c`. I ran the drawer in a
1280 × 960 graphical guest. Scripted Codex and OpenCode harnesses
supplied the answers and reported the acts. The folder, Git repository,
settings, service, shell, input and socket reconnect were real. Some
captures show just the relevant part of the drawer.

## A finding and a recheck

1. In a Git project, the parent asked for three reviews on turn 2.
   I left a draft in the parent and opened **Trace restart recovery**.
   The [assigned answer](assets/lever-evidence-2026-12-14/answer.png)
   said the retry count reset on restart. Lever showed no change to the
   recorded revision, folder or settings.
2. I edited `retry.py` without committing and chose **Refresh**.
   [Files changed](assets/lever-evidence-2026-12-14/edit.png) appeared
   while the revision stayed the same. The comparison did not identify
   the file. I knew which one it was because I made the edit.
3. I opened [turn 1](assets/lever-evidence-2026-12-14/source.png).
   The reviewer had finished. Its reported test command had failed.
   I followed the parent link to the turn with the original request.
   The parent still had its draft.
4. I reopened the review, committed the change and touched Lever’s
   settings by appending a newline. **Refresh** showed the original and
   [current revisions](assets/lever-evidence-2026-12-14/revision.png)
   and flagged the settings change. A change to the file need not
   change the effective settings.
5. I chose **Draft recheck**. The [prepared message](assets/lever-evidence-2026-12-14/prepared.png)
   quoted the first sentence of the finding. The evidence stayed open.
   I cleared the draft and prepared it again. Only turn 1 existed. I edited the
   [draft](assets/lever-evidence-2026-12-14/draft.png), closed and
   reopened the drawer, then interrupted its connection to Lever
   through a forwarding socket. The text survived both interruptions.
   I pressed Enter to send the message.
6. The [follow-up](assets/lever-evidence-2026-12-14/rechecked.png)
   had its own comparison. I checked the stored text. Turn 1 still had
   its original answer, turn 2 held exactly what I sent, and the parent
   had its original return and no extra turn. Its draft was intact.

## A folder without Git

In a second project, the child returned an answer of 69,323 UTF-8 bytes.
Its first page ended at a character boundary. The drawer labelled the
[partial answer](assets/lever-evidence-2026-12-14/cut.png).
**Read more** restored the [whole text](assets/lever-evidence-2026-12-14/whole.png),
which matched the script byte for byte. Lever reported [no file changes](assets/lever-evidence-2026-12-14/plain.png)
and an unknown revision. I edited the file and chose **Refresh**.
[Files changed](assets/lever-evidence-2026-12-14/plain-edit.png) appeared.
There was still no revision to copy.
I returned to the parent and deleted the child. The task lost its
[link](assets/lever-evidence-2026-12-14/deleted.png) in the drawer and
in the service reply.

## Window sizes

The shell’s gallery at `90f9152618f006be0f9a267d9757ee98f08dc186` on the
same main commit supplied two fixed examples. In a [420 × 480 window](assets/lever-evidence-2026-12-14/edge.png)
the first sentence and **Jump to answer** keep the answer in reach. In a
[1040 × 760 window](assets/lever-evidence-2026-12-14/related.png) the review
reports a read and the parent reports an edit with the same path. That
overlap does not establish which file changed after the review.

## Limits

This checks how Lever records and displays a review. It does not
establish what a Model read or whether a test passed. I did not use
live inference, sign in to a provider, share a real window, run a
screen reader, reboot or test hardware.
