# A Swarm worker can take another assignment

On December 12, 2026 UTC, a client used Lever's person socket with
Ask first, an existing sign-in and isolated settings and project folders.
The official Antigravity CLI 1.5.29 made the Model calls through
`agy acp`. This extends the [single-turn checks](antigravity-worker-rows-2026-12-12.md).

1. The coordinator added one worker, cedar, with one item in `tasks`.
   The worker posted a synthetic code on the board. Lever showed the
   report on cedar's row, and the parent returned the code.
2. On the same thread, the coordinator posted another assignment on the
   board. It started no new worker. Lever showed a request for the exact
   command `printf BIRCH-359` on the second turn with the label
   “Worker from an earlier turn”. The client denied it. The parent
   reported that no reply was available. The original row stayed on
   the first turn. No conversation or call ID appeared in either turn.

The second request arrived on the parent's live session. This check
does not establish how long a worker stays active between turns or
whether it survives a CLI restart. A separate stub check exercised
attribution and denial before and after restarting Lever.
