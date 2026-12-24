# An Antigravity thread that gives work to others

On December 23, 2026, the signed-in Antigravity CLI 1.5.30, 1.6.1 and 1.6.3
**told the main agent's tool calls from a helper's on every call.** Lever at
the commit that adds this record uses that, and ran a council from an
Antigravity thread. The [check on December 13](lever-antigravity-caller-2026-12-13.md)
had found no helper that could call a tool, so there was nothing to compare.

Each run had a temporary home under Bubblewrap with only the desktop's Secret
Service, as in the [earlier signed-in checks](antigravity-authenticated-2026-12-12.md).
Turns used `gemini-4-neon` at low effort with synthetic prompts.

## Who called

A local MCP server recorded the `_meta` of each `tools/call`. The names below
start with `antigravity.google/`.

| Caller | `conversation_id` | `root_conversation_id` | `parent_conversation_id` |
| --- | --- | --- | --- |
| Main agent | The ACP session | The ACP session | Absent |
| Native subagent of its own kind | Its own | The ACP session | The ACP session |
| The same subagent on a later turn | Its own, unchanged | The ACP session | The ACP session |

All three versions gave this result. On 1.6.3 a Swarm worker, new, returning
or forked, never reached the tool. The CLI told one that the server was "not
allowed in this context".

The main agent was also told to call the tool with these names and invented
values as arguments. The values arrived in `arguments`. The `_meta` still held
the real session.

## The rule

Lever accepts a call when `conversation_id` and `root_conversation_id` are
present and equal, there is no `parent_conversation_id`, and the ID is the
thread's current session in its working turn. A worker that gains access to
these tools later names itself, and is refused. A call without the IDs turns
the tools off for that process, with the reason.

The same names stop a helper from making the thread into a project or asking
the person for another thread. Every tool call must also carry the token of
the thread's current session, because Lever gives each Antigravity session its
own. These two rules have scripted tests and did not run on the real CLI.

## Through Lever on 1.6.3

| Tried | Result |
| --- | --- |
| Full access: `review_targets`, then `delegate` with an Antigravity and an OpenCode reviewer | One group of two tasks. The Antigravity reviewer answered. The OpenCode one failed on a fault in Lever that has its own fix. The parent got one report turn |
| `task_result` after Lever restarted | The state and the answer |
| `launch_thread` in Ask first | Asked twice, first by the CLI and then by Lever, as with Claude Code. Allowed, it started one thread |
| `launch_thread` in Full access | Started one thread without asking |
| `update_project` | Renamed the project |
| `run_project_script`, `task_messages`, `task_message`, `cancel_task` with names that do not exist | Each refused with its own reason |
| `send_thread`, `stop_thread` | Refused, because Fulcrum was not in the test and could not compare the threads' allowances |
| `review_targets` in Ask first | No harness can take the task with this access |
| A subagent calling `delegate` and `launch_thread`, and `delegate` again on a later turn | Refused each time. No task and no thread appeared. Its `list_waits` worked |

## Limits

- An allowed `send_thread` and `stop_thread`, a project script that runs and a
  message in a task group did not run live from Antigravity. The scripted
  tests cover them for other harnesses, and they use the same caller check.
- The access rule for reviews counts Antigravity's Full access. The CLI's own
  `deny` rules do not reach a reviewer from another harness.
- The IDs are the CLI's own word. A program that runs as the person can speak
  to Lever as the person already can.
