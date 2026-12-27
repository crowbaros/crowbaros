# crowbar-protocol

The desktop's wire contracts for CrowbarOS Rust components (`base/launcher`,
`base/notify`, `base/recorder`, `base/transfer`, `lever`, `lever/client`, `libs/crowbar-actions`, `apps/shell`,
and `apps/lever-settings`): what each service and its clients say to one
another, defined once so both ends share one definition.

It depends on [`crowbar-ipc`](../crowbar-ipc/README.md) for the transport
these contracts travel over and the items they take from it: the request
limits in `line`, `root_helper::PowerAct`, `peer::current_euid`, and
`secret::wipe`.
`crowbar-ipc` never depends on this crate, and neither do `crowbar-helpers`,
which holds the root helper, or `crowbar-person`: the root helper's own
contract is `crowbar_ipc::root_helper`, so the process that acts as root
links none of what is here (`xtask` checks it,
[the layers](../../docs/architecture.md)). This crate has no `unsafe` code.

- **[`remote`](src/remote.rs)** defines the v1 HTTP and WebSocket messages for
  remote access to Lever. The [route table and JSON fixtures](fixtures/remote/v1/README.md)
  are shared with mobile client developers. Only the bridge translates between
  these messages and Lever's local protocol.
- **`describe`**: The action catalog `crowbar describe` prints:
  `CatalogDescription`, `ActionDescriptor`, and `DESCRIPTION_SCHEMA_VERSION`.
  `crowbar-actions` builds and prints these types and Lever reads the same
  ones back, so a field has one definition. A reader takes an action that
  leaves out `summary`, `description`, or `output_schema`.
  `ActionDescriptor::secret_inputs` names the input fields whose schema says
  `"writeOnly": true`.
