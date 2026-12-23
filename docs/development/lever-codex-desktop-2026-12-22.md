# A desktop task with Codex

On December 22, 2026, a [desktop task](../../lever/README.md#desktop)
ran on Codex CLI 0.177.3 with Lever at the commit that adds this record.
The child opened an app after the person allowed it and pressed a key in
its own window.

## Setup

The installed CLI had an empty home, no sign-in and a scripted Responses
provider on loopback. No hosted Model ran. The parent was Lever's scripted
harness. A stand-in for Fulcrum supplied the child's socket and windows,
and a stand-in for `crowbar` recorded the launch. Lever, its bridge and
the Codex session were real.

## Observations

- **Start.** `mcpServerStatus/list` reported the Crowbar bridge as
  `connected` with its tools. It never reported `ready`, which belongs to
  the `mcpServer/startupStatus/updated` notification. With a bridge that
  took 3 seconds to start, the list waited and then reported `connected`.
- **One server table.** The CLI dropped the bridge in 7 of 20 runs when it
  arrived under `mcp_servers.crowbar` beside an `mcp_servers` table. It
  kept the bridge in 20 of 20 runs inside that table. These runs used
  0.179.0. Version 0.177.3 also dropped it.
- **Approval.** With approval policy `never`, Codex refused `apps_start`
  before Lever saw it. With `default_tools_approval_mode` set to `approve`
  for this bridge, the call reached Lever and Lever asked the person.
- **The task.** Allow once launched the app through Lever. The child waited
  for its window to open, listed it as its only window and pressed Return
  in it. This worked with direct tool calls on `gpt-5.5` and through code
  mode on `gpt-6.3-astra`.

## Limits

A script chose each tool call. The check says nothing about how a hosted
Model uses the tools. The lab's [desktop check](../../lab/void/README.md#review-a-desktop-assignment)
covers real apps, Fulcrum and the lock screen with a scripted harness.
