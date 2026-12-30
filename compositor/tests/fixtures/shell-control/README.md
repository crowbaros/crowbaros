# The shell's control channel's contract

The shell learns of the desktop, and asks Fulcrum to change it, over its
control channel.
The shell holds a connection to the socket `--shell-control-socket` names,
both ends state the version ([`frames/`](../frames/README.md)), and then each
message is one frame: a request from the shell, which gets one reply, or an
event from Fulcrum, which gets none. These files are every message of that
channel, written once. Fulcrum owns them: its reader and its reply writers are in
[`src/control/`](../../../src/control/), and each event is written where it
happens.

Each file is one JSON document, named `<op>.request.json`, `<op>.reply.json`,
or `<event>.event.json`.

Thirteen more ops carry settings over this channel. They are `outputs`,
`configure_output`, `trial_output`, `confirm_output`, `revert_output`,
`input_config`, `configure_input`, `power_config`, `configure_power`,
`window_placement_config`, `configure_window_default`,
`configure_window_app` and `clear_window_placement`.
The [settings bridge](../settings-bridge/README.md) covers live edits.
The two placement exchanges here cover startup replay. The shell clears
all rules before restoring the saved ones, including apps that choose
their own placement.

Each window in the snapshot reply and event has a `placement` field.
`focused` identifies the eligible desktop window behind the launcher.
`available` enables capture from another window's actions. `unavailable`
omits capture. The launcher service checks the actual window state again
at capture time.

In the `prepare_screenshot` reply, `window_ids` names the window of each
rectangle in `windows`, in the same order.

`record_screen` says the person pressed Super+Print on the unlocked desktop.
The shell decides what it does: open the picker, cancel the countdown, or
stop the recording.

`recording_menu` says the person pressed Super+Shift+Print there. The shell
opens the menu of the recording that runs, or does nothing.

`follow_window` asks where a window is, on this connection, until another is
followed or `id` is null. Fulcrum answers with a `window_bounds` event at once
and on each change: the window's display, and its left, top, width and height in
that display's logical pixels, also while something hides it. `displays` has
every display with its place on the desktop, since a window may lie across
several. The last one for a window that closed has null `bounds` and an empty
`output`. The shell places the camera of a window's recording by it.

`thread` names the thread that opened a window, and decides what may be done
with it. `agent` says that Fulcrum frames the window as the Agent's, which is
also so for a dialog another program opened over a thread's window. The shell
uses `agent` in the window's accessible names alone. Without the field it
goes by `thread`.

The `window_icon` request carries 16 × 16 straight RGBA pixels in row order,
two hexadecimal digits per byte. Empty text selects the built-in icon.

## Workspace previews

`open_workspace_preview` spends one recent real press on the Agent’s
surface. The shell chooses a positive `preview` number unique among its
open previews. The connection holds at most eight. The grant names the
current drawer or popped-out Agent surface, Lever session, child thread,
Agent workspace and an unminimized window there. It gives no thread a
share. `workspace_preview` asks for one frame. It accepts a width of 8
through 192 pixels and fits the 1280 × 800 workspace to that width,
rounding the height to the nearest pixel. The reply echoes the number
and gives `width`, `height` and `rgb` in row order, two hexadecimal digits
per byte. Fulcrum sends no frames on its own.

For a popped-out Agent, the shell sends `workspace_preview_area` before
the first frame and when the visible part of a picture moves or changes
size. The rectangle is in logical pixels from the surface’s top left. Its
`x` and `y` are nonnegative and its `width` and `height` are positive.
Each fits in 16 bits. A drawer needs no area report. Only displays
showing the Agent window’s workspace count toward a picture’s visibility.
If a visit hides part of the Agent window, pictures still visible on
another display keep updating. Pictures entirely on the visited display
pause until the person returns.

