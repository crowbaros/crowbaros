# How much of Lever's tool list reaches the Model

On December 29, 2026 UTC, OpenCode sent all 191 tools from `crowbar` on each
of two turns. Shorter descriptions cut 5,691 bytes from each request.
Codex sent a namespace. Claude Code and Antigravity sent the names.
For those three, shorter descriptions had no effect before lookup.

## Requests to a scripted Model

The first three numeric columns give compact JSON bytes for the first request
after shortening, in separate sessions. The last two give the extra
bytes for the server and for just its 144 desktop actions. They include
any instructions or native tools the harness added for MCP. The same
extra bytes appeared on the second turn.

| Harness and Model | No server | Lever's own 47 tools | All 191 tools | Server added | Of that, actions |
| --- | ---: | ---: | ---: | ---: | ---: |
| Codex 0.180.0, app-server, Responses, `gpt-5.5` | 32,248 | 34,390 | 34,390 | 2,142 | 0 |
| Claude Code 2.1.358, stream JSON, Messages, `claude-sonnet-5-5` | 54,029 | 55,893 | 60,263 | 6,234 | 4,370 |
| OpenCode 2.6.7, ACP, OpenAI-compatible Chat Completions, `sample/example` | 21,088 | 74,680 | 158,266 | 137,178 | 83,586 |
| Antigravity CLI 1.6.4, ACP, Gemini API, `gemini-4-neon`, high | 48,248 | 50,708 | 53,062 | 4,814 | 2,354 |

- **Codex** included a shortened `mcp__crowbar` namespace description and
  three native MCP resource tools. With `gpt-6.2-astra` in Code Mode the
  namespace alone added 268 bytes. Neither request listed individual actions.
- **Claude Code** listed all 191 names with the `mcp__crowbar__` prefix
  beside its native deferred tools. With `ENABLE_TOOL_SEARCH=false`, all
  191 definitions went directly to the Model. Against a control with search
  also off, the server added 135,669 bytes before and 129,978 after.
- **OpenCode** sent all 191 as functions with the `crowbar_` prefix.
  Before shortening, the server added 142,869 bytes, including 87,444
  for desktop actions. Afterward the array of `crowbar` functions alone
  took 136,658 bytes.
- **Antigravity** listed all 191 bare names under `Lazy` in its system
  instruction, with directions to the schema files. Its native tools
  included `call_mcp_tool`, `list_resources` and `read_resource`. It sent
  no `crowbar` function declarations. This was default mode with a synthetic
  Gemini API key. Auto was unavailable in this session. Other sign-in
  paths were outside the check.

### Looking up one action

In separate sessions the scripted reply asked for `vendor_apps_save`.
These counts cover the input schema in the very next request. No session
called the action.

| What the scripted Model requested | Before | After |
| --- | ---: | ---: |
| Codex `tool_search` for `vendor_apps_save` with limit 1 | 3,037 | 3,037 |
| Claude Code `ToolSearch` for `select:mcp__crowbar__vendor_apps_save` | 8,927 | 6,741 |
| Antigravity `read_file` on the server's `vendor_apps_save.json` | 8,927 | 6,741 |

Codex returned the tool in `tool_search_output`, leaving out field
descriptions and constraints such as the name pattern and length limits.
Claude Code added one definition to `tools`. Antigravity returned the
definition as text in a function response. Both full schemas matched
Lever's exactly. Across the full direct lists, Claude Code and OpenCode
both rounded four integer maxima in `appearance_set`, `appearance_undo`,
`theme_list` and `theme_marketplace`. They did so on both revisions.

### Keep OpenCode's direct tools

With only the server's `codemode` switched to `true`, the first request
took 21,698 bytes, 610 above the no-server control. Both turns named the
server and pointed to `execute`. Neither listed a single desktop action.
In a separate run, `search({namespace: "crowbar", limit: 256})` inside
`execute` returned all 191 paths. With a limit of one, searches for
`software_search`, `services_restart` and `vendor_apps_save` by exact
name each returned the right signature. The request carrying the
`vendor_apps_save` result took 30,413 bytes before and 28,026 after.

