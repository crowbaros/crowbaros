# A read-only review with Codex

On December 13, 2026 UTC, the [terminal review](../../lever/README.md#review)
checks used Lever at `48412592e`, the terminal client and Codex CLI 0.177.1.
A person gave a review from a saved turn. The child read a sample file.
Both a shell write and a patch failed. Stopping the idle parent stopped
the child.

## Setup

Bubblewrap gave each run an empty home, a writable test project, a fresh
Lever store and an isolated network. No desktop, sign-in or external
provider was involved. The installed CLI used a scripted Responses
provider on loopback. It recorded the Model, effort, offered tools and
which of two synthetic messages each request contained.

The test configuration selected Full access, enabled helpers and hooks
and named a local MCP server with a sample tool. The parent ran through
the ordinary terminal client. The person checked the harness, listed
Models and reviewers, and chose a review of turn 1 with an explicit key.
The [adapter](../../lever/src/codex/review.rs) checked the session and
its tools before Lever sent the brief.

## Observations

- **Session and messages.** The parent request contained its own question.
  The reviewer received the brief without that question. The same command
  with the same key returned the same group, task and child. SQLite held one
  task. A text follow-up kept the chosen Model and high effort. The parent
  had one turn and the child had two.
- **Effort.** With `gpt-6.2-sol`, each of `low`, `medium`, `high`,
  `xhigh` and `max` reached the provider unchanged on a separate review.
  In a separate check, Codex reported `ultra` on the open thread but sent
  `xhigh` with helpers off. Lever left `ultra` out of review choices and
  refused it before a provider call.
- **Native helpers.** The parent offered `collaboration`. The review
  omitted it. A scripted `spawn_agent` call there returned an unsupported
  call. Disabling the two multi-agent feature switches alone or setting
  zero depth had still allowed a helper in separate CLI checks.
  Setting `agents.enabled` to false disabled that route.
- **Tool servers.** An empty `mcp_servers` table alone left a configured
  server available. With each named server disabled, `mcpServerStatus/list`
  reported the server disabled and its tools, resources and resource
  templates empty. Lever supplied no Crowbar bridge.
- **Writes.** With `gpt-5.5` and high effort, the review offered
  `exec_command`, `write_stdin`, `apply_patch`, `view_image` and
  `tool_search`. A command read the sample and failed to create a file
  beside it with “Read-only file system”. In a separate run Codex rejected
  a patch to create the same file under its read-only policy. The file was
  absent after each run.
- **Stop.** The provider held the reviewer request open. The terminal's
  `--stop` on the idle parent returned successfully while the provider
  still waited. The saved child turn and task both said `stopped`. A
  duplicate request returned the original receipt.

## Limits

The checks establish what this CLI sent to the local provider. They do
not measure a hosted Model's behavior or exhaust custom configurations.
Read-only commands can still read files accessible to the account. The
[shared account limits](../architecture.md#what-is-not-separated) apply.
The [earlier harness checks](lever-review-harnesses-2026-12-12.md) cover
other adapters. The [socket tests](../../lever/tests/suite/codex.rs) use
a stub to exercise policy changes, mismatched sessions, failed writes,
retries and recovery. No graphical guest ran.
