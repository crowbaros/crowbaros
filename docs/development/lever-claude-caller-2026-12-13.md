# Who can request a review from Claude Code

On December 13, 2026 UTC, Lever with **Claude Code 2.1.345** let the
main session submit and cancel a review. A native task in the same
session tried both operations. Each was refused. These checks cover
[L04](lever-issues.md#l04-identify-the-claude-code-session-requesting-work).
A [Claude Code reviewer](lever-claude-review-2026-12-13.md) still has
no Crowbar bridge.

## What identifies the caller

The main session and its native task shared a session ID and a prompt
ID. MCP supplied `_meta["claudecode/toolUseId"]` on each call. That ID
connects the call to evidence on the CLI's separate stream.

1. Lever sends a message with a fresh UUID. The CLI reports that command
   started in the expected session. Its `UserPromptSubmit` callback
   identifies the prompt.
2. The [adapter](../../lever/src/claude/caller.rs) requires an assistant
   message for that session with an explicit null `parent_tool_use_id`,
   no native task identity and a fresh tool use ID. The native task's
   message carried both a parent and an agent ID.
3. A `PreToolUse` callback must agree on the session, prompt, tool use ID,
   tool name and arguments. It must name the dynamic Crowbar server and
   carry no agent identity. This check also runs in Full access, where
   the CLI can omit its permission request.
4. The authenticated bridge can claim that exact call once. A result,
   Stop or turn end retires it. Lever rechecks the caller when the person
   answers and when a folder check finishes.

## What ran

Three runs on the L04 branch based on `5c0d611f9` used the installed
CLI, a temporary Lever store and a loopback provider in an isolated
Bubblewrap network. Responses were scripted. No hosted Model saw a
prompt. The Full access parent queried the available reviewers, launched
a native task and requested a Sonnet review at high effort. The native
task tried the same submission and tried to cancel the accepted task.
The CLI reported both denials and the native task finished. The review
received the brief. The parent's cancellation left exactly one task,
`stopped`, and a child with `read-only+never` access.

With `disableAllHooks` in the CLI settings, the callbacks registered
through the stream still ran. In a separate fault injection, a wrapper
removed the callback registrations from initialization. Lever refused
the parent and native task and saved no assignments. In a run with
`ENABLE_TOOL_SEARCH=false`, the child could not confirm its tool
restrictions. It failed before the fixture received the review prompt.

The [socket tests](../../lever/tests/suite/claude_code.rs) use a stub
CLI that can still call the bridge after a hook denial. They check the
four tools, the helper's ordinary reply, a late confirmation after Stop
and a reused call ID on a later turn. Unit tests cover missing,
conflicting and stale evidence and mismatched arguments. Run
`cargo build --locked --all-features -p crowbar-lever --examples` and
`cargo test --locked --all-features -p crowbar-lever`.

Lever trusts the configured CLI and its reports within the
[shared account](../architecture.md#what-is-not-separated). These
checks establish caller attribution for the observed protocol. They
do not isolate programs running as the person.
