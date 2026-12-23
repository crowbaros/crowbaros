# Lever on Codex CLI 0.177.0 to 0.180.0

On December 23, 2026, Lever's [real Codex tests](../../lever/tests/suite/codex/real_client.rs)
ran on Codex CLI 0.177.0, 0.177.3, 0.179.0 and 0.180.0, with Lever at the
commit that adds this record. **Every test passed on all four.** Each release
was the official Linux package, checked against the SHA-256 GitHub publishes.
A script on loopback stood in for the Model. Each run had a home of its own
and no account.

## What changed between the releases

The schemas came from `codex app-server generate-json-schema --experimental`.

- **0.177.0 and 0.177.3** have the same schema.
- **0.177.3 to 0.180.0** adds methods, optional parameters and response
  fields. No method, parameter or field that Lever uses was removed or
  changed type.
- **Features turned on by default** since 0.177: `external_agent_memory_import`,
  `incremental_exec_tools`, `statsig_gates`, `tui_extensions_statusline` and
  `tui_multi_backend`. One feature, `incremental_tools_legacy_gcp`, is gone.
  `analytics_plan_history` went from off to `removed` and on, which cannot be
  changed.
- **An unknown feature on the command line** (`-c features.<name>=false`) is
  ignored with a warning on 0.177. From 0.179 Codex exits. In a session's own
  `config` it is ignored on every release.
- **An unknown method** is answered with code `-32600` and a message that
  starts `Invalid request:`. Codex does not use `-32601` for it.

## What this means for a read-only session

`config/read` returns any feature named on the command line, including one
that does not exist. It is no proof that a feature is off.
`experimentalFeature/list` with a `threadId` gives the state the session's own
settings lead to. Lever now turns features off in the session and reads that
list before it sends the brief. The twelve features a reviewer must not have
are also off on the command line, because plugins load before a session
exists. Started without that, 0.177.0 and 0.180.0 connected to GitHub and
chatgpt.com and wrote to the Codex home. With it, they did neither. If a
later version drops one of the twelve, Codex exits or the check fails, and
the review is refused with that reason.


- Each of the twelve has to be listed and off.
- Any feature that 0.177.0 did not have on by default is turned off, and has
  to be off.

A real reviewer was offered the same tools on all four releases:
`exec_command`, `write_stdin`, `apply_patch`, `view_image`, the clock, the
question tool and the MCP resource readers through code mode. In the same
session, commands that wrote to the project, wrote to `/tmp` and connected to
a loopback port all failed.

The tests also covered a desktop task, a research group's messages, an opened
image, planning, compaction, background compaction, a native fork and a
resume after a restart.

## Limits

- The list leaves out features that Codex marks `removed` when Lever decides
  what to turn off. Such a feature can be permanently on. If it is one a
  reviewer must not have, the check fails. Lever cannot see one that has no
  flag at all.
- Codex can hide a feature from the list by audience. A hidden feature from
  Lever's own list fails the check. Lever cannot name any other.
- An optional parameter that a later version drops is ignored without an
  error. Lever checks the results that matter, such as the sandbox, the
  account and a fork's independence.
- No signed-in account and no live Model were used.
