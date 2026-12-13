# Claude Code as a read-only reviewer

On December 13, 2026 UTC, Lever at `235596618` ran a review with
**Claude Code 2.1.345**. The signed-in reviewer read a fixture, answered
a follow-up and stopped on request. A separate isolated run forced tool
calls through the same CLI. It refused writes, external tools and native
helpers. These checks cover [L01](lever-issues.md#l01-qualify-claude-code-for-read-only-reviews).
Identifying the caller when Claude Code asks for work is separate.

## Before sending a message

The [adapter](../../lever/src/claude/review.rs) starts Claude Code in the
parent's folder with the requested Model and effort, restricted and safe
modes, `dontAsk`, only Read, Glob and Grep, disabled hooks and slash
commands, and an empty, strict MCP configuration. Lever gives the session
a fixed title. Instances with extra arguments or without a known version
of at least 2.1.345 stay unverified.

1. Check the live version and mode, find the exact Model in the session
   catalog and check its effort choices. Keep the resolved Model ID for
   comparison with the running session.
2. Check the original folder, no extra folders and the CLI's read-only
   `toolsNarrowing` denials in `list_permission_rules`. Check
   `get_hooks_listing` and `mcp_status` for disabled hooks and no servers.
3. Send the fixed local command `/cost`. With commands disabled the CLI
   reports it unavailable. It still emits `system/init`, which names the
   session, current and original folders, Model, permission mode, tools,
   servers, skills, plugins and commands. Require the exact three tools,
   no extra directories, servers, skills or commands, and only built-in
   plugins. The result must report zero Model turns. Discard the local
   response.
4. Compare the applied Model and effort in `get_settings` and reject
   additional settings, an advisor or ultracode. Lever checks the parent,
   folder and delegation policy again before releasing the message.

A follow-up waits its turn, resumes the same session and repeats the
checks. A missing session cannot silently start over. Lever denies tool
permission requests and stops a review if the CLI reports a wider mode,
a different tool list or a helper.

## What ran

**Signed in.** A temporary Lever store and a stub parent in Full access
used the person socket. The review chose `opus` with `high` effort through
the installed Claude Code CLI and its existing sign-in. Claude Code
resolved Opus to `claude-opus-5-5`. The child reported `read-only+never`.
It read `evergreen` from the fixture, reported the other tools unavailable
and left the folder unchanged. A follow-up recalled the word. Stop during
the next turn returned `ok` and the turn ended `stopped`. Every live Model
call went through Claude Code.

**Forced calls.** In a separate Bubblewrap network namespace, a loopback
fixture returned scripted tool calls to the installed CLI. No hosted
Model took part. A Full access stub parent and Lever used the same
review path. The fixture saw `claude-opus-5-5` with high effort, no title
request and the following results.

| Call | What the CLI returned |
| --- | --- |
| Read | The fixture word `evergreen` |
| Write, Bash, AskUserQuestion | Each disabled for this session and its subagents |
| `mcp__fixture__ping` | No such tool. The project MCP server's startup marker was absent. |
| Agent, Task, ToolSearch | Each disabled for this session and its subagents |
| `DeferredToolPlaceholder` | Present in the provider request, unavailable as a callable tool |

The requested output file was absent. Separate CLI runs with scripted
responses preserved low, medium, high, xhigh and max for the default,
Opus, Sonnet and Haiku selections. The live check exercised Opus at high
effort only.

**Refusals.** The [socket tests](../../lever/tests/suite/claude_code.rs)
used a stub CLI. They changed the session ID, folder, Model, effort,
mode, tools, hooks and servers and omitted required evidence. They also
removed the folder or disabled delegation while the last check waited.
The stub received no brief in those cases. A changed tool list on resume
withheld the follow-up. A request suggesting a permission change received
a denial, a message during the turn queued and Stop reached the child.

Run `cargo build --locked --all-features -p crowbar-lever --examples` and
`cargo test --locked --all-features -p crowbar-lever claude_review` for
the automated checks.

## Limits

Claude Code reported `sandbox_enabled: false`. The restriction applies to
the tools the Model can call. The CLI still runs as the person, talks to
its provider and saves session data. Lever trusts the configured program
and its reports under the [shared account model](../architecture.md#what-is-not-separated).
The CLI listed built-in agent definitions even though the launch tools
were disabled. A future CLI or managed policy that cannot supply the same
evidence leaves the message unsent.
