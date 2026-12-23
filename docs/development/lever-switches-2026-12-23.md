# Fast modes and Ultracode as switches

On December 23, 2026 UTC, Lever set Codex Fast, Claude Code fast mode and
Claude Code Ultracode on the installed command-line programs. Scripted
Models on loopback stood in for the hosted ones, except in
[two signed-in turns](#two-signed-in-turns) with Claude Code. **Ultracode
worked there. Fast mode was refused, and the [last section](#not-shown-here)
says what that leaves open.**

The programs were **Claude Code 2.1.354** and **Codex 0.177.3**, the release
that the [install recipe](../../libs/crowbar-actions/recipes/codex.toml)
names. The [switch reference](../../lever/README.md#set-switch) describes
the result. A thread from a client that does not know switches starts with
every switch off, whatever the defaults say. The suite checks that with
scripted clients.

## What Claude Code needs for fast mode

At the start every session reported fast mode off with the reason
`sdk_opt_in_required`. These are the ways it could be asked for.

| Request | Result |
| --- | --- |
| `apply_flag_settings` with `{"fastMode":true}` | On from the next turn, on a Model with `supportsFastMode` |
| `--settings` with `{"fastMode":true}` at the start | On, but the session also began on another Model than its default |
| `fastMode` in the person's own settings file | Off. The reason stayed `sdk_opt_in_required` |
| `/fast on` before any opt-in | Refused as unavailable in the Agent SDK |
| `/fast on` after `{"fastMode":true}` | On |
| `/fast off` | Off, and the opt-in was gone too |
| `/FAST on` | Taken as a message for the Model, not as a command |
| `CLAUDE_CODE_DISABLE_FAST_MODE=1` | Off with `disabled_by_env`. No Model reported support |

Lever uses the first. It treats a typed `/fast` as the same switch and
opts in before it passes the command on. The person's settings file stays
as it was.

`get_settings` lists `fastMode` as asked for, never whether it is in force.
Each turn's first and last messages do, in `fast_mode_state`. When Lever
asked for fast mode and a turn says it is off, the switch goes off with a
note that gives Claude Code's reason. The message itself still goes, at
standard speed.

## What Ultracode does

- `ultracodeAvailable` was true for the Models with an `xhigh` effort and
  false for the others. It was false for all of them with
  `CLAUDE_CODE_DISABLE_WORKFLOWS=1`.
- With workflows off, `{"ultracode":true}` succeeded and changed nothing.
  Lever reads `get_settings` after the request, so the turn fails unsent
  with a reason.
- Changing the effort turned Ultracode off unless the same request named it.
  This differs from the first notes on the issue. Lever names both.
- Changing Model left it on. Lever turns it off.

## Faults the real programs showed

The scripted client agreed with Lever about these things that Claude Code
does differently. It now behaves as Claude Code does.

- A `get_settings` sent straight after `set_model` was answered first, for
  the Model before. Every Model looked as if it had no Ultracode. The probe
  now waits for each answer.
- A resumed session listed its own Model by its full ID in place of its
  short name. After a restart Lever then lost both the switches and the
  effort of a thread on any Model but the default. It now matches the two
  names.
- A typed `/effort ultracode on` changed the session without a word. Lever
  reads the settings again after a slash command.
- A resumed session is on its own Model from the start, not on the default.
  Lever filed what it said about Ultracode under the default. After a
  restart, one message to a thread on Haiku 4.5 took Ultracode away from
  every thread on the default Model. Lever now files the answer under the
  Model that `get_settings` names.
- `/effort` and `/fast` ignore the case of the word that follows them, so
  `/effort Ultracode on` works. A thread could turn Ultracode on that way.
  Lever now refuses it in any case, as it refuses the plain form.
- The commands themselves are lowercase only. `/FAST on` and `/EFFORT
  ultracode on` went to the Model as a message. Lever reads them as the
  command in any case, for the person and for an Agent alike, and passes the
  lowercase form on.
- A `/fast on` steered into a working turn came without the opt-in, so
  Claude Code refused it and the thread did not say so. A typed switch now
  waits for the turn to end, on Codex as well.

Codex showed two more.

- With `service_tier = "fast"` in its own `config.toml`, a new thread ran
  fast while the switch showed Off. Lever now asks for standard speed when
  that is configured and the switch is off, and in every read-only session.
- When a turn asks for a speed, Codex answers with `thread/settings/updated`,
  which names the effort `effort`. Lever looked for `reasoningEffort`, as in
  the answer that opens a session, and ended a read-only session as changed.

## Checks on the real programs

The [Claude Code checks](../../lever/tests/suite/switches/real_client.rs)
and [Codex checks](../../lever/tests/suite/codex/real_client.rs) read what
each request asked of the Model.

| Step | Claude Code asked for | Codex asked for |
| --- | --- | --- |
| New thread | `effort: high`, no `speed` | No service tier, though `config.toml` asks for `fast` |
| Each switch on | `speed: fast` with the `fast-mode-2026-02-01` beta, and a message that Ultracode is on | `service_tier: priority` |
| Effort to Low | `effort: low`, both switches still on | Not tried |
| Lever restarted, session resumed | The same, after a thread on Haiku 4.5 resumed first | `service_tier: priority` |
| `/fast` typed off, then on, in mixed case | Standard speed, then `speed: fast` | No service tier, then `priority` |
| `/effort ultracode` typed off, then on, in mixed case | A message that it is off, then on | Not offered |
| Another Model, then back | Standard speed and no Ultracode on both | No service tier on both |

With Ultracode on, the scripted Model started a workflow with one subagent.
The thread showed it at work under the workflow's name. Stop ended it, and
the record kept it as stopped. The scripted Model chose the workflow, so
this shows what Lever does with one, not how often a hosted Model starts it.

Lever Settings, the drawer and the terminal ran against the scripted
clients. No desktop session was used.

## Two signed-in turns

A test Lever with its own state and sockets ran Claude Code 2.1.354 with an
existing sign-in, at low effort, in an empty folder. Each turn used one
switch, set when the thread started.

| Switch | Prompt | Observed result |
| --- | --- | --- |
| Ultracode | Use a workflow with one agent that waits a minute, then replies ok. | The hosted Model started the workflow. The thread showed its subagent at work. Stop ended it, and the record kept it as stopped |
| Fast | Reply with ok. | Claude Code turned fast mode off. The thread's switch went off with a note that gave the reason. The message went at standard speed, `usage.speed` said `standard`, and the answer came |

## Not shown here

- Fast mode served by the hosted service. The service can refuse it without
  usage credits, or when an organization turns it off. The scripted runs show
  that Claude Code sends the request for it, and the signed-in one shows what
  Lever does with a refusal.
- What a longer turn with Ultracode costs.
- Codex Fast on a signed-in account.
