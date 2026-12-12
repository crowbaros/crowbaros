# Native Antigravity workers in Lever

On December 12, 2026 UTC, the checks used synthetic assignments, Ask
first and the [existing sign-in in an isolated folder](antigravity-authenticated-2026-12-12.md).
The official CLI made every Model call through `agy acp`.

## What the person can see

With both 1.5.28 and 1.5.29, a client asked Lever to start a subagent
with the role checker and, in another thread, to add a Swarm worker
named cedar. Each received a different code to report. Both threads
showed the launch, the assignment and the right answer. The Swarm
thread also showed a board read. After a restart, Lever showed the
same acts. A fresh Lever store discovered both conversations and
imported the launches and answers from the CLI.

An ACP stub exercised a batch launch, board posts and waits, a status
check and a request to stop a worker. The tests also checked that a
failed launch kept its error, a similarly named MCP tool kept its
title, and shared text stayed out of the assignment in the record.

## What the CLI reports

Separate probes of 1.5.29 compared the parent's ACP updates with the
effects of short commands that wrote a start marker, waited and wrote
a finish marker. The client allowed only the specified commands once.

- `invoke_subagent` and `swarm` with action `add` completed before the
  worker ran its command. Neither launch returned a child session ID.
  A worker's command and approval arrived on the parent's session.
  The tool call ID began with the worker's conversation ID and a colon.
- Even when asked to reply immediately, the parent prompt stayed open
  through the command in both runs. After restarting the CLI, only
  the parent appeared in `session/list`. Its `session/load` replay
  included the launch and omitted the worker's command.
- A command asked to run in the background also finished before the
  prompt ended. A separate cancellation stopped it before the finish
  marker. The next prompt succeeded in the same session.

## Cancellation through the CLI

In two trials with Swarm workers oak and pine, both start markers
existed before the client sent `session/cancel`. The client read the
worker IDs from the CLI's local records for these probes.

| Target | Finish markers | Parent reply |
| --- | --- | --- |
| oak | pine alone | `end_turn` |
| parent | neither | `cancelled` |

The local Swarm roster still said both workers were running after
the parent cancellation. The subagent records still said they were
alive. Neither field establishes that a command is still running.

These probes did not exercise an individual Stop control in Lever,
work continuing past the end of a parent prompt, a fresh sign-in,
or the graphical guest.
