# Which subagents a person can reach

On December 30, 2026 UTC, three installed CLIs at the
[pinned versions](../../.github/workflows/harness_releases.json) ran in
disposable homes. Each used a scripted Model on loopback in a network
namespace with no other interface. No account, hosted Model or real
project was involved. These are checks of the harness protocols before
integrating them into Lever.

| Harness and kind of work | Read while working | Stop just one | Write while working |
| --- | --- | --- | --- |
| Claude Code 2.1.358, local Agent | Forwarded messages and tools name the launching call | `stop_task` with the live task ID | No public request |
| Claude Code 2.1.358, local Workflow | Task status, launch result and progress | `stop_task` with the workflow task ID stops the **whole workflow** | No public request |
| Claude Code 2.1.358, one reader in a Workflow | `workflow_progress` and that reader's session transcript | `stop_task` with the live reader's `agentId` skips just that reader | No public request |
| Codex CLI 0.180.0, native helper | App-server child turn and item events | `turn/interrupt` with the child thread and turn | `turn/steer` with the child thread and expected turn |
| OpenCode 2.6.7, native helper | `opencode/session/child_update` | No. It finished normally after a child cancel | No child grant |
| ACP v1, schema 1.22.0 | Where the agent sends child session updates | Only with the child's explicit `capabilities.cancel` object | No child grant in the schema |
| Antigravity CLI 1.6.3, ACP v1 | Only what the adapter can identify as a child | Same ACP rule | No child grant |

## What distinguished the runs

- Two Claude Code Agents read separate files. One stopped, its sibling
  answered, and the parent received a task notification. With the same
  work in a parallel Workflow, even with subagent text forwarding on,
  only the **workflow** had a task start. Its description changed as
  different readers made progress. Its launch result supplied a
  `runId` (the transcript folder), distinct from the task's `run_id`.
  Progress snapshots named the readers. A progress delta could omit the
  snapshot. The journal already held both starts while the answers were
  on hold. Each reader's JSONL had its own prompt, words, Read call and
  result. The control with one progress ID succeeded. That reader became
  `error` with `skipped: true`, its sidecar said `stoppedByUser`, and the
  journal recorded `failed`. The other reader answered. The workflow
  completed with one empty result and reported one skip to its parent.
  No reader ID from a file alone establishes a target for Stop.
- The public [Claude Agent SDK 0.3.358](https://www.npmjs.com/package/@anthropic-ai/claude-agent-sdk/v/0.3.358)
  declares `stopTask` and `SDKControlStopTaskRequest`. Its control request
  union has no `send_task_message`. The Model's SendMessage tool and
  a private control for another client give Lever no such contract.
- Codex's generated app-server schema requires `expectedTurnId` on a
  steer. The response named that same turn. Only that reader's request
  contained the test message. Its sibling's turn ended as `interrupted`.
  A parent waiting just for that sibling timed out with an empty status
  map. A separate, factual steer to the still-active parent with its own
  expected turn reached its next Model request. There was no need to
  start another turn or change the read-only sandbox.
- OpenCode advertised its child update extension and main-session
  steering. A helper held at the scripted Model received a
  `session/cancel` addressed to the child session. Releasing the answer
  still produced the child's text and `completed`. In the
  [ACP schema](https://docs.rs/agent-client-protocol-schema/1.22.0/agent_client_protocol_schema/v1/struct.SubagentSessionCapabilities.html)
  a child grant replaces earlier grants, omission keeps them and null
  clears them. Neither a parent capability nor the ability to identify
  a caller authorizes changing the child. The generic ACP and Antigravity
  entries use that contract and the [caller record](lever-antigravity-delegates-2026-12-23.md).
  No signed-in Antigravity run was made.
