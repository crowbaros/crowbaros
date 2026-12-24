# Long commands in a read-only Claude Code session

On December 24, 2026 UTC, a read-only delegate on the installed
**Claude Code 2.1.354** ran a 30-second and a 31-second command in its
sandbox beside a read of a slow file that took about 40 seconds. It answered
with what all three returned. Before the fix,
Lever ended such a session three seconds into a command. The same test
passed on 2.1.353, the oldest version Lever lets run commands in these
sessions, on 2.1.356, where the fault was reported, and on 2.1.358.

A scripted Model on loopback stood in for the hosted one. The account was
an empty folder with a placeholder key.

## What Claude Code sends

The CLI ran under the outer sandbox and the arguments Lever uses. All four
versions sent the same messages.

| Command | Messages |
| --- | --- |
| Ends within three seconds | None |
| Runs for longer | `task_started` at 3 seconds with `task_type` `local_bash` and `is_backgrounded` false. `task_notification` when it ends, before the tool result. |
| Runs for 30 seconds or longer | Also `tool_progress` every 30 seconds, with the command’s own call as `parent_tool_use_id` |
| Two at once | Each sends its own, matched by `tool_use_id` and then `task_id` |
| Passes a time limit of more than three seconds | `background_tasks_changed` with the command in `tasks`, then `task_updated` with `is_backgrounded` true. The command goes on after the answer. |
| Passes a time limit of three seconds or less | `background_tasks_changed` with the command in `tasks`, then `task_started` with `is_backgrounded` true. Checked on 2.1.358 only. |
| Asked to run in the background | `background_tasks_changed` with the command in `tasks`, then `task_started` with `is_backgrounded` true. The command goes on after the answer, and its end starts a turn nobody asked for. |
| Stopped with the turn | `task_notification` with `status` `stopped` |

`tool_progress` was a second fault. Lever took its `parent_tool_use_id` for
a helper, so a command would still have ended the session at 30 seconds.
Claude Code sends it for any tool, with the tool’s name. A Read of a slow
file and, with its time limit raised, a Grep of a very large one did so on
2.1.358. Every one named its own call as `parent_tool_use_id`. Lever accepts it
only for a call the session is waiting for, and only with that call’s tool. One
that names no call ends the session.

## With background commands off

Lever now starts these sessions with `CLAUDE_CODE_DISABLE_BACKGROUND_TASKS=1`.

| Command | Result |
| --- | --- |
| Runs for longer than three seconds | No task message. `tool_progress` still comes every 30 seconds. |
| Passes its time limit | Claude Code stops it and returns “Command timed out”. The delegate goes on. |
| Asked to run in the background | Refused as an unexpected parameter. The delegate goes on. |

After both of the last two, no process of the command was left while the
session was still open. Lever still checks task messages, because a version
that sent them despite the setting would bring the fault back. If one moves
a command to the background, or lists any background work, Lever ends the
session and its processes. With
the setting taken out of Lever, 2.1.354 finished the 30-second commands, and
the one asked to run in the background ended the session with that reason.

## To repeat

The [test](../../lever/tests/suite/claude_code/long_commands.rs) needs
Bubblewrap, socat, ripgrep and an installed Claude Code. CI has no Claude
Code.

```sh
CROWBAR_CLAUDE=~/.local/bin/claude cargo test --locked -p crowbar-lever --test suite -- --ignored real_claude_runs_long_commands
```

No signed-in account or hosted Model was used.
