# Fulcrum

Fulcrum is the CrowbarOS Wayland compositor, written from the ground up in
Rust. It is part of CrowbarOS Base and part of what CrowbarOS trusts, and lives in
CrowbarOS's `compositor/` directory. It builds
one program, `crowbar-compositor`.

[The plan](docs/PLAN.md) says how it is built. Fulcrum writes its own wire
protocol, event loop, display, input, rendering, and window-management code,
and builds on no other compositor's crates.

CrowbarOS decides what the compositor must do, in the
[vision](../docs/VISION.md) and the
[architecture guide](../docs/architecture.md):

- CrowbarOS owns its compositor.
- The shell and the person's apps each have their own socket and globals.
  The optional idle player receives a private connection with drawing and
  output globals only.
- Each thread gets a Wayland socket of its own for gated capture and future
  Agent protocols.
- Fulcrum draws every ask itself, and the root helper acts only on Fulcrum's
  word, but for the person's own change of time zone.
- Fulcrum shapes ask text in Rust with `cosmic-text` from root-owned system
  fonts.
- It is built in this repository, and reaches Base when a change merges.
- It is written from the ground up.

What Fulcrum does as a desktop, its frames, workspaces, chords, and
placement, is what this README says, and changes by pull request.

## Where it stands

Milestones 1 and 2 are done: the Wayland core
([record](docs/wayland-core-2026-11-17.md)) and first light
([record](docs/first-light-2026-11-17.md)). Fulcrum shows windows on a virtual
terminal, and Void's own `foot` and `wayland-info` run on it. What is built:

- **`fulcrum-wire`**, the wire protocol: the codec, connections that pass
  descriptors beside the bytes, and Rust code generated from the protocol XML.
  Every queue is bounded, and nothing a peer sends can make it panic.
