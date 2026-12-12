# Steering an Antigravity turn through Lever

On December 12, 2026 UTC, the official Antigravity CLI 1.5.28 and 1.5.29
each took follow-up messages during a running command. The checks used
synthetic prompts, Ask first and the [existing sign-in in an isolated
folder](antigravity-authenticated-2026-12-12.md). All Model calls went
through `agy acp`.

## What the CLI reported

With 1.5.29, sending a second `session/prompt` on the same session
returned `end_turn` for the first prompt while the command still ran.
A third prompt did the same for the second. The command completed and
the answer followed the last instruction. Sending two prompts back to
back before any command also worked.

The CLI gave no separate receipt. A reply with `end_turn` could include
usage or omit it. Neither tells Lever whether the earlier prompt finished
on its own just as the message arrived. Lever treats that reply after
writing the follow-up as a handoff. It keeps the turn open for the
latest prompt.

## Through Lever

Two clients followed the same thread. The first asked to run `sleep 4`
and reply with a particular word and number. The second answered the
permission request and sent follow-ups. Both versions passed each check.

| Check | Result after resuming the thread |
| --- | --- |
| Change the requested answer once | One turn with one follow-up and the new answer. |
| Change it twice | Both follow-ups in order on one turn, with the last answer. |
| Stop after a follow-up | Turn one stopped. Turn two answered a fresh message in the same thread. |
| Send while permission is pending, then Stop | The message waited and was dropped. Turn two answered a fresh message. |

The simulated harness exercised a disconnect before the handoff. Lever
kept the message as uncertain across a restart and sent it only once.
The checks did not cover a fresh sign-in, the graphical guest or native
Swarm workers.