- **`launcher`**: The wire contract of Base's launcher service
  (`base/launcher`), which the service reads and the shell,
  `crowbar-actions`, `crowbar-ui` and Lever Settings write: `Request` for the shell's
  socket and `PersonRequest` for the person's, each one line of JSON named by
  `op`; a power request carries the root helper's `PowerAct` under the
  launcher's own words. Both sockets read `launch`, `save_drawer_place`
  and `theme_trial`. Lever Settings saves where the Agent's surface shows
  through the launcher, so `drawer.json` has one writer. Only the person's
  socket reads `watch_theme_trial`. The module also gives where the sockets are
  (`SHELL_SOCKET`, `person_socket`, `SOCKET_ENV`, `socket_for_caller`).
  For previews, `trial_socket` honors an empty override as an opt-out
  and restricts the default socket to the login account's configuration.
  Both ends observe the wire limits, including the
  longest request each socket reads (`MAX_SHELL_REQUEST_BYTES`,
  `MAX_PERSON_REQUEST_BYTES`), the longest replies (`MAX_REPLY_BYTES`,
  `MAX_APPEARANCE_REPLY_BYTES`, `MAX_APPEARANCE_EVENT_BYTES`, `MAX_TRIAL_PALETTE_BYTES`,
  `MAX_ENTRIES_REPLY_BYTES`, `MAX_WALLPAPER_HEADER_BYTES`), the icon square
  (`ICON_EDGE`), a launch's arguments and time (`MAX_LAUNCH_ARGS`,
  `MAX_LAUNCH_ARG_BYTES`, `LAUNCH_TIMEOUT`), and the dock's pins
  (`MAX_DOCK_PINS`). `AGENT_SIGN_IN_DESKTOP` is Base's desktop entry for a
  harness's sign-in, which the shell and Lever Settings hand the service to
  start. Its tests hold each request to the line its client
  wrote before the types were shared.

  The service writes its replies from the types here and the shell reads
  them, as Lever Settings reads the `Done` of its save: `Reply<T>`, which is `"ok": true` with the fields of `T` beside it or
  `"ok": false` with an `error`, and one `T` for each kind of reply: `Done`,
  `AppearanceChanged`, `AppearanceSnapshot`, `ThemeApplied`, `SavedPreferences`,
  `WallpaperPixels`, `FontFiles`, `TrialInfo`, `TrialCanceled`, `TrialStatus`, `TrialApplied`,
  `TrialPalette`, `SavedDrawerPlace`, `SavedDockPins`, `LauncherEntries` with `PersonEntry`
  and `WireIcon`, `ScreenshotSaved`, `QuickStatus` with `AudioStatus`,
  `WifiStatus`, `BluetoothStatus`, and `BrightnessStatus`, and `AudioReply`,
  `BrightnessReply`, `WifiReply`, `BluetoothReply` and `TransferStatus`. Each `Request` names
  the type of its reply.

  On the shell's socket, `transfer_status` and `set_transfer_discoverable`
  return [`Reply<TransferStatus>`](../../base/launcher/README.md#transfer-in-quick-settings).
  Its two flags, `available` and `discoverable`, keep device identities and
  transfer contents private to the person's account.

  Only the shell's socket accepts [`check_clone` and `clone_repository`](../../base/launcher/README.md#cloning-a-repository).
  `check_clone` changes nothing and returns `Reply<GitClonePlan>`: the resolved
  destination and whether its parent will be made too. The `GitCloneArgs` of `clone_repository` carry the reviewed remote and destination in one
  bounded line. The shell can close its write half to cancel and still
  read the final `Reply<GitCloneReply>` on that connection. Success
  requires the checkout’s `identity`. The shell sends it to Lever as
  `expected_identity` in `open-project` for this checkout.

  Two equal [folder identities](../../lever/README.md#folder-identity) name
  one folder.

  On the shell's socket, `watch_time_format` returns a stream of
  [`Reply<TimeFormatSnapshot>`](../../base/launcher/README.md#time-format)
  lines, each with the person's whole choice.

  On the shell's socket, `watch_updates` returns a stream of
  [`Reply<UpdatesSnapshot>`](../../base/launcher/README.md#updates) lines, at
  most `MAX_UPDATES_REPLY_BYTES` each, with how many updates are ready.

  On the shell's socket, `watch_launcher_entries` returns a stream of
  [`Reply<Done>`](../../base/launcher/README.md#what-it-serves-the-shell)
  lines, at most `MAX_ENTRIES_CHANGED_BYTES` each. Each says that
  `launcher_entries` may have changed.

  On the shell's socket, `watch_appearance` returns a stream of
  `Reply<AppearanceChanged>` lines, at most 128 bytes each. The first
  confirms that the watch is armed. Each carries a connection sequence, the
  saved revision and a number that changes with the person's icon packs. The shell sends `TrialLock` lines on the open watch
  as Fulcrum reports the lock state. The shell reads `appearance` on a separate connection
  to get an `AppearanceSnapshot` with preferences, the `Themes` catalog,
  a picture header and, in `lock_wallpaper`, the header of the lock screen's
  own picture. That one is left out while the lock screen follows the desktop
  or shows no pixels of its own. The snapshot and catalog take the theme
  library's types as parameters. `wallpaper_pixels` takes the revision of
  either header. A successful
  `Reply<WallpaperPixels>` line gives the length of the binary wallpaper
  record that follows. A refusal has no payload. An optional `OriginalArtwork`
  in the reply names the theme ID, family and file of a verified system
  picture. The optional `Themes.original_family` identifies its current
  catalog source, and `lock_original_family` that of the lock screen's own
  picture. Readers can ignore them and use the same bounded pixels.
  A `Reply<FontFiles>` line to `desktop_font` gives the size of each file of a
  font, and the files follow.
  A [desktop trial](../../base/launcher/README.md#desktop-previews)
  adds `trial_sequence` to the snapshot and supplies the displayed
  design and picture. A connected shell trial also sets the optional
  `requires_receipt` flag. The shell matches the sequence to the switcher
  reply before displaying the snapshot. Omission means false. The flag
  identifies a shell preview. Trial IDs stay private.
  The shell's `browse_themes` and `theme_thumbnail`
  return a bounded `ThemeGuide` and `ThemePicture`. Each `ThemeHint` has the
  theme's ID, a digest of its current edition, its favorite mark, its recent
  rank and the background it would show. `favorite_theme` marks a theme by
  its ID. `TrialCommand` supports preview, current, apply and cancel.
  A personal editor sends `preview_edit` and waits for `EditReady`
  before sending a bounded `EditPreview<Active>` line. A new picture
  follows as a wallpaper record with the declared length. A matching
  wallpaper revision in `EditReady` allows the editor to omit that
  transfer. This trial can be canceled or replaced, never applied. The edit
  is a theme alone. It is shown with the saved preferences and ends when the
  saved theme or wallpaper changes.
  The shell's connected `browse` adds a `TrialReview` to check the staged
  choice. `ONE_SHOT_TRIAL` and `CONNECTED_TRIAL` bound the
  lifetime. A native palette watch streams `Reply<TrialPalette<Active>>`
  lines up to 8 KiB with a sequence and a required nullable palette.
  Customize opens Theme Studio through `launch`, with `THEME_STUDIO_DESKTOP`
  and the [`theme_link`](../../base/launcher/README.md#desktop-previews) of a
  theme.
  The shell's `reset_appearance` request takes no arguments.
  `Themes.active_in_catalog` records whether the catalog still lists the
  displayed theme with the same name, tone and colors. The direct `set_background` request supplies its
  ID and a filename. To release a pin, `follow_theme_wallpaper` supplies
  the displayed theme ID, `appearance_revision` and `wallpaper_revision`.
  After `reset_appearance`, `apply_theme`, `set_background`,
  `follow_theme_wallpaper` or `cycle_background`, `ThemeApplied` carries
  the committed ID and revision. Its optional `notice` names any app that needs
  attention without disclosing a personal path. A failed recovery write
  returns `ok: false` with a `ResetRefusal` in `error`. It carries a message
  and the saved revision at refusal, or null for an unreadable revision.
  Where the service passes a saved file's
  JSON through (`SavedPreferences`, `SavedDrawerPlace`, `SavedDockPins`), the
  reply holds it as a `serde_json::Value`. A reply type reads as leniently as
  the shell always has: a field the shell took as absent when it was missing
  or of another type is read so, and none refuses a field it does not name.
  Its tests hold each reply to the JSON the service wrote by hand.
- **`lever`**: Strongly typed `serde` contract for Lever's surface, person,
  and tool sockets (`ClientRequest`, `Reply`, `Event`, `ServerMessage`,
  `DesktopContext`, `TurnWire`, `ActWire`, `RequestWire`, `SubagentWire`,
  `Offer`, `StatusInfo`, and shared formatting/mode helpers).
  `LEVER_SOCKET_ENV` names the environment variable (`CROWBAR_LEVER_SOCKET`)
  that tells a process which Lever socket to connect to: the surface socket
  for the shell, and the person socket, in place of its default path, for
  every other client. `DEFAULT_OPENCODE_PROGRAM`,
  `DEFAULT_CLAUDE_CODE_PROGRAM`, and `HarnessKind::default_program` name the
  program each harness kind starts unless the person names another.
  The tools Lever serves the Agent over MCP are named here once, for Lever,
  which serves them, and the shell, which knows them by name to draw them and
  to keep a secret out of what it shows: the server's name
  (`MCP_SERVER_NAME`), each built-in tool's (`TOOL_READ_CLIPBOARD` and the
  rest), the prefixes a harness puts before one (`TOOL_PREFIX`,
  `MCP_TOOL_PREFIX`), `action_tool_name` for the tool made from an OS
  action, `prefixed_tool_name` for the title Lever writes, and the two
  readers of a harness's spelling: `bare_tool_name`, which takes either
  prefix off, and `names_tool`, which says whether a spelling is one tool
  with the server's name before it.
  `normalize_window_id` gives a window's ID the one spelling Lever and the
  shell compare, so a Share's `target` matches the window it names however
  either end wrote the number.
- **`video_embed`**: `media_embeds` finds the local pictures and videos an Agent's reply
  embeds with `![name](destination)`, each alone on its line and outside code.
  Lever and the shell both use it, so they agree on what is one and where it
  is. A remote address never counts. `is_picture` and `viewer::is_video`
  check the file extension. `video_embeds` gives just the videos.
- **`notifications`**: The versioned link from the person's notification
  service (`base/notify`) to the shell: `ToShell`, `ToService`, `CloseReason`,
  `Urgency`, a card's buttons (`CardAction`, `card_actions`), how long a card stays (`timeout_for`, `clamp_timeout`), and
  `clean_text`, which both ends use to bound and clean what an app sent.
  `SOCKET_ENV` names the environment variable (`CROWBAR_NOTIFY_SOCKET`) that
  says where the link's socket is. One image ships both ends, and they are
  updated together. The version stays 1 for buttons: a card with none is
  written as it was before there were any, and an end that knows none refuses
  a card with one.
- **`service_report`**: Base's service report, which root's
  `crowbar-monitor-status` (`base/desktop/monitor-status-run`) publishes and
  `crowbar-actions` and Lever read: where it is (`PATH`), the most the
  publisher writes (`MAX_BYTES`), and the start of a line, which
  `split_state_word` takes off and `StateWord` names (`run`, `down`,
  `finish`). Its tests hold `PATH` and `MAX_BYTES` to the publisher's script.
  Past the state word each reader reads a line by its own rules.

- **`settings`** lists every Studio Settings and Lever Settings page in
  `ALL_SETTINGS_PAGES`. The launcher searches those entries and the apps
  parse the same page names and URIs. A second invocation sends a
  `ControlRequest` to the open window and gets a `ControlReply` with
  the navigation outcome.
  [The shared UI library](../crowbar-ui/README.md#settings-navigation)
  verifies both peers with `SO_PEERCRED` and uses `crowbar_ipc::line` for framing.

- **`settings_bridge`**: The shell accepts display, input and power requests
  (`outputs`, `configure_output`, `trial_output`, `confirm_output`,
  `revert_output`, `input_config`, `configure_input`, `power_config`,
  `configure_power`), `lock`, and the read-only `frame_capabilities`
  query. It carries no `unlock`. The contract defines each op's name and fields
  (`Op`, `Field`), the typed `Request` and `Reply`, and the display types
  the `outputs` reply carries. The actions library builds its requests from
  it and the shell takes from it which fields each op may carry. Its tests
  hold it to Fulcrum's contract files in
  `compositor/tests/fixtures/settings-bridge/` and the lock and capabilities
  exchanges in `compositor/tests/fixtures/shell-control/`.

- **`recorder`** carries what the shell and `crowbar record` ask of the
  [recorder](../../base/recorder/README.md): `start` with a display, a region or
  a window, and whether desktop sound and the microphone are recorded, `stop`,
  `discard`, `pause`, `resume`, `microphone`, `status` and `subscribe`. The
  shell alone may ask for `cameras` and `camera`. The second keeps its
  connection: the recorder sends the camera's frames on it, each a line and then
  its pixels, and the shell sends where the bubble is. The camera is open only
  as long as the connection is. `opening` comes before every opening, which
  waits until the shell says `signed`, and `resting`, `lost` and the end of the
  connection once the camera is closed. A request for a recording that runs may
  give its `id`, so that it never reaches the one after. Each message is one
  JSON line of at most 16 KiB. The shell connects at
  `/run/crowbar-recorder/surface` and the person's account at
  `/run/user/<uid>/crowbar-recorder/socket`, where a thread is refused, and so
  is a program one of the person's buses started. Lever has requests of its own
  there: `prepare`, which says whether the recorder is
  free and which microphone is the default, and `start_for_thread` and
  `stop_for_thread` with a ticket of Fulcrum's. The first of those two answers
  `began` with the path the file is to have, and `made` at the end, with the
  length, why it ended and how long each source was heard. It is `unsaved` where
  the file could not be saved or moved to the Trash, and says why the recording
  ended all the same. `started` comes once the first frame is in and `saved`
  once the file has its name, with its path, its size and why it ended. A
  subscriber gets the current state first and then each change. It is told
  nothing of the file of a recording made for a thread.
- **`transfer`** carries requests, replies and events for the person's
  [Transfer service](../../base/README.md#nearby-transfers). Both ends check
  the peer UID with `SO_PEERCRED` on `/run/user/<uid>/crowbar-transfer/socket`.
  Tests can set `CROWBAR_TRANSFER_SOCKET` to a private socket. Each line
  contains one JSON object, at most 1 MiB including its newline. Readers
  ignore additional fields and reject unknown operations and incomplete lines.

  `exchange(&Request)` validates the request before connecting and returns
  one `Reply`. The `op` field names `status`, `discoverability`, `devices`, `set`,
  `send`, `recent`, `accept`, `decline` or `cancel`. The launcher reads
  `discoverability` for Quick Settings. Its reply contains only the
  `discoverable` flag alongside `op`. Settings include discoverability, the local
  alias, the download folder and trusted certificate fingerprints. An
  `accept` names a pending transfer by ID. Its optional `trust` flag asks
  the service to remember a verified sender. A `send` names a fingerprint
  or unique alias and up to 256 items. File and folder paths are absolute
  and at most 4096 bytes. Each text or HTTP(S) URL can occupy up to 32 KiB
  of UTF-8 within the line limit.

  A `sent` reply identifies a queued send by ID. Follow that ID in the
  `active` and `outgoing` arrays of `status`. Each finished send carries
  its ID, alias, fingerprint, timestamp and `result` (`completed`, `failed`
  or `cancelled`). A failure carries a `message`. The service keeps up to
  64 outcomes in memory, newest first, within 128 KiB. The separate
  `recent` array holds received items.

  `subscribe()` sends `events`, reads `subscribed` and returns an iterator
  over `Event` lines tagged by `kind`. Subscribe before reading `status` to
  follow changes to settings, discovery, requests awaiting review, progress,
  completion, cancellation and failures. The `sending` flag on
  `transfer_started` identifies outgoing jobs from the first event.
  Reconnect and refresh the snapshot after a disconnect. File contents
  stay off the control socket.

  `browser_interfaces` lists the connected interface names and addresses
  the person can choose in Transfer. `BrowserSession::start(address)` sends
  `browser_start` and keeps that connection open. Only its `browser_started`
  reply carries the private HTTP URL. Keep the URL out of logs. Only this
  connection can send `browser_stage` with an absolute path, `browser_unstage`
  with the returned file ID, or `browser_stop`. Staged replies contain an
  opaque ID, name and byte length. A stop, disconnection or five idle
  minutes retires the URL and all the IDs.

  The `browser_drop` field in `status` and the `browser_drop_changed` event
  expose only `active` and `staged_count`. A `browser_progress` event carries
  an incoming item ID, name and received and total bytes. The same ID
  identifies its `transfer_completed` or `transfer_failed` event. Completed
  items appear in `recent` with sender `Browser Drop`.

## Visual Quote

[`quote`](src/quote.rs) accepts a one-based page, a playback position
(`timestamp_ms`) or an ordered span ending at `timestamp_end_ms`. Milliseconds
must fit exactly in a JSON safe integer. A `region` identifies a nonempty
rectangle in source pixels before thumbnail scaling, with zero-based `x`
and `y` measured from the top left. The exclusive right and bottom
edges each fit in a `u32`. These coordinates describe the source and
do not determine the allocation for an attachment. A PDF uses the rendered
page raster at the zoom where Markup opened in Viewer. A screenshot
uses the frozen frame of a single
display, without a display identifier. After a cut, the bounds enclose the
retained source pixels. A selection entirely within inserted space has no
source region.

A sender can include images in `submit` or offer a `visible_image` or `frame`
with no pixels. After the ordinary acknowledgement, only an offer keeps
the connection open. The shell asks once with `{"op":"attach"}` when the
person chooses the attachment. The sender replies with one `QuoteImage`.
Dismissal or a two-minute timeout releases an unused snapshot. Intake
acceptance opens the preview. Staging and sending remain separate choices.

An optional top-level `destination` object with a `thread` ID asks the shell
to preselect an existing thread in Quote. IDs contain 1–256 UTF-8 bytes
without spaces, other whitespace or control characters. The shell resolves
the hint against the current picker choices and attachment permissions.
If unavailable, the popover asks the person to check the destination.
The hint stays out of source metadata and grants no permission to stage,
send or attach an image.

## Test

```sh
cd libs/crowbar-protocol
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
