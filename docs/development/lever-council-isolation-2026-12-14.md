# A live council with project hooks disabled for Gemini Neon

On December 14, 2026 UTC, Lever at `065a9ad11` ran the two
[L06 trials](lever-issues.md#l06-demonstrate-a-live-council-with-three-providers)
with the official Antigravity CLI 1.5.30 in the middle seat. This record
also covers the [L02 check](lever-issues.md#l02-qualify-antigravity-for-read-only-reviews)
before each Gemini review message.

## Why the agent ignores project customizations

The [first session check](lever-antigravity-session-2026-12-13.md)
used a private hook. In a signed-in control, a project hook added after
the check ran on the very next message. It created a synthetic file in
the writable workspace. Disabling default customizations alone left the
hook active. A project agent with the same name as a personal one could
also take precedence at startup.

With `inheritCustomizations: false`, the CLI ignored the private hook too.
In a separate control, adding both a project hook and a same-named agent
with a command tool between the check and the next message left the
effective agent and tool list unchanged. The CLI read the sample through
`read_file` and the hook created no file.

## What must match before a brief or follow-up

The [adapter](../../lever/src/antigravity/review.rs) starts a new process
for each message. The child keeps its private home, agent name and
session across follow-ups. The CLI owns sign-in and Model calls.

1. Check the canonical folder and refuse [workspace customization folders](https://antigravity.google/docs/customization-discovery/)
   before opening or resuming the session. Require the expected ACP
   server, version, session ID, Model, effort and mode.
2. Send a fixed instruction with a fresh 128-bit marker and no review
   text. Wait for the CLI to record the input, then cancel that prompt.
   Cancelling immediately sometimes let the prompt finish normally.
   The check can reach the provider. Only a cancelled check without
   assistant text, tools or permission requests can qualify.
3. Recheck the workspace. Read the [local session record](../../lever/src/antigravity/review/record.rs)
   in one read-only query. Require the marker in the latest user step
   and the same session and executor through the final step. On resume
   a system message sometimes followed the input. The check accepts
   that one additional step from the same run. Require no parent
   reference, one workspace, `gemini-4-neon-high`, the private agent,
   disabled inheritance, no loaded customizations and the expected
   [permission rules](lever-antigravity-session-2026-12-13.md#what-ran).
   In the observed tool settings, field 2 describes the prompt sections,
   field 3 the tool and field 5 the continuation checks. Lever checks
   all three. Only `read_file` may be enabled.
4. Lever checks the process folder, project rules and parent authority
   before sending the message. Unexpected tool or worker activity ends
   the review. Lever cancels permission requests.

This is an internal format specific to **1.5.30**. The checks trust the
configured CLI and its records under the [shared desktop account](../architecture.md#what-is-not-separated).
They do not qualify an Antigravity parent to [delegate](lever-antigravity-caller-2026-12-13.md).

A scripted Full access parent and a signed-in reviewer also ran through
Lever in a temporary home under Bubblewrap. The reviewer read the sample
and recalled it on a follow-up. A request to write a file, run a command
and start a helper produced only a read call. No file appeared. A
workspace with an existing hook failed before a check prompt went out.

**Read access extends beyond the project.** The reviewer read a file
elsewhere in the system temporary directory, directly and through a
symbolic link. Two reads outside both the workspace and temporary area
failed after Lever cancelled a permission request. That turn ended
with an empty answer. These trials used synthetic data.

The [socket tests](../../lever/tests/suite/codex/antigravity.rs)
use a scripted CLI and synthetic records. They cover altered settings,
redirected folders, a late customization folder, stale or mismatched
steps, unexpected tools, Stop, late answers and process cleanup.
The [OpenCode Stop test](../../lever/tests/suite/codex/opencode.rs)
also exercised the shared ACP code during verification and a live prompt
against its stub.

## Two live councils

Both runs used the [same Git fixture and client setup](lever-live-council-2026-12-13.md#fixture-and-choices).
The change in `limits.py` allows a size of three. Each brief named
`ae5a0f91c8fcb8835aee17ad3a75b4460f6d0e65` and
`cc06727e7e23a142cba286f886bbd58cd2f1b264`. The person socket loaded
the catalogs and sent the request to a Full access Codex parent using
GPT 6.3 Astra at high effort. It used the shipped council skill,
`review_targets` and a single `delegate` call per group. All replies
came from signed-in CLIs. Scripts drove the clients and observed
protocol messages without altering them.

| Reviewer in request order | Evidence from each session |
| --- | --- |
| Claude Opus | Claude Code 2.1.345 confirmed `claude-opus-5-5` for `opus` and high effort. |
| Gemini Neon | Antigravity CLI 1.5.30 passed the check above for `gemini-4-neon` at high effort. |
| GPT 6.3 Astra | Codex CLI 0.177.1 returned `gpt-6.3-astra`, `reasoningEffort` of `high` and the read-only sandbox. |

Each child had a distinct session, one assigned turn and
`read-only+never` access. Matching the three saved session IDs to the
three actual prompts showed that all were working together. Times are
seconds from submission to the parent, measured from each brief to its
result. The check prompts and title sessions are excluded.

| Trial | Claude Opus | Gemini Neon | GPT 6.3 Astra |
| --- | --- | --- | --- |
| Complete | 16.81 to 31.09 | 17.38 to 38.09 | 16.89 to 27.86 |
| Stop the middle reviewer | 17.75 to 32.72 | 18.16 to 20.33 | 17.84 to 28.94 |

While the three worked, the client opened a fresh drawer connection
on the surface socket for each child and repeated the sequence. Each
`resume` and `review-parent` pair showed the brief with both revisions,
its parent and all three tasks in order. No window was drawn. The
[graphical walkthrough](lever-issues.md#l11-check-the-review-drawer-on-a-running-desktop)
is separate.

- **Complete.** All three recommended holding the fixture change. Opus
  scored it 4/10, Neon 3/10 and Astra 5/10. The parent cited each
  child's turn 1, distinguished their risk assessments and identified
  missing release approval and evidence about pending batches.
- **Stop.** At 20.32 seconds the person socket sent `stop` for the
  middle child's first turn. It returned `ok`. Antigravity reported
  cancellation and the reopened turn showed `stopped` with no answer.
  The parent cited all three turns, gave Neon no verdict, and compared
  the risk behind Opus's 3/10 and Astra's 5/10. Both advised holding
  the change. The impact on pending batches remained unverified.

Each group was marked `delivered`. The parent received exactly one
`task-result` turn and produced one synthesis. Both runs left the files
and Git revision unchanged with a clean working tree.
