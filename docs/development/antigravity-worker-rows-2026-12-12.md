# Following Antigravity workers in a turn

On December 12, 2026 UTC, a client used Lever's person socket with
synthetic assignments, Ask first and an existing sign-in in isolated
settings and project folders. The official CLI made every Model call
through `agy acp`. These checks follow the [launch and cancellation
probes](antigravity-workers-2026-12-12.md).

## What the person saw through Lever

| CLI | Check | Result |
| --- | --- | --- |
| 1.5.28 and 1.5.29 | A worker requested a shell command | The request identified the subagent and showed the exact command. Allow once let the command run. Its act and the report appeared under the worker. |
| 1.5.28 | Stop during a running command | The start marker appeared. The finish marker was still absent after the command would have finished. Both the worker and the parent stopped. The next turn succeeded. |
| 1.5.29 | Two Swarm workers ran different commands | The requests arrived in reverse order. Each matched the worker with that assignment. Both start markers appeared before Stop. Both rows and the turn stopped. Neither finish marker appeared after the full wait. The next turn succeeded. |
| 1.5.29 | Stop at a worker request | A follow-up queued, Stop withdrew the request and dropped the follow-up. No command ran. The thread answered a new message. |
| 1.5.29 | A follow-up during a worker command | Lever steered it into the turn. The worker reported to the same row and the parent included the additional code in its answer. |
| 1.5.29 | A subagent and a Swarm worker each asked a question | Each form identified its worker. Choosing Pear returned Pear in each parent's answer. |
| 1.5.29 | A single subagent, a single Swarm worker and two batches | One batch used `n` with a common brief, the other used `tasks` with different codes. Each worker had its own assignment and report. The same rows appeared after restarting Lever. |

## How Lever matches the work

The launch and its completion carry the same call ID, tool name and
arguments. The CLI sends worker acts, requests and questions on the
parent's session with the worker's conversation ID as a prefix on the
tool call ID. The launch itself omits that conversation ID.

Lever reads the CLI's subagent and message records inside the instance's
settings folder. A match needs a supervisor entry and a launch message
from this parent to this worker with the same call and arguments. Swarm
also needs the roster to match. The reads run off Lever's loop. Each
lookup can hold that CLI's incoming messages for up to one second.
Lever limits the number of workers, directory entries, files and bytes
it reads. The local records give no authority to make a tool call.

At the end of the turn Lever looks for new messages to the parent or
new posts on the same Swarm board under the same worker name and
conversation. A report shows what the worker said. It cannot prove that
a process has exited. Stop targets the parent session. Lever sends no
command to a conversation ID taken from a file.

These checks did not cover a fresh sign-in, the graphical guest, a
worker running beyond its parent prompt or a separate Stop control for
one worker. A fresh import depends on what the CLI replays.
