# The settings bridge's contract

Display, input, power and window settings reach Fulcrum over the settings bridge,
and so does a request to lock the desktop.
A client sends the shell one request on the socket `CROWBAR_DISPLAY_SOCKET`
names, the shell passes it to Fulcrum over its control channel, and Fulcrum's
reply goes back the same way. The shell also shares the frame capabilities it
negotiated for this connection. The bridge accepts no frame or cursor writes.
Fulcrum owns the contract. Its reader and reply writer are in
[`src/control/requests.rs`](../../../src/control/requests.rs).

Each file is one JSON document, named `<op>.<direction>.json`.

| Op | Request | Reply |
| --- | --- | --- |
| `outputs` | [`outputs.request.json`](outputs.request.json) | [`outputs.reply.json`](outputs.reply.json) |
| `configure_output` | [`configure_output.request.json`](configure_output.request.json) | [`configure_output.reply.json`](configure_output.reply.json) |
| `trial_output` | [`trial_output.request.json`](trial_output.request.json) | [`trial_output.reply.json`](trial_output.reply.json) |
| `confirm_output` | [`confirm_output.request.json`](confirm_output.request.json) | [`confirm_output.reply.json`](confirm_output.reply.json) |
| `revert_output` | [`revert_output.request.json`](revert_output.request.json) | [`revert_output.reply.json`](revert_output.reply.json) |
| `input_config` | [`input_config.request.json`](input_config.request.json) | [`input_config.reply.json`](input_config.reply.json) |
| `configure_input` | [`configure_input.request.json`](configure_input.request.json) | [`configure_input.reply.json`](configure_input.reply.json) |
| `power_config` | [`power_config.request.json`](power_config.request.json) | [`power_config.reply.json`](power_config.reply.json) |
| `configure_power` | [`configure_power.request.json`](configure_power.request.json) | [`configure_power.reply.json`](configure_power.reply.json) |
| `window_placement_config` | [`window_placement_config.request.json`](window_placement_config.request.json) | [`window_placement_config.reply.json`](window_placement_config.reply.json) |
| `configure_window_default` | [`configure_window_default.request.json`](configure_window_default.request.json) | [`configure_window_default.reply.json`](configure_window_default.reply.json) |
| `configure_window_app` | [`configure_window_app.request.json`](configure_window_app.request.json) | [`configure_window_app.reply.json`](configure_window_app.reply.json) |
| `clear_window_placement` | [`clear_window_placement.request.json`](clear_window_placement.request.json) | [`clear_window_placement.reply.json`](clear_window_placement.reply.json) |
| `lock` | [`lock.request.json`](../shell-control/lock.request.json) | [`lock.reply.json`](../shell-control/lock.reply.json) |
| `frame_capabilities` | [`frame_capabilities.request.json`](../shell-control/frame_capabilities.request.json) | [`frame_capabilities.reply.json`](../shell-control/frame_capabilities.reply.json) |

Each write reply shows a successful request. Each query's reply is what Fulcrum
sends for one known state:

- `outputs`: two displays side by side. `DP-1` is the monitor
  `CRB Studio 27 SN0042`, showing 2560x1440 at 60 Hz, the first of its two
  modes. `HDMI-A-1` has no identity but its name and one mode, 1920x1080 at
  60 Hz.
- `input_config`: the settings `configure_input.request.json` sets.
- `power_config`: the timers `configure_power.request.json` sets.
- `window_placement_config` gives the built-in global rule and no overrides.
  Writes carry one flat rectangle in whole basis points. An app may opt out
  with `mode: "app_default"` and no rectangle. Clear by app ID, or pass
  `all: true` to clear the whole configuration before replay.

The `lock` exchange is the [shell's own](../shell-control/README.md). The reply
says that the session is locked. It comes once every display shows that, or
after a second. The shell sends Fulcrum a `lock` from the person's own programs
alone and refuses everyone else's itself. The bridge has no `unlock`.

The `frame_capabilities` exchange is shared with the [shell's control
channel](../shell-control/README.md#window-frames). The tests
`the_bridge_shares_the_negotiated_capabilities_without_granting_frame_control`
and `cursor_support_requires_an_advertised_capability_in_a_known_reply`
cover both ends of the bridge.

`refresh` is in millihertz and `scale` in 120ths. `x` and `y` are a display's
top-left corner in logical pixels, each from -1000000 to 1000000. Fulcrum
answers a `configure_output` with a place out of that range with an error, and
applies nothing in it.

`trial_output` asks to try an exact resolution and refresh rate for
15 seconds. Fulcrum returns the output name and `deadline_ns`, an absolute
deadline on `CLOCK_MONOTONIC` in nanoseconds. The fixture uses
`15000000000` for a trial starting at zero. The client echoes both fields
in either `confirm_output` to save that placement or `revert_output` to
restore the previous mode. A late confirmation fails. A repeated Revert
is harmless. Fulcrum restores the mode itself at the deadline even when
the client sends nothing else.

## The tests that read them

A message has four ends, two of them in the actions library, and each end
has a test that reads these files. A
test compares parsed JSON, so the spacing here means nothing.

| End | Test | What it holds |
| --- | --- | --- |
| Fulcrum | `control::requests::tests`, in [`src/control/requests.rs`](../../../src/control/requests.rs) | Each request is read as its op and fields and does what it names, and each reply is what Fulcrum writes for the state above |
| The shared definition both ends below are built on | `every_message_of_the_contract_is_read_into_its_type_and_written_back_as_it_was`, in [`libs/crowbar-protocol/src/settings_bridge.rs`](../../../../libs/crowbar-protocol/src/settings_bridge.rs) | Every request and reply here is read into its type and written back as it was, and each op is named as it is here |
| The shell | `display_bridge_passes_fulcrums_settings_bridge_contract_both_ways_unchanged`, in [`apps/shell/src/control_server.rs`](../../../../apps/shell/src/control_server.rs) | The shell takes each request, sends Fulcrum the same op and fields, and hands back the reply as it came |
| The actions library | `socket_bridge_speaks_fulcrums_settings_bridge_contract`, in [`libs/crowbar-actions/src/fulcrum.rs`](../../../../libs/crowbar-actions/src/fulcrum.rs) | The client sends the input, power, window placement and lock requests and reads their replies |
| The actions library's display client, which the `displays` actions and Studio Settings call | `display_client_speaks_fulcrums_settings_bridge_contract`, in [`libs/crowbar-actions/src/displays/tests.rs`](../../../../libs/crowbar-actions/src/displays/tests.rs) | The client queries and configures displays, starts a trial and returns its name and deadline in each decision |

An op or a field renamed at one end fails that end's test. Renamed here to
match, it fails the test at every other end that speaks the message.

The shell, the actions library, and Studio Settings are built in the root
Cargo workspace, which does not build Fulcrum, so Cargo does not count these
files among what those crates depend on. CI's
[`classify.py`](../../../../.github/workflows/classify.py) runs their tests
when a file here changes.
