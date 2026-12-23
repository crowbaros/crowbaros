# Task messages with Codex and OpenCode

On December 22, 2026, collaborating children sent and read
[task messages](../../lever/README.md#task-messages) on Codex CLI 0.177.3
and OpenCode 2.4.5, with Lever at the commit that adds this record. Each
ran in its own group with a scripted parent.

## Setup

Both installed CLIs had empty homes and no sign-in. A scripted provider on
loopback answered for the Model, so no hosted Model ran. OpenCode ran in an
isolated network where its hosted service's name led to that provider.
Lever, its bridge and the child sessions were real.

## Observations

- **Codex.** `mcpServerStatus/list` reported the bridge as `connected`.
  With approval policy `never`, Codex can refuse a call to a tool that
  changes something, so Lever approves this bridge's two tools in the
  session it starts. Through code mode on `gpt-6.3-astra`, the child read
  the group, sent a message to the parent and read it back.
- **OpenCode.** On `opencode/hy4-flash-free` with high effort, the session
  offered `read`, `crowbar_task_message` and `crowbar_task_messages` and no
  other tool. The child did the same exchange.
- **A finished parent.** The Codex child's question was refused because the
  parent's turn had ended. The refusal told it to continue without an
  answer.
- **The record.** The parent's tasks showed each message with its sender
  and origin after the child finished.

## Limits

A script chose each tool call. The check says nothing about how a hosted
Model uses the discussion. No single group held both real CLIs. The
[lab check](../../lab/void/README.md#review-task-messages) covers a
cross-harness exchange, the drawer and the terminal with scripted
harnesses.
