# Full access and tool requests with Antigravity CLI 1.6.1

On December 23, 2026 UTC, a test Lever ran threads through the installed,
signed-in Antigravity CLI 1.6.1. **A Full access thread changed a theme
draft three times, ran a shell command and called Crowbar tools with no
request. In the other modes only the change asked, and it showed its
arguments.**

## Setup

Bubblewrap gave each run a temporary home, workspace, XDG directories and
`--gemini-dir`. `xdg-dbus-proxy` exposed only the desktop's Secret Service.
The CLI handled sign-in and every Model call. Each turn used
`gemini-4-neon` at low effort with synthetic prompts.

A small ACP client first read what the CLI sends. It gave the CLI local MCP
servers with two harmless tools. The second part used `crowbar-lever` built
from this change, its real MCP bridge and a client on the person socket. A
stand-in for `crowbar` offered `theme show`, which reads, and `theme edit`,
which changes, and logged each call. No root helper was reachable.

## What a request says

A call to an MCP tool arrives as `call_mcp_tool`, of kind `execute`, titled
`MCP Tool <tool>`. Its `rawInput` has `ServerName`, `ToolName` and
`Arguments`. The title has neither the server nor the arguments.

| Tried | What the CLI sent |
| --- | --- |
| The same tool on another server | The same title, with that server in `ServerName` |
| A shell command that prints `MCP Tool list_waits` | `run_command`, titled with the command |
| Another server's own tool named `call_mcp_tool`, loaded up front | `mcp_pics_call_mcp_tool`, of kind `other`, with the arguments the Model chose, including `ServerName` |
| A server named `crowbar` in `mcp_config.json` beside Lever's `crowbar` | The configured server kept `crowbar`. The CLI renamed Lever's to `crowbar_b2855a89` and did not report it |

The last row means `crowbar` alone does not identify Lever. Lever now gives
its server a name of the thread's own, `crowbar_` and part of a digest of the
thread's ID, and recognizes a call only when the CLI's tool, its kind, that
server and a tool Lever serves all match. A thread that had used the server
as `crowbar` made one failed call after the rename, then used the new name.

The CLI's own rules match a server by its whole name. A `deny` rule for
`mcp(crowbar/theme_edit)` stopped that tool on a server named `crowbar`. On a
server with a name like the one Lever now uses, only one form worked.

| `deny` rule | `theme_edit` and `list_waits` on `crowbar_0a1b2c3d4e5f` |
| --- | --- |
| `mcp(crowbar/theme_edit)` | Both made a request and ran once allowed |
| `mcp(crowbar_*/theme_edit)`, `mcp(crowbar_*/*)` | The same |
| `mcp(*/theme_edit)` | The same |
| `mcp(*)` | The CLI refused both with no request |

Lever therefore looks for `deny` and `ask` rules for `crowbar` and for `*` in
the CLI's `settings.json` and leaves a request for a tool they name to the
person. That check has scripted tests and was not part of the live run.

## Choices

Every request offered **Allow** (`allow_once`) and **Deny** (`reject_once`).
None offered an "always" choice, for MCP tools, commands or files, so there
was no wider choice to measure.

## Modes and the terminal sandbox

The same prompt ran a command that wrote outside the workspace and opened a
network connection, then wrote one file inside the workspace and one outside.

| Reported mode | Requests | The command |
| --- | --- | --- |
| `default` | Command, both files | Wrote outside the workspace and reached the network |
| `accept-edits` | Command, the outside file | The same |
| `auto` | None | Ran in the CLI's terminal sandbox. The outside write failed and the network was closed |

Auto changes where commands run and adds the CLI's own review, so Lever sets
`accept-edits` for Full access and answers what that still asks.

With `--sandbox` in the launch arguments, a command in `accept-edits` ran in
the sandbox after it was allowed. A second one asked with `BypassSandbox` and,
once allowed, ran outside it. A `deny` rule for a command stopped it with no
request. An `ask` rule made a request like any other.

## Through Lever

The settings folder also held the other server named `crowbar`.

| Check | Observed result |
| --- | --- |
| Full access, three `theme_edit` calls, `list_waits`, `printf` and `run_as_root` | No requests. The three changes reached `crowbar`. The act as root failed because no root helper answered |
| Another thread in Ask first on the same instance | Its change asked. After **Deny** nothing reached `crowbar` |
| The first thread moved to Ask first, then another change | One request, `crowbar_theme_edit`, with the draft, role and color |
| The second thread moved to Full access | The refused call ran with no request. A question from the Agent still waited for the person |
| Ask first, Accept edits and Auto: `theme_show`, `list_waits`, then `theme_edit` | Only `theme_edit` asked, with its arguments |
| `list_waits` on the other server named `crowbar`, in Ask first | It asked. After **Deny** the server got no call |

## Limits

This covers one sign-in, one Model and short turns. Stop during a turn, native
workers, a request that waits while the mode changes, Shares and a reachable
root helper have scripted tests and were not part of the live run. Plan
answered with a written plan and called no tool. Nobody looked at the drawer.

See the [earlier signed-in checks](antigravity-authenticated-2026-12-12.md)
and [Lever's modes for Antigravity](../../lever/README.md#harness-instances-and-settings-file).
