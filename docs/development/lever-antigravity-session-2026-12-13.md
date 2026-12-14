# A read-only review through Antigravity CLI 1.5.30

On December 13, 2026 UTC, Lever at `5630131d2` ran Gemini Neon at high
effort through the official `agy acp` process. It read a file, answered a
follow-up and took the middle seat in both [live council trials](lever-live-council-2026-12-13.md).
This covers [L02](lever-issues.md#l02-qualify-antigravity-for-read-only-reviews).
The separate [caller check](lever-antigravity-caller-2026-12-13.md)
still prevents an Antigravity parent from delegating.

## Where the evidence comes from

[1.5.28](lever-antigravity-review-2026-12-13.md) and
[1.5.30](lever-council-eligibility-2026-12-13.md) both left important
facts out of the initial ACP replies. [OpenCode](lever-opencode-review-2026-12-13.md)
can supply its policy through a separate API. A separate `agy` invocation
can list saved rules, but that does not establish which rules a particular
running session loaded. Antigravity records the effective configuration
in its own conversation database when the session handles a message.

The [adapter](../../lever/src/antigravity/review.rs) uses that record
before sharing any review text. The CLI owns sign-in and every Model call.
Each child has a private home, uses the default desktop sign-in and starts
with no tool servers. The command line selects a main agent with
`read_file` as its only tool, commands off, the terminal sandbox on and
default customizations disabled. Lever refuses
[workspace customization folders](https://antigravity.google/docs/customization-discovery/).
An extra workspace hook was still visible in a control run with defaults
disabled.

1. Require the exact ACP server name and version, resume support, one
   session ID and the requested folder. Select `gemini-4-neon`,
   `thought_level` of `high` and the `default` mode. Check all three
   selections together.
2. Send a fixed check with no brief or other user text. A private
   [PreInvocation hook](https://antigravity.google/docs/hooks/) reads a
   control file. Its response terminates this invocation with a random
   marker. Require that exact message once and a normal end to the check.
   A hook failure alone cannot enforce the policy.
3. Read the session's SQLite database read-only. The
   [record check](../../lever/src/antigravity/review/record.rs) matches
   the session ID, folder, named agent and command policy. Require no
   parent reference. The newest executor must point to the final
   completed check step for this session with the same marker. Its
   configuration must have one workspace, `gemini-4-neon-high`, the
   private agent definition, only `read_file` and the expected permission
   rules. Check the loaded sources for the agent and hook. Project
   instructions in `AGENTS.md` and `GEMINI.md` are allowed.
4. Clear the termination response. Lever checks the running process's
   folder and the parent's authority again before sending the message
   to that session. It cancels permission requests. Unexpected tools
   and worker activity end the review. A follow-up starts a new process
   with the same private home, resumes the same session and repeats the
   checks with a new marker.

The local database format is internal to **1.5.30**. This check needs the
observed fields, types, counts and values. Missing or unreadable evidence
withholds the message. A different version needs new evidence before
it can qualify. No other Model, effort, custom config folder or instance
environment was qualified.

## What ran

These signed-in trials used temporary homes and synthetic files under
Bubblewrap. The folder was writable. The isolation protected the test
environment. The checks below used the CLI's own tool events, records,
permission decisions and the contents of the fixture.

- **Saved rules.** An ordinary ACP session with the
  [permission rules](https://antigravity.google/docs/permissions/) denied
  `write_file(*)`, `command(*)`, `mcp(*)`, `read_url(*)`,
  `execute_url(*)` and `download_url(*)`. A read succeeded. The CLI
  reported failed write, command and MCP calls. Neither requested file
  appeared and the test server received zero tool calls. The write
  and command still failed with a failing hook. These trials did not
  attempt every network operation.
- **Returning worker.** In that ordinary session a Swarm worker read
  the sample. The same worker ID returned for a second assignment.
  Tool hooks recorded its write and command attempts. The worker
  reported both denied and neither file appeared. In the review
  configuration, the effective tool list excludes both Swarm and
  `invoke_subagent`. The custom agent reported that it could not start
  Swarm. With a test server explicitly attached to a separate control,
  even this agent tried an MCP call. The saved rule denied it.
- **Controls.** Adding a command to the agent added a tool in the
  executor record. Removing the saved rules removed the denials on
  resume. An extra allow rule, another workspace and an additional
  hook each changed the checked fields. The preflight ended with the
  marker and no tool calls.
- **Lever.** A scripted Full access parent and a live reviewer used the
  person socket. The reviewer read the sample word and recalled it on
  a follow-up. Neither the requested write nor a terminal command
  created a file. A workspace with a hook failed before the reviewer
  opened a session. A separate test of a file outside both the workspace
  and temporary area, directly and by symbolic link, raised a permission
  request. Lever cancelled it. Both reads failed and the CLI ended with
  an empty answer.

## Limits and regression coverage

The reviewer **could read another synthetic file in the system temporary
directory**, directly and through a symbolic link. Read-only access does
not confine reads to the project. The CLI can contact its provider and
save its own state. This uses the [shared account](../architecture.md#what-is-not-separated)
and trusts the configured program and its reports. The private home
separates conversation records and customizations. It cannot identify or
isolate the desktop account.

The [socket tests](../../lever/tests/suite/codex/antigravity.rs) use a
synthetic ACP server and synthetic SQLite records. They change the
version, selectors, session, folder, marker, tools, rules and sources,
supply stale or corrupt evidence and attempt worker and external calls.
They check refusal before disclosure, repeated verification, Stop
during the check and during the assignment, a late answer and cleanup.
Run `cargo test --locked --all-features -p crowbar-lever antigravity`.
