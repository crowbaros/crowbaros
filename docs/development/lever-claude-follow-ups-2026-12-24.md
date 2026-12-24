# A follow-up while a command runs

On December 24, 2026, the real CLIs were given a message while a foreground
command ran. **Claude Code held it until the command ended. Asked to move the
command to the background, it read the message within a second and the command
ran on.** The `send_now` request that was meant for this ended the command.

## Setup

Each CLI ran in a temporary home with no session bus and with made-up keys. A
scripted provider on loopback gave the replies, so no hosted Model ran and no
account was signed in. The npm packages of Claude Code matched the registry's
integrity hashes. Most runs of Claude Code 2.1.356 and the runs of the
versions beside it were repeated in a network namespace with loopback alone.
The command printed a line a second for 25 seconds.

| Harness | Versions |
| --- | --- |
| Claude Code | 2.1.285 (the oldest Lever accepts), 2.1.354, 2.1.356, 2.1.358 |
| Codex | 0.180.0 |
| OpenCode | 2.6.7 |

## How long each harness held the message

| Harness | Its answer | When the Model got the message |
| --- | --- | --- |
| Claude Code | `queued` at once, `started` when the step ended | When the command ended. Sent 3 seconds into a 15-second command, after 12 seconds |
| Codex | The turn's ID, in under 10 ms | When the command gave up its step, after 10 seconds by default. With `yield_time_ms` at 30 seconds, when the command ended 20 seconds later |
| OpenCode | `injected`, in 20 ms | When the command ended, 17 seconds later |
| Antigravity | Not measured | Not measured |

So only Claude Code could hold Lever's reply. Antigravity needs a signed-in
account and was not run. Lever writes it another `session/prompt` and waits for
the earlier prompt's `end_turn`, which can hold the answer just as long. An
[earlier check](antigravity-steering-2026-12-12.md) saw that `end_turn` arrive
while a command still ran.

## `interrupt` with `send_now`

Claude Code 2.1.356 and 2.1.358 advertise `interrupt_send_now_v1`. Its
description says that the CLI may move what the turn waits on to the
background, or abort the turn as a plain interrupt does. Here it always
aborted. The answer was `"send_now":"stopped"` in each case:

| Sent while | What happened |
| --- | --- |
| A command had run for 3, 4 or 8 seconds | The command was killed. Its result told the Model that the user "doesn't want to proceed" and to stop |
| A foreground subagent worked | The subagent and its command were killed |
| An MCP tool worked | The call was dropped with the same words |
| A permission request waited | The request was withdrawn and answered as if the person had refused |
| The Model wrote or had yet to write | The reply was cut off |
| Claude Code compacted, by itself or for `/compact` | The compaction failed. The automatic one began again and took its full time |
| Two messages came, each with its own request | The first ended the turn. Both were read in the next one, in order |
| Claude Code had taken the message | `nothing_waiting`, and nothing changed |

The turn ended with an `error_during_execution` result and the follow-up began a
turn of its own. The entrypoints `sdk-ts` and `claude-desktop` gave the same. An account may receive other
settings from the provider, which was not tested. Lever can't tell beforehand
which way the CLI will choose, so it does not send this request.

## `background_tasks`

This request is what Ctrl+B does in the terminal. With a `tool_use_id` it moves
that one call. All four versions of Claude Code took it.

| Sent while | What happened |
| --- | --- |
| A command had run for 8 seconds | `backgrounded: true`. The message was `started` 30 to 80 ms later in the same turn. The command ran on, and its result began a turn marked `task-notification` |
| A command had run for 1 or 2 seconds | `backgrounded: false`, and nothing changed. The CLI tells of a command's task after 3 seconds |
| The task had just been told of | `true`. The message was `started` a second later |
| A foreground subagent worked | `true`. It reported back later. The subagent's own command was untouched |
| An MCP tool worked, a permission request waited or Claude Code compacted | `false`, and nothing changed. The message was read when that ended |
| Claude Code worked on its own report, before a new prompt | `true`, and the prompt was `started` a second later |
| Two messages waited | One request moved the command. Both were read in order |

A command that failed later reported `failed` with its exit code in the
summary. The whole output was in the file the notification names. `interrupt`
with `cancel_queued` ended the turn and left the moved command running.
`stop_task` then ended it, and no turn followed. Claude Code says that it ends a
command that has run for 30 minutes in the background. Two commands in one step ran one
after the other, so the second was told of only when the first ended.

## Through Lever

A test build drove 2.1.356 and 2.1.358 with Full access, and 2.1.285 for the
first row. Times are from the start of the command.

| Check | Result |
| --- | --- |
| Follow-up after 6 seconds | Saved in 2 ms. Read at 6.0 to 7.0 seconds. The turn ended at 9 to 10 seconds with the command still running. The command ended at 25 seconds and its result came in turn 2 |
| Follow-up after 1 second | Saved in 2 ms, read at 4 seconds, when the CLI could first move the command |
| Two follow-ups after 5 seconds | Read together at 5.1 to 6.0 seconds, in order, each once |
| Follow-up, then Stop | The turn and the command ended. The action kept its output and says that it was stopped |
| Follow-up, then Stop or Stop all once the Agent had answered | The turn had ended at 8 to 9 seconds and the thread still worked. The command ended within 2 seconds of the Stop and no turn followed. The next message began turn 2 |
| Delete, a changed setting and the next message while the command ran on | Delete was refused as `working`. Turn 2 was answered at 9 seconds in the same process, and the command still ran |
| A message that changed the mode, then Stop at once | The new turn and the command ended within 2 seconds. The command's action kept its output. Delete then went ahead |
| Follow-up while a permission request waits in Ask first | The request stayed. After it was allowed at 6 seconds, the message was read at 10 |

## The answer that was only a thought

In the first report of this fault, the Agent answered the question in its
reasoning and not in its reply. Both ways of delivery put the message in the
same place: at the end of the tool result, with a note that the user sent it
and that the Agent should address it as it goes on. A scripted Model can't show
whether a real one then replies. Lever adds no words of its own to the message,
so no cause was found in it.

## Not covered

- A hosted Model, a signed-in account and Antigravity.
- A real desktop session.
- What a moved command does past the CLI's 30 minutes.