Fulcrum checks the grant at every request. Every unminimized window must
belong to the child and be clear of program restrictions. Only those
windows and their own surfaces appear, against a flat canvas. While a
picture is covered by other windows, an ask or the screensaver, or while
a new program awaits identification, `workspace_preview_paused` carries
the preview number and no pixels. Fulcrum tells the connection when
delivery pauses or resumes with `workspace_preview_visibility`. The shell
drops the image and stops asking while paused or scrolled out of view.
It asks again only when the picture can be seen.

A foreign or protected window ends the grant as soon as it appears in
the workspace, even if it leaves or is minimized before the next frame.
Losing the binding, hiding the Agent surface, locking, Stop or revoking
the thread’s access from Lever or the shell also ends the grant. Moving
the chosen window out, minimizing either window or leaving the Agent
window’s workspace ends the grant even if the window comes straight
back in the same batch.
Only the connection that held it gets `workspace_preview_ended`.
Its `unavailable` field is true for a foreign window or protected program.
Otherwise the row offers a fresh preview when the window returns.
A voluntary `close_workspace_preview` needs no event. Dropping the
connection drops all its grants.

## Window frames

The shell remembers the `frame_capabilities` reply for the connection.
Settings can read that reply over the settings bridge. Only the shell can
send `set_frame_style` and `set_theme`.
On timeout it uses `set_theme` and asks for capabilities again on the
next frame update.

Version 1 supports a border of 0–2 logical pixels, a top corner radius of 0–14
and a shadow of 0–12. A renderer without shadows gets zero shadow.
Opacity is a whole percentage from 90 to 100. A value below 100 needs
blur. Both current renderers report `blur: false` and require 100. The
example shows Glass on such a renderer.

A `set_frame_style` request carries the version, three opaque colors and
all four measurements together. When the reply advertises `icons: true`,
the shell includes `icons` with the value `outline`, `solid` or `duotone`.
Omitting it selects Outline. Folder color stays with the apps. The
[window symbol list](../app-ids/window-icons.json) identifies the built-in
symbols. The Agent mark and supplied RGBA pixels keep their own shape.

When the reply advertises `agent: true`, the shell includes `agent`, the
opaque color of the ring and sign on a thread's window. Without the field
Fulcrum uses its built-in color for a dark or light desktop. A sign whose
color has less than 3:1 contrast with the titlebar wears the titlebar's ink,
and the ring keeps the color.

When the reply advertises `cursor: true`, the shell includes both
`cursor_family` (`outline`, `solid` or `duotone`) and `cursor_size` (20, 24,
32, 40 or 48 logical pixels). Only the effective pair crosses the socket.
Fulcrum has the artwork. It accepts no paths. Omitting both selects
Outline at 24 px. Supplying only one fails the whole request. The lock
screen and a trusted ask with the pointer keep the fixed default.

Fulcrum rejects the whole request if a required field is missing or a
field is unknown, out of range or unsupported. With a peer without frame
styles, an unknown version or a refused request, the shell sends
`set_theme`. This selects Outline icons, the default cursor and the square, two-pixel frame
with no shadow. Both operations leave input, placement and trusted surfaces
alone.

## The desk

The replies and events that say what the desktop holds are written for one
desk:

- One display, `DP-1`, 1280 by 800 at scale 1.
- The person's window `0x1`, `notes.md`, of the app `org.example.Editor`, 400
  by 300 on workspace 1, with the keyboard.
- The thread `t-0123456789ab`, and its window `0x4`, `Example Domain`, of the
  app `org.example.Page`, in the thread's Agent's workspace, where nobody is
  looking: workspace 0, on no display.

A request names the window or the thread of the desk it acts on.

## Requests

A request Fulcrum takes is answered `{"reply":"ok"}` unless its reply says
more. The last column says what such a reply is written for.

