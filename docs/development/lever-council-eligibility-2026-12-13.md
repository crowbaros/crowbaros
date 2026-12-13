# Checking the live council before sending a brief

On December 13, 2026 UTC, **the live council remained blocked**.
Lever at `232601031` listed Gemini Neon at high effort through the
official Antigravity CLI 1.5.30. The instance was `unverified` for
read-only reviews. [L06](lever-issues.md#l06-demonstrate-a-live-council-with-three-providers)
calls for Claude Opus, Gemini Neon and GPT 6.3 Astra. The
[council skill](../../base/desktop/skills/council/SKILL.md) requires
each choice to be available and forbids substitutions. No reviewer
received a brief.

## What Antigravity could confirm

The [1.5.28 check](lever-antigravity-review-2026-12-13.md) left the
folder and worker permissions unverified. The official CLI reports
a fix for ACP ignoring saved permission rules in the 1.5.30 entry of
`agy changelog`. The checks used the signed-in CLI in Bubblewrap with
temporary homes and an empty writable folder. The CLI handled sign-in.
Isolation protected the fixture and gave no evidence about the CLI's
own restrictions.

- **ACP.** With `agy acp --sandbox --disable-telemetry`, `session/new`
  succeeded for both the existing folder and a missing folder. Neither
  reply named the folder. Before a prompt, `session/list` was empty.
  The configuration replies confirmed `gemini-4-neon`, `thought_level`
  of `high` and Plan. A mode named `read-only` was rejected.
- **Custom agent and rules.** A temporary agent definition named
  `read_file` as its only tool. The settings specified denials for all
  targets of `command`, `write_file`, `mcp`, `read_url` and `execute_url`.
  A separate `agy -p /permissions` reported all five rules. With
  `--agent` and those saved rules, ACP still supplied no effective
  folder, tool limits or worker policy before a prompt. In a separate
  control, even an unknown agent name with
  `--include-default-customizations=false` allowed `session/new` to succeed.
- **Headless check.** These runs used stream-JSON input and output,
  Plan, the custom agent and the terminal sandbox. With slash commands
  disabled, the initial event reported the expected folder, Model, agent
  name and permission mode `request-review`. Low and high runs both
  omitted effort. Both listed 60 tools, including `run_command`,
  `write_to_file`, `call_mcp_tool` and `invoke_subagent`. Listing a tool
  does not show whether it can run.
  With slash commands enabled, the stream rejected `/model` and
  `/permissions` as unavailable in that input mode. A separate
  `agy -p /model` confirmed high effort only for its own invocation.
  This matches the [headless command limits](https://antigravity.google/docs/cli/headless/).

The checks stopped before asking a Model to act. They did not test
enforcement. A single denied write could not establish the full policy.
Lever needs to verify the effective folder, Model, effort and access of
the session receiving the brief, including any new or returning workers,
before the first assignment and each follow-up.

## What ran through Lever

At `232601031` the [Antigravity adapter](../../lever/src/antigravity/mod.rs)
qualifies no version for reviews. The [target status](../../lever/src/service/delegation.rs)
reflects this rule. Lever does not test the CLI’s permissions during
discovery.

A scripted Codex parent completed one turn with Full access. The
Antigravity instance ran the official CLI with ACP and the terminal
sandbox. The person socket reported the instance ready at 1.5.30.
After loading the Model and effort catalog, `review-targets` showed
`gemini-4-neon` with `high` and status `unverified`. A second connection
reported the same result. Both saw zero tasks. This check covered only
the Antigravity target. It did not check Opus or Astra availability.

No group was submitted and no Model was substituted. Neither the full
trial nor the trial with the middle reviewer stopped ran. The overlapping
sessions, exact choices, drawer reconnection, child inspection and cited
synthesis remain open for L06.
The [scripted council trials](lever-council-2026-12-13.md) cover delivery
and cancellation separately.
