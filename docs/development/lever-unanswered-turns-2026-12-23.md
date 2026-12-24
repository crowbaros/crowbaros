# What a harness says when a message goes unanswered

On December 23, 2026, the real CLIs were run with no network, with a
connection lost partway through a reply, with no sign-in and with a provider
that refused them. **Codex waits for the network without end and Antigravity
reports the trouble as an ordinary reply.** Before the change that adds this
record, Lever showed the first as a turn at work and the second as an answer.

## Setup

Each CLI ran in a temporary home with no session bus and a network namespace
of its own. No account was signed in or out and no hosted Model ran. A
scripted provider on loopback gave the replies and refusals. Keys were
made up. "Refused" below is a closed port, "no network" a host whose name
cannot be looked up, and "lost" half a reply followed by a closed port.

| Harness | Version | Protocol |
| --- | --- | --- |
| Codex | 0.177.3 | app-server |
| Claude Code | 2.1.354 | stream-json |
| OpenCode | 2.4.5 | ACP |
| Antigravity | 1.6.1 | ACP |

A generic ACP harness has no CLI of its own. Its row follows the protocol and
Lever's scripted harness.

## No network at the start of a turn

| Harness | What the CLI sent | What Lever did before | What it does now |
| --- | --- | --- | --- |
| Codex | `error` with `willRetry` and `Reconnecting... waiting for network`, at 4, 12, 25, 48 and 91 seconds when refused and at 34, 67 and 105 with no network. The turn never ended in 110 seconds. | Dropped the errors and showed a turn at work | Interrupts at the second notice and fails the turn as `unreachable` |
| Claude Code | `api_retry` ten times with `error_status` null, then a synthetic reply and a `result` with `api_error` `connection_failed`, after 175 seconds | Showed a turn at work, then the error both as the reply and as the failure | Interrupts at the fifth try, 8 to 10 seconds in, as `unreachable` |
| OpenCode | `opencode/retry` with `provider.transport`, up to the eleventh try at 84 seconds, then a JSON-RPC error naming it | Cancelled at the third try and showed the message | The same, with the cause |
| Antigravity | Nothing for 135 seconds, then `⚠ There was a network issue connecting to the server, please try again.` as its reply and `end_turn` | Recorded an answer | Fails the turn as `unreachable`. It still takes 135 seconds, since the CLI says nothing earlier |
| Generic ACP | A JSON-RPC error with the harness's own text | Showed the message | The same |

## The connection lost partway

Each CLI kept what it had said and tried again. Codex, Claude Code and
OpenCode then went on as in the table above, and Lever ended their turns in
the same way with the half reply kept. When only the stream broke and the
provider still answered, Codex tried five more times over 8 seconds and failed
with `codexErrorInfo` `other` and `stream disconnected before completion:
Transport error: network error`. Each new try sent its text again, so the
record holds what was said more than once. When Lever interrupts Claude Code,
it first hands over the half reply as an ordinary `assistant` message with
`aborted` set to `true`. That is not an answer, so the turn still fails as
`unreachable`. Antigravity could not be given a
scripted provider, so this case was not seen there.

## No sign-in, or one the provider refuses

| Harness | What the CLI sent |
| --- | --- |
| Codex | Six tries over 8 to 13 seconds, then a failed turn with `httpConnectionFailed` and status 401. `account/read` gives a null `account` with `requiresOpenaiAuth` |
| Claude Code | With no sign-in, `api_error` `no_credential` and `Not logged in · Please run /login` at once. With a refused key, ten tries with status 401 over 174 seconds |
| OpenCode | JSON-RPC error -32000, `Authentication required: provider authentication required`, at once. With no provider at all it offers free hosted Models, or none |
| Antigravity | Error -32000, `Authentication required`, from `session/new`. Its [sign-in checks](antigravity-sign-in-2026-12-12.md) have more |
| Generic ACP | -32000 is the protocol's own code for it |