| Op | Request | Reply | What it does | Its reply is for |
| --- | --- | --- | --- | --- |
| `snapshot` | [`snapshot.request.json`](snapshot.request.json) | [`snapshot.reply.json`](snapshot.reply.json) | Lists the windows, the workspace that shows, and the window with the keyboard | The desk |
| `clear_window_placement` | [`clear_window_placement.request.json`](clear_window_placement.request.json) | [`clear_window_placement.reply.json`](clear_window_placement.reply.json) | Clears the global default and all app overrides | |
| `configure_window_app` | [`configure_window_app.request.json`](configure_window_app.request.json) | [`configure_window_app.reply.json`](configure_window_app.reply.json) | Lets foot choose its own size with built-in placement | |
| `prepare_screenshot` | [`prepare_screenshot.request.json`](prepare_screenshot.request.json) | [`prepare_screenshot.reply.json`](prepare_screenshot.reply.json) | Names the display with its pointer position and window rectangles in local logical pixels | The desk: `notes.md` at 48, 48 on `DP-1` |
| `focus_workspace` | [`focus_workspace.request.json`](focus_workspace.request.json) | [`focus_workspace.reply.json`](focus_workspace.reply.json) | Shows a workspace |  |
| `focus_window` | [`focus_window.request.json`](focus_window.request.json) | [`focus_window.reply.json`](focus_window.reply.json) | Shows a window's workspace, unminimizes it if minimized, raises it, and gives it the keyboard |  |
| `minimize_window` | [`minimize_window.request.json`](minimize_window.request.json) | [`minimize_window.reply.json`](minimize_window.reply.json) | Minimizes a window in place on its workspace (refused while locked) |  |
| `move_window` | [`move_window.request.json`](move_window.request.json) | [`move_window.reply.json`](move_window.reply.json) | Moves a window to one of the person's workspaces |  |
| `close_window` | [`close_window.request.json`](close_window.request.json) | [`close_window.reply.json`](close_window.reply.json) | Asks a window to close |  |
| `show_agent_workspace` | [`show_agent_workspace.request.json`](show_agent_workspace.request.json) | [`show_agent_workspace.reply.json`](show_agent_workspace.reply.json) | The person goes to a thread's Agent's workspace |  |
| `open_workspace_preview` | [`open_workspace_preview.request.json`](open_workspace_preview.request.json) | [`open_workspace_preview.reply.json`](open_workspace_preview.reply.json) | Authorizes one child’s workspace on this connection | |
| `workspace_preview_area` | [`workspace_preview_area.request.json`](workspace_preview_area.request.json) | [`workspace_preview_area.reply.json`](workspace_preview_area.reply.json) | Reports the picture’s visible rectangle | |
| `workspace_preview` | [`workspace_preview.request.json`](workspace_preview.request.json) | [`workspace_preview.reply.json`](workspace_preview.reply.json) | Returns one [preview](#workspace-previews) | The desk, 8 × 5 pixels |
| `workspace_preview` | [`workspace_preview_paused.request.json`](workspace_preview_paused.request.json) | [`workspace_preview_paused.reply.json`](workspace_preview_paused.reply.json) | Keeps the grant while delivery pauses | No pixels |
| `close_workspace_preview` | [`close_workspace_preview.request.json`](close_workspace_preview.request.json) | [`close_workspace_preview.reply.json`](close_workspace_preview.reply.json) | Ends this preview | |
| `arrange_agent_workspace` | [`arrange_agent_workspace.request.json`](arrange_agent_workspace.request.json) | [`arrange_agent_workspace.reply.json`](arrange_agent_workspace.reply.json) | Checks the owning thread, numbered workspace and current visit before visiting, returning or bringing one window over. Use null for no visit and a null window for return. |  |
| `return_window` | [`return_window.request.json`](return_window.request.json) | [`return_window.reply.json`](return_window.reply.json) | Sends a thread's window back to its Agent's workspace |  |
| `launching` | [`launching.request.json`](launching.request.json) | [`launching.reply.json`](launching.reply.json) | Says the person is starting an app | The token for the app, 32 hex digits, new for each launch |
| `frame_capabilities` | [`frame_capabilities.request.json`](frame_capabilities.request.json) | [`frame_capabilities.reply.json`](frame_capabilities.reply.json) | Reports support for frame style version 1, blur, shadows, icon treatments, cursors and the Agent's color | Both renderers |
| `set_frame_style` | [`set_frame_style.request.json`](set_frame_style.request.json) | [`set_frame_style.reply.json`](set_frame_style.reply.json) | Sets colors, border, radius, shadow, opacity, icon treatment, cursor and the Agent's color together | |
| `set_theme` | [`set_theme.request.json`](set_theme.request.json) | [`set_theme.reply.json`](set_theme.reply.json) | Sets the colours of the frames and the background |  |
| `lock` | [`lock.request.json`](lock.request.json) | [`lock.reply.json`](lock.reply.json) | Locks the desktop. `locked` comes before the reply |  |
| `start_screensaver` | [`start_screensaver.request.json`](start_screensaver.request.json) | [`start_screensaver.reply.json`](start_screensaver.reply.json) | Requests one [manual visit](../idle-art/README.md) on an eligible desktop. Acceptance leaves the lock and suspend deadlines alone. |  |
| `unlock` | [`unlock.request.json`](unlock.request.json) | [`unlock.reply.json`](unlock.reply.json) | Unlocks the desktop, where no unlock authority listens. `unlocked` comes before the reply |  |
| `focus_agent` | [`focus_agent.request.json`](focus_agent.request.json) | [`focus_agent.reply.json`](focus_agent.reply.json) | Gives the Agent's surface the keyboard |  |
| `unfocus_agent` | [`unfocus_agent.request.json`](unfocus_agent.request.json) | [`unfocus_agent.reply.json`](unfocus_agent.reply.json) | Gives the keyboard back to the window that had it |  |
| `clipboard_start` | [`clipboard_start.request.json`](clipboard_start.request.json) | [`clipboard_start.reply.json`](clipboard_start.reply.json) | Starts the clipboard history for this connection |  |
| `clipboard_history` | [`clipboard_history.request.json`](clipboard_history.request.json) | [`clipboard_history.reply.json`](clipboard_history.reply.json) | Lists the history, newest first | The person copied `earlier text`, and then `copied text` |
| `clipboard_clear` | [`clipboard_clear.request.json`](clipboard_clear.request.json) | [`clipboard_clear.reply.json`](clipboard_clear.reply.json) | Clears the history |  |
| `grant_share` | [`grant_share.request.json`](grant_share.request.json) | [`grant_share.reply.json`](grant_share.reply.json) | Gives a thread one share: here an allowance to use `notes.md`. `token`, which it leaves out, goes with `once` alone |  |
| `grant_shares` | [`grant_shares.request.json`](grant_shares.request.json) | [`grant_shares.reply.json`](grant_shares.reply.json) | Gives a thread a clipboard share, a share to see, a share of what the desktop plays in a recording, and a use share at once, from one press: here each for once, with its token, of the clipboard, of `DP-1` for a recording and of the desktop's sound |  |
| `revoke_share` | [`revoke_share.request.json`](revoke_share.request.json) | [`revoke_share.reply.json`](revoke_share.reply.json) | Ends the one share for once that its token names: here the use share of `DP-1` |  |
| `bind_share` | [`bind_share.request.json`](bind_share.request.json) | [`bind_share.reply.json`](bind_share.reply.json) | Moves the shares granted for a thread not yet made onto the thread's ID: here from the key `pending:1a2b-1` to a second thread, `t-ba9876543210` |  |
| `list_shares` | [`list_shares.request.json`](list_shares.request.json) | [`list_shares.reply.json`](list_shares.reply.json) | Lists the allowances, the use shares a turn holds, the windows the Agent's pointer has, the capture streams, and whether the Agent is stopped | The shares both grants above gave, after `stop_agent`. A list that is empty is left out, and `stopped` is left out while false |
| `stop_agent` | [`stop_agent.request.json`](stop_agent.request.json) | [`stop_agent.reply.json`](stop_agent.reply.json) | Stops the Agent's input in every window |  |
| `resume_agent` | [`resume_agent.request.json`](resume_agent.request.json) | [`resume_agent.reply.json`](resume_agent.reply.json) | Ends the stop |  |
| `ask_yolo_mode` | [`ask_yolo_mode.request.json`](ask_yolo_mode.request.json) | [`ask_yolo_mode.reply.json`](ask_yolo_mode.reply.json) | Raises Fulcrum's own ask to turn YOLO mode on for the `duration` it names: `15-minutes`, `1-hour`, `1-day`, or `until-off`. It names one, and comes within 5 seconds of the person's real press on one of the shell's surfaces |  |
| `yolo_mode_off` | [`yolo_mode_off.request.json`](yolo_mode_off.request.json) | [`yolo_mode_off.reply.json`](yolo_mode_off.reply.json) | Turns YOLO mode off |  |
| `thread_title` | [`thread_title.request.json`](thread_title.request.json) | [`thread_title.reply.json`](thread_title.reply.json) | Tells Fulcrum a thread's title, for the asks that name the thread. An empty title says it has none |  |
| `ask_root_allowance` | [`ask_root_allowance.request.json`](ask_root_allowance.request.json) | [`ask_root_allowance.reply.json`](ask_root_allowance.reply.json) | Raises Fulcrum's own ask to give a thread a root allowance |  |
| `end_root_allowance` | [`end_root_allowance.request.json`](end_root_allowance.request.json) | [`end_root_allowance.reply.json`](end_root_allowance.reply.json) | Ends a thread's root allowance |  |

[`error.reply.json`](error.reply.json) is what Fulcrum answers to a request
it refuses: here, `unlock.request.json` where an unlock authority listens.
The shell reads `reply`, and takes `message` as why. The text is Fulcrum's to
word.

## Events

| Event | File | Written for |
| --- | --- | --- |
| `snapshot` | [`snapshot.event.json`](snapshot.event.json) | The desk, as a connection is told of it once it has stated the version. It carries what the `snapshot` reply does |
| `launcher` | [`launcher.event.json`](launcher.event.json) | The person tapped Super alone |
| `summon` | [`summon.event.json`](summon.event.json) | The person pressed Super+L with the pointer on `DP-1`, while the Agent's surface does not have the keyboard |
| `workspace_preview_visibility` | [`workspace_preview_visibility.event.json`](workspace_preview_visibility.event.json) | Delivery of preview 1 paused |
| `workspace_preview_ended` | [`workspace_preview_ended.event.json`](workspace_preview_ended.event.json) | Lock ended the grant for preview 1 |
| `locked` | [`locked.event.json`](locked.event.json) | The desktop locked |
| `unlocked` | [`unlocked.event.json`](unlocked.event.json) | The desktop unlocked |
| `screenshot` | [`screenshot.event.json`](screenshot.event.json) | The person pressed Print |
| `edit_last_screenshot` | [`edit_last_screenshot.event.json`](edit_last_screenshot.event.json) | The person pressed Shift+Print or Super+Shift+E |
| `clipboard` | [`clipboard.event.json`](clipboard.event.json) | The person pressed Super+V |
| `characters` | [`characters.event.json`](characters.event.json) | The person pressed Super+. |
| `terminal` | [`terminal.event.json`](terminal.event.json) | The person pressed Super+Enter |
| `browser` | [`browser.event.json`](browser.event.json) | The person pressed Super+Shift+Enter |
| `theme_switcher` | [`theme_switcher.event.json`](theme_switcher.event.json) | The person pressed Super+Shift+T |
| `background_switcher` | [`background_switcher.event.json`](background_switcher.event.json) | The person pressed Super+Shift+B |
| `appearance_settings` | [`appearance_settings.event.json`](appearance_settings.event.json) | The person pressed Super+Shift+A |
| `reset_appearance` | [`reset_appearance.event.json`](reset_appearance.event.json) | The person pressed Super+Ctrl+Shift+R to restore a readable desktop |
| `quote` | [`quote.event.json`](quote.event.json) | The person pressed Super+Q to quote the focused selection or clipboard |
| `clipboard_changed` | [`clipboard_changed.event.json`](clipboard_changed.event.json) | A copy reached the clipboard history |
| `volume_up` | [`volume_up.event.json`](volume_up.event.json) | The volume-up key |
| `volume_down` | [`volume_down.event.json`](volume_down.event.json) | The volume-down key |
| `volume_mute` | [`volume_mute.event.json`](volume_mute.event.json) | The mute key |
| `mic_mute` | [`mic_mute.event.json`](mic_mute.event.json) | The microphone-mute key |
| `brightness_up` | [`brightness_up.event.json`](brightness_up.event.json) | The brightness-up key |
| `brightness_down` | [`brightness_down.event.json`](brightness_down.event.json) | The brightness-down key |
| `stop_agent` | [`stop_agent.event.json`](stop_agent.event.json) | The person pressed Super+Escape |
| `put_agent_away` | [`put_agent_away.event.json`](put_agent_away.event.json) | Lever Settings opened too wide to fit beside the Agent's surface |
| `outputs` | [`outputs.event.json`](outputs.event.json) | A second display, `HDMI-A-1`, was connected |
| `display_scale` | [`display_scale.event.json`](display_scale.event.json) | The person scaled `DP-1` to `126` (105%) with `Super` + scroll on bare desktop |
| `shares_changed` | [`shares_changed.event.json`](shares_changed.event.json) | The shares both grants above gave, while the thread's pointer has `notes.md` and the thread watches it in a capture stream. Every list is there, empty or not |
| `share_take` | [`share_take.event.json`](share_take.event.json) | The thread took a frame of `notes.md` |
| `asks` | [`asks.event.json`](asks.event.json) | The thread's ask began to wait |
| `root` | [`root.event.json`](root.event.json) | The person turned YOLO mode on for `1-hour`, an hour before `until`, and the thread holds a root allowance. `until`, when YOLO mode ends, in Unix seconds, is there only while it is on for a time |

## The tests that read them

The channel has two ends, and each end has tests that read these files. A
test compares parsed JSON, so the spacing here means nothing.

| End | Where | What its test holds |
| --- | --- | --- |
| Fulcrum | `fulcrum_takes_and_answers_every_message_of_the_shells_control_channel`, in [`tests/suite/contract_shell.rs`](../../suite/contract_shell.rs) | On the desk, each request is taken and does what it names, each reply is what Fulcrum sends, and each event is what Fulcrum sends when what it tells of happens |
| The shell | `the_shell_sends_each_request_of_fulcrums_control_contract_and_reads_each_reply`, in [`apps/shell/src/compositor/contract.rs`](../../../../apps/shell/src/compositor/contract.rs), and `every_event_fixture_and_its_extra_field_form_is_read_over_the_channel`, in [`apps/shell/src/compositor/tests.rs`](../../../../apps/shell/src/compositor/tests.rs) | `Compositor` sends each request, and reads the desk, the screenshot's display, the launch token, the clipboard history, the shares, and the refusal from their replies. `Compositor` reads each event as what it tells of |

The [theme library](../../../../libs/crowbar-theme/tests/style.rs) also
checks that resolving Glass on the advertised renderer gives the
measurements in the request.

An op, an event, or a field renamed at one end fails that end's test. Renamed
here to match, it fails the tests at the other end. The tests at each end
also fail when a file is here that they do not read.

The shell is built in the root Cargo workspace, which does not build Fulcrum,
so Cargo does not count these files among what its crates depend on.
CI's [`classify.py`](../../../../.github/workflows/classify.py) runs its tests
when a file here changes.
