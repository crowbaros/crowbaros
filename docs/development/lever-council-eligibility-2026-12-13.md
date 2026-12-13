# Checking the live council before sending a brief

On December 13, 2026 UTC, **the live council remained blocked**.
Lever at `232601031` listed Gemini Neon at high effort through the
official Antigravity CLI 1.5.30. The instance was `unverified` for
read-only reviews. The [council skill](../../base/desktop/skills/council/SKILL.md)
requires Claude Opus, Gemini Neon and GPT 6.3 Astra to be available
for this request before submission. No reviewer received a brief.

## What Antigravity could confirm

The [1.5.28 check](lever-antigravity-review-2026-12-13.md) left the
folder and worker permissions unverified. The 1.5.30 changelog reports
a fix for ACP ignoring saved permission rules. These checks used the
signed-in CLI in Bubblewrap with temporary homes and an empty writable
folder. The CLI handled sign-in. Isolation protected the fixture and
gave no evidence about the CLI's own restrictions.

- **ACP.** With `agy acp --sandbox --disable-telemetry`, `session/new`
  succeeded for both the existing folder and a missing folder. Neither
  reply named the folder. Before a prompt, `session/list` was empty.
  The configuration replies confirmed `gemini-4-neon`, `thought_level`
  of `high` and Plan. A mode named `read-only` was rejected.
- **Custom agent and rules.** A temporary agent definition named
  `read_file` as its only tool. The settings specified denials for all
  targets of
  `command`, `write_file`, `mcp`, `read_url` and `execute_url`. A separate
  `agy -p /permissions` invocation reported all five rules. With
  `--agent`, ACP still supplied no effective folder, tool limits or
  worker policy before a prompt. In a separate control even an unknown
  agent name with `--include-default-customizations=false` allowed
  `session/new` to succeed.
- **Headless check.** With stream-JSON input and output, Plan, the
  custom agent, terminal sandbox and slash commands disabled, the
  initial event reported the expected folder, Model, agent name and
  `request-review`. Low and high runs both omitted effort. Both listed
  60 tools, including `run_command`, `write_to_file`, `call_mcp_tool`
  and `invoke_subagent`. Listing a tool does not show whether it can
  run. With slash commands enabled, the stream rejected `/model` and
  `/permissions` as unavailable in that input mode. A separate
  `agy -p /model` confirmed high effort only for its own invocation.
  This matches the [headless command limits](https://antigravity.google/docs/cli/headless/).

These observations do not establish whether the CLI enforced the saved
rules. Lever needs to verify the effective folder, Model, effort and
access of the session receiving the brief, including any new or returning
workers, before the first assignment and each follow-up.

## What ran through Lever

A scripted Codex parent completed one turn with Full access. The
Antigravity instance ran the official CLI with ACP and the terminal
sandbox. The person socket reported the instance ready at 1.5.30.
After loading the Model and effort catalog, `review-targets` showed
`gemini-4-neon` with `high` and status `unverified`. A second connection
reported the same result. Both saw zero tasks.

No group was submitted and no Model was substituted. Neither the full
trial nor the trial with the middle reviewer stopped ran. The overlapping
sessions, exact choices, drawer reconnection, child inspection and cited
synthesis remain open for [L06](lever-issues.md#l06-demonstrate-a-live-council-with-three-providers).
The [scripted council trials](lever-council-2026-12-13.md) cover delivery
and cancellation separately.
