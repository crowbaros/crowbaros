# Which harnesses can take a review

On December 12, 2026 UTC, the [A3 checks](lever-delegation.md#a-prepare-the-turn-and-check-the-harness)
examined Lever at `35b108912` with the socket tests alongside this record.
**OpenCode identified its main session and a native subagent separately.
Codex reported a verifiable read-only sandbox, but Lever read the wrong
field for its caller.** None of the five adapters yet verifies everything
a review needs. No delegation operation was available in this build.

## What the checks used

- The installed CLIs ran separately in Bubblewrap with an empty home,
  a writable test project, no desktop or sign-in and an isolated network.
  A local fixture supplied scripted responses for the OpenCode and Codex
  tool calls. It ran on loopback inside the same namespace. The MCP server
  returned one word. No external provider received a prompt.
- The [Lever socket tests](../../lever/tests/suite/) used temporary stores
  and stub harnesses. Run `cargo build --locked --all-features -p crowbar-lever --examples`
  and `cargo test --locked --all-features -p crowbar-lever`.
  A stub can demonstrate what Lever sends and refuses. It cannot establish
  what access the installed CLI enforces.
- The earlier [signed-in Antigravity checks](antigravity-authenticated-2026-12-12.md)
  used Google's official CLI for every Model call. This check used only
  `agy acp` for Antigravity and stopped at the sign-in requirement.

## Who made the call

A main session and its native subagent each called the same test tool.
The check compared the metadata on each MCP `tools/call` with the IDs
reported by that harness, without putting either ID into the tool arguments.

| CLI | Result |
| --- | --- |
| OpenCode 2.4.5 | In six runs, `ai.opencode/sessionID` matched the main ACP session on the first call and the child session on the second. The child update named the main session as its root. The [dialect](../../lever/src/opencode/dialect.rs) asks for these updates and names this field to the bridge. |
| Codex 0.177.1 | In five runs, `sessionId` named the main session on **both** calls. `threadId` matched the main session on the first call and the receiver of the native subagent launch on the second. The [adapter](../../lever/src/codex/events.rs) did not name a caller field to the [bridge](../../lever/src/mcp.rs), which picked `sessionId`. Correct this before relying on it. |
| Claude Code 2.1.345 | Its [adapter](../../lever/src/claude/mod.rs) tracks native tasks. The check did not establish a distinct MCP caller ID for each task. |
| Antigravity | The offline check with 1.5.28 stopped at sign-in. In a separate signed-in check with 1.5.29, a [returning worker](antigravity-returning-worker-2026-12-12.md) asked through its parent's session. Neither a worker ID on disk nor a command request establishes who called an MCP tool. |
| Generic ACP | No single implementation to qualify. A session field with an unknown meaning is insufficient. |

For OpenCode the fixture selected an OpenAI-compatible local provider,
configured a local MCP tool with `codemode` off and requested
`opencode/child-session-updates`. It called the tool, started a general
subagent and called the tool from that session too. For Codex the fixture
used a local Responses provider and the app-server's native subagent tool.
The Codex client allowed each call to the test server individually.

A [thread token](../../lever/src/service/mcp_tools.rs) can route ordinary
calls without identifying a native subagent. A delegation call needs the
adapter's own caller field, the matching authenticated thread and main
session, and the [active, unstopped turn](../../lever/src/service/record.rs).
Reject missing or ambiguous evidence. Check again after the person answers
a request.

## What a reviewer can do

### Codex

`codex app-server --stdio` returned the requested folder both on the thread
and at the top level, one matching workspace root, the requested Model,
high effort, a read-only sandbox without network access, no active
permission profile and a request policy of `never`. A separate offline
`thread/start` returned an invented Model ID unchanged even with
`allowProviderModelFallback` false. Require a current catalog match too.

With hooks, apps, plugins, remote plugins, computer use, both multi-agent
features, automatic skill MCP installation, goals and web search disabled
and an empty MCP configuration, the local provider saw the chosen Model
and effort. Its tool list contained `exec_command`, `write_stdin`,
`message_user` and `view_image`. A command read a sample file, then
failed to create a file beside it with “Read-only file system”. The file
was absent. The ordinary configuration with a test server exposed both
MCP and native subagent tools.

This was a clean configuration with a scripted provider. It does not
prove that a custom configuration or a managed policy excludes other
tools. [Lever](../../lever/src/codex/access.rs) verifies the returned
sandbox and folder. An ordinary session can still ask for more access.
A reviewer must remain read-only even after a request, including when
its parent has Full access. Apply the same restriction to any helpers it
can start, or keep that route unavailable.

### Other adapters

- **OpenCode.** A clean ACP session returned Model and mode. Switching to
  Plan returned `plan` without a verified write policy or folder. The
  fixture provider also exposed an effort selector. The [Ask first
  rules](../../lever/src/opencode/permissions.rs) allow some actions and
  ask about others. They do not impose a read-only ceiling.
- **Claude Code.** A stream-JSON probe asked for Read, Glob and Grep,
  disabled hooks and slash commands and supplied an empty, strict MCP
  configuration. Initialization reported `dontAsk` and no sandbox.
  `get_settings` reported the requested Model and effort. `mcp_status`
  reported zero servers. These replies did not attest the full tool set or
  helper restrictions. [Session launch](../../lever/src/claude/session.rs)
  can omit the requested working directory when it is missing. A review
  must refuse a missing folder.
- **Antigravity.** The CLI initialized ACP and refused `session/new` with
  “Authentication required”. The signed-in checks cover Model and effort
  changes, mode, commands and requests. A Plan turn that made no edit
  leaves the effective policy for the reviewer and its helpers unknown.
- **Generic ACP.** [Capabilities](../../lever/src/acp/dialect.rs) vary by
  server. No verified policy, folder or helper guarantee follows from ACP
  support alone.

## What Lever refused and stopped

The [socket cases](../../lever/tests/suite/codex.rs) rejected Read only
for the four adapters without that sandbox and Plan as a Codex access
mode. No thread was created. With Full access configured, an explicit
Read only choice reached the Codex stub. A matching reply let the prompt
through. An extra root, network access, workspace writes, a different
thread folder or an automatic reviewer each failed before the prompt.
The existing move test required the person to choose access when moving
between incompatible policies in either direction.

The suites cover [Codex interruption](../../lever/tests/suite/codex.rs),
[Claude Code requests and Stop](../../lever/tests/suite/claude_code.rs),
[ACP cancellation](../../lever/tests/suite/subagents.rs) and
[stopping a harness that ignores cancellation](../../lever/tests/suite/models_modes_efforts.rs).
The signed-in Antigravity check also stopped a running command.
A completed parent turn can leave a native helper working. Verify that
all attached work has settled before returning a review. No three-provider
council or signed-in delegated cancellation was exercised here.
