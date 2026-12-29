# When a harness offers Auto

On December 28, 2026, Claude Code 2.1.358 and Antigravity CLI 1.6.4 ran
with temporary home and settings folders. No personal account or hosted
Model was used. These checks tell us what the clients report and accept.
A plan or an administrator can still limit what an account may do.

## Claude Code

The client ran with stream JSON input and output and no session
persistence. The `initialize` reply included `supportsAutoMode: true`
for each of `default`, `opus`, `fable`, `sonnet` and `haiku`.
After selecting each with `set_model`, the control request
`{"subtype":"set_permission_mode","mode":"auto"}` succeeded with
`{"mode":"auto"}`.

With `{"permissions":{"disableAutoMode":"disable"}}` passed through
`--settings`, those same entries still reported support. All five mode
requests failed with `auto_mode_settings` and “Cannot set permission
mode to auto: auto mode disabled by settings”.

With either `claude-haiku-4-5-20251001` or `claude-3-5-sonnet-20241022`
as the starting Model, the extra entry for that ID omitted
`supportsAutoMode`. The five built-in entries still reported true. The
request failed with `auto_mode_model` and “Cannot set permission mode to
auto: auto mode unavailable for this model”. Lever treats a missing flag
as a negative answer only when the list reports this capability.

Fable alone advertised `supportsFastMode`. After selecting it and sending
`apply_flag_settings` with `{"fastMode":true}`, one turn went to the
[scripted Messages provider](../../lever/tests/suite/switches/messages_stub.py)
on loopback. Claude reported `fast_mode_state: on` at the start and end.
Setting Auto then succeeded with `{"mode":"auto"}`. The next turn also
reported Fast on. The provider saw `speed: fast` both times. Initialization
alone had reported Fast off even with the setting supplied at startup.

## Antigravity

`agy acp --disable-telemetry` ran without `--sandbox`, with an empty
program search path and no terminal sandbox helper on that path. ACP
`initialize` identified Antigravity ACP Server 1.6.4. Both `modes` and
the mode entry in `configOptions` from `session/new` offered `default`
(current), `accept-edits`, `auto` and `plan`. A `session/set_config_option`
for `mode` with value `auto` returned `currentValue: auto`. The separate
`session/set_mode` check also succeeded. The client received no shell
command. This leaves sandbox enforcement untested.

Lever checks the current offer and asks the harness to confirm Auto after
setting the Model and switches, before sending a message. A positive
Model flag alone cannot establish whether the harness will accept Auto.
