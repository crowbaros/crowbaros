# A Codex bridge that is slow to start

On December 22, 2026, on a busy machine, Codex CLI 0.177.3 sometimes said
that the Crowbar bridge was still `starting` when Lever checked a new
child's tools. Lever refused the task. The earlier
[desktop task check](lever-codex-desktop-2026-12-22.md) had seen the list
wait for a slow bridge, on an idle machine.

## Observations

- **How often.** With 32 copies of the desktop and task message checks
  running at once, 15 of about 135 sessions reported `starting`. Each of
  those also listed every bridge tool.
- **Why.** For a full `mcpServerStatus/list`, the CLI reads the tools over a
  connection of its own. `runtimeStatus` describes the session's connection,
  which can still be on its way. The
  [listing code](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/app-server/src/request_processors/mcp_processor.rs)
  shows both.
- **What says it is up.** The CLI sends `mcpServer/startupStatus/updated`
  with `ready`, `failed` or `cancelled` once the session's connection
  settles.

Lever now holds the brief until that notification, then asks for the tools
again. With this change, 120 of 120 runs of the checks passed with 16 and 24
copies at once.

## Limits

The machine had 32 cores. A script stood in for the Model. The runs did not
include a bridge that failed to start, which the scripted tests cover.
