# Shared MCP servers in four harnesses

On December 29, 2026 UTC, each of the four harnesses listed the tools
of a command saved through Lever's person socket. Each also started
its own server of the same name. A third server needed values from
an unavailable keyring. The sessions started and that program never ran.

## Setup

The [four release checks](../../lever/tests/suite/codex/shared_mcp.rs)
use disposable settings, dummy credentials and a network restricted to
loopback. The harness has a server named `books`. The person saves a
different `books` in Lever. Both use a [local fixture](../../lever/tests/suite/codex/shared_server.py)
that records `tools/list` and refuses tool calls. The original offers
`original_book` and the shared copy offers `shared_book`. Lever registers
the latter as `lever_books_` and the server's ID. It passes neither the
Crowbar bridge's authentication nor its other private variables to the
program.

| Harness | What ran and what was observed |
| --- | --- |
| Claude Code 2.1.358 | With tool search off, the scripted local Model saw the shared tool. The original server entry stayed intact. |
| Codex 0.180.0 | The scripted local Model found the shared tool in the Code Mode catalog. The original configuration file was unchanged. |
| OpenCode 2.6.7 | The scripted local Model saw the shared tool directly. The original configuration file was unchanged. |
| Antigravity CLI 1.6.5 | The CLI received the saved registration over ACP. It initialized both servers and listed both sets of tools. Its MCP file was unchanged. No prompt was sent. |

The first three checks ran a thread through Lever. The Antigravity
check used Lever's registration and server process with an ACP client
that sent only `initialize` and `session/new`. None used an account,
live inference or a remote server.

## Names and limits

In separate checks with the CLI protocols, using the exact same
registration name for a native entry and a supplied one had different
effects. Codex combined a native URL and a supplied command and refused
to start the thread. Claude Code used the supplied server. OpenCode
and Antigravity started both. The stable name used above let all four
keep the two registrations separate.

The checks establish startup and tool discovery. They did not exercise
a live permission prompt. Antigravity's
[rule matching and per-thread bridge checks](antigravity-full-access-2026-12-23.md)
cover exact server names and `mcp(*)`. A shared server keeps one
registered name across threads. The CLI evaluates its own shared and
project rules against that name. Lever's special handling of the
per-thread Crowbar bridge does not extend to it.
