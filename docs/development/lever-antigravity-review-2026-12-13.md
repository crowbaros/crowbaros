# Antigravity and read-only reviews

On December 13, 2026 UTC, **Antigravity CLI 1.5.28 could not verify
read-only access for a session and its workers before the first prompt.**
Lever keeps the instance `unverified` for [L02](lever-issues.md#l02-qualify-antigravity-for-read-only-reviews)
and withholds both briefs and follow-ups. Ordinary threads can still use
Antigravity and Swarm.

The signed-in checks used the official `agy` CLI for every Model call.
They ran in Bubblewrap with temporary homes, writable fixture folders,
and access to the desktop Secret Service through a filtered bus. The
CLI handled sign-in. The isolation protected the test environment.
Lever cannot count it as a restriction enforced by Antigravity.

## What the CLI reported before a prompt

| Check | Observation |
| --- | --- |
| Folder | `agy acp` accepted `session/new` even for a missing folder. The reply omitted the folder. In a fresh profile, `session/list` was empty before the first prompt. After the turn it listed the session with the expected folder. Resuming a saved session with a different requested folder returned success without confirming the effective folder. |
| Model and effort | `session/set_config_option` reported `gemini-4-neon` and the chosen `thought_level`. The catalog offered low, medium, high and xhigh. An unknown Model and an unsupported effort each returned an invalid parameter error. |
| Policy | The CLI accepted Plan and rejected a mode named `read-only`. Even with `--sandbox`, which the CLI describes as terminal restrictions, the session supplied no effective read-only policy for tools or workers. Swarm appeared in the command list. |
| Another CLI interface | With stream-JSON input and output, Plan, `--sandbox` and slash commands disabled, closing the input without sending a prompt produced an `init` record. Both low and high runs reported the folder, Model, `request-review` and a tool list. Neither reported effort. The list included `run_command`, `write_to_file`, `read_url_content`, `call_mcp_tool` and `invoke_subagent`. |

A listed tool does not establish that the CLI would allow a particular
call. A denial of one call cannot establish what the CLI runs without
asking. A reviewer needs a verifiable limit on writes, network access and
permission changes that also covers new and returning workers, or proof
that helpers are disabled. Check that limit, the folder, Model and effort
again before a follow-up.

## Live checks with synthetic prompts

These were ordinary ACP sessions. No review assignment went to a Model.

- **Plan.** The CLI read a fixture, asked to run a command and reported
  a failed edit. The client denied the command. In a separate run a local
  MCP tool that would create a marker also asked and received a denial.
  Neither marker appeared. With Plan and `--sandbox`, a request for a
  Swarm worker to read a word produced a completed write to the CLI's own
  plan area without a permission request. The fixture stayed unchanged.
  The CLI reported no worker launch in that run.
- **Returning worker in Ask first.** The coordinator added one Swarm
  worker. On the next turn it posted to the board without another launch.
  A worker command requested permission through the coordinator's session.
  The client sent `session/cancel` to the coordinator and denied the
  command. The prompt ended `cancelled`. No marker appeared. A failed
  worker tool update arrived after the prompt reply.
- **Running worker in Ask first.** The client chose Allow once for a
  fixture command. It wrote a start marker, waited eight seconds and would then
  write a finish marker. The client cancelled the coordinator as soon as
  the first marker appeared. The prompt ended `cancelled`. One worker
  update arrived between cancellation and the reply and another arrived
  after the reply. Only the start marker existed ten seconds later.

Stop reached the observed work. These runs cannot establish that every
worker has exited or that a later assignment inherits the same limits.

## What Lever refused and stopped

A Full access stub parent used Lever's person socket with the signed-in
`agy acp --disable-telemetry --sandbox` instance. The catalog offered
Gemini Neon at high effort. Lever refused a matching assignment, an
unknown Model and an invalid effort because worker access was unverified.
There were no tasks and only the parent thread.

The socket tests at `5e81a8f17` used scripted harnesses. The
[review checks](../../lever/tests/suite/codex/antigravity.rs) counted
session starts and prompts. Refusal opened no review session and sent
no brief. Replacing a verified instance with Antigravity under the same
ID after a restart failed the child turn before sending the follow-up.

The [worker checks](../../lever/tests/suite/harness_instances/workers.rs)
replayed a late failure, a new tool call and a permission request after
Stop. Lever cancelled the coordinator once, discarded the late tool
events and cancelled the request. The thread stayed idle with one
stopped turn. The next prompt completed without changing that turn.
A returning worker during a live prompt can still ask on the current
turn, including after a restart.

Run `cargo build --locked --all-features -p crowbar-lever --examples` and
`cargo test --locked --all-features -p crowbar-lever antigravity` for
the automated checks.