Keep [direct registration](https://github.com/crowbaros/crowbaros/issues/1190).
The scripted replies knew the tool names. The difference in bytes warrants
comparing Code Mode and direct registration in [Hone](hone-plan.md) with
ordinary requests for frequent and rare actions. Check which action the
Model chooses, permission handling and task completion before switching.

## What Lever offered

The built `crowbar describe` listed 158 actions, including 14 reserved for
the person. The [bridge](../../lever/src/mcp.rs) used the other 144 in
the form [Lever builds](../../lever/src/actions.rs), including the root
notice and mutation hints. Each row counts the compact JSON array,
including brackets and separators. Joining two arrays removes one byte.

| MCP definitions | Before | After | Limit | Room left |
| --- | ---: | ---: | ---: | ---: |
| 144 desktop actions | 94,891 | 91,033 | 98,304 | 7,271 |
| 47 other tools in the requests | 56,856 | 55,023 | — | — |
| All 191 in the requests | 151,746 | 146,055 | — | — |
| 49 Lever tools including project goals and image generation | 60,410 | 58,577 | 65,536 | 6,959 |

Counting just names, descriptions and input schemas gives 79,813 bytes
before and 75,955 after for the desktop actions. The checks include the
annotations as well. The [action check](../../libs/crowbar-actions/src/describe/tests.rs)
uses the shipped catalog. The [Lever check](../../lever/src/mcp.rs)
includes the optional goal field on `delegate` and the image tool without
a configured backend name. The [shared check](../../libs/crowbar-protocol/src/lever/tools.rs)
reports the five largest tools and limits each to 8,192 bytes. This leaves
room for several typical actions while catching a return to the two largest
original definitions.

| Largest MCP entries | Before | After |
| --- | ---: | ---: |
| `vendor_apps_save` | 9,137 | 6,951 |
| `delegate` with the goal field | 8,477 | 6,644 |
| `delegate` as sent in these sessions | 8,066 | 6,233 |
| `appearance_set` | 4,944 | 4,326 |

## How to repeat the comparison

The baseline was `5c058ac3f7` and the tested code was `74d5bc5320`.
For each revision, pass the built command's catalog to Lever's
`parse_description` and render its actions with `to_mcp_tool_json`.
Use the [thread's tool selection](../../lever/src/service/mcp_tools.rs)
for a writable parent that can delegate and exchange messages, outside
a goal conversation and without image generation. Capture `initialize`
and `tools/list` through `serve_stdio_with_tools`. Replay the results over
stdio, matching the requested MCP version and refusing calls. Register
`crowbar` or, for Antigravity, `crowbar_` followed by twelve hex digits.

Run each installed CLI in a fresh home and project in a Bubblewrap
network namespace with only a loopback provider and synthetic settings.
Use Codex's read-only sandbox, Claude Code's default permission mode,
OpenCode's Build mode with `codemode: false` and Antigravity's default
mode. Replay the same list in each client to isolate how it presents
tools. This does not test Lever's permission decisions.

Send “Respond with the single word Ready.” twice in one session and
reply “Ready” to each. Exclude title requests. Decode each Model
request as JSON and count UTF-8 bytes with
`len(json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode())`.
This removes differences in escaping and spacing. The checks measured
request content only. They did not measure tokens, caching, latency or
cost. No live inference or signed-in desktop was involved.

All 158 action descriptors and both lists of MCP definitions matched
across revisions after removing only string-valued `description` fields.
The structured `recipe.description` argument remained in the comparison.
In fresh homes, 14 `vendor-apps save` and eight `appearance set` inputs
gave identical exit codes, stdout, stderr and saved file contents.
They included structured and TOML recipes, a package requirement, missing
and conflicting arguments, invalid fields, versions and checksums, a lock
screen change, bounds and a stale revision. No release was fetched.
