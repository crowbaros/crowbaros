# Calling a shared MCP tool through four harnesses

On December 29, 2026 UTC, a thread through Lever called the shared
`shared_book` tool in each real program. All four returned
“The illustrated fixture”. Each harness also listed the tools of its
own `books` server, and left that entry intact. A further entry whose
keyring was unavailable started no program and the threads still ran.

## Setup

The [release checks](../../lever/tests/suite/codex/shared_mcp.rs) used
temporary homes, test credentials, loopback networking and scripted
responses at the Model endpoints. They saved a command through Lever's
person socket and opened a new thread. No account or live Model was
used. The command ran a [local fixture](../../lever/tests/suite/codex/shared_server.py)
that accepts one tool call on the shared copy. The Settings check
only initialized the fixture and listed its tools.

| Program | How the scripted Model called the tool |
| --- | --- |
| Claude Code 2.1.358 | With tool search off, it picked the shared name from the tools offered directly. |
| Codex 0.180.0 | In Code Mode it found the registered name in the catalog and called that tool. |
| OpenCode 2.6.7 | It picked the shared name from the tools offered directly. |
| Antigravity CLI 1.6.5 | It found the shared name in the instructions and passed it to `call_mcp_tool`. |

A separate Codex thread used a disposable D-Bus session and GNOME
Keyring. The program checked its dummy variable and echoed the value
to standard error and in a tool result. The thread returned
“The illustrated fixture [redacted]”. Its events, Lever log and settings
file contained no copy of the value. The Settings check listed one tool
and the person socket accepted removal.

## Antigravity permissions

This corrects the account of shared and project rules in the
[discovery check](lever-shared-mcp-2026-12-29.md#names-and-limits).
[Antigravity documents separate permission stores for its app and CLI](https://antigravity.google/docs/permissions/).
A separate ACP client ran CLI 1.6.4 against a scripted Gemini endpoint
on loopback, with a temporary home and a local tool called `who`.
The registered server name was `lever_books_0123456789ab`.

| Deny rule in `antigravity-cli/settings.json` | Result |
| --- | --- |
| `mcp(lever_books_0123456789ab/who)` | Denied without a request |
| `mcp(lever_books_0123456789ab/*)` or `mcp(*)` | Denied without a request |
| `mcp(books/who)` or `mcp(lever_books_*/who)` | Asked once and ran after approval |

Through Lever, CLI 1.6.5 in Full access called the shared tool with
`mcp(books/shared_book)` denied. In a second thread with the exact
registered server and tool denied, the CLI returned a permission error
and no call reached the fixture.

The same exact rule and `mcp(*)` under `permissionGrants.permissionGrants.deny`
in the Gemini directory's `config/config.json` or a project file under
`config/projects` still produced a request. The exact rule also left
a request when the CLI had created the project for the working folder.
These checks cover those files and the CLI's ACP path. They say nothing
about enforcement in the desktop app or a managed account.

The [per-thread Crowbar name](antigravity-full-access-2026-12-23.md)
changes from thread to thread. A shared server keeps its own name.
A rule for the original or the Crowbar bridge does not name that copy.
Use the registered name shown by Studio Settings for CLI rules.