Lever fails each as `not-signed-in` and names the instance to sign in to. It
ends Claude Code's tries with a refused key at the fifth.

## Limits, Models and busy servers

| Provider's answer | Codex | Claude Code | OpenCode |
| --- | --- | --- | --- |
| Usage limit, 429 | `usageLimitExceeded` | `rate_limit`, status 429 | `provider.quota` |
| No credit | `usageLimitExceeded` | `billing_error` | Not tried |
| No such Model, 404 | `modelNotFound` | `model_not_found` | `provider.invalid-request`, which says no more |
| Overloaded | `serverOverloaded`, after 4 seconds | Status 529, after 2 seconds | Not tried |
| Server error, 500 | `internalServerError`, after 26 seconds | `server_error`, after 178 seconds | `provider.internal`, after 84 seconds |

Lever maps the first four rows where the CLI names them. A 403 and a 500 have
no cause, and the CLI's message stands alone.

Claude Code did one more thing. With `--model opus` and a provider that did not
have that Model, or answered 403, it moved to Opus 5.5 and then Opus 5 by
itself and reported `model_fallback`. It kept a Model given by its full name.
With `CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK=1`, which Lever now sets, it
kept the alias's Model too and failed the turn.

## A CLI that is missing or exits

This does not depend on the CLI. Lever refuses a message for a program it
cannot find before a turn begins. A program that is gone by then, or cannot be
executed, fails the turn as `harness-missing`. Any other error on the way to a
start keeps its own words and has no cause. If Claude Code exits before it has a
session, its adapter fails the turn and says so. Any other exit leaves the turn
`interrupted`, as before, now with `harness-stopped`.

## Through Lever

A test built for this check and not kept ran Lever itself with each CLI in the
same namespace. Codex refused failed as `unreachable` in 12 seconds, Claude
Code in 14 and OpenCode in 3, counted from the message and with each CLI's
start. Claude Code with no sign-in took 5 seconds, OpenCode with a refused key 1
and Antigravity with no sign-in under 1. Each had the cause, the CLI's words
and no text in the reply that the CLI wrote about itself. Claude Code asked for
`opus` and refused with 404 stayed on that Model.

`real_codex_that_cannot_reach_its_model_ends_the_turn_with_the_cause` keeps
the Codex case and is run by hand with `CROWBAR_CODEX`.
`real_codex_that_loses_its_model_ends_the_turn_though_a_command_keeps_printing`
is run the same way. Codex 0.177.3 goes on sending a command's output between
its notices, and Lever ended that turn as `unreachable` too.

Two more tests run by hand give Codex a helper that asks its Model again every
second. In `real_codex_that_loses_its_model_ends_its_helper_too_and_can_try_again`
both lose the Model. Both turns ended within about 15 seconds and the message
could be sent again. In
`real_codex_answers_though_its_helper_lost_the_network_meanwhile` the Model
comes back while the parent runs a command. The helper had failed alone, and
the parent answered. Codex sometimes reports that a helper's turn began before
it names the helper to its parent. Lever missed such a turn in 2 of 72 runs,
and in none of 150 once it kept the turn until the helper was named.

A parent may wait for its helper again after it failed. Codex then names the
helper with no state, both when the wait starts and when it times out, and it
calls the helper interrupted when the parent closes it. Neither is news of the
helper's work, so Lever goes by the helper's own turns once one has ended. In
`real_codex_that_waits_again_for_a_helper_that_lost_the_network_leaves_it_failed`
the helper keeps its state and its reason through both. The
[scripted](../../lever/tests/suite/codex/unanswered.rs)
[harnesses](../../lever/tests/suite/claude_code/unanswered.rs) send the frames
seen here.

## Limits

The providers were scripted, so their refusals have the shape of the public
APIs and not of any account's. A real network that comes and goes, a captive
portal and a signed-in session that expires were not tried. Neither was a
Claude Code or OpenCode subagent that loses the network while its parent has it.
