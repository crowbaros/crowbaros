# Who can request a review from Antigravity

On December 13, 2026 UTC, **Lever kept delegation unavailable to
Antigravity**. The official CLI identified the coordinator on a test
call. Neither a new Swarm worker nor the same worker on a later turn
reached that tool. [L05](lever-issues.md#l05-identify-the-antigravity-session-requesting-work)
needs evidence that distinguishes those callers on the call itself.
[Qualifying a reviewer](lever-antigravity-review-2026-12-13.md) is a
separate check.

## What reached the tool

The signed-in trials used `agy acp` with Gemini Neon at low effort in
Ask first. The CLI handled authentication and every Model call. Each
trial had a temporary home, settings and empty workspace in Bubblewrap,
with only Secret Service available through the filtered session bus.
The prompts and the tool were synthetic.

A local MCP server exposed one read-only tool, `read_stamp`. Each call
with empty arguments returned a fresh random word. The client allowed
this tool once per request and refused other permission requests.

1. The coordinator called the tool and repeated its word.
2. The coordinator added one worker to call the same tool and report
   the result on the Swarm board.
3. The coordinator posted a second assignment to that worker on a
   later turn. The board showed a new report from the same member
   without another launch.

| Official CLI | Server supplied through | Calls from the coordinator | Calls observed during the two worker assignments |
| --- | --- | --- | --- |
| 1.5.28 | ACP `session/new` | 1 | 0 |
| 1.5.30 | ACP `session/new` | 1 | 0 |
| 1.5.30 | `agy mcp add` in the temporary home | 1 | 0 |

The worker reported that the MCP tool was unavailable. The counts come
from the server, independently of the Model's answer. The table covers
the three trials with both the roster and board checked. An earlier
1.5.28 trial also reached the server only on the first turn.

On the coordinator call, both `antigravity.google/conversation_id` and
`antigravity.google/root_conversation_id` in MCP `_meta` matched the ACP
session. Neither the JSON-RPC request ID nor `progressToken` matched the
ACP tool call ID. There was no worker call for comparison. These trials
cannot establish that workers always lack MCP access or what caller
fields they would supply. A thread token routes calls. A roster, worker
name or board post helps display activity. None proves who called a tool.

## What Lever checked

A signed-in 1.5.30 trial used Lever's person socket on the L05 branch
based on `8341409c7`. The coordinator called the ordinary Crowbar
`list_waits` tool after Allow once. Lever showed a completed Swarm
worker with its assignment and report. On the next turn the client
declined a request marked “Worker from an earlier turn”. The original
turn stayed unchanged. No Lever tasks appeared.

The remaining checks used scripted harnesses and synthetic identities.

- The [bridge test](../../lever/src/mcp.rs) passes coordinator, worker
  and conflicting fields through MCP. None supplies review authority.
- The [Swarm socket test](../../lever/tests/suite/harness_instances/workers.rs)
  uses the authenticated tool socket while a worker has a question,
  when it returns and after Stop. Discovery omits all four review
  tools. Calling each directly with just the token or with an asserted
  coordinator ID, worker ID or name fails at the caller check. The
  first question and report stay with their worker. Stop withdraws the
  returning worker's request. A late answer fails. No task appears.
- A [pending delegation](../../lever/tests/suite/codex/antigravity.rs)
  starts with a verified Codex parent. The test replaces its instance
  with Antigravity under the same ID before the person approves.
  Lever rejects the call on rechecking the caller. It opens no review
  session and records no task.

Run `cargo build --locked --all-features -p crowbar-lever --examples`
and `cargo test --locked --all-features -p crowbar-lever antigravity`.
