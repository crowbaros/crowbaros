# Finding an OS action in a large catalog

On December 15, 2026 UTC, [Lever](../../lever/README.md#how-harnesses-find-os-actions)
offered all 512 fixture actions through one MCP server. Codex and Claude
Code found the first and last by native search. OpenCode exposed both
directly. These [L48](lever-issues.md#l48-keep-uncommon-os-actions-discoverable-as-the-catalog-grows)
checks used scripted replies. No Model chose a tool.

## What Lever offered

The built `crowbar describe` printed 55 actions in 222,294 bytes. The
[fixture](../../lever/tests/suite/os_actions/large_catalog.py) printed
512 in 445,560 bytes. A package search came first, followed by an
appearance change, a snapshot list, 508 sensor reads and a service restart.
The first and last stand in for common and rare requests. Their positions
test whether distance into the catalog matters.

With a 256 KiB limit on the description, the large catalog yielded no OS
actions. Only the 24 built-ins and four review tools reached OpenCode for
an eligible parent. With the separate 4 MiB catalog limit, the
[socket test](../../lever/tests/suite/os_actions/discovery.rs) launched
the configured stdio bridge and compared every `tools/list` input schema
with its source, including constraints. It checked unique names, an
absent action, mutation hints and the Ask first rules for the primary
agent and General. A non-root change needed a harness request. Reads
and actions guarded by the root helper were allowed by default.

## What the installed CLIs sent

Each run used a fresh Lever store, home and project in a Bubblewrap
network namespace with only a loopback provider. The provider recorded
the requests and returned scripted search and call messages. The table
counts the 512 fixture actions in the main turn. It excludes harness
tools, the other 28 Crowbar tools and separate requests for titles.

| Harness and configuration | First request | After lookup |
| --- | --- | --- |
| Codex 0.177.1, app-server, Responses, `gpt-5.5` | `tool_search` and the `mcp__crowbar` namespace with the bridge's instructions. No action schemas. | Exact queries for `software_search` and `services_restart` each returned the named tool. The CLI kept the types, descriptions, required fields and `additionalProperties`. It omitted the bounds on `limit` and the length limits on `name`. |
| Claude Code 2.1.345, stream JSON, `claude-sonnet-5-5` | All 512 names and `ToolSearch`. No action schemas. | `select:mcp__crowbar__software_search,mcp__crowbar__services_restart` loaded both complete input schemas. One request for all names loaded 64. Eight requests of 64 loaded all 512 with matching schemas. |
| Claude Code with `ENABLE_TOOL_SEARCH=false` | All 512 input schemas matched the fixture. | No lookup needed. |
| OpenCode 2.4.5, ACP, OpenAI-compatible provider, `codemode: false` | All 512 input schemas matched the fixture. | No lookup needed. |
| Same OpenCode with only Code Mode enabled for the bridge | No direct Crowbar tools. The initial catalog said `crowbar (540 tools, none shown)`. | This comparison stopped at the initial catalog. It did not exercise search inside `execute`. |

With a limit of two, Codex returned `software_search` for “Void package
search” and both `services_restart` and `wait` for “restart a service”.
Queries for `appearance_set` and `snapshots_list` returned those actions.
With a limit of 600, `sensor` returned 508 fixture tools and the namespace
alone returned none. Both CLIs with search returned no match for an
invented action.

In a separate run the fixture served the built command's 55 descriptors
and refused all calls. The stdio bridge returned 55 matching input
schemas. OpenCode and Claude Code sent all 55 names. Both sent 48
schemas unchanged and rounded the same 11 integer maxima in the other
seven, from `18446744073709551615` to `18446744073709552000`. Those
fields were appearance revisions, the history cursor and theme offset.
Codex returned both `power_restart` and `services_restart` for “restart
a service” at a limit of two. A match alone cannot show which action a
Model would select.

## What ran and what Lever kept

The provider requested `software_search` with `{"query":"editor","limit":2}`
and `services_restart` with `{"name":"example"}`. Through either search or
direct registration the fixture received the typed package query and
returned the owning thread's ID. Codex also raised its own permission
request for the restart, answered once in the fixture. Each permitted restart
reached the fake root helper once as an action on `services` with act
`restart`, the same arguments and the owning thread's ID. The helper
refused it. No service or graphical guest ran.

Resuming the thread showed the search as `done` and restart as `failed`.
Codex used bare action names. Claude Code and OpenCode used the
`crowbar_` prefix. Claude Code also recorded its native lookups.

In a [separate check](../../lever/tests/in_process/os_actions.rs),
replacing the command with one that gave an invalid catalog left a
cached install action able to start another root ask. Discarding the
old catalog on a change made the same call fail as unknown. Removing
the command also left the helper with only its first request. A
[transient failure](../../lever/src/actions.rs) cleared both the tool
list and the permission rules. A successful retry restored the action.

## When the permission list grew

Extending the sensor range to give 1,024 actions worked with direct
registration. At 2,048, the two sets of permission rules made
`OPENCODE_CONFIG_CONTENT` too large for a Linux environment entry.
The harness failed to start with `Argument list too long`.
[Lever's OpenCode adapter](../../lever/src/opencode/permissions.rs)
can split those rules across entries and use OpenCode's `{env:…}`
substitution. The [test](../../lever/src/opencode/tests.rs) expands them
and compares the entire configuration with the unsplit version.

OpenCode then sent all 2,048 and all 4,096 input schemas unchanged in
separate runs. A personal deny rule for `crowbar_services_restart` left
2,047 actions in the first case. The same rule supplied by an environment
reference gave the same result. A scripted attempt to call the missing
tool failed in OpenCode and the helper received nothing. The catalog size,
total process environment and provider limits still bound what can be
offered.

## Repeating the deterministic checks

```sh
cargo build --locked --all-features -p crowbar-lever --examples
cargo test --locked --all-features -p crowbar-lever --test suite os_actions
cargo test --locked --all-features -p crowbar-lever --test in_process os_actions
cargo test --locked --all-features -p crowbar-lever --lib large_action_permissions
```

These tests use stubs. The installed CLI observations cover the versions
and provider interfaces above. They establish what reached a request.
Model visibility, choice, completion and the cost of the extra lookups
remain [questions for Hone](hone-issues.md#which-lever-choices-to-test).
