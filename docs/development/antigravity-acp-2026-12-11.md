# Antigravity CLI 1.5.28 and Lever

## What the CLI reported

`agy acp` accepted ACP v1 on standard input and output. During
`initialize` it advertised loading, listing, resuming and closing sessions.
It did not advertise deletion. Lever uses the shared ACP adapter and the
[Antigravity dialect](../../lever/src/antigravity/mod.rs).

A temporary home and settings folder alone left the desktop runtime
available. In that environment `session/new` returned these selectors.
The session accepted a switch to Plan through `session/set_config_option`
and closed through `session/close`. This check established the wire format.
It established nothing about which account was available.

| ACP option | Values observed |
| --- | --- |
| `model` | The CLI's Model list |
| `thought_level` | `low`, `medium`, `high`, `xhigh` |
| `mode` | `default`, `accept-edits`, `auto`, `plan` |

With a clean environment, temporary home, working directory and private
XDG directories including `XDG_RUNTIME_DIR`, the same CLI initialized and
listed no sessions. Opening a session returned JSON-RPC error `-32000`,
`Authentication required`. Lever's `models` and `efforts` requests surfaced
that message. The CLI created `antigravity-cli` under the configured
`--gemini-dir`. Neither probe sent a Model prompt or ran login.

## What the tests cover

Run `cargo test --locked --all-features -p crowbar-lever -p crowbar-agent -p crowbar-protocol -p crowbaros-lever-settings antigravity`.
The tests use synthetic selectors and a local ACP stub. They cover
instance selection on upgrade, sign-in arguments, config folders, Model
and effort selection, a turn, two-way mode changes and refusal to send
when the harness cannot confirm a mode.

## What remains to verify

Use a dedicated signed-in test account for a real turn. Check a refused
edit and command, an allowed act through Lever's MCP server, Stop during
a request, and recovery after reopening the thread. Verify account
separation independently of folder selection. Test native Swarm child
events and cancellation before showing them as work Lever can control.