- **The server core**: an event loop on `epoll`; path sockets for the shell,
  the person's apps, Lever's Wayland manager connection (`--agent-wayland-socket`),
  each active thread's dedicated Wayland socket, the
  person's actions socket (`--person-actions-socket`), and the person's
  [screen recorder's](#the-recorders-socket) (`--recorder-socket`), each
  taking one user ID as the kernel reports it; and the registry, which
  advertises and binds a global only if the policy offers it. Each client is
  offered every global the compositor has, less a short list (except Lever's
  manager connection, which is offered `crowbar_agent_manager_v1`,
  `crowbar_agent_context_v1` and `crowbar_agent_tree_bridge_v1` alone).
  Every app can [give a tree](#the-tree-an-app-gives) with its frames.
  An app is refused layer shell, session
  lock, security contexts, `ext-image-copy-capture`, foreign toplevel lists, virtual
  input, and every `crowbar_agent_v1` global; the shell is refused security
  contexts, `ext-image-copy-capture`, foreign toplevel lists, virtual input, and every
  `crowbar_agent_v1` global; and a thread's socket is offered
  `ext_foreign_toplevel_list_v1`, `zwlr_foreign_toplevel_manager_v1`,
  `ext_image_capture_source_v1` (output and foreign toplevel),
  `ext_image_copy_capture_v1`, `zwp_virtual_keyboard_manager_v1`,
  `zwlr_virtual_pointer_manager_v1`, `crowbar_agent_context_v1`, and
  `crowbar_agent_ops_v1` on its thread socket, with `crowbar_windows_v1`, which
  the person's actions socket (`--person-actions-socket`) is offered alone. The shell and ordinary apps get version 1 of
  `zwlr_screencopy_manager_v1` for output and region screenshots, with an
  optional cursor. `zxdg_output_manager_v1` supplies the logical layout.
  Fulcrum checks the lock again before writing pixels. A client
  that breaks the protocol gets `wl_display.error` and is disconnected, and
  everyone else is served.
- **Surfaces and shared memory**, with double-buffered state, held commits for
  synchronized subsurfaces, `wp_viewporter`'s crop and scale, and pools read
  with positioned file I/O. If a file ends mid-buffer, the client gets a
  protocol error.
- **xdg-shell windows and popups**: the configure handshake, window geometry,
  positioners, `wl_surface.enter` and `leave`, and the protocol's errors. A
  new window opens inside the usable area of the output the pointer is on,
  at the [first free opening position](#opening-floating-windows). It
  opens above and takes the keyboard (`com.crowbaros.LeverSettings` opens centred on that output instead
  of staggered). A dialog, a window with a parent, opens on its parent's
  workspace, centred over its parent, inside the usable area, and stays
  above it: raising a window raises its dialogs with it, and raising a
  dialog raises the windows it belongs to beneath it. Moving a dialog or its
  parent to another workspace moves them together, except that a window of
  the shell's stays unless it is the one moved, and into an Agent's
  workspace only what belongs to its thread goes, with the pickers over
  it. A dialog takes the keyboard only if its parent has it. A parent that
  is not mapped is no parent. When a parent unmaps, its dialogs take its
  own parent, or none, and it does not get them back when it maps again.
- **xdg-activation**, version 1 (`src/activation.rs`): the window that answers
  the person's launch comes to them. The shell's `launching` is answered with
  a token, which the launcher service puts in the launched app's environment.
  An app that runs already passes the token to the process that answers, which
  may be a thread's. The window it activates with the token leaves its Agent's
  workspace for the person's, on the display the pointer is on, and takes the
  keyboard. A window that is not mapped yet opens there instead. One the
  person can already see stays where it is, and one on another of the nine is
  shown there. A visit to an Agent's workspace on the window's display ends.
  A thread's window stays the thread's. A token works once, for 60 s. While
  the desktop is locked the window comes without the keyboard and wants
  attention. A client that asks for a token is given one that activates
  nothing, so neither an app nor a thread can move the person's keyboard with
  it.
- **xdg-foreign**, version 1 of `zxdg_exporter_v2` and `zxdg_importer_v2`:
  one client exports a window and is sent a handle of 128 random bits.
  Another imports the handle and makes the window its dialog's parent, as a
  portal's file picker does for the app that asked for it. A handle that is unknown, or whose window or export has gone,
  does nothing: its import is told it is destroyed, and the parent it gave
  is taken back. No client is ended for what another does. The shell and
  every app are offered it.
- **Windows maximize, go fullscreen, snap to a half, minimize, and close**: a window
  maximizes, goes fullscreen, or snaps to a half of its output at a client's
  request or by Super+Up, Super+F, and Super+Left or Right, and goes back to
  where and as it floated. Super+M minimizes the window with the keyboard, and
  Super+Down is two-step (maximized, snapped, or fullscreen to floating;
  floating to minimized); `xdg_toplevel.wm_capabilities` advertises `MINIMIZE`
  and `xdg_toplevel.set_minimized` minimizes. Minimizing hides a window (and
  its parent/child dialog family) in place on its workspace, preserves its
  prior mode and saved floating geometry, ends any active move or resize grab,
  returns keyboard focus to the previous visible window on that workspace (or
  none), sends `wl_surface.leave` and `xdg_toplevel::state::SUSPENDED` (v6)
  while idle-minimized, omits it from rendering, hit-testing, screenshots,
  idle-inhibit, and `Display`/`UseDisplay` shares, while keeping `Window`/
  `UseWindow` shares and thread-owned windows capturable, tree-readable, and
  drivable off-screen at 60 Hz with `SUSPENDED` cleared while Agent-active and
  outlines hidden. Only `focus_window`, explicit `unminimize`, `focus_agent`
  (for a popped-out Agent's surface), or hidden-prompt auto-restore (a new
  child dialog mapping, or staying open past `CLOSE_WAIT` after
  `close_window`) restores a minimized window. Super+W, with or without
  another modifier, asks the window with the keyboard to close
  (`xdg_toplevel.close`). A maximized or snapped window fills the room the
  shell's layers leave and fits it again when it changes.
  A fullscreen window covers the bar and the dock, and nothing else the shell
  draws; minimizing it uncovers them and hides the fullscreen mark overlay
  when no other fullscreen window shows.
- **Windows move and resize with the pointer**: when a client asks during a
  press on its window, or when the person holds Super and drags with the
  left button to move or the right button to resize from the nearest corner.
  No client hears the pointer while it drives a window. A resize keeps within
  the size the client can take, and the edge it did not grab stays put.
- **A frame around every window.** The border shows keyboard focus.
  With no border, a 2px line beneath the titlebar identifies the focused
  window. Floating windows can have rounded top corners and a shadow.
  Maximized and snapped windows have square corners and no shadow.
  Fulcrum offers version 1 of `zxdg_decoration_manager_v1` and
  `org_kde_kwin_server_decoration_manager`. Both default to Fulcrum drawing
  the [titlebar](../DESIGN.md#window-titlebar-and-controls) above the client.
  A KDE client can opt out of that bar for an individual surface.
  Drag the bar to move and double-click to maximize or restore. A floating
  window resizes from any edge or corner, up to 8px beyond the frame where
  its client takes no input. Dragging a snapped window’s inner edge moves
  the split on its workspace and output. Fullscreen keeps only the line,
  inside the output’s edge.
- **The Agent's frame.** A window a thread opened, and any dialog of one, has
  a 1px ring in the [Agent's color](../DESIGN.md#the-agents-color) outside the
  ring that shows keyboard focus, and the Agent's sign beside its icon. It
  keeps both when the person brings it to their workspace. An app that draws
  its own titlebar gets the ring alone. The display, the shell's
  `wlr-screencopy` and a recording of the display show them. Another app's screencopy and a thread's
  captures do not. Those also leave out the screenshot picker, which holds
  the person's own picture, and show the desktop beneath it.
- **Nine workspaces**, each spanning every output, one showing at a time. An idle window on a hidden workspace stays quiet: not drawn on
  any display, given no input from the person, on no output, and without the
  person's keyboard. When the Agent captures or uses a shared window on a
  hidden workspace, Fulcrum progresses that workspace off screen
  without waking physical displays, answering frame callbacks and presentation
  feedback at 60 Hz while driven, keeping output membership until the turn or
  wait ends, and nudging pending callbacks once on a read-only capture, so
  still-idle hidden workspaces draw nothing and never spin. Every chord with
  Super belongs to the compositor and never reaches a client: Super+1 to 9 show
  a workspace, and Super+Shift+1 to 9 move the window with the keyboard there.
  Super+Shift+0 sends a thread's window back to its Agent's workspace.
- **The Agent's workspaces** (`src/agent_workspaces.rs`): a window that a client of a thread's Wayland
  socket maps is that thread's, and the snapshot and the desktop context name
  the thread. One with no parent opens in its thread's Agent's workspace, not
  on the person's, never takes the person's keyboard, and wants no attention,
  unless it answers the person's launch (xdg-activation, above) or the person
  opens it from a window they are using, as with Ctrl+N. That is so when a
  window of the same client on their workspace has their keyboard, both as the
  new one is made and as it maps, and as it is made they are holding a key or
  a button in that app or let go of one in the last two seconds
  (`HUMAN_HOLD_DURATION`, while the Agent's input there waits). The new window
  then opens on their workspace and takes the keyboard. One that may be an
  Agent's opens in its Agent's workspace instead: an Agent pressed a key or a
  button in that app in the last two seconds, or any thread sent
  `starting_app` in the last twenty, whose app may hand its start to this one.
  Fulcrum cannot tell a window the app opens for another reason, such as a
  page's script, while the person is using it.
  An Agent's workspace is not one of the nine: it is 1280 by 800 logical
  units of its own (`AGENT_WORKSPACE_SIZE`), and needs no display, so a
  thread's window maps, is captured, and is used with none connected. While
  nobody looks at it, its windows sit where it would show on the first
  display, for that display's scale, and run at full speed off screen,
  answering frame callbacks from the off-screen loop whether or not the Agent
  is driving them. A window outside it is said to be on workspace 0 and on no
  display. The person goes there through the shell's `show_agent_workspace`:
  it shows on the display the pointer is on, in place of the person's
  workspace there, at its own size, centred in the room the shell's layers
  leave, with the theme's canvas colour around it and a line of the
  unfocused frame colour at its edge. One larger than the room keeps its
  top-left corner in view. Every other display keeps the person's workspace.
  There the person clicks and types in the thread's windows, and the Agent's
  pointer is paced, drawn, and outlined, and held when the person steps in,
  as in a shared window. Showing any of the nine, even the one beneath, ends
  the visit. The person moves a thread's window to one of their own
  workspaces with Super+Shift+1 to 9 or the shell's `move_window`, or by
  launching the app from the shell where that window answers, and back
  with Super+Shift+0 or `return_window`: it keeps its place and size, kept
  inside where it lands, and stays the thread's. A thread may move its own
  window to one of the nine with `crowbar windows move`, as it may any app's
  window; it takes no keyboard. A thread's `crowbar windows focus`
  on its own window in its Agent's workspace takes the person there and gives
  that window their keyboard, as focusing any window shows its workspace, and
  is refused while the person types. A window the person drags in an
  Agent's workspace stays in it, its top edge inside and some of it on each
  side. A share of a display is pinned to what that display shows when it is
  given, one of the nine or an Agent's workspace being visited, and covers
  the display only while it shows that again; a window in an Agent's
  workspace is on a display only while the person looks at it there. A window of the person's on
  the display a visit takes is shown nowhere, so it lets go of their keyboard,
  and the Agent's work in it goes on off screen at full speed. An Agent's
  workspace lasts while its thread has a window anywhere, or while the person
  is there. When Lever says the thread has long been idle
  (`close_unseen_windows`), the windows it saw there are asked to close,
  unless the person is there. Another client's window left in it, such as a dialog over one of
  the thread's windows that has closed, comes to the person's workspace.
  Super tapped alone sends the shell a `launcher` event on its control
  channel.
- Super+Shift+T opens the Quick Theme Switcher. Super+Shift+B starts
  on wallpapers. Super+Shift+A opens Appearance in Studio Settings.
  These shortcuts are inactive while locked or an ask is showing.
  Super+W closes the focused window with or without Shift.
- Super+Ctrl+Shift+R returns the frames and background to their default
  colors immediately and sends the shell `reset_appearance` to recover the
  saved appearance. Press the whole chord on a physical keyboard. Either
  side works. The gesture is inactive while locked or an ask is showing.
- Super+Enter sends the shell a `terminal` event, for it to open the
  person's default terminal, and Super+Shift+Enter a `browser` event, for a
  new window of their default browser. Locked, both are taken and nothing is
  sent.
- **The summon gesture and the Agent's surface**:
  Super+L sends the shell a `summon` event, and no client hears the
  Space. Locked, the gesture is dropped. The Agent's surface is the shell's
  layer surface of namespace `crowbaros-agent`, which the shell shows by
  making it and puts away by destroying it. Made with no output, it goes on
  the display the pointer was on at the gesture. An overlay, it is above
  every window, a fullscreen one included, and reserves no room. The shell
  holds its state. Fulcrum keeps only what the shell cannot know: the
  display of the last gesture, and what had the keyboard when the surface
  took it, so that the shell's `unfocus_agent` can give it back. After an
  unlock the surface is up as it was, with the keyboard if it held it.
  The person can pop the surface out of the drawer. It is then a window of
  the shell's with the app ID `com.crowbaros.Agent`, laid out with the
  person's other windows, and Fulcrum takes it for the Agent's surface in
  every way above: the gesture says whether it has the keyboard,
  `focus_agent` shows its workspace, raises it, and gives it the keyboard,
  and the desktop context leaves it out and names the window that had the
  keyboard before it. An app's window with that app ID is an app's window.
- **The shell's control channel**: a path socket of its own, checked against
  the shell's user ID, where the shell asks for a snapshot of the windows and
  shows a workspace or a window. Each message is a length and then JSON, the
  framing of every channel of Fulcrum's own.
  [The control channel](#the-control-channel) lists its messages. The
  compositor sends the snapshot as an event whenever it changes, so the bar
  shows a workspace as it shows.
- **Redraw on change**: an output is drawn only when something it shows
  changed, then waits for the display, so a still desktop draws nothing and a
  busy client is held to the display's rate. On a display that reports paced
  vertical blanks (either with a non-zero vertical blank sequence or once
  consecutive zero-sequence flips confirm hardware refresh pacing), Fulcrum
  holds a draw until an adaptive margin before the next blank (at least 1 ms,
  widened on a missed blank), drawing immediately when the needed margin
  exceeds half a refresh, when the deadline has passed, or when no paced blank
  is reported. When the wait includes a fraction of a millisecond, the
  loop uses `ppoll` on its `epoll` descriptor so rounding the wait up
  cannot use up the margin. Frame callbacks are answered after each draw, or one
  frame later when a draw changes nothing.
- **Layer shell** for the shell's bar, dock, launcher, and wallpaper: layers
  placed by anchors and margins, exclusive zones that make the usable area
  where windows open, background and bottom layers below the windows and top
  and overlay layers above, popups of layers, and a layer closed when its
  output goes. A layer that maps again moves to the top of its band except
  for `crowbaros-capture-pins`, which stays below other overlays. The shell
  uses one such layer per display. Its input region follows the pinned
  pictures and their controls. Pins stay above windows across workspaces
  and appear in captures. The layer takes the keyboard only on a click
  and returns it to the previous visible window when the shell clears
  the input region or closes the layer. The Agent's mark (`crowbaros-mark`)
  and the recording's (`crowbaros-recording-floating-mark`) float over a
  fullscreen window: Fulcrum draws them, and gives them the pointer, only
  while their display shows one.
- **The pointer's image** comes from a client's cursor surface, a shape
  it names, or the compositor itself. A null surface hides the pointer.
  The [cursor family and size](#cursors) apply to named shapes and the
  compositor's own pointer. A client's image is clipped so it covers no
  frame. On the TTY, a suitable display cursor plane lets the pointer
  move without redrawing the scene.
- **The seat**: one keyboard and one pointer. The keymap is compiled by
  libxkbcommon and shared through a sealed memfd. The topmost mapped top or
  overlay layer that requests exclusive interactivity takes the keyboard
  until it goes away or releases it. This lets the person type into the
  launcher as soon as it opens. The keyboard then returns to the desktop's
  current focus. On-demand layers take the keyboard on a click. A click on a
  window raises and activates it. A new window takes the keyboard, and a
  dialog does where its parent has it. When the window with the keyboard goes
  away, the keyboard returns to the window that had it before, if it is still
  on the workspace in view. A new window of the person's apps that maps while
  the person types, soon after a thread said it was starting an app
  (`starting_app`, [below](#the-actions-on-windows-and-workspaces)), does not
  take it. A new window that does not get it,
  as one that maps while the session is locked, wants attention, which the
  shell's snapshot shows.
  The shell's `launching` request also records when the shell started an app, so
  Fulcrum logs how long until the first new window's first frame reaches a
  display (within 60 s).
  The pointer follows what
  is under it, by input region, and stays with its surface while a button is
  held.
- **linux-dmabuf**, version 4: feedback names the GPU's device and a sealed
  table of what the compositor takes. Where the GLES renderer draws, the
  table is every format and layout EGL imports, tiled ones included. The GPU
  imports such a buffer when it is made and draws from it where it is, with
  no copy, and the compositor holds it until other content replaces it. Only
  a real dma-buf reaches the import. Elsewhere, or where the GPU refuses a
  buffer, the CPU copies single-plane `XR24` and `AR24` at each commit.
  This path maps real dma-bufs and uses positioned reads for regular files.
  The shell and every app are offered it.
- **Presentation time**: a client learns when its content was shown, on
  which output, and the refresh, so it can pace itself. A page flip's time
  is the kernel's, on the monotonic clock, with the display's vertical blank
  count. Content replaced before it was drawn is discarded.
- **Output scale** from 1 to 3 in steps of 0.05 (5%, multiples of 6 in 120ths), for each output. The desktop is in logical units: an output covers its pixels
  over its scale, outputs meet at their logical edges, and what an output
  shows, frames included, is drawn at its pixels. A client hears the scale
  rounded up as `wl_output.scale`. Holding Super and scrolling vertically over
  bare desktop space (no hit, or a `BACKGROUND` or `BOTTOM` layer, while
  unlocked and outside asks, grabs, or drags, from human input only) steps the
  display under the pointer by 5% per detent, keeps the pointer pinned to the
  same physical screen pixel, prevents Super release from toggling the
  launcher, debounces layout persistence (flushing on Super release), and sends
  the shell a `display_scale` event. Cached cursor images and textures stay
  pruned to active output scales.
- **The layout of displays**: each monitor's mode, place, and
  scale, kept by its identity from its EDID in the file `--layout` names,
  and updated through the shell's control channel (`outputs` and
  `configure_output`) or interactively with `Super` + scroll over bare
  desktop space. A mode the kernel refuses in a test commit is
  an error, and the display keeps the mode it shows. Studio Settings
  uses `trial_output` for a resolution or refresh change. Fulcrum waits
  up to 15 seconds for `confirm_output` before saving the mode. On
  `revert_output` or expiry it restores the previous mode and placement
  even if the app has exited. Other layout changes wait for this trial
  to end. The monitor must offer the current mode when the trial starts
  and the new mode when the person chooses Keep. If it withdraws the
  trial mode, Fulcrum starts reverting at once. If the driver refuses
  the previous mode, Fulcrum retries once a second. After three failed
  attempts it tries the preferred and first offered modes before
  retrying, skipping the trial mode. A disconnect or
  withdrawal of the previous mode ends the trial without saving.
  Later scale and position changes leave the saved mode alone.
  Of monitors connected at once that report one identity, the first
  keeps it. Each further one is kept by the identity and its connector's
  name, so each keeps a place of its own.
  Once the person has set the place of one kept by its connector, each
  keeps its place whichever connects first. Until then, whichever connects
  first takes the place kept under the identity. A display's top-left
  corner is at most 1,000,000 logical pixels from the desktop's origin on
  each axis. `configure_output` refuses a place past that and changes
  nothing. A saved one is left out when the file is read, so the monitor
  sits to the right of the others and keeps its saved mode and scale. The
  next save writes the file without it. A display that Fulcrum places or
  moves along itself stops at the same limit. A saved mode wins when
  the monitor offers it. Without one, Fulcrum checks the preferred mode
  against the panel's physical aspect ratio. If those disagree, it tries
  the matching mode with the most pixels at its highest refresh rate.
  If the panel reports no reliable size, no mode matches or that mode
  fails to light, Fulcrum tries the preferred mode, then the first mode.
  A scale or position change after a driver refusal leaves the saved mode
  alone so the next connection can try the original choice again.
  A new monitor sits to the right of the others. Its scale comes from
  its pixel density and the physical size its EDID reports. A scale of 1
  suits about 110 pixels an inch on a monitor, and about 135 on a panel
  under 20 inches, which is looked at from closer. The scale is the density
  over that, to the nearest quarter, from 1 to 3, so a 27-inch 4K
  monitor starts at 1.5 and a 1080p one at 1. A display that reports no
  size, or one that cannot be its own, starts at 1. Fulcrum recalculates
  that scale on a mode change. A scale the person sets stays in the layout
  and takes precedence across mode changes and restarts.
- **Fractional scale**: a surface hears the scale it should draw at, in
  120ths: the largest scale of the outputs it is on, again whenever that
  changes.
- **Lock**: the shell's `lock` request,
  the shell request or `--lock-after` seconds without input lock the session, unless
  a shown surface inhibits idle. Locked, the shell's lock screen (its layer
  surfaces of namespace `crowbaros-lock`, at most one for each display) is all
  that is drawn, a display without one is blank, and input goes to it alone.
  Enter shows a hidden sign-in card. The key that reveals it never enters a
  password character or submits the form. The pointer reaches the
  lock surface under it. The keyboard goes to the one that asks for exclusive
  keyboard interactivity. Where several ask, that is the last mapped as the
  session locks, and then the one that asked or was clicked last. Where none
  does, it is nobody. An unlock authority ends it: a part of
  Base at `--unlock-socket`, checked against `--unlock-uid`, that checks the
  person's password and says `unlock`. With one, the shell's `unlock` is
  refused, and `--start-locked` starts the session locked; without one, the
  shell's `unlock` ends it. A `lock` is answered once every display shows
  the session locked, or after a second where one shows nothing, so the
  suspend hook, which waits for the answer, never sleeps on the desktop.
- **Idle art** is optional. With `--idle-art-socket PATH`, Fulcrum can
  [invite the launcher](tests/fixtures/idle-art/README.md) after
  `--idle-art-after SECONDS` (120 by default) or when the shell sends
  [`start_screensaver`](tests/fixtures/shell-control/start_screensaver.request.json).
  A manual request waits up to two seconds for held input to be released.
  The pointer shows progress while a manual start loads the first picture.
  Moving the mouse during startup leaves the request pending. A new key
  press, click, scroll or blocker cancels it before the picture appears. The
  [launcher checks the person's settings and installed world](../base/launcher/README.md#idle-art).
  Only the invited connection can place a fullscreen picture on each
  requested output. The desktop remains visible until the first picture
  maps. Other outputs stay dark until their pictures arrive. The player
  gets frame callbacks on each output, no input and no windows in the
  shell's list. The pointer disappears, including on a hardware cursor plane.
  A key dismisses the picture. The launcher can request keyboard-only
  wake for one visit. Fulcrum then consumes mouse and touchpad activity
  without dismissing the picture, forwarding input or postponing lock.
  A protected ask, capture, an open recording, a visible idle inhibitor, switching away,
  losing all outputs, lock and the suspend deadline take precedence.
  Fulcrum stops showing the pictures immediately and disconnects a client
  still present two seconds later. The lock never waits for that timeout.
  A temporary blocker defers the next offer by the idle-art delay without
  moving lock or suspend. A failed launch waits for new activity.
- **Self-rendered asks and the confirm chord.**
  With `--root-helper-socket`, Base's root helper connects on a
  root-only socket (checked against `--root-helper-uid`, `0` in Base) and
  sends the exact act bytes to show. Fulcrum draws the ask itself from
  root-owned, non-group/world-writable system fonts shaped in Rust with
  `cosmic-text` (`src/text.rs`, `src/ask/render.rs`), never from any client buffer or
  `$HOME` file. Without a trusted font it refuses every ask.
  Fulcrum chooses one of [three system palettes](../DESIGN.md#the-ask-card)
  from the desktop tone when a question first opens. It keeps that
  palette even if a thread's ask goes back to the queue. No theme can
  supply colors, fonts, artwork or layout for the card.
  While an ask is shown, Fulcrum draws a dimming scrim and the ask
  card above every app, shell layer, client cursor, and capture outline, and
  leaves both out of a thread's captures, of recordings, and of `wlr-screencopy`. No client
  has the keyboard or the pointer under an ask: the client that had the
  keyboard hears `leave`, so a key held when the ask appeared neither repeats
  nor sticks, a move, resize, or drag in progress ends, and Super tapped alone
  opens no launcher. Only the person's own physical keyboard or pointer input
  counts: nothing from the Agent's pointer, virtual input, or any client
  counts as a yes. The Agent's input still reaches the window it is using,
  under the scrim, and never the ask. The confirm chord (`Ctrl+Alt+Enter`) or
  a real click on **Yes**, pressed and let go, counts only after the ask has
  been shown unchanged and uncovered for 500 ms, wherever a long act is
  scrolled to.
  The 500 ms wait starts when the ask's display has shown the frame that
  holds the card, not when Fulcrum drew it, and an ask that follows another waits its
  own;
  locking, switching to another virtual terminal, changing the act, or
  changing outputs restarts the 500 ms wait. `Escape` or a real click on
  **No** refuses immediately, and `Ctrl+Alt+Enter` never reaches any client.
  What is above is the person's own ask, drawn at once over the active
  display. A **thread's ask** draws only over the Agent's surface, the
  drawer or the window it was popped out into, while that surface shows on
  the workspace that shows, with room for the whole card, and nothing covers
  it: no window above it, and no OVERLAY shell layer on its display, such as
  the launcher. The bar, the dock, and the mark's floating overlay never hold
  it back. The scrim darkens the surface alone and the card sits in it. Fulcrum never brings the surface up for it. Until the person
  opens it, the ask waits, and the shell is told (the `asks` event) so the
  mark shows it. A thread's ask takes the pointer only over the Agent's
  surface, and the keyboard only while the surface has it and no shell
  layer, as the launcher, holds it, so the person
  goes on working in a window beside a pinned drawer. A press on the ask
  gives the surface the keyboard. The confirm chord answers it only from
  there, so a chord pressed in a window, perhaps for an ask of the person's
  own to come, never says yes to a thread's act. Super chords, the summon
  gesture among them, still work over it. While a press, move, or drag that
  began elsewhere is under way, it keeps the pointer. When the surface goes away, moves, or resizes, the ask waits
  again, or is laid out again, with its 500 ms wait from the start. The
  person's own ask that comes while a thread's shows goes first, and the
  thread's waits behind it. A Stop, from Super+Escape or the shell's
  `stop_agent`, refuses every thread's ask, shown or waiting, with
  `"reason":"stopped"`, and one that comes while the Agent is stopped.
  A thread's ask has a third button, **Allow this thread…**: a real click on
  it, with no wait, raises Fulcrum's own ask for that thread's root
  allowance, and the thread's ask waits behind it. A yes there lets this act
  through, and the thread's other waiting acts. Where the Agent's surface is
  too short for that row too, the card goes without it; once the act is
  answered, the thread's header offers the allowance.
- **YOLO mode and a thread's root allowance** (`src/ask/authority.rs`): each turns on only through an ask of Fulcrum's own, drawn
  and answered as the person's own ask is, with fixed text that says what it
  opens. The shell asks for YOLO mode on the person's real press on any of
  its own surfaces, the bar's switch or its menu (`ask_yolo_mode`), and for a
  root allowance on their press on the Agent's surface
  (`ask_root_allowance`), within 5 seconds of it, each press good for one. Turning either off is one act with no ask (`yolo_mode_off`,
  `end_root_allowance`). Both survive a lock. A root allowance lives in
  Fulcrum's memory alone. YOLO mode is turned on for 15 minutes, 1 hour, 1
  day, or until it is turned off, as the shell names and the ask states, and
  it also opens `sudo` with no password. Its record is a sudoers rule the root helper keeps: the
  root helper tells Fulcrum on the ask socket what the record says when it
  connects and in answer to each of Fulcrum's events, and Fulcrum holds YOLO
  mode to match and tells that connection the person's on and off and a
  timed mode's end. YOLO mode turned on while
  no root helper keeps the record is held in memory, and the root helper is
  told to record it when it connects. Fulcrum ends a timed YOLO mode itself
  at its deadline, read against the wall clock. While YOLO mode is on, ordinary acts as root pass at once with
  `"decision":"yes","reason":"yolo-mode"`, the person's own too, locked or
  not, and the `yolo_mode` checks below let the Agent take captures and the
  clipboard and use any window with no share, but those [only the person
  uses](#apps-only-the-person-uses), each take and use still outlined; while
  the desktop is locked those stay refused and no ask is drawn. A thread's root allowance lets that thread's acts through, with
  `"reason":"root-allowance"`, and no other thread's or the person's. It
  cannot answer a batch with `"require_person":true`, nor can YOLO mode.
  These batches name the delegate's system copy and wait for a personal
  answer even if an allowance begins while the ask is open. An allowance
  ends when the shell ends it, when Lever ends the thread's shares (the
  thread ends, or is archived or deleted), and when Lever goes, which also
  withdraws an ask for one. A Stop refuses a thread's act in either. The
  shell is told through the `root` event. Turning either on lets through
  every act it covers that already waits.
- **Idle inhibit**: a surface that is shown, drawn on an output on the
  workspace the person is on, keeps that output from going idle. One that is
  hidden or gone does not. The idle timer that locks the session
  (`--lock-after`) honours it.
- **Explicit sync and implicit dma-buf fences**: a commit with a dma-buf waits,
  without blocking the compositor, until its explicit acquire point on the
  client's timeline is signalled, or, for an implicitly synchronized GPU
  dma-buf, until the read fence exported with `DMA_BUF_IOCTL_EXPORT_SYNC_FILE`
  signals, so a slow client delays only its own commits. The compositor
  signals a buffer's release point (and sends `wl_buffer.release`) when it is
  done with the buffer: at once for a copy, and once neither any surface nor
  any unfinished GPU frame still holds a buffer the GPU draws where it is.
  Explicit sync is needed by drivers without implicit sync, as NVIDIA's, and is
  offered where the display's device has timeline syncobjs and the kernel can
  wake an eventfd at a timeline point. An app's commit is applied at once,
  unwaited, only when the wait would take the shell's reserve of descriptors;
  an explicit-sync wait that cannot be set up for any other reason is the
  client's `no_memory` error.
- **Touchpad gestures**. Fulcrum advertises version 1 of
  `zwp_pointer_gestures_v1`. Pinches and swipes from libinput go to the
  surface under the person's pointer. Pinch scale is relative to the
  start of the gesture. Losing pointer focus cancels the gesture.
- **The data device**: copy and paste work between the shell and every app,
  as on any desktop. There is one selection, and the client that
  holds the keyboard is offered it, as it gains the keyboard and when the
  selection changes. The primary selection, which a middle click pastes,
  follows the same rules. A drag drops on any client. A drag starts from a held pointer press, negotiates an action
  with its destination, and ends if the session locks or its source goes
  away. Any drag icon follows the pointer below trusted frames.
- **Limits on each client**: the apps cannot take the
  descriptors the shell needs, since a reserve is kept for it. The reserve
  covers every connection an app opens, every descriptor an app sends,
  whatever request carries it, and every descriptor the compositor makes for
  an app: a keyboard's keymap, linux-dmabuf's format table, and the eventfd or
  sync file of a commit that waits for its acquire point or implicit dma-buf
  fence. One client cannot make the
  compositor hold pools, pixels, or exported windows without end.
- **The TTY backend**: the seat from seatd, through Fulcrum's own client of
  its socket; displays through the kernel's atomic mode setting; input
  through libinput; and monitors and input devices plugged in and out, heard
  from the kernel's netlink uevents. A monitor still plugged in that offers
  other modes, as a virtual machine's display does when its window is
  resized, follows the same mode selection rules as a new connection.
  Ctrl+Alt+F1 to F12 switch virtual
  terminals. The kernel never sees Ctrl+Alt+Del, so with
  `--ctrl-alt-del-socket` the compositor says `ctrl-alt-del` at that socket,
  even locked, and Base reboots.
- **The main graphics card.** At startup Fulcrum tries the firmware's boot
  display card first (Linux's `boot_vga`), then the others in order of
  their device paths in sysfs. The first card it can open with a connected
  display offering a mode draws the desktop. The choice holds until
  Fulcrum restarts.
  To put a particular card first, set `FULCRUM_PRIMARY_DRM` to its PCI
  address (for example `0000:03:00.0`) or its full `/dev/dri/by-path/*-card`
  link. On Base, put the assignment beside `FULCRUM_LOG=info` in
  `/etc/sv/crowbar-compositor/run` before the next boot. An absent card
  or one with no display leaves the others in their usual order.
  A `cardN` name can change across boots and is ignored.
- **Mirrors on other graphics cards.** Connect a second display to another
  card to see the first active display on the main card, including its
  pointer and lock screen. Each mirror uses its own preferred mode where
  possible. The main display keeps its own resolution and refresh rate.
  A mirror adds no desktop space, so connecting it moves no windows.
  Studio Settings and `configure_output` operate on the source displays.
  On the unlocked desktop the same exclusions apply as for a screen
  recording, including asks, identity checks and notification cards.
  Fulcrum draws the copy at the size the picture occupies on the mirror,
  up to the source resolution. Mirrors that take the same frame share
  one image, drawn for the largest fitted picture. Each card averages
  the pixels that fall together on a smaller display and fills the
  unused space with black.

  To map a point back to the source, use physical pixels, measured from
  the top left. For source size `W × H` and mirror size `M × N`, take
  `s = min(M/W, N/H)`. Round `W*s` and `H*s` to the nearest pixel
  (ties up, minimum one) to get `w × h`. The picture starts at
  `x0 = floor((M-w)/2)`, `y0 = floor((N-h)/2)`. Ignore the black bars.
  Inside the picture, map `(x,y)` to
  `(floor((x-x0)*W/w), floor((y-y0)*H/h))` on the source.
  A 6144 × 2560 desktop on a 3840 × 2160 mirror fills 3840 × 1600
  pixels with 280 black rows above and below.
- **The GLES renderer**: where Mesa's EGL and GBM load, each monitor's frames
  are drawn by the GPU into GBM buffers the display scans out. Where they do
  not, or `FULCRUM_RENDERER=cpu` says so, the CPU renderer draws into dumb
  buffers. Both draw the same scene: what each output shows, back to front.
  The GPU draws only what changed: each frame's scene beside the last one
  gives its damage. Fulcrum compares the elements in order and checks each
  surface's commits for damage. When a viewport only scales a copied buffer
  and its destination stays the same, Fulcrum can copy and upload just the
  pixels the client marks with `damage_buffer`. It includes one neighbouring
  pixel on each side before scaling the redraw area, since linear filtering
  blends adjacent pixels. Large updates can still use a full copy or upload.
  Crops, transforms, imported textures and mixed buffer and surface damage
  keep the whole-surface redraw for buffer damage under a viewport. A change
  of viewport, buffer dimensions or copied pixel format refreshes the whole
  surface, even if its displayed size stays the same.
  When elements move, appear, or go away, it
  counts matching elements between the first and last differences and checks
  their drawing order. A buffer is brought up to date with the damage of
  every frame since it was last drawn. For each damaged rectangle, the
  renderer skips what lies behind a solid colour or an opaque surface that
  covers the rectangle. XRGB8888 buffers are opaque. For other buffers the
  client must mark the whole surface opaque and leave the source uncropped.
  Filtering can sample transparent pixels just outside a crop.
  EGL, GLES, and GBM are loaded at run time, so building Fulcrum needs
  none of them.
- **The nested backend**, for development: the desktop in a window on a host
  session. Only in a build with `--features nested`, which Base never is.
- **A headless backend** that draws each output with the CPU renderer, and
  `crowbar-probe`, the test client, on `fulcrum-wire`'s client side.

The later milestones, as [the plan](docs/PLAN.md) sets them. The test machine's
runs, on its RTX 5060 and on its integrated Radeon with Mesa, are
[recorded](../docs/development/README.md):

| Milestone | Where it stands |
| --- | --- |
| 3 · Buffers and timing | Built, and run on the test machine's RTX 5060 and its integrated Radeon. The run on Jason Alexander's Mesa machine is next ([how](docs/hardware-runs.md)) |
| 4 · The shell's channel | Built: the control channel, the launcher's key, and the confirm chord, which does nothing until the vision's Milestone 3 decides what it confirms |
| 5 · Working window manager | Built |
| 6 · Clipboard and drag and drop | Built: copy and paste, the primary selection, and drag and drop between the shell and every app. The shell and ordinary apps can capture an unlocked output or region with wlr-screencopy. Per-thread Wayland capture (`ext-image-copy-capture-v1`) serves Lever and thread clients |
| 7 · Displays, input, and hardware | Scale, the layout of displays, a readable scale by default, and hotplug. Suspend and a monitor unplugged are recorded on the test machine. Input devices' settings wait for a record. The Mesa machine's run, mixed scale with two monitors, and a dense panel's scale are still to come |
| 8 · Lock and recovery | Built: the desktop starts locked, the person's password unlocks it through Base's helper, and a compositor restart comes back locked. Locked across suspend is recorded on the test machine, with one monitor, and waits for a run with two |
| 9 · CrowbarOS cutover | Done: CrowbarOS's desktop runs on Fulcrum, built into Base's image |

[The plan](docs/PLAN.md) says what each milestone has, the records that decide Fulcrum, and what is next. [Picking up the work](docs/picking-up.md) says where the work paused, how to run everything, and how to start each next piece.

The compositor Milestone 0 brought here, the baseline, is at commit
`d11400f`. Fulcrum passed the baseline's 57 tests and the Void guest's checks,
and CrowbarOS has built it in the baseline's place since
[crowbaros#198](https://github.com/crowbaros/crowbaros/pull/198).

## Opening floating windows

[`window_placement.rs`](src/model/window_placement.rs) resolves the opening
rectangle on the display under the pointer. The global rule covers ordinary
floating windows on workspaces 1–9, the Agent's surface popped out into a
window among them. An app ID can select its own rectangle or opt out. The
built-in position offsets the content by 48 logical pixels on each axis and
lets the app choose its size. Child dialogs, Lever Settings, maximized and
fullscreen launches and Agent workspaces keep their own rules.

Each saved coordinate is a fraction of the usable area in basis points.
Fulcrum rounds each to the nearest logical pixel. It subtracts the frame
edges and titlebar, applies the client's size hints and asks for that content
size in the first configure. A position-only rule leaves both dimensions at
zero. Mapping takes account of the size the client actually commits and
reconciles the requested size. If the display changes size or moves before
the client responds, Fulcrum resolves the opening rule on that display's
current usable area and keeps the stagger offset. A minimum larger than the
available space still takes precedence.

A visible floating window on that workspace and display occupies a slot
when its outer top left is less than 16 logical pixels away on both axes.
Try the default first, then step 32 pixels right and down. Reverse an axis
that has no room for a step, or keep it fixed if neither direction fits.
Use the clamped default again when every reachable slot is occupied.
A Studio Settings guide opens directly at the target and occupies no slot.

## The control channel

The shell's control channel is a path socket of its own, at
`--shell-control-socket`, which takes the shell's user ID alone.
There the shell learns which windows exist and on which workspace, asks
Fulcrum to show a workspace or a window, locks the desktop, and reads and
sets the layout of displays, and moves the keyboard to the Agent's surface
and back. The requests are a fixed set, and none runs a
command or loads code. `src/control/` serves it.

### Framing

Every channel of Fulcrum's own speaks one framing,
which `src/frames.rs` holds:

- **A message is a frame**: its length in four bytes, the most significant
  first, and then that many bytes of JSON in UTF-8. Nothing comes between
  frames. A request is one flat object whose values are strings, whole
  numbers, booleans, or null. A reply or an event may also hold lists. The
  root helper's ask socket alone nests an act's words in its requests
  ([below](#the-root-helpers-ask-socket)).
- **The first frame each way states the protocol version** and nothing else:
  `{"version":1}`, or `{"version":2}` on the root helper's ask socket. The
  peer sends its first. Fulcrum answers with its own,
  and the channel goes on. A peer whose first frame is anything else, or
  states a version Fulcrum does not speak, is closed with no answer, and
  Fulcrum logs why. Until a peer has stated the version, it is sent nothing.
- **A request is at most 4096 bytes**, not counting its length. A longer
  frame closes the connection as soon as its length is read. A peer that
  reads nothing until a mebibyte waits for it is closed too. The shell may
  hold four connections at once.

The control channel's version is 1. Here the shell connects, is told the
snapshot, and says the person started an app. The lengths are shown in
hexadecimal:

```text
-> 00 00 00 0d {"version":1}
<- 00 00 00 0d {"version":1}
<- 00 00 00 5c {"event":"snapshot","workspace":1,"active":null,"locked":false,"visiting":null,"windows":[]}
-> 00 00 00 12 {"op":"launching"}
<- 00 00 00 40 {"reply":"launching","token":"6b1f0c9e27d84a35b2c4e8f7a9135d60"}
```

### Messages

Each request gets one reply, in the order the requests came. A request
Fulcrum does not know or cannot carry out gets
`{"reply":"error","message":"..."}`, and the channel goes on. Every other
request below is answered `{"reply":"ok"}` unless the table gives its reply.

| Request | What it does |
| --- | --- |
| `{"op":"snapshot"}` | Lists every window with its workspace, the workspace that shows, the window with the keyboard, whether the desktop is locked, and the thread whose Agent's workspace the person is looking at. Its reply: `{"reply":"snapshot","workspace":1,"active":"0x2","locked":false,"visiting":null,"windows":[{"id":"0x2","app_id":"foot","title":"~","workspace":1,"attention":false,"fullscreen":false,"minimized":false,"output":"DP-1","thread":null}]}`. `thread` names the thread that opened a window, and a window in its Agent's workspace is on workspace 0, with an empty `output` while nobody looks at it. `active` is null when no window on the workspace that shows has the keyboard. `attention` marks a window that opened without the keyboard and has not had it since (or was auto-restored on a hidden workspace), for the bar to show, `fullscreen` marks a non-minimized window that covers its output, `minimized` marks a minimized window, and `output` names the display it is on. A shell overlay of namespace `crowbaros-mark` opened with no output is placed on the fullscreen window's display |
| `{"op":"focus_workspace","id":2}` | Shows a workspace, from 1 to 9 |
| `{"op":"focus_window","id":"0x2"}` | Shows a window's workspace, unminimizes the window if minimized, raises the window, and gives it the keyboard. For a window in an Agent's workspace, the person goes there. A window a display shows already is focused where it is |
| `{"op":"window_icon","id":"0x2","rgba":"…"}` | Supplies a 16 × 16 icon as hexadecimal RGBA, or an empty string to restore the built-in icon |
| `{"op":"frame_capabilities"}` | Reports the [frame protocol](tests/fixtures/shell-control/README.md#window-frames) version and support for blur, shadows, icon treatment, cursors and the Agent's color |
| [`set_frame_style`](tests/fixtures/shell-control/set_frame_style.request.json) | Applies colors, validated frame measurements, and the optional Agent's color, icon treatment and cursor choices together |
| [`set_theme`](tests/fixtures/shell-control/set_theme.request.json) | Applies the colors with Outline symbols, a square 2px border, no shadow and the built-in Agent's color |
| `{"op":"follow_window","id":"0x2"}` | Tells this connection where a window is, now and on each change, as the event `window_bounds`: its display and its `[x,y,width,height]` there, and every display with its own on the desktop, also while it is hidden. A `null` ID, or another window, ends it. The last event of a window that closed has `null` bounds |
| `{"op":"minimize_window","id":"0x2"}` | Minimizes a window (and its parent/child family) in place on its workspace. Refused while locked |
| `{"op":"show_agent_workspace","thread":"t-1"}` | The person goes to a thread's Agent's workspace, on the display the pointer is on. Refused while locked, with no display, or for a thread with no window. `focus_workspace` ends the visit |
| `{"op":"move_window","id":"0x2","workspace":3}` | Moves an app's window to one of the nine, a thread's window too. It takes no keyboard, and the workspace that shows stays. Refused while locked |
| `{"op":"open_workspace_preview","preview":1,"thread":"one","window":"0x2"}` | Spends a real press on the Agent’s surface to authorize this connection to preview the thread’s workspace. The [preview contract](tests/fixtures/shell-control/README.md#workspace-previews) gives the lifetime and limits |
| `{"op":"workspace_preview_area","preview":1,"x":64,"y":56,"width":160,"height":100}` | Reports the visible part of a picture in logical coordinates on the Agent’s surface. Required before the first frame in a popped-out window and whenever the area changes |
| `{"op":"workspace_preview","preview":1,"width":192}` | Checks the grant, window ownership, visibility and program restrictions. A frame gives `reply` set to `workspace_preview`, the `preview` number, `width`, `height` and hexadecimal `rgb` pixels. While paused the reply gives `workspace_preview_paused` and the number alone. The owner gets `{"event":"workspace_preview_visibility","preview":1,"visible":false}` when delivery pauses and `true` when it can resume |
| `{"op":"close_workspace_preview","preview":1}` | Ends the grant. When Fulcrum ends it first, the connection receives `{"event":"workspace_preview_ended","preview":1,"unavailable":false}`. A foreign window or protected program sets `unavailable` to `true` |
| `{"op":"arrange_agent_workspace","action":"visit","thread":"one","window":"0x2","workspace":3,"visiting":null}` | Checks the numbered workspace, visit and window owner at execution. A drawer visit restores the window and keeps the drawer keyboard. `bring_here` restores it on the numbered workspace and ends any visit. `return` takes a null window and the visited thread, even on an empty workspace |
| `{"op":"close_window","id":"0x2"}` | Asks an app's window to close, as its own close button would; the app may ask first or refuse. Refused for the Agent's surface, and while locked |
| `{"op":"return_window","id":"0x2"}` | Sends a thread's window back to its Agent's workspace. Refused for a window no thread opened, and while locked |
| `{"op":"focus_agent"}` | Gives the Agent's surface the keyboard. The shell asks as it makes the surface, so one not shown yet takes the keyboard when it shows. Where the surface is a window, its workspace is shown and it is raised. Refused while the desktop is locked |
| `{"op":"unfocus_agent"}` | Takes the keyboard from the Agent's surface, or from nothing where the surface has just gone, and gives it to the window that had it when the surface took it, if that window is still on the workspace that shows. A keyboard that is in a window stays there. Refused while the desktop is locked |
| `{"op":"launching"}` | Says the person is about to start an app from the shell. Its reply, `{"reply":"launching","token":"…"}`, carries the token that brings the app's window to them (xdg-activation, above). It also marks the start time used for the next new window's `first frame shown:` log line (consumed by the first window shown, or dropped after 60 s) |
| `{"op":"lock"}` | Locks the desktop. It is answered once every display shows it locked, or after a second where one shows nothing, and the connection is sent nothing in between |
| `{"op":"unlock"}` | Unlocks the desktop. Refused where an unlock authority listens |
| `{"op":"outputs"}` | Lists each display with its modes. Its reply: `{"reply":"outputs","outputs":[{"name":"HDMI-A-1","identity":"DEL DELL U2723QE ABC1234","width":3840,"height":2160,"refresh":60000,"x":0,"y":0,"scale":150,"modes":[{"width":3840,"height":2160,"refresh":60000}]}]}`. `refresh` is in millihertz and `scale` in 120ths, as fractional scale counts |
| `{"op":"configure_output","name":"HDMI-A-1","width":2560,"height":1440,"refresh":59951,"x":0,"y":0,"scale":120}` | Sets and saves the requested mode, place and scale immediately (`src/layout.rs`). A new mode recalculates an automatic scale unless the request supplies one. A place more than 1,000,000 logical pixels from the desktop's origin on either axis is refused, and nothing in the request is applied |
| `{"op":"trial_output","name":"HDMI-A-1","width":2560,"height":1440,"refresh":59951}` | Tries an exact mode without saving it. The reply carries `{"reply":"output_trial","name":"HDMI-A-1","deadline_ns":15000000000}` with the actual deadline on `CLOCK_MONOTONIC` in nanoseconds |
| `{"op":"confirm_output","name":"HDMI-A-1","deadline_ns":15000000000}` | Saves the placement for this trial if it is still active and the display has switched |
| `{"op":"revert_output","name":"HDMI-A-1","deadline_ns":15000000000}` | Restores this trial's previous mode. A request for a trial that has ended leaves the display alone |
| `{"op":"window_placement_config"}` | Returns schema version 1, the global rectangle or `null`, and the overrides by app ID |
| `{"op":"configure_window_default","x_bp":2000,"y_bp":1000,"width_bp":6000,"height_bp":7500,"apply_size":true}` | Sets the global rule. Send only `"clear":true` with the op to reset it |
| `{"op":"configure_window_app","app_id":"foot","mode":"app_default"}` | Opts out of the global rule. For a custom rule, send `"mode":"custom"` and the rectangle fields |
| `{"op":"clear_window_placement","app_id":"foot"}` | Removes one override. Omit the app ID to clear the global rule alone, or send `"all":true` without an app ID to clear all rules |
| `{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"once","token":"..."}` | Grants a thread Share (`"once"`, optionally bound to `"token"`) or Allowance (`"allowance"`) for `"clipboard"`, `"window"` (with `"target":"0x..."`), `"display"` (with `"target":"HDMI-A-1"`), `"use_window"` (with `"target":"0x..."`), `"use_display"` (with `"target":"HDMI-A-1"`, pinned to the workspace showing when granted), or `"desktop_sound"`, what the desktop plays in a recording made for the thread. `"recording":true` says that a share for once to see is for a recording: it then pays for no capture, and one without it pays for no recording. Accepted only while unlocked, with the Agent's surface mapped, and within 5 seconds of real human pointer or keyboard input on the Agent's surface (`src/control/shares.rs`) |
| `{"op":"grant_shares","thread":"t-1","clipboard_scope":"once","clipboard_token":"...","visual_kind":"window","visual_target":"0x2","visual_scope":"once","visual_token":"...","recording":true,"desktop_sound_scope":"once","desktop_sound_token":"...","use_kind":"use_window","use_target":"0x2","use_scope":"once","use_token":"..."}` | Atomically grants clipboard, visual (`"window"` / `"display"`), desktop sound, and/or use (`"use_window"` / `"use_display"`) Shares for one `thread` from a single real human press on the Agent's surface. `recording` is that of `grant_share`, for the visual share (`src/control/shares.rs`) |
| `{"op":"revoke_share","thread":"t-1","kind":"clipboard","token":"..."}` | Revokes a matching Share/Allowance for a thread (all Shares/Allowances for that thread when `"kind"` is omitted, or only the single matching one-shot `"token"` when `"token"` is given) |
| `{"op":"bind_share","from":"pending:1","thread":"t-1"}` | Moves a human-verified new-thread pending Share/Allowance onto the thread's real ID once Lever creates it |
| `{"op":"list_shares"}` | Lists all live thread Allowances held in memory, plus `"turn_uses"` when any turn-scoped (`once`) use shares are active, `"active_uses"` when an Agent thread's pointer currently owns a window, `"active_streams"` when any `ext-image-copy-capture-v1` session is actively streaming a shared window or display, and `"stopped":true` while the global Agent stop is active (`{"reply":"shares","allowances":[{"thread":"t-1","kind":"use_window","target":"0x2"}],"turn_uses":[...],"active_uses":[{"thread":"t-1","window":"0x2"}],"active_streams":[{"thread":"t-1","kind":"window","target":"0x2"}],"stopped":true}`) |
| `{"op":"stop_agent"}` | Halts Agent input across every thread and window at once (aborting in-flight paced input, releasing Agent pointer ownership, and refusing further Agent input with `"code":"stopped"`), while leaving active Shares and Allowances intact (`src/agent_input/lifecycle.rs`) |
| `{"op":"resume_agent"}` | Clears the global Agent stop after `stop_agent` or `Super+Escape` so the person's next message continues with preserved Shares and Allowances. Shell-only; never exposed on `crowbar_agent_v1` |
| `{"op":"ask_yolo_mode","duration":"1-hour"}` | Raises Fulcrum's own ask to turn YOLO mode on for `duration`: `"15-minutes"`, `"1-hour"`, `"1-day"`, or `"until-off"`, which it must name. Accepted only while unlocked, and within 5 seconds of a real press, not a modifier key, on any of the shell's surfaces, such as the bar's YOLO menu; the Agent's surface need not show. Synthetic input on the shell, a press on another client, or the lock clears that press, and each is good for one ask. Nothing is raised while YOLO mode is on or its ask is open (`src/ask/authority.rs`) |
| `{"op":"yolo_mode_off"}` | Turns YOLO mode off, with no ask, and tells the root helper that keeps its record |
| `{"op":"ask_root_allowance","thread":"t-1"}` | Raises Fulcrum's own ask to give `thread` a root allowance, while Lever is connected. Accepted only while unlocked, with the Agent's surface shown, and within 5 seconds of real human input on it |
| `{"op":"end_root_allowance","thread":"t-1"}` | Ends `thread`'s root allowance, with no ask, and withdraws its ask for one |
| `{"op":"thread_title","thread":"t-1","title":"Tidy"}` | Tells Fulcrum `thread`'s title, at most 200 characters, as Lever takes them, for the asks that name the thread beside its ID; an empty title says it has none. Fulcrum keeps the last 64 it is told. An ask that shows naming the thread is set again and waits its half second afresh |

Fulcrum also sends the shell events, at any time, which get no reply:

| Event | When |
| --- | --- |
| `{"event":"snapshot","workspace":2,"active":null,"locked":false,"windows":[]}` | It carries what the snapshot reply does. A connection is sent it once it has stated the version, and again after each turn of the event loop in which something it carries changed, so the bar shows a workspace or a window as it changes, with no asking |
| `{"event":"launcher"}` | The person tapped Super alone, for the shell to open or close its launcher |
| `{"event":"summon","output":"HDMI-A-1","width":2560,"keyboard":false}` | The person pressed Super+L, the summon gesture. It names the display the pointer is on, with its width on the desktop, in logical units, and says whether the Agent's surface has the keyboard. The shell decides what the gesture does: show the surface, bring the keyboard back to it, or put it away. Not sent while the desktop is locked |
| `{"event":"locked"}`, `{"event":"unlocked"}` | The desktop locked or unlocked, whoever asked: the shell request and the idle timer lock it too. A connection that asks is sent the event before its reply |
| `{"event":"shares_changed","allowances":[...],"turn_uses":[...],"active_uses":[...],"active_streams":[...],"stopped":false}` | The set of live thread Allowances, turn-scoped use shares, windows actively in use by the Agent's pointer, active capture streams, or the global Agent stop flag changed (grant, revoke, bind, input op claim, stream start/stop, turn end, stop/resume, pinned window close, display removal, YOLO disable, or Agent disconnect) |
| `{"event":"stop_agent"}` | The person pressed Super+Escape, halting Agent input in Fulcrum across every window and signalling the shell to interrupt active turns in Lever (`stop-all`) without revoking active Shares or Allowances |
| `{"event":"put_agent_away"}` | Lever Settings is opening on a display where the Agent's drawer shows, and is too wide for the room beside it. Fulcrum centres it on the display, and the shell puts the drawer away so it covers no part of it. Lever Settings that fits beside the drawer opens centred in that room, and the drawer stays |
| `{"event":"outputs","outputs":["HDMI-A-1"]}` | The connected display list changed (output added or removed) |
| `{"event":"display_scale","output":"DP-1","scale_120":126}` | The person adjusted a display's scale in real time via Super+scroll on bare desktop space |
| `{"event":"asks","threads":["t-1"]}` | Each ask that waits or shows over the Agent's surface contributes its thread ID, including repeats. The shell counts the asks in the mark. The first ask starts the list. |
| `{"event":"root","yolo":true,"until":1765310400,"allowances":["t-1"]}` | YOLO mode, its deadline, or the threads that hold a root allowance, changed: the shell shows them in its header and in the mark. `until`, when a timed YOLO mode ends in Unix seconds, is there only while YOLO mode is on for a time. A connection is first sent it when either is on |
| `{"event":"share_take","thread":"t-1","kind":"clipboard","target":null}` | Fulcrum served a live `crowbar_agent_ops_v1.read_clipboard` or Wayland `ext-image-copy-capture-v1` window/display frame take for a thread, so the shell can highlight the bar mark |

The summon gesture's messages are `summon`, `focus_agent`, and
`unfocus_agent`: Fulcrum takes the gesture and tells the shell, and the shell
shows the Agent's surface, puts it away, and moves the keyboard by asking.
Each message follows the
[Milestone 3 spec](https://github.com/crowbaros/crowbaros/issues/291). The spec names requests to show and hide the surface;
the shell asks for those through layer shell, by making the surface and
destroying it, so the control channel carries only the keyboard's two.

### Window frames

The shell supplies `focused`, `unfocused` and `background` as opaque
`#rrggbb` colors. The background determines the titlebar surface, control
ink and hover fill. Built-in app symbols use the same ink. An icon from
`window_icon` keeps its own colors until the shell clears it or the app ID
changes. Only the shell control channel accepts frame updates.

The CPU and GLES renderers draw the same bounded corner and edge tiles.
GLES shares identical textures across displays on one GPU and keeps each
texture until the last display using it changes frames or disconnects.
A filtered display capture can reuse those textures without dropping
any that only the live display needs.
Both renderers support shadows and require opaque titlebars. The shell can
send `set_theme` if the [frame protocol](tests/fixtures/shell-control/README.md#window-frames)
is unavailable. A rejected request leaves the last frame intact. A repeated
choice schedules no redraw. Changes while locked take effect on unlock.

### Cursors

At startup, Fulcrum reads the system XCursor theme (`XCURSOR_THEME`,
`XCURSOR_SIZE` and `XCURSOR_PATH`). A missing, unreadable or invisible
arrow falls back to the bundled Outline family at 24 logical pixels.
The lock screen and protected prompts use a separate copy of that
default throughout the session.

The shell can select Outline, Solid or Duotone at 20, 24, 32, 40 or
48 logical pixels through the [frame protocol](tests/fixtures/shell-control/README.md#window-frames).
The two fields must arrive together. Omitting both or sending
`set_theme` selects Outline at 24 px. The settings bridge can query
support. It cannot set a cursor or pass artwork to Fulcrum.

[Bundled masks](assets/README.md#cursors) cover all 36 named shapes.
Fulcrum scales each one and its hotspot for the output, up to 144
physical pixels at 300%. A change replaces the pointer in place, even
when the mouse stays still. A client that supplies or hides its own
cursor keeps control. If GLES cannot upload the pointer image, it
draws a light square with a dark edge at the hotspot.

| Outline at 48 px and 300% | Solid | Duotone |
| --- | --- | --- |
| ![Light arrow with a dark outline](docs/assets/cursor-outline.webp) | ![Dark arrow with a light edge](docs/assets/cursor-solid.webp) | ![Light arrow with a shaded face](docs/assets/cursor-duotone.webp) |

### Clipboard history

Clipboard history adds shell-only messages on the existing control channel:

| Request or event | Meaning |
| --- | --- |
| `{"event":"screenshot"}` | The person pressed Print, Super+Ctrl+Alt+C, or Super+Shift+S on the unlocked desktop |
| `{"event":"record_screen"}` | The person pressed Super+Print, with no other modifier, on the unlocked desktop. The shell starts, cancels, or stops a recording |
| `{"event":"window_bounds","id":"0x2","output":"DP-1","bounds":[48,48,400,300],"displays":[{"output":"DP-1","bounds":[0,0,1280,800]}]}` | Where the window is that this connection follows with `follow_window`, and where each display is on the desktop |
| `{"event":"recording_menu"}` | The person pressed Super+Shift+Print, with no other modifier, on the unlocked desktop. The shell opens or closes the menu of the recording that runs |
| `{"event":"edit_last_screenshot"}` | The person pressed Shift+Print or Super+Shift+E to edit the latest screenshot held by the unlocked shell |
| `{"op":"prepare_screenshot"}` | Reply `screenshot` names the pointer’s output, its logical width and height, scale in 120ths, the output-local logical pointer position `[x,y]` for the first frame and window rectangles in front-to-back order. Each rectangle is an output-local `[x,y,width,height]`. `window_ids` names the window of each rectangle, in the same order. Pins the next `crowbaros-capture` layer and its `crowbaros-capture-notice` preview to this output. A standalone `crowbaros-capture-status` follows the current pointer independently. Refused while locked |
| `{"op":"clipboard_start"}` | Opt this shell connection into capture. Replies `ok`. Disconnect clears history and stops capture |
| `{"op":"clipboard_history"}` | Replies `{"reply":"clipboard_history","items":["newest text"]}`; empty while locked |
| `{"op":"clipboard_clear"}` | Clears history and cancels the pending read; replies `ok` |
| `{"event":"clipboard_changed"}` | A captured text selection completed; no contents in the event |
| `{"event":"clipboard"}` | Super+V, while unlocked |
| `{"event":"characters"}` | Super+., while unlocked |
| `{"event":"terminal"}` | Super+Enter, while unlocked |
| `{"event":"browser"}` | Super+Shift+Enter, while unlocked |
| `{"event":"theme_switcher"}` | Super+Shift+T, while unlocked with no ask showing |
| `{"event":"background_switcher"}` | Super+Shift+B, while unlocked with no ask showing |
| `{"event":"appearance_settings"}` | Super+Shift+A, while unlocked with no ask showing |
| `{"event":"reset_appearance"}` | The person pressed Super+Ctrl+Shift+R while unlocked with no ask showing. Fulcrum has restored its frame and background colors |
| `{"event":"quote","output":"DP-1","x":120,"y":90,...}` | Super+Q, while unlocked: either `in_agent: true` when the Agent's surface has focus, or the focused client's UTF-8 primary selection (≤ 64 KiB) with window metadata (`window_id`, `app_id`, `title`, `workspace`), falling back to clipboard UTF-8 text or `image/png` (≤ 2 MiB, `from_clipboard: true`), or `empty` / `too_large` |

The clipboard history (`src/model/clipboard.rs`, `src/clipboard.rs`) holds up
to 50 UTF-8 items, 8 KiB each and 64 KiB total, with consecutive
deduplication. It requests only plain text on selection
changes, reads a nonblocking pipe, and discards unfinished reads after two
seconds or a new selection. Lock and Clear cancel the read before clearing
history. No capture is retried on unlock. History is memory-only; the Agent
and unlock authority cannot start, read, or clear it. No new Wayland global
or library is needed. The existing `rustix` dependency enables its pipe API.

### The recorder's socket

Where `--recorder-socket` is given (`/run/crowbar-trusted/recorder/wayland` in
Base), the person's screen recorder captures there. The socket takes
`--apps-uid` alone, one connection at a time: a second is refused while the
first is open. Where `--thread-cgroups` is given, a peer anywhere in Lever's
control group, the one that holds the threads' (`/crowbar-lever` in Base), is
refused, and so is one whose group cannot be read or understood. Lever's
groups belong to the person's account, so a thread's process can move between
them. It is offered buffers
(`wl_shm`, `zwp_linux_dmabuf_v1`), the displays (`wl_output`,
`zxdg_output_manager_v1`), `ext_foreign_toplevel_list_v1`, the
`ext_image_copy_capture_v1` family, and
[`crowbar_recorder_source_manager_v1`](protocols/crowbar-recorder-v1.xml),
which no other client is offered. It has no surfaces, input, or window actions.

- **A display, or a region of it,** is what the display shows, wallpaper and
  the Agent's surface included, less Fulcrum's asks and their scrim, the lock
  screen, and the layers that `LAYERS` in `src/model/layer.rs` keeps from
  a recording, each with its popups: `crowbaros-recording-mark`,
  `crowbaros-recording-floating-mark`, `crowbaros-recording-menu`,
  `crowbaros-recording-countdown`, `crowbaros-recording-camera`,
  `crowbaros-notifications`, the screenshot picker and editor
  (`crowbaros-capture`) and result card (`crowbaros-capture-notice`), which
  show a picture of the whole display, and the shell's ask layers. Pinned
  pictures and the standalone capture status stay in. A region is given in
  the display's logical units and captured at its native pixels. Fulcrum cuts
  it to the display. A change of mode or scale is a new source size. A change
  outside the region draws no frame.
- **A window** is its own surfaces and popups alone, whatever covers it, and
  also while it is minimized or on another workspace, where its frames go on.
  Every mapped window is listed, the popped-out Agent window among them, by
  the ID the shell knows it by.
- **The pointer** is in a frame only where the session asked for
  `PAINT_CURSORS`, and in a window's only while it is in that window.
- **A lock** sends `lock_state`, then fails each waiting frame and stops every
  session before `lock` returns, so no frame is drawn after it. A new session
  stops at once until the unlock. Windows stay listed. The displays stay
  blank until the recorder has ended every session the lock stopped, or for
  300 ms, so that it can let go of the microphone and the camera before the lock
  screen shows.
- **A closed window** closes its handle and stops its sessions. A display that
  goes stops its own and its regions'.

A recording for the person needs and spends no share, draws no outline, and is
in neither `share_take` nor `active_streams`. An open session holds off the idle art, not
the lock. Fulcrum waits for the GPU before it sends `ready`, so a dma-buf's
pixels are complete for a reader in another process on a driver without
implicit sync too. A session's next frame comes no sooner than 4 ms after the
last was drawn, so a client that asks at every commit does not hold the loop,
and a recording misses no refresh.

#### What is recorded for a thread

Lever asks on the thread's own socket with `crowbar_agent_ops_v1.record`,
which names one window or display, whether what the desktop plays is recorded,
how long it may be, up to ten minutes, and the microphone by its PipeWire
serial, if there is to be one. Fulcrum takes the thread from the socket. Where
`--thread-cgroups` is given, it takes the request from a process in Lever's
own group alone. That keeps the request to Lever, and is no wall around a
program that runs as the person. `src/shares/recordings.rs` then decides:

| What is asked for | What allows it |
| --- | --- |
| A window or a display of the person's | A share of it, given for once to a recording or as an allowance, a use share that covers it, or YOLO mode |
| A window the thread opened | Nothing more |
| What the desktop plays | A share of `desktop_sound`, for once or as an allowance, or YOLO mode, for any window or display |
| A microphone | The person's yes to an ask that names it, for that one recording. No share, allowance, or YOLO mode gives it |
| Anything while the desktop is locked, or the person has stopped the Agent | Nothing |

What is allowed is a ticket: 128 random bits from the kernel, for that thread,
target, sound, length, and microphone together. The recorder redeems it on its
own socket (`crowbar_recorder_source_manager_v1.redeem`) within ten seconds,
once, and Fulcrum decides again. The recorder learns what to record from the
grant alone. A share for once is used up then. Whoever learns a ticket can
have the recorder start that recording, for that thread and into its files,
and nothing else.

Such a recording shows no more than a capture by the thread under the same
share. One of a window is the same picture as a capture of it, whatever covers
it. One of a display goes through the capture's scene and leaves out what no
recording holds too:

| On the display, with its popups | A thread's capture | A thread's recording |
| --- | --- | --- |
| The person's windows, and another thread's on the person's workspace | Yes | Yes |
| Minimized windows, and windows in the Agent's workspace the person is not in | No | No |
| The Agent's surface, as a drawer or a window, and its mark | No | No |
| Asks, the lock screen, and both Quote layers | No | No |
| Screenshot's picker, with its frozen picture, and the card of a screenshot or a recording | No | No |
| The person's camera | No | No |
| The wallpaper, and the outline around what is captured | No | No |
| Notification cards | Yes | No |
| The recording's marks, menu, and countdown | Yes | No |
| The bar, dock, launcher, pinned pictures, Screenshot's notice, and the shell's other layers | Yes | Yes |

What a recording made for a thread shows of the shell's layers is what `LAYERS`
in `src/model/layer.rs` keeps from neither a thread nor a recording, so it is
never more than a capture shows. `tests/suite/thread_recordings.rs` holds each
layer of that one table to it. The recorder asks for no
pointer in one. The window or display
keeps the outline of one that is watched, and `active_streams` names it, from
the first session to the last. Fulcrum decides again at every turn of its
loop. When a share, YOLO mode, the turn, or the thread ends, when the person
stops the Agent, or when the object that asked goes, as it does with Lever,
it sends `ended` with the reason and stops the sessions. A picture asked for in
the turn its cover goes gets the same reason. It allows one request or
recording to a thread, and none while the recorder records, which it looks at
when it is asked, at the person's yes and at the redemption. When nothing but
a refusal could follow a yes, because the desktop locked, the window or the
display went, a share or YOLO mode ended or another recording began, it takes
the ask down and gives that reason. A window's title in the ask is cut to 80 characters.

### The unlock authority's socket

Where `--unlock-socket` is given, the unlock authority has a socket of its
own, which takes `--unlock-uid` alone. It speaks the same framing and the
same version, and is served by the same code. The authority may send `lock`
and `unlock`, with no other field, the three requests of an
[identity check](#identity-checks), and the two that tell [which programs only
the person uses](#apps-only-the-person-uses), and nothing else. It is sent no events.
Every message is in
[`tests/fixtures/unlock-authority/`](tests/fixtures/unlock-authority/README.md).
Base's `crowbar-unlock` is its one peer.

### Identity checks

An app such as 1Password can ask the system whether the person is at the
machine. The unlock authority sends `check`, and Fulcrum asks for the person's
password on [a card of its own](../DESIGN.md#the-identity-check). It is no
ask, and no ask can pass for it:

- Only the password answers it, typed on the person's own keyboard. YOLO mode,
  a root allowance and `Ctrl+Alt+Enter` do nothing. `Enter` or **Continue** sends
  what was typed to the authority, which checks it. `Escape` or **Cancel** ends it.
- The password goes to the authority's connection and nowhere else. It is kept in one
  buffer that never moves and is zeroed once it is sent, erased or let go of. The
  log says that a check was opened and how it ended.
- It takes the keyboard and the pointer as the person's ask does, dims every
  display, and is left out of the same captures.
- It takes nothing while no display shows it, with none connected or another virtual
  terminal in front. What was typed is dropped, keys still reach no app, and `Escape`
  still cancels.
- It never shows on a locked desktop. A lock cancels the one that is open.
- The person's own ask goes in front of it, and what was typed is gone when it
  shows again. A thread's ask takes no keyboard from an app beside it, so one that
  comes while a check is open waits until the check ends. A check that comes while a
  thread's ask shows waits behind that.
- `Escape` while the authority checks a password still tells it that the person cancelled.
- One shows at a time. When the authority's connection closes, the card says that
  the app stopped asking, and drops what was typed and every key that follows. It goes
  on `Escape`, `Enter`, the next check, or after 3 seconds with no key, and after 10
  seconds whatever is typed. At forty words a minute that is time for some thirty more
  characters of a password, and no app can hold the keyboard by leaving. A check
  that was left before a display showed it is dropped, and never shows.

### Apps only the person uses

An app that keeps the person's secrets asks in windows of its own, and one click there
can hand them out. So no thread's pointer, keyboard, drag or clipboard reaches a window of
such an app: not under a use share, an allowance or YOLO mode, and not in a window the
thread opened. The person uses it as any other. What a thread may see of it, close or
arrange is unchanged. Today 1Password is the one such app.

- **The program that runs decides**, never a title, an app ID or a process's name. Fulcrum
  runs as an account of its own and cannot read which program a process of the person's
  runs, so the unlock authority reads it, against the list its identity checks have
  (`crowbar_ipc::identity_check`).
- The authority keeps one connection open for it and sends `tell_programs`. The reply waits
  until Fulcrum has a client to ask about, and gives its process: the one that connected, as
  the kernel reports it. `program` answers with `person_only`, and its reply is the next
  process. One question is out at a time, and a client waits for one at most, so a program
  that opens many connections or windows fills neither end.
- Fulcrum asks each time a client makes a window, before the client can show it. So a
  process that connected and then became the program is caught at the program's first
  window. An answer counts for the windows its client had when it was asked. A client once
  told of as `person_only` stays so until it goes, in all its windows, and is not asked
  about again.
- **Input never waits for an answer.** Until a window's program is told, a thread's op there
  is refused `unavailable` at once, a virtual event is dropped, and `grant_share` refuses
  `use_window`. The answer mostly comes before the window shows. While the authority is
  away, windows already told of go on as before, and new ones can be used once it is back.
- `person_only` comes before `not_shared`, so that no thread is led to ask for a share.
  `grant_share` and `grant_shares` refuse `use_window` for such a window. A `use_display`
  share leaves the window out.
- `wait` sends the app nothing. With the use share it needs in any window, it is never
  refused for this.
- When a client turns out to be one while a thread uses its window, the use ends there, and
  so do the use shares of its windows. The app hears the Agent's pointer and keyboard leave,
  and not the release of a button or key, which could finish a click. The thread's clipboard
  and primary selection are withdrawn from it.

Where no unlock authority listens, as in a nested Fulcrum, nothing tells the programs and no
window is held back. This is no wall against a program of the person's that is made to get
around it ([what is not separated](../docs/architecture.md#what-is-not-separated)).

### The root helper's ask socket

Where `--root-helper-socket` is given,
Fulcrum listens for Base's root helper on a socket that accepts
`--root-helper-uid` (`0`, root, in Base) alone via `SO_PEERCRED`. The two
options come together, and neither has a default. It speaks the same
framed JSON at version 2 (`{"version":2}`, up to 256 KiB per frame). A
request with a field not listed here is refused.

An `act` is the act in the root helper's own words:
`{"title":"...","sentence":"...","rows":[{"label":"...","value":"...","machine":true}]}`,
with `sentence` left out when the act has none, and `machine` saying
whether the value is machine text, set in monospace, or words. A batch is
`{"title":"2 acts as root","acts":[...]}`, each of its acts as above.
Fulcrum draws each word in a slot of its own, escaped, and never splits
text to find one. An act holds 1 to 16 rows, a batch 1 to 32 acts, a title
or label at most 256 bytes, and every word together at most 128 KiB.

- `{"op":"ask","id":"...","caller":"person","act":{...}}` shows an ask card
  drawn by Fulcrum itself, or queues it behind the one shown (at most 64
  wait). Threads' asks have a bound of their own, 32, so the person's own
  ask has room however many of theirs wait.
  `{"op":"ask","id":"...","caller":"thread","thread":"t-...","act":{...}}`
  is a thread's ask: it waits for the Agent's surface and draws only over
  it, as above. A thread's ask names its thread, and the person's names
  none. Fulcrum answers
  `{"reply":"ask","id":"...","decision":"yes","act":{...}}` once the person
  says yes after the 500 ms wait, or
  `{"reply":"ask","id":"...","decision":"no","reason":"refused","act":{...}}`
  when they refuse, echoing the exact `act` the person saw, every word of
  it as it came. With no
  root-owned system font to draw it with, the answer is `no` at once, with
  `"reason":"no-trusted-fonts"`. While YOLO mode is on, or the thread holds
  a root allowance, the answer is `yes` at once, with
  `"reason":"yolo-mode"` or `"reason":"root-allowance"`, and nothing is
  drawn.
- `{"op":"update","id":"...","act":{...}}` changes the act of an ask that is
  shown or queued and restarts its 500 ms wait, and is answered
  `{"reply":"ok"}`. The root helper does not send it yet.
- `{"op":"cancel","id":"..."}` ends an ask that is shown or queued (for
  example when the caller disconnects), and is answered `{"reply":"ok"}`.
- `{"op":"yolo","state":"on","until":1765310400}`, `{"op":"yolo","state":"on"}`,
  and `{"op":"yolo","state":"off"}` say what YOLO mode's record holds: on
  until a Unix time in whole seconds, on until it is turned off, or off. Each is answered `{"reply":"ok"}`, and the connection that
  sent the latest keeps the record. Fulcrum holds YOLO mode as the record
  says, a passed `until` counting as off. The keeper answers each event
  below with one such request, in order: an answer to an event before the
  last changes nothing, and the answer to the last is the record even
  where the root helper could not record the event, which Fulcrum logs. A
  word no keeper answered, because none was connected or it went first, is
  sent to the next keeper in place of taking its first record. Fulcrum sends
  the keeper `{"event":"yolo","state":"on","until":...}`,
  `{"event":"yolo","state":"on"}`, or `{"event":"yolo","state":"off"}`
  unasked when the person turns YOLO mode on or off, or its deadline comes,
  and the root helper answers with a `yolo` request once it has recorded it.

A request Fulcrum cannot carry out is answered
`{"reply":"error","message":"..."}`. Closing the root helper's connection
ends every ask opened on that connection. When Fulcrum restarts, the root
helper sends a thread's waiting ask again on its new connection, and Fulcrum
shows it afresh.

### The tree an app gives

Fulcrum offers [`crowbar_app_tree_v1`](protocols/crowbar-app-tree-v1.xml)
to every app (#544). On its own Wayland connection the app names a
`wl_surface`, gives the nodes of its AccessKit tree, the focus and the
window's command names, then sends only changes. Each node carries its
role, name, value, states, acts and place inside the window. The app can
replace a node, remove one or reset the whole tree. A node that no longer
reaches the single root goes away with its parent.

The tree becomes current when Fulcrum applies that surface's
`wl_surface.commit`. A fence or a synchronized subsurface holds the tree
with the buffer. A later change waits for its own commit. Fulcrum applies
the tree before telling a thread waiting on input that the window drew.
A commit with no changes keeps the tree. Closing the surface frees it.

One connection may hold trees for at most 32 surfaces, including pending
trees. Each holds at most 4,096 nodes and 512 KiB, including 64 bytes per
node and up to 3 KiB of command names. The role, name and value limits
match the bridge's. Naming another client's surface, exceeding a limit or
committing a tree without exactly one root is a protocol error.

An app that accepts acts sends `offer(surface, stamp)` with each change
(version 2). It picks a fresh nonzero stamp and keeps it with the presented
tree. Fulcrum sends `act` back on that binding with the exact surface, stamp,
target and a serial. The app checks the stamp and live target before
dispatching, then answers `finished` once. Destroying the binding ends the
offer. A version 1 tree or a change without an offer allows reads alone.

The [Agent's wire](#the-agents-wayland-wire) guards every read, change and
act, whichever way the tree arrived. Once the app
supplies a tree, Fulcrum ends any bus watch, refuses outstanding bus changes
and keeps the app's tree even when the bridge disconnects.

### The Agent's Wayland wire

Where `--agent-wayland-socket` is given,
Fulcrum listens for Lever's persistent Wayland manager connection (accepting
`--apps-uid` alone, at most one live connection, offering
`crowbar_agent_manager_v1`, `crowbar_agent_context_v1`, and
`crowbar_agent_tree_bridge_v1` alone).

- **`crowbar_agent_manager_v1`**: Lever creates a `crowbar_thread_socket_v1`
  for each active thread, and Fulcrum binds a dedicated Wayland listening
  socket in the sibling `threads/` directory (protected by the shell's
  descriptor reserve, capped per compositor, and unlinked when the object is
  destroyed or Lever disconnects). Lever also calls `end_turn` when a turn ends
  (clearing turn-scoped `once` use shares and releasing Agent window ownership
  for that thread immediately) and `revoke_thread_shares` when a
  thread is archived or deleted. With version 2, Fulcrum sends
  `thread_asks` when the set of threads waiting on a queued or visible
  Ask changes. Only the thread IDs cross the connection. With version 4,
  `close_unseen_windows` asks the windows it names of an idle thread's Agent's
  workspace to close, unless the person is there or has them. With version 5,
  `close_windows` asks the windows it names of a thread to close wherever they
  are, once the person has asked Lever to archive or delete the thread. It
  moves and focuses nothing, and a minimized window that stays open comes back
  as it does from its own close button. Disconnecting
  Lever's manager socket clears all Shares, Allowances, thread sockets,
  and Agent input state in memory.
- **`crowbar_agent_context_v1`** (version 3): delivers desktop context (the numbered workspace,
  the window with the keyboard or the one that had it when the Agent's
  surface took it, lock state, `pointer_display`, every display, and every
  window by workspace with `display`, `mode`, `rect`, `attention`, and
  `thread`, plus version-2 `window_minimized` events, excluding the Agent's
  surface; never window contents), pushed on change and on explicit `refresh`.
  Version 3 adds `visiting`, the thread whose workspace the person is
  visiting even when empty, or null when the numbered workspace shows.

- **`crowbar_agent_tree_bridge_v1`** (`src/trees/bridge.rs`, #530): Lever's bridge
  from the accessibility bus. At most one is bound. For a window whose app
  gives no tree, Fulcrum sends `watch` from a thread's first `read_tree`, while a share lets
  some thread see it and the desktop is unlocked, naming the process that owns
  the window (its Wayland peer's PID), its title, how many of that process's
  windows have the title (shared or not), its geometry's corner and
  size within its surface, and the surface's size; it sends `watch` again when
  any of these change, and `unwatch` when no share lets any thread see the
  window, the window closes, the desktop locks, or no thread has read it for
  30 s (`TREE_IDLE`), dropping the tree it held.
  The bridge gives a tree, and then each change, with
  `crowbar_agent_tree_update_v1` (`node`, `remove`, and `commit`, applied all
  or none, answered `applied` or `refused`; `replace` makes a change the
  whole tree, as after the bridge lost track), or says with `unavailable` why
  none can be read. A change committed while the desktop is locked, or no
  share lets a thread see the window, is refused, even in the turn the lock
  or the share's end came in. The bridge may hold eight open changes; a new
  change for a window supersedes one left open for it, as unwatching the
  window does, and the commit of a superseded change is refused; losing the
  bridge drops every open change. A node carries AccessKit's role name, its name, its value
  (text), its state and act bits, its parent and order, and its place in the
  window's own logical coordinates, the ones the input ops take. A tree has
  one root; what no longer reaches it goes with what it held. Each window's
  tree is bounded (`src/model/limits.rs`): 4,096 nodes and 512 KiB, a role of 48 bytes,
  a name of 1 KiB, and a value of 2 KiB. A change past the bound is refused,
  and the tree stays as it was. If the bridge gives no tree within 5 s, the
  window's readers are told none came.
  In version 2 the bridge can include an `offer` in a change. A change in
  the watch ends the offer. To take an act Fulcrum sends `prepare` naming
  the window, stamp, node and act. Lever checks the live control and answers
  `ready` or refuses. Only a matching `invoke` lets Lever take the act.
  A late `ready` after a cancellation has no effect.

Every client connecting to a thread's socket is checked against `--apps-uid`
and tied to that thread's identity. A window such a client opens is the
thread's (see the Agent's workspaces, above): the thread lists, captures,
watches, and drives it with no share, and goes on doing so while the desktop
is locked, while no other thread reaches it without a share. Its capture
spends no share and is no take the shell is told of. The Stop holds the
Agent's input there as everywhere. On a thread's Wayland socket (never on the
shell's or the person's apps' socket; [the recorder's](#the-recorders-socket)
is offered the first three, without the shares), Fulcrum offers:

- **`ext_foreign_toplevel_list_v1`**: lists only windows the thread is
  currently allowed to see (via a live window/display Share, Allowance, use
  share, or unlocked `YOLO mode`, updating dynamically as shares change or the
  desktop locks), exposing each window's stable Fulcrum ID (`0x...`) as its
  `identifier`.
- **`ext_output_image_capture_source_manager_v1`** and
  **`ext_foreign_toplevel_image_capture_source_manager_v1`**: create capture
  sources from a `wl_output` or an `ext_foreign_toplevel_handle_v1`.
- **`ext_image_copy_capture_manager_v1`**: captures shared windows (visible or
  on a hidden workspace) and shared displays with frame damage, excluding the
  Agent's surface, mark overlay, screenshot picker, ask cards, capture
  outlines, and the Agent's pointer. Where the GPU renderer runs, Fulcrum advertises `dmabuf_device` and
  renderable `dmabuf_format` modifiers (`AR24` / `XR24`, excluding
  `external_only` modifiers) alongside `wl_shm` (`ARGB8888` / `XRGB8888`), and
  draws directly into the client's imported dma-buf (respecting the union of
  compositor damage and client `damage_buffer`, with zero CPU readback); SHM
  buffers continue to work as a fallback. In display captures, Fulcrum also
  omits the `BACKGROUND` wallpaper layer so the theme's flat canvas colour
  appears where the wallpaper sits while windows and other layers stay as drawn.
  After a session's first frame, Fulcrum renders a subsequent `capture`
  synchronously before dispatching a following `wl_display.sync` whenever the
  source has damaged and the output pacing interval has elapsed, and parks the
  frame without replying when nothing has changed. Each completed frame also
  nudges pending frame callbacks on hidden-workspace windows once and consumes
  one-shot Shares; unshared or locked captures stop or fail cleanly without
  closing the client, and capture sessions, frames, and buffers are held to
  per-client caps (`CLIENT_BUFFERS`, `CLIENT_CAPTURE_SESSIONS`).

  **What makes a session a stream:**
  - **Starts** when either (a) a frame after frame 1 stays parked waiting for a
    change past 100 ms, or (b) a second or later frame completes within 2 s of
    the previous frame (which also includes repeated captures of a changing
    window under 2 s apart on a reused session).
  - **While streaming**, Fulcrum keeps a standing outline around the watched
    window or display and reports it in `active_streams` (for the shell's
    `Looking` mark) without repeating per-frame `share_take` events.
  - **Clears** immediately when the session closes or stops (including on Share
    revocation, window close, or desktop lock), or after 2 s idle with no
    waiting frame.
  - **Not a stream:** opening a session alone, taking a single capture, or
    keeping a session open for synchronous unchanged probes (as Lever does to
    learn whether a window changed); single captures draw only the brief 1.5 s
    capture outline and emit `share_take`.
- **`crowbar_agent_ops_v1`**: drives shared windows and reads clipboards for
  that thread (`src/agent_ops/`, `src/agent_input/`):
  - **Input ops** (`pointer_move`, `pointer_button`, `click`, `drag`, `scroll`,
    `key`, `text`, `wait`, `act_on_tree`): each creates a `crowbar_agent_op_v1` object that
    completes with `done(drawn)` or `refused(reason, message)` using fixed
    machine reasons (`not_shared`, `person_only`, `stepped_in`, `in_use`, `locked`,
    `stopped`, `not_found`, `not_visible`, `invalid_request`, `unavailable`, `busy`).
    `person_only` is a window of [an app that keeps the person's
    secrets](#apps-only-the-person-uses), and no share changes it.
    Drives a shared app window with the Agent's own pointer, keyboard, drag
    state, and clipboard/primary selection in window-local logical coordinates
    without moving the person's pointer, keyboard focus, or clipboard, and
    without triggering Fulcrum's compositor bindings. Works on both the visible
    workspace and hidden workspaces: requires a live `use_window` /
    `use_display` share (or unlocked `YOLO mode`), single-thread ownership
    (`in_use` for a second thread), non-empty window area (`not_visible` if
    zero-sized), unlocked desktop (`locked`), and never targets the bar,
    Agent's surface, asks, or lock screen. While the Agent's pointer owns a
    visible window, Fulcrum draws the Agent's pointer at its current position:
    a black arrowhead with a near-white outline and a glow in the theme's focus
    color, lightened where that is dark
    (`src/model/scene/agent_pointer.rs`), drawn at each display's own
    pixels with the outline's tip on the pixel the Agent clicks. It is above
    sibling app windows and below shell overlays, skipped when the window is
    fully covered, excluded from thread captures, and takes no input. Fulcrum
    also keeps a standing double-rail outline (2px outer accent + 1px canvas
    seam + 2px inner accent) inside the window bounds while keeping the normal
    outer focus frame intact.
    Ownership survives switching away from the window's workspace (so the mark
    keeps showing `Using` and switching back immediately restores the standing
    outline, drawn pointer, and visible pacing) and clears on `end_turn`, share
    revocation, window close, YOLO disable, display removal, or moving off a
    shared display. While a shared window is on a hidden workspace and actively
    owned or waited on by the Agent, Fulcrum keeps its output membership
    (`wl_surface.enter` / `wp_fractional_scale`) and drives its
    `wl_surface.frame` callbacks and `wp_presentation` feedback via a
    display-independent 60 Hz off-screen redraw loop without waking physical
    displays, sending `wl_surface.leave` and stopping once ownership and waits
    end (or on lock/stop). On a visible, uncovered window, Fulcrum paces input
    so the person can follow along: pointer moves glide with smoothstep easing
    at 1200 logical px/s (clamped 120–350 ms for moves ≥ 8 px, ~60 Hz / 16 ms
    steps; 40 ms between multi-clicks), drags hold 30 ms on press (allowing
    per-thread `wl_data_device.start_drag` isolated from the person's seat,
    including out-of-sight drags) then glide at 900 logical px/s (150–450 ms,
    ≥ 8 steps), and `text` types at 25 ms/char (40 chars/s, scaled down above
    401 chars and batched in small chunks above 2,001 chars so total typing
    time stays strictly ≤ 10 s). When the window is on a hidden workspace or
    fully covered by windows above it (out of sight), clicks, scrolls, and
    typing run at full speed with zero pacing delay (drags keep only the 30 ms
    `start_drag` protocol hold before sending motion and release in one burst;
    switching away mid-op finishes the remaining work at full speed on the next
    tick). When `wait_ms` is requested, Fulcrum waits until the input finishes
    and the window then commits a visual change (a new buffer, damage, or
    size/scale change, up to `wait_ms`; a frame-callback-only commit does not
    wake the wait early) before emitting `done(drawn=1)`. **Human hold & global
    stop:** pressing a real human key or pointer button in a window (or any
    other window of the same app process, grouped by Wayland peer PID; a client
    that reaches Fulcrum through a proxy shares the proxy's PID, so every app
    behind it is held together) immediately cancels any in-flight paced input
    on that process and holds further Agent input there for a 2-second quiet
    period (`HUMAN_HOLD_DURATION`), refusing held ops (never queueing them)
    with `stepped_in` while keeping read-only capture and `wait` available so
    the Agent can look again; a drop at the end of the person's drag holds the
    window it lands on; a press that begins moving or resizing a window (the
    app's own or `Super` with a button) holds the Agent there as any press
    does, but the move or resize after it does not; and letting go of a key or
    button starts the quiet period again in the process its press went to,
    however long it was held (a release whose press went elsewhere, such as the
    Escape that put the drawer away, holds nothing); focusing a window to watch
    without sending keys or buttons does not hold the Agent, and neither does a
    `Super` chord, which Fulcrum keeps for its own bindings and the window
    never receives. Pressing `Super+Escape` (or the shell's `stop_agent` op)
    cancels in-flight paced input and refuses Agent input for every thread
    across every window with `stopped` while preserving active Shares and
    Allowances until the shell calls `resume_agent`, which it refuses while
    locked. The stop outlives Lever's connection: a reconnecting Agent is still
    refused until `resume_agent`.
  - **Descriptor-streamed clipboard and primary selection reads**
    (`read_clipboard`): creates a `crowbar_agent_clipboard_read_v1` object that
    hands the client read-end pipe descriptors (`clipboard(mime, fd)` and/or
    `selection(mime, fd)`) directly from the source client (or from the thread's
    own isolated Agent clipboard when `source=agent`), followed by `done` or
    `refused(reason, message)`. For `source=person`, requires a matching
    Clipboard Share/Allowance (and matching `token` for token-bound one-shot
    grants) and emits `share_take`; always refused with `locked` while locked.
    Raw `image/png` bytes stream directly over the descriptor so Fulcrum links
    no PNG reader or writer (Lever validates, bounds, downscales, and re-encodes
    images on its side).
  - **Tree reads** (`read_tree`, #530): creates a `crowbar_agent_tree_v1`
    that is sent the window's whole tree (`node` events, root first) and
    `done(focus)`, and then each change (`removed` and `node`, then `done`;
    `removed` names one node) for as long as the read is allowed, checked
    again for each reader at each change. Version 3 readers also get
    `commands` before `done` when the window offers commands or their names
    change. Each event replaces the list, which starts empty. Version 5 readers
    get an opaque `revision` before `done` for a live offer. An empty revision
    withdraws it. A change needs a share a take does
    not use up: a window allowance, a use share, or `YOLO mode`. A read's first tree is a take, as a
    capture is: it uses up a one-time share, draws the brief outline, and is
    told as `share_take`; a read only a one-time share allowed ends after its
    first `done`. It is allowed under any share that
    lets the thread see the window, the same test as the window list's: a
    capture share or allowance, a use share, or unlocked `YOLO mode`; a window
    the thread opened is its own, read with no share and while the desktop is
    locked too, with no take told and the outline drawn only while unlocked,
    as its capture is. It is
    refused, and a live read ended, with `refused(reason, message)`:
    `not_shared`, `locked` (for a window of the person), `not_found`,
    `unavailable` (no bridge, the bridge's reason, or no tree in time),
    `invalid_request`, or `busy` (16 live reads a client, or more than
    768 KiB waiting for it).
  - **Tree acts** (`act_on_tree`, version 5, #1675) take a window, the
    revision from its tree and either one exact command or one advertised
    act without arguments on an enabled node. The Agent's pointer goes to
    the window center for a command and the control center for a node.
    Fulcrum applies the input rules again at delivery and on the bridge's
    `ready`, including the live program, use, lock, ownership, human hold,
    protected layers and point. It checks the same surface, revision, offer,
    target and receiving object. A changed target needs a new read. A
    [window only the person uses](#apps-only-the-person-uses) always refuses.
    Only the receiver can answer for that serial. Fulcrum waits up to five
    seconds for preparation and two for an answer, counting any draw after
    dispatch toward the requested wait. An uncertain result calls for
    checking the window before trying again.
  - **The Agent's keyboard** (`give_keyboard`, version 2, #541): gives a
    window this thread's Agent's keyboard, by the ID its lists give, without
    moving the person's. A thread's virtual keyboards type there, and a
    virtual pointer made with no output moves within it. Held to the input
    ops' rules, and answered `done` or `refused` with their reasons. It waits
    its turn in the thread's queue of virtual events, so keys sent before it
    go where they were aimed. The window is entered with the first key, and
    a key held down in the window that had the keyboard is let go there. The
    keyboard leaves a window when the thread's use of it ends, and stays
    through a hold, a stop, or the lock. When another window was to have it
    and does not get it, the keyboard is in no window, so the keys meant for
    that one are dropped. That holds for a `give_keyboard` that is refused,
    for `activate` on a handle whose window has closed, and for a virtual
    pointer's press that is dropped, and also where it is not known which
    window was meant. A press over no app's window leaves the keyboard where
    it is.
  - **Spontaneous events**: `share_take`, `hold`, and `stop` keep thread
    clients informed of share consumption, human step-in holds, and global
    Agent stops.
- **The standard virtual keyboard and pointer** (`src/virtual_input/`,
  #541): `zwp_virtual_keyboard_manager_v1` (version 1) and
  `zwlr_virtual_pointer_manager_v1` (version 2), for the programs a thread
  runs that were not written for CrowbarOS. Their events drive the thread's
  Agent's pointer through the same ops as `crowbar_agent_ops_v1`, one thread
  queue at a time and in order, so every rule above holds them. They cannot
  refuse aloud: a refused event is dropped and touches no window, as is one
  past the queue's 512 events. A release is never dropped for the bound or for
  a paced op in flight, since it only undoes what was given, and one refused
  for any other reason is let go all the same. A press is held only once it is
  queued, so a release of a press that was dropped is dropped too. A key past
  `KEY_MAX`, or a button other than `BTN_LEFT` to `BTN_TASK`, is dropped as it
  comes. A motion dropped at the bound leaves the pointer's place unknown, so
  presses and scrolls are dropped until the next motion to a place is queued,
  and each key carries its device's modifiers, so a change of them that was
  dropped is put right by the next key. Closing a thread's socket drops what
  waits in its queue and lets go of every key and button the thread holds
  down.
  - **Keys** go to the window with the thread's Agent's keyboard: the one
    `give_keyboard`, a wlr handle's `activate`, or a virtual pointer's press
    gave it. Each is read in the virtual keyboard's own keymap, which must be
    a regular file in memory (a memfd, or one in `XDG_RUNTIME_DIR`) of at most
    1 MiB, so no file system can keep Fulcrum waiting; Fulcrum compiles it
    with libxkbcommon and sends the app the text the library writes, in a
    sealed memfd, which counts against the descriptor budget, once for each of
    the app's keyboards. The app is sent the person's keymap again when the
    thread's keys leave the window, and before the person's next key, or a key
    from Lever's ops, reaches it. A keyboard the app makes is sent one keymap,
    the one its keys are read in. In a window on screen and uncovered, one key
    goes down every 25 ms (`VIRTUAL_KEY_PACE`, the `text` op's rate); out of
    sight they go at once. A key held down is let go at the stop, the hold,
    the lock, the end of the use, and when its device goes, so no app is left
    repeating it. A key state that is neither a press nor a release does
    nothing. No virtual key is ever one of Fulcrum's bindings: Super+Escape
    from a virtual keyboard reaches the window and stops nothing.
  - **The pointer**: one made with an output maps absolute motion onto that
    output, and its events go to the app's window under it on the workspace
    showing there; over the bar, the Agent's surface, an ask, the lock screen,
    or no window, they are dropped. One made with no output moves within the
    window with the thread's Agent's keyboard, at that window's own size,
    wherever the window is, the Agent's workspace included. A move glides as
    `pointer_move` does, buttons are `pointer_button`, and the wheel, summed
    over a frame (15 per step where no step count is given), is one `scroll`,
    and `axis_stop` ends a gesture's remainder. Motion while a button is held
    stays in the window it was pressed in, at its edge when it goes past, for
    either kind of pointer, and the release goes there too. A move that is
    refused, at once or partway through its glide, leaves the Agent's pointer
    in no window, so the click after it is dropped. A press gives its window
    the Agent's keyboard, and one that is dropped leaves it as a refused
    `give_keyboard` does. A pointer made with no output finds the window with
    the Agent's keyboard when each motion runs, so a `give_keyboard` sent
    before it counts.
- **`zwlr_foreign_toplevel_manager_v1`** (version 3, `src/wlr_toplevels.rs`): the windows `ext_foreign_toplevel_list_v1` lists, for tools
  written for the wlr list. `activate` is `give_keyboard`, dropped when
  refused, and a handle reports `activated` while its window has the thread's
  Agent's keyboard and `minimized` while the window is minimized. A handle the client destroys is not announced again
  while its window stays in sight, as for the `ext` list. Its other requests
  are dropped: arranging is `crowbar_windows_v1`'s.

### The actions on windows and workspaces

A caller that is not the shell has the actions on windows and workspaces:
`crowbar windows list`, `workspaces show`, `windows move`, `windows focus`,
`windows minimize`, `windows unminimize`, and
`windows close`. `src/window_actions.rs` serves them, over
`crowbar_windows_v1` (`protocols/crowbar-windows-v1.xml`), version 9. It also
hears `starting_app`, which `crowbar apps start` sends before a thread starts
an app (#612).

Version 7 adds a `window_geometry` event for each window on workspaces
1–9 with an output. It gives the window state, logical outer frame relative
to the usable area, that area's dimensions and the four fractions in basis
points. A snapped window reports the frame the person sees. A minimized
window reports the minimized state even if it was snapped. An older binding
receives the same list as before.

Viewer uses version 5's `inhibit_idle` on a separate connection. Fulcrum
requires an unlocked session and exactly one mapped app window whose
kernel peer PID is positive and matches the caller's, with the same Lever
thread attribution. The caller supplies no identifiers. Only outputs showing
that surface stay awake. Destroying the operation or disconnecting releases
the inhibitor. There is no command-line action for this request.

**How `crowbar` reaches Fulcrum.** One protocol, on two sockets:

- **A thread's Wayland socket.** It is offered `crowbar_windows_v1` beside the
  Agent's other globals, and a call there is that thread's. Lever runs a
  thread's `crowbar` with `WAYLAND_DISPLAY` set to the thread's socket, and a
  harness's own shell has it already. With `CROWBAR_THREAD_ID` set, `crowbar`
  uses that socket and never another.
- **The person's actions socket**, at `--person-actions-socket`
  (`/run/crowbar-apps/actions` in Base, beside the apps' socket, in the
  directory only the compositor and the person's group can enter). It takes
  `--apps-uid` alone and offers `crowbar_windows_v1` and nothing else, not even
  `wl_compositor`. The person's `crowbar` reaches it at a desktop terminal, at
  a console, or over SSH while the desktop runs. Where `--thread-cgroups`
  names the control group of Lever's threads (`/crowbar-lever/threads` in
  Base, as `/proc/<pid>/cgroup` names it), Fulcrum reads the control group of
  each peer, by the process ID the kernel reports, when it connects. A peer in
  `<that group>/<thread ID>` is held to that thread's rules. A peer anywhere
  else in Lever's control group, the one that holds the threads'
  (`/crowbar-lever` in Base), is held to a thread's rules as
  `(unattributed)`, Lever's own group included, and so is one whose group
  cannot be read or understood. Every other peer is the person. With no
  `--thread-cgroups`, every peer is.

  As with the root helper, this tells the Agent's mistakes from the person's
  acts and is no wall. Lever's groups belong to the person's account, so a
  thread's process can move between them and pass for another thread or for
  none, but not for the person: the kernel lets that account move no process
  out of `/crowbar-lever`. It can still have a program outside act for it, as
  Base's launcher service starts any app it is asked to. And where Base could
  not give Lever its control group, Lever and its threads run outside it and
  count as the person here. Where the kernel has version 1 control groups
  alone, no caller's group can be understood, and every caller is held to a
  thread's rules.

No app and not the shell is offered the global, and Lever's manager
connection is not. The shell arranges windows over [its control
channel](#the-control-channel), as before: its bar and its keys are the
person's own hand, and nothing the shell does moves onto this path.

**What each request does.** Each answers once, `done` or
`refused(reason, message)` with a reason of `locked`, `typing`, `not_found`,
or `invalid_request`. From version 3, a close that is not refused answers
`closed` or `still_open(dialog)` instead of `done`:

| Request | What it does |
| --- | --- |
| `list` | Sends a `window` event for each window, with its ID (`0x...`), app ID, title, workspace, display (or null), and whether it has the person's keyboard, plus a version-4 `window_minimized` event (0 or 1) when bound at version 4 or newer. Version 6 also sends `window_owned` for windows of the same peer process and thread, without disclosing process IDs. Fulcrum ends the list with `done` with the workspace that shows. Never what a window holds |
| `show_workspace(workspace)` | Shows a workspace, from 1 to 9 |
| `move_window(window, workspace)` | Moves a window to a workspace, keeping its minimized state. The workspace that shows stays |
| `focus_window(window)` | Shows the window's workspace, unminimizes it if minimized, raises it, and gives it the keyboard, as the shell's `focus_window` does |
| `arrange_agent_workspace(action, thread, window, workspace, visiting)` (version 9) | Checks the numbered workspace and current visit, including no visit. `visit` focuses a window still in its owner’s Agent workspace. `bring_here` checks the same owner and placement, restores the window on the numbered workspace and ends any visit. `return` takes a null window and requires the named visit. A refusal changes nothing |
| `activate_window(window, token)` (version 8) | Answers the person's launch with a window, as xdg-activation does, for an app whose running copy cannot present the token itself. The token is spent. One that names no launch, was spent or has expired is refused `invalid_request` and changes nothing |
| `minimize_window(window)` (version 4) | Minimizes a window (and its parent/child family) in place on its workspace. Refused `typing` for a thread when the target window or its family holds the person's keyboard or is the focus-return target behind the Agent's surface, launcher, or an ask |
| `unminimize_window(window)` (version 4) | Clears minimized on the window's workspace without switching workspaces or moving the person's keyboard (never refused for `typing`) |
| `close_window(window)` | Sends the window `xdg_toplevel.close`, as Super+W does. The app may ask the person first, or refuse. Before version 3, answered `done` once asked. From version 3, Fulcrum watches the window for up to one and a half seconds (`CLOSE_WAIT`) and answers `closed` when it goes, `still_open` with a dialog's ID when the app maps a window whose parent is this one, or `still_open` with no dialog when the time runs out: the app may then be asking something inside the window, such as whether to save |
| `starting_app` (version 2) | Says a thread is about to start an app. For twenty seconds after (`STARTING_APP_HOLD`), a window of the person's apps with no parent that maps while the person types does not take their keyboard: it opens beneath the window their keys go to, which stays raised, and wants attention. A window that maps once they have stopped typing takes the keyboard, as any new window does. Nor does a window of a thread's app follow the person from one they are using in that time. Answered `done`, locked or not, since it changes no window |

**What no request reaches.** The shell's windows, the Agent's surface among
them, are never listed, and a request that names one, or any ID that is no
app's window, is refused `not_found`. The bar, an ask, and the lock screen are
not windows. While the desktop is locked every request is refused `locked`,
`list` too. Arranging needs no share: it uses nothing a window holds. A window
a thread moves or shows onto a display that thread has the use of, on the
workspace the share is pinned to, is under that use share, as any window there
is.

**What counts as the person typing.** The person is typing while a key from
their own keyboard that went to a window or a shell layer, such as the
Agent's surface or the launcher, is down, and for five seconds
(`TYPING_QUIET`) after the last such key went down or came up. Keys Fulcrum
keeps for itself do not count: Super and every chord with it, the confirm
chord, and the media keys. Nor does the pointer, nor anything from the
Agent's pointer or a thread's virtual keyboard. While the person types, a
thread's request that would change where their keys go is refused `typing`,
with the message "the person is typing, and this would move their keyboard".
That is `focus_window` on a window without the keyboard, `show_workspace` of
another workspace while a window has the keyboard, `move_window` of the
window with the keyboard, and `close_window` of any window, since the app may
answer a close with a window of its own that takes the keyboard. It is never
`activate_window`, whose token is the person's own launch. While the
launcher, the Agent's surface, or an ask holds the keyboard, the window the
keys go back to when it lets go counts as having it. A request that leaves
the keyboard where it is goes ahead. The person's own call, on the person's
actions socket from outside Lever's control group, is their own hand and is
never refused for typing.

**An app a thread starts.** `crowbar apps start` called by a thread runs the
app on the thread's own socket, so its windows open in the thread's Agent's
workspace and never take the person's keyboard, unless one answers the
person's launch or the person opens one from a window they are using
(`src/activation.rs`). With `for: "person"`, it
goes through Base's launcher onto the person's socket instead. Either way,
`crowbar` sends `starting_app` first, so a window of the person's that comes
of it, the one the person asked for or one an app hands to a copy of itself
already running, leaves the person's keys where they are while they type. Fulcrum cannot tell which of the person's new windows came of the
start, so for the hold every one that maps while the person types is held
alike.

## Layout

| Path | Contents |
| --- | --- |
| `wire/` | `fulcrum-wire`: `codec.rs` (the wire format), `socket.rs` (one end of a connection), `client.rs` (the client's end of a session: connecting, its objects' IDs, and the registry), and `protocol/` (generated; do not edit) |
| `codegen/` | `fulcrum-codegen`: writes `wire/src/protocol/` from `protocols/`. A development tool, never part of Base |
| `protocols/` | The protocol XML Fulcrum speaks, each file with its own license. [Where each came from](protocols/README.md) |
| `src/main.rs`, `src/lib.rs` | The program `crowbar-compositor`, which reads the flags and starts a backend, and the library it and the tests are built on |
| `src/event_loop.rs` | One thread on `epoll`, with timers in the loop and a waker for other threads |
| `src/state/` | The compositor as one struct, `State`: `mod.rs` (everything it keeps, the backend it draws through, its timers, and its queue of redraws), `questions.rs` (the plain questions every module asks of it: whose a surface is, where a window is, whether the session is locked), `placement.rs` (where a window may go), `events.rs` (events to the shell, and what the unlock authority is asked and has told: which windows only the person uses), and `seat.rs`, `ask.rs`, and `agent_input.rs` (what the modules outside the seat, the asks, and the Agent's input ask of each) |
| `src/model/` | What each part keeps: its types and constants, in a file named for the part (`surface.rs` for `src/surface/`, `shares.rs` for `src/shares/`), with `ids.rs` for the IDs the parts name each other's things by and `limits.rs` for the number each limit is |
| `src/dispatch/` | How each request reaches the code that carries it out: `turn.rs` (one turn of the loop: what is ready is read, and what is queued is sent), `mod.rs` (a request checked, decoded, and handed to its protocol's code), `registry.rs` (`wl_registry.bind`), `agent_ops.rs` (requests on `crowbar_agent_ops_v1`), and `wlr_toplevels.rs` (requests on `zwlr_foreign_toplevel_handle_v1`) |
| `src/connections.rs` | Every way a client can connect: the shell's socket, the apps' socket, Lever's Wayland manager socket, the person's actions socket, the recorder's socket, and per-thread Wayland sockets |
| `src/identity.rs` | Who a client is: the shell, an app, Lever's manager connection, a client on a thread's socket, a caller on the person's actions socket, or the person's screen recorder |
| `src/policy.rs` | The one place that says which client is offered which global |
| `src/client.rs` | One connected client: its connection, who it is, and its objects |
| `src/globals.rs` | Globals and the registry |
| `src/thread_sockets.rs` | Per-thread Wayland sockets managed by Lever via `crowbar_agent_manager_v1` |
| `src/trees/` | Window trees (#530, #544, #1675) in `mod.rs` (nodes, bounds and order), `app.rs` (an app's tree with its surface commit), `bridge.rs` (Lever's bridge and each tree and change it gives), `agent/mod.rs` (reads, watches and waits under a thread's shares) and `agent/acts.rs` (live command and control checks and delivery) |
| `src/window_actions.rs` | `crowbar_windows_v1`: the actions on windows and workspaces for a thread and for the person's `crowbar`, the shell's surfaces out of reach, the lock, the note of the person typing, and the hold a thread's `starting_app` puts on the keyboard |
| `src/agent_context.rs` | `crowbar_agent_context_v1`: the desktop context, sent whole on bind and on `refresh`, and as changes after |
| `src/agent_ops/` | `crowbar_agent_ops_v1` on a thread's socket: `ops.rs` (each op's `crowbar_agent_op_v1` object, and how many may wait), `clipboard.rs` (descriptor-streamed clipboard and selection reads), and `events.rs` (the `share_take` event) |
| `src/agent_answers.rs` | What an op of the Agent's hears back, `done` or `refused`, and `stop` to every thread's socket |
| `src/agent_input/` | The Agent's pointer, keyboard, and clipboard, one of each for a thread: `ops.rs` (each input op), `pacing.rs` (the glide, the pace of typing, and the waits), `wire_delivery.rs` (the events an app hears, and the keys a chord names), `ownership.rs` (one thread to a window, and what its Agent holds), `lifecycle.rs` (the stop and the resume, the lock, YOLO mode, and a share, thread, window, or display that goes), and `drag_icons.rs` (the icon of an Agent's drag) |
| `src/human_holds.rs` | The person's holds on the Agent's hands: the apps they stepped in to, the quiet period after, and the `hold` events |
| `src/wire_focus.rs` | Who a client's keyboard, pointer, and selections are with on the wire: the person, or a thread's Agent |
| `src/capture/` | `ext_foreign_toplevel_list_v1`, `ext_image_capture_source_v1`, and `ext_image_copy_capture_v1` for a thread, held to its shares, and for the person's recorder: `protocol.rs` (the requests), `recorder.rs` (regions, and telling the recorder of the lock), `source.rs` (what each may see, and a source's size), `frame.rs` (a frame captured, the pace, and when a session is a stream), `render.rs` (the scene a capture draws), and `reconcile.rs` (lists and sessions kept in step with the windows, the displays, and the shares) |
| `src/virtual_input/` | A thread's `zwp_virtual_keyboard_v1` and `zwlr_virtual_pointer_v1`, run through the Agent's pointer's ops: `mod.rs` (a keymap read), `protocol.rs` (the requests), and `queue.rs` (each thread's events, run in the order sent) |
| `src/wlr_toplevels.rs` | A thread's `zwlr_foreign_toplevel_manager_v1`, whose `activate` gives the Agent's keyboard |
| `src/surface/` | Surfaces, regions, and subsurfaces: `mod.rs` (pending state, and a surface's tree drawn), `commit.rs` (double-buffered state and held commits), `subsurface.rs` (a subsurface's place and stacking), and `destroy.rs` |
| `src/shm.rs` | Pools and buffers in a client's shared memory |
| `src/image.rs`, `src/geometry.rs` | The CPU renderer, rectangles, and regions |
| `src/limits.rs` | What one client may make the compositor hold, and the reserve kept for the shell |
| `src/xdg.rs`, `src/windows.rs`, `src/mapping.rs` | xdg-shell; the order windows are stacked in, where each is, and what each output shows; and where a window goes when it maps, and who is told when it maps and unmaps |
| `src/hit.rs` | What is under a point: the surface under the pointer, and the topmost window on a workspace |
| `src/layer.rs` | The shell's layer surfaces and the room they reserve |
| `src/agent.rs` | The summon gesture, and what Fulcrum keeps for the Agent's surface |
| `src/agent_workspaces.rs` | A thread's own windows and its Agent's workspace: its size and place, the person's visit, and moving a window to the person's workspace and back |
| `src/shares/` | Thread-scoped Shares and Allowances (`clipboard`, `desktop_sound`, `window`, `display`, `use_window`, `use_display`) and human-input verification, which `src/model/shares.rs` keeps: `outlines.rs` holds the note of real human input on the Agent's surface, the check that a thread may use a window, the outline drawn around what is captured, and the shares that end with a window, a display, the lock, or Lever's connection. `recordings.rs` decides what the recorder may record for a thread, and gives and redeems the tickets |
| `src/cursor.rs` | The pointer's image |
| `src/cursor_shape.rs` | Cursor shapes a client names |
| `src/model/cursor.rs` | The separate desktop and protected cursor caches and the redraw serial |
| `src/xcursor.rs` | The startup XCursor theme and the images cached for each shape and scale |
| `src/xcursor/bundled.rs` | Scaled images and hotspots from the bundled cursor masks |
| `src/seat/` | The keyboard and the pointer, and who has them: `mod.rs` (`wl_seat`, `wl_keyboard`, and `wl_pointer`), `pointer/gestures.rs` (touchpad pinch and swipe), `keyboard.rs` (which surface has the keyboard, and which had it before), and `pointer.rs` (what is under the pointer, and the surface a button holds it to) |
| `src/input/` | The person's keys, pointer, and buttons as a backend reads them: `keys.rs` (each key, and the compositor's Super chords) and `pointer.rs` (motion, buttons, and the wheel) |
| `src/workspaces.rs` | The nine workspaces |
| `src/modes.rs` | Maximized, fullscreen, and snapped windows |
| `src/minimize.rs` | Minimizing and restoring windows, parent/child families, output refit on restore, and hidden-prompt auto-restore |
| `src/grabs.rs` | Moving and resizing windows with the pointer |
| `src/control/`, `src/frames.rs`, `src/json.rs` | The shell's control channel and the unlock authority's socket (`mod.rs` for the two sockets and what the shell is told, `requests.rs` for each request and its reply, `shares.rs` for the requests that grant, bind, revoke, and list shares), the framing of both channels, and the flat JSON a request is |
| `src/ask/`, `src/text.rs` | Fulcrum's asks and its identity check (`identity_check.rs`, `render/identity_check.rs`): `socket.rs` (the root helper's ask socket), `render.rs` (self-rendered ask cards), `look.rs` (system palettes and type), `input.rs` (the confirm chord, the buttons, and scrolling), `lifecycle.rs` (which ask shows, the 500 ms dwell, and what resets it), `authority.rs` (YOLO mode and a thread's root allowance, each through an ask of Fulcrum's own, and YOLO mode's record, its keeper on the ask socket, and its deadline), and `cosmic-text` shaping from root-owned system fonts |
| `src/data_device.rs` | Data sources and offers, and the clipboard the shell and the apps share |
| `src/selection.rs` | The clipboard and the primary selection on the wire: offering a source to a client, sending it, and cancelling it |
| `src/clipboard.rs` | The clipboard history, kept for the shell alone |
| `src/drag.rs` | Drag targets, action negotiation, drop, and cancellation |
| `src/primary_selection.rs` | The primary selection, under the clipboard's rules |
| `src/viewporter.rs` | `wp_viewporter`: a surface's crop and scale |
| `src/fractional_scale.rs` | The scale a surface should draw at |
| `src/output.rs` | Each display the desktop is shown on, and its `wl_output` global |
| `src/layout.rs` | The layout of displays, kept by each monitor's identity |
| `src/default_scale.rs` | The scale a display the layout does not name starts at, from its density |
| `src/edid.rs` | A monitor's identity, from its EDID |
| `src/lock.rs` | The locked session: the lock screen alone, and the idle timer |
| `src/idle_art.rs` | The launcher's private idle invitation and withdrawal |
| `src/idle_inhibit.rs` | Surfaces that keep their outputs from going idle while shown |
| `src/activation.rs` | The window that answers the person's launch, and the token that names it |
| `src/xdg_foreign.rs` | Windows one client exports and another makes its dialogs' parent |
| `src/redraw.rs`, `src/draws.rs` | Drawing only on change, and the draws that are due, run once a turn, with the wait after each. A surface that is unmapped has its waiting frame callbacks answered at once, since no draw will, and a client whose driver waits for one would hang when it shows again |
| `src/explicit_sync.rs` | Commits that wait for their explicit acquire point or implicit dma-buf read fence, and release points |
| `src/presentation.rs` | When each commit's content was shown |
| `src/screencopy.rs` | Version 1 of wlr-screencopy, for the shell and the person's apps |
| `src/evidence.rs` | The line it logs for the checks that run it: commits by window and layer, and frames drawn |
| `src/dmabuf.rs` | linux-dmabuf: feedback, params, and buffers made from dma-bufs |
| `src/scene.rs` | What an output shows, back to front, for either renderer, frames included |
| `src/render.rs` | The GLES renderer's compositor half: a texture for each surface, kept until its content changes, and a scene drawn inside its damage |
| `src/damage.rs` | What changed on an output from one frame to the next, and what a buffer of a given age must draw |
| `src/backend/` | Where frames go: `tty/` (a virtual terminal: `mod.rs`, with `cards.rs` for the choice of graphics card, `drm.rs` for mode setting, `mirror.rs` and `scanout.rs` for copies on other cards and `input.rs` for libinput and the backend's own chords), `session.rs` (Fulcrum's client of seatd), `uevent.rs` (hotplug from netlink), `nested.rs` (a window on a host session), `headless.rs` (the tests), and `vblank.rs` (`test-support` only: a simulated periodic vertical blank with no rendering) |
| `sys/` | `fulcrum-sys`: the only crate with `unsafe` code. Every binding to the kernel and to C goes here: `dl.rs` (libraries loaded at run time), `gles/` (EGL and GLES: the context, textures, targets, draws, and native EGL fences), `gbm.rs`, `dmabuf.rs` (telling a dma-buf from other files, reading one with the CPU, and exporting, merging, and polling sync files), `syncobj.rs` (DRM timelines), `drm.rs` (mode setting, dumb buffers, and framebuffers, by ioctl), `libinput.rs`, `xkb.rs` (libxkbcommon), and `shm.rs` (copying client pixel rows) |
| `src/log.rs` | One line per event to standard error, at the level `FULCRUM_LOG` sets |
| `src/timing.rs` | Periodic 5 s `timing_us` debug summary (at `FULCRUM_LOG=debug`) reporting count, p50, p95, and max for loop turns, draws, GPU frame submission (`gpu_draw_incl_finish`), `glFinish` fallback (`gl_finish`), post-flush GPU fence wait (`gpu_fence_wait`), KMS commits, flip lateness and intervals, shared-memory copies, and input-to-flush latency; writes nothing while still |
| `probe/` | `crowbar-probe`: test clients, apps that copy, paste, drag, and drop (`probe/src/apps.rs`), and the `latency frames|input` protocol latency probe (`probe/src/latency.rs`, timing frame callbacks and key presses via `wp_presentation`, with `input` printing `ready` to stderr once keyboard focus arrives). Base builds it with Fulcrum, and installs it only in an image built with the lab account, for the lab's checks; a person's image has none |
| `tests/` | Tests that run the compositor in-process against real client connections. The files in `suite/` are the modules of one test binary, `suite/main.rs`, and their tests run side by side in one process; a file directly in `tests/` is a binary of its own, for a test that needs the process to itself. `suite/table.rs`, `suite/connections.rs`, `suite/attacks.rs`, and `descriptors.rs` are ported from the baseline; `suite/protocol.rs` covers what the compositor refuses; `suite/surfaces.rs` checks pixels, held commits, and the shared-memory attacks; `exhaustion.rs` checks the limits on each client; `suite/redraw.rs` is the baseline's, ported; `suite/windows.rs` covers xdg-shell; `suite/layers.rs` covers layer shell; `suite/keyboard.rs` covers who gets the keys, and `suite/focus.rs` which new window takes them; `suite/seat.rs` covers the pointer and activation; `suite/cursor.rs` and `suite/cursor_shape.rs` cover the pointer's image; `suite/outputs.rs` covers outputs that change size; `suite/data_device.rs`, `suite/primary_selection.rs`, and `suite/viewporter.rs` cover those protocols; `suite/nested.rs` runs Fulcrum nested in Fulcrum; `suite/workspaces.rs` and `suite/control.rs` cover the workspaces and the shell's control channel, with its framing; `suite/summon.rs` covers the summon gesture and the Agent's surface; `suite/agent_socket.rs`, `suite/agent_input.rs`, and `suite/agent_ops.rs` cover `crowbar_agent_v1` desktop context, descriptor-streamed clipboard reads, and per-thread input ops (including non-Lever thread clients); `suite/window_actions.rs` covers `crowbar_windows_v1`: who is offered it, each action, the refusal while the person types, the shell's surfaces out of reach, a locked desktop, a window moved onto a used display, and a thread's process on the person's actions socket; `suite/agent_workspaces.rs` covers a thread's own windows: placed in its Agent's workspace without the person's keyboard, seen and used by that thread alone with no share, going on while locked, the person's visit and stepping in there, moving a window beside the person's and back, the workspace going with its last window, and no display at all; `suite/thread_capture.rs` covers per-thread Wayland sockets, `ext_foreign_toplevel_list_v1`, and `ext_image_copy_capture_v1`; `suite/modes.rs` covers maximized, fullscreen, and snapped windows and their frames; `suite/minimize.rs` covers minimizing and restoring windows, families, chords, Wayland states, hidden-prompt auto-restore, off-screen Agent continuity, `crowbar_windows_v1` v4, and `crowbar_agent_context_v1` v2; `suite/grabs.rs` covers moving and resizing; `suite/gles.rs` draws each scene with both renderers and compares them; `suite/scale.rs` covers outputs at other scales; `suite/layout.rs` covers the layout of displays and the scale a display starts at; `suite/dmabuf.rs` covers linux-dmabuf; `suite/idle_inhibit.rs` covers idle inhibit; `suite/xdg_foreign.rs` covers dialogs whose parent is another client's window; `suite/activation.rs` covers the window that answers the person's launch, and the tokens that bring none; `suite/lock.rs` covers the locked session; `suite/ask.rs` covers self-rendered asks, palette stability, root-helper peer checks, 500 ms dwell, a long act answered without scrolling, input-source rejection (through the Agent's own input ops too), lock/cover/output resets, held keys and buttons, the refusal with no trusted font, capture exclusion, and a thread's ask: placed over the Agent's surface alone, told to the shell for the mark, taking input only there, waiting behind the person's own ask and through the surface going and the root helper's side restarting, and refused by a Stop; `suite/gpu_import.rs` covers dma-bufs the GPU draws where they are; `suite/damage.rs` holds each frame drawn where it changed beside the frame drawn whole; `suite/probe_apps.rs` runs the probe's apps as the desktop check does; `suite/vblank_timeline.rs` covers the simulated-blank backend, the latency probe, the debug timing summary, and the ignored 60 Hz refresh-timeline benchmark (`vblank_timeline`); `shell_outputs.rs` runs the real shell while its only output goes away and comes back, unlocked and locked, when `CROWBAR_SHELL` names its binary; `suite/linked.rs` reads the built binary for what it links; `suite/dependencies.rs` fails if a crate [the plan](docs/PLAN.md) rules out enters `Cargo.lock`; `fixtures/` holds the written contract of each of Fulcrum's channels, which the tests at both ends of a channel read: [`settings-bridge/`](tests/fixtures/settings-bridge/README.md), [`shell-control/`](tests/fixtures/shell-control/README.md), [`root-helper-ask/`](tests/fixtures/root-helper-ask/README.md), [`unlock-authority/`](tests/fixtures/unlock-authority/README.md), [`frames/`](tests/fixtures/frames/README.md), and [`thread-cgroup/`](tests/fixtures/thread-cgroup/README.md); `suite/contract_shell.rs`, `suite/contract_ask.rs`, `suite/contract_unlock.rs`, and `suite/contract_cgroup.rs` hold Fulcrum to them, beside the tests in `src/control/requests.rs` and `src/frames.rs` |
| `docs/` | [The plan](docs/PLAN.md), [picking up the work](docs/picking-up.md), [how to run Fulcrum on real hardware](docs/hardware-runs.md), and dated records of what was run |

Only `sys/` may hold `unsafe` code. Every other crate forbids it.

## Run

All four flags are required. There is no default for any of them. On a
virtual terminal, with seatd running and the compositor's user in its group:

```sh
crowbar-compositor \
    --shell-socket /run/crowbar/compositor-shell/wayland --shell-uid 1001 \
    --apps-socket /run/crowbar-apps/wayland-0 --apps-uid 1003
```

Every app connects at the apps' socket, and the compositor accepts a peer
there only if the kernel reports the person's user ID. Base makes its
directory, which only the compositor and the person's group can enter, and
links the socket into the person's `XDG_RUNTIME_DIR` as `wayland-0`, so any
Wayland app finds it.

`--shell-control-socket PATH` adds [the shell's control
channel](#the-control-channel), from the shell's user ID.
`--agent-wayland-socket PATH` adds Lever's Wayland manager socket for
[the Agent's Wayland wire](#the-agents-wayland-wire), from the person's user
ID (`--apps-uid`).
`--root-helper-socket PATH` with `--root-helper-uid UID` (`0` in Base; the two
come together) adds [the root helper's ask socket](#the-root-helpers-ask-socket).
`--person-actions-socket PATH` adds the person's actions socket, from the
person's user ID, and `--thread-cgroups PATH` says where Lever's threads'
control groups are, inside Lever's own ([the actions on windows and
workspaces](#the-actions-on-windows-and-workspaces)).

For development, a build with the nested feature runs in a window on the
session it is started from:

```sh
cargo run --features nested -- --backend nested \
    --shell-socket /tmp/fulcrum/shell --shell-uid "$(id -u)" \
    --apps-socket /tmp/fulcrum/apps --apps-uid "$(id -u)"
```

Then run apps at the apps' socket. `crowbar-probe` is built here, in
`probe/`, and is no part of the desktop:

```sh
WAYLAND_DISPLAY=/tmp/fulcrum/apps foot
WAYLAND_DISPLAY=/tmp/fulcrum/apps cargo run -p crowbar-probe -- globals
```

## Build and test

The keyboard links libxkbcommon, whose tests need the keymaps of
xkeyboard-config, and the TTY backend links libinput (Arch: `libxkbcommon
libinput`; Debian and Ubuntu: `libxkbcommon-dev xkb-data libinput-dev`; Void:
`libxkbcommon-devel libinput-devel`).

```sh
cargo test --locked
cargo test --locked --features nested
cargo clippy --all-targets --locked -- -D warnings
cargo clippy --all-targets --features nested --locked -- -D warnings
cargo fmt --all --check
```

To exercise a private Void pair, use a fresh private trial folder outside
Git. Set `CROWBAR_IDLE_TRIAL` to its absolute path in two terminals. Use
[Base's verification and installation](../base/README.md#murmuration-idle-art)
to prepare an `edition` directory there owned by the test user. Save a
Balanced preference with `HOME="$CROWBAR_IDLE_TRIAL" crowbar idle-art set --profile balanced`.
Start the launcher peer from the repository root with
`cargo test --locked -p crowbar-launcher nested_idle_visit -- --ignored`.
Once the trial folder contains the `idle` socket, run
`CROWBAR_IDLE_OUTPUTS=60 cargo test --locked --test suite private_fjord_playback -- --ignored --nocapture`
from this directory. Repeat in fresh folders with `120` and `60+60`. The
test checks changing pictures on each simulated output and Escape dismissal.
The draw count and the player's private `player.log` measure this setup
only. Keep the log, the weather state and the pair private.

What only the tests use of the compositor's library is behind its
`test-support` feature. The tests turn it on through the package's
dev-dependency on itself, and Base builds without it.

The tests in `tests/suite/` are one binary, so that Cargo links them once.
A new file there takes a `mod` line in `tests/suite/main.rs`, and its tests
must not change what the process shares: the environment, the working
directory, or a resource limit. To run one file's tests, name its module:

```sh
cargo test --locked --test suite table::
```

A test that needs what the machine lacks, such as a render node, a GPU, or
EGL, passes and prints a line that starts `skipped: ` and says what was
missing (`fulcrum_sys::skip`). The line passes libtest's capture, and CI's
Compositor job ends by counting them. The GLES tests draw with Mesa's
software renderer where there is no GPU, so where it is installed, as on CI,
set `FULCRUM_REQUIRE_EGL=1` and a test that finds no EGL fails instead.

After changing a file in `protocols/`, regenerate the protocol code. A test
fails while the committed code differs from what the XML generates:

```sh
cargo run -p fulcrum-codegen
```

`wire/tests/protocol.rs` checks every message of every protocol. Each valid
message must survive a typed read and write unchanged. Random bodies,
truncations, and byte streams must never panic it, and a truncated message
with arguments must be refused.

## Where it came from

Fulcrum began in CrowbarOS's `compositor/` directory. On November 17, 2026,
it moved to a repository of its own,
`crowbaros/fulcrum`, starting from commit
[`30fadd8`](https://github.com/crowbaros/crowbaros/tree/30fadd8e88fbeb9991eb340f5dee27998b02c9fe/compositor),
with the seven commits that touched it (tag `import/crowbaros-30fadd8`). The
[Milestone 0 record](docs/independent-build-2026-11-17.md) shows CrowbarOS
building it as a pinned commit. The baseline's code left `main` when this
rewrite began, and it is at commit `d11400f`.

On November 18, 2026, Fulcrum came back to CrowbarOS's `compositor/`.
It came as the tree of its `main` at `15322b2`, in one commit. The old
repository, `crowbaros/fulcrum`, is archived and keeps the 64 commits before
that. The numbers of its pull requests
in these docs, such as #41, are its own, not CrowbarOS's.

Code adapted from an MIT-licensed project keeps its attribution, in a
`LICENSE-*.txt` file beside Fulcrum's own [`LICENSE`](LICENSE). Code under GPL-3.0 is read
for ideas, and none of it is copied.
