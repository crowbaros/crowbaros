# Architecture

CrowbarOS is a set of separate programs on Base that talk over Unix sockets.
Each runs as one of five accounts, and every listener checks which account
is at the other end.
The shape, in the terms the rest of this guide uses:

- **Layered services over shared contracts.** A contract is what two programs
  say to one another on a socket. Each contract is written once, in a crate
  both ends link, or in files both ends are tested against. The crates sit in
  layers, and a crate depends only on the layers below it.
- **One action layer.** An act on the machine is written once, as an action in
  `crowbar-actions`. The person's apps, the `crowbar` command, and the Agent
  call the same one.
- **A root helper apart from everything else.** One program acts as root. It
  links none of the desktop's other contracts, and on the desktop it acts only
  on Fulcrum's word, but for the person's own change of time zone.
- **Ports at the edges, and nowhere else.** A port is an interface one crate
  defines and another implements. The vendor-app installer and theme
  archive reader implement ports in `crowbar-actions`. Lever's harness
  adapters share one interface. Fulcrum uses ports for its backends.
  Everything else calls what it needs directly.
- **One loop over one struct, inside Fulcrum and inside Lever.** Each of the
  two runs one event loop on one thread, over one struct that holds all it
  keeps. A part owns its own state, does its own work, and returns what should
  happen next. A step above the parts acts on it.

The sections below say what runs and how the programs talk, what CrowbarOS
trusts, where an act on the machine is written, how the crates are layered,
how Fulcrum and Lever are built inside, the patterns a change should follow,
the choices that cost something, and the checks that hold all of it. Terms are
in the [glossary](../GLOSSARY.md), and the [vision](VISION.md) says what
CrowbarOS is for.

## The programs and how they talk

### Who starts whom

runit starts the desktop's services, each from a script in
[`base/desktop/`](../base/desktop/) that
[`base/host/image.sh`](../base/host/image.sh) installs. No service starts
another. Base installs the programs [`base/image.py`](../base/image.py) lists
in `PROGRAMS`.

| Program | Started by | Runs as |
| --- | --- | --- |
| Fulcrum, `crowbar-compositor` | runit, on a virtual terminal of its own (`compositor-run`) | `crowbar-compositor` |
| The shell, `crowbaros-shell` | runit starts `crowbar-shell-connect`, which connects to Fulcrum's two sockets for the shell and becomes the shell (`shell-run`) | `crowbar-shell` |
| The launcher service, `crowbar-launcher` | runit. It binds the shell's socket as root, then becomes the person (`launcher-run`) | The person's account |
| The person's session bus and accessibility bus | The launcher service, before it serves, and again whenever one ends, in a control group that root keeps, `/crowbar-bus` | The person's account |
| Apps | The launcher service, when the shell asks or `crowbar apps start` does | The person's account |
| The notification service, `crowbar-notify`, and the portal backend, `crowbar-portal` | The session bus, the first time each one's name is asked for, in the bus's control group, as all it starts is | The person's account |
| Lever, `crowbar-lever` | runit, in the launcher's environment for apps and in a control group of its own (`lever-run`) | The person's account |
| Transfer, `crowbar-transfer` | runit, in the launcher's environment for apps ([`transfer-run`](../base/desktop/transfer-run)) | The person's account |
| The recorder, `crowbar-recorder` | runit, in the launcher's environment for apps ([`recorder-run`](../base/desktop/recorder-run)) | The person's account |
| The update check, `crowbar-vendor-updates` | runit, in the launcher's environment for apps ([`vendor-updates-run`](../base/desktop/vendor-updates-run)). It runs the `crowbar` command's `software check` every 6 hours, and takes out of what is ready each update another program made | The person's account |
| The zone suggestions, `crowbar-zone-suggestions` | runit, in the launcher's environment for apps ([`zone-suggestions-run`](../base/desktop/zone-suggestions-run)). It looks up the time zone of each new network once and offers it in a notification | The person's account |
| Remote access, [`crowbar-remote`](../lever/remote/README.md) | runit for local control, network off by default ([`remote-run`](../base/desktop/remote-run)) | The person's account |
| A harness | Lever, one process for each thread that needs one, in that thread's control group | The person's account |
| Lever's tool bridge, `crowbar-lever mcp-bridge` | A harness, as the server of the Agent's tools | The person's account |
| A shared MCP server, `crowbar-lever mcp-server` | A harness, for each server the person shares with it. Lever can also check the server for Studio Settings | The person's account |
| The `crowbar` command | The person at a terminal, Lever for a thread's action, or the update check | The person's account |
| The Agent's terminal client, `crowbar-agent` | The person at a terminal | The person's account |
| The root helper, `crowbar-root-helper` | runit (`root-helper-run`) | root |
| The unlock helper, `crowbar-unlock` | runit (`unlock-run`), and zzz's suspend hook to lock | root |
| The identity service, `crowbar-identity` | runit (`identity-run`) | `crowbar-identity` |
| `crowbar-ctrl-alt-del` | runit (`ctrl-alt-del-run`) | root |
| PipeWire | runit (`pipewire-run`) | The person's account |
| chrony, `chronyd` | runit, with Void's own service and its default pool | root, then its own account, `chrony` |
| The service report | runit (`monitor-status-run`), which writes `sv status` to a file every five seconds | root |
| The apps' output, `crowbar-apps` | runit (`apps-run`), which links `/run/crowbar-apps-output` to its own output, the pipe runsv keeps for its svlogd, and then waits | The person's account |

`crowbar-root-helper`, `crowbar-unlock`, `crowbar-ctrl-alt-del`,
`crowbar-shell-connect`, `crowbar-snapshots`, `crowbar-boot-kernel`, and
`crowbar-log-limit`, which every desktop service's log service runs before
svlogd, are one binary,
`crowbar-helpers`, which takes the helper from the name it runs by
([`base/helpers/`](../base/helpers/README.md)). The launcher service is a
program of its own ([`base/launcher/`](../base/launcher/README.md)).
`crowbar-probe` and `crowbar-tree-driver` are the lab's programs
(`LAB_PROGRAMS`), installed only in an image built with the lab account.

```mermaid
flowchart TD
    runit["runit"]
    fulcrum["Fulcrum"]
    connect["crowbar-shell-connect"]
    shell["The shell"]
    launcher["Launcher service"]
    lever["Lever"]
    roothelper["Root helper"]
    unlock["Unlock helper"]
    identity["Identity service"]
    cad["crowbar-ctrl-alt-del"]
    bus["Session bus"]
    apps["Apps"]
    notify["Notification service"]
    portal["Portal backend"]
    harness["A thread's harness"]
    bridge["Lever's tool bridge"]
    crowbar["crowbar command"]

    runit --> fulcrum
    runit --> connect
    connect -->|"becomes"| shell
    runit --> launcher
    runit --> lever
    runit --> roothelper
    runit --> unlock
    runit --> identity
    runit --> cad
    launcher --> bus
    launcher --> apps
    bus --> notify
    bus --> portal
    lever --> harness
    lever --> crowbar
    harness --> bridge
```

The desktop file chooser runs on the person's session bus. For an ordinary
Open or single-file Save request, including Attach in the drawer,
`crowbar-portal` starts one Files picker and exchanges
`crowbar_protocol::picker` messages over its
standard input and output. The launcher still handles the drawer's access
to the selected files. Files imports a Wayland parent's handle through
`xdg-foreign` for the life of the dialog. For a save, Files checks the
destination and asks before replacing a file. Only the calling app writes
the document. GTK handles multiple-file saves, `current_file`, nonmodal
dialogs, other parent types, filters and extra choices.

### A window's tree of controls

Every app can give Fulcrum the visible controls of its own window through
[`crowbar_app_tree_v1`](../compositor/protocols/crowbar-app-tree-v1.xml).
Our copy of GPUI sends an AccessKit tree and then its changes just before
presenting each frame on the same Wayland connection. Fulcrum bounds the
tree and makes it current with that surface's commit, before answering a
wait for a draw. Places are logical coordinates inside the window frame.

Without the protocol GPUI uses the accessibility bus. For a window whose app
gives no tree, Fulcrum asks [Lever's
bridge](../lever/README.md#the-tree-of-a-windows-controls) for one from the bus.
The app's first committed tree ends any watch on that window. A thread reads one
tree through `crowbar_agent_ops_v1.read_tree`. Fulcrum checks the same
ownership, shares and lock on both paths. A layer of the shell's is no window,
so no share gives a thread its controls.

An app or the bridge can offer acts with a tree. Fulcrum gives readers an
opaque revision for that offer. A thread can send `act_on_tree` with the
revision and either an exact command name or one act on a numbered control.
Fulcrum checks the window for use, moves the Agent's pointer to the center
of the control or window, then checks the live window, program, permission,
point and offer again. The person's input and Stop take priority throughout.
A new offer invalidates the old revision. Reading a tree grants no use.

Only the object that offered the tree receives the act. GPUI checks the
presented frame and dispatches through the window's own command or
accessibility handlers. For an accessibility bus control, Lever first
locates the exact live frame, control and toolkit act. Fulcrum checks use
again before it tells Lever to proceed. Lever rechecks the target and asks
that object to take the act once. A timeout leaves the outcome uncertain.
The caller checks the result before trying again.

A clipboard or primary selection write belongs to the input that requested
it. GPUI carries that serial through a tree act and through image encoding.
Fulcrum routes the write to that thread. After a tree act, it refuses
ambiguous writes and writes with an obsolete serial. An accessibility
bridge cannot carry the serial through the app. Fulcrum reserves that
connection through the act and for 400 ms after a definite reply, or for
up to three seconds after cancellation or an uncertain result. During
that time even fresh input from the person can leave copy or paste
unavailable. When the interval ends, Fulcrum restores the selections for
the current holder. GPUI marks each live source
with a private MIME type. Only its own connection can see or request the
marker. Other connections receive the ordinary formats.

### Window frames

Fulcrum owns the titlebar and resize edges of ordinary windows. It offers
version 1 of both `zxdg_decoration_manager_v1` and
`org_kde_kwin_server_decoration_manager` on the app, shell and thread
sockets. Both default to server-side decoration. A window that never
negotiates gets the same frame. A KDE decoration can request a client
titlebar or no titlebar and release the request to restore Fulcrum's bar.
An active XDG decoration takes precedence and uses Fulcrum's bar.
Fullscreen, popups and shell layers have no titlebar. The client geometry,
input coordinates, window captures and accessibility tree describe the app
inside the frame. Fulcrum derives the bar, controls and built-in symbols
from the desktop canvas. On its control channel the shell asks for
[`frame_capabilities`](../compositor/tests/fixtures/shell-control/README.md#window-frames)
and remembers the reply for that connection. It sends the three colors
and bounded frame measurements together in `set_frame_style`. If Fulcrum
also advertises `icons`, the same message names the resolved symbol
treatment. A peer without that field uses Outline. If it advertises
`agent`, the message carries the palette's
[Agent color](../DESIGN.md#the-agents-color) too. A missing frame
capability or rejected update leaves the color-only `set_theme` path
available. The border, top corners and shadow affect drawing only.
Fulcrum keeps the titlebar height, resize targets and tile bounds fixed.

Fulcrum alone says whose a window is. It draws the Agent's ring and sign
from the thread it recorded when the window opened, or the thread of the
window a dialog belongs to. Neither the app nor the shell can set or clear
them on a window a thread opened. An app's own window gains or loses them
as the app makes it a dialog of a thread's window or stops. The ring wears
the shell's color, or a built-in one until the shell sends it. The sign
wears the ring's color, or the titlebar's own ink where that color would be
lost on the bar. Both appear on the person's display, in the shell's own
screencopy and in the person's recording of a display. Other apps' screencopy and every capture under a thread's shares
show the plain frame, and leave out the screenshot picker with the person's
own picture.

A frame can reach a display its app's surface is not on. When a frame
changes or moves, Fulcrum checks every display, and one that shows nothing
new draws nothing. A commit that leaves the frame alone draws only the
displays the app's surface is on.

The snapshot gives the shell the same answer as `agent`, for a window's
accessible name. What may be done with a window goes by its `thread`.

The [window symbol list](../compositor/tests/fixtures/app-ids/window-icons.json)
holds the shell and Fulcrum to the same names. The shell draws the
[shared SVGs](../libs/crowbar-ui/assets/icons/README.md). Fulcrum embeds
[16 px masks](../compositor/assets/README.md) made with that renderer.
The Agent keeps its own mark. Neither workspace depends on the other's
renderer. A treatment change updates built-in symbols in place.

When Fulcrum advertises `cursor`, the shell includes the resolved
cursor family and size in the same update. Settings can read the
negotiated capabilities on the settings bridge. A family names
[embedded artwork](../compositor/assets/README.md#cursors). No personal
file path or pixel data travels with the selection. The app can still
set its own cursor surface or hide its pointer. The lock screen and an
ask that owns the pointer keep a separate, fixed cursor. Recovery selects
Outline at 24 logical pixels.

The shell can supply a 16px launcher icon over the same channel. Fulcrum preserves
the supplied colors, decodes a fixed number of pixels and opens no path
the app or shell names.

Only the person’s pointer operates the frame. The Agent’s virtual pointer
and the app’s accessibility tree stop at the client boundary. The person
can use Super+M to minimize, Super+Up to maximize, Super+Down to restore,
Super+Left or Right to snap and Super+W to close. Lever’s window commands
let the Agent minimize, unminimize or close a window it can act on.

The shell draws the Agent's activity in the bar. It can also place a
floating mark over a fullscreen window. Fulcrum draws that mark and
routes pointer input to it only while its display shows a fullscreen
window. The bar takes over as soon as the window leaves fullscreen,
even if the shell still has the floating layer open.

When the launcher opens a drawer, the shell keeps the launcher until
the drawer has drawn and Fulcrum has handled its keyboard request.
On the same display, Fulcrum holds back the incoming drawer, its pointer
targets and its asks while the older launcher holds the keyboard.
Opening the launcher over a drawer already in view leaves that drawer
in place. The [layer names](../compositor/tests/fixtures/shell-layers/README.md)
are shared by the two workspaces.

The app keeps its own toolbar and answers the normal Wayland close request,
including any prompt to save. Fulcrum handles the frame buttons, movement,
floating resize and the split between snapped windows. A snapped window’s
assigned tile bounds its frame, clipped surface tree and desktop input
even if the app commits a larger buffer. Popups may cross the divider.
A resize starts in the frame or up to eight logical pixels beyond it
where the client has no input. The
[design system](../DESIGN.md#window-titlebar-and-controls) gives
the measurements.

### Terminal and browser shortcuts

On the unlocked desktop Fulcrum sends the shell a `terminal` event for
Super+Enter and a `browser` event for Super+Shift+Enter. The shell cannot
read the person's settings, so it asks the
[launcher service](../base/launcher/README.md) for `open_terminal` or
`open_browser` with the launch's token. The launcher service reads the
person's default apps and starts the terminal or a new browser window as
the person.

### Screenshot

On the unlocked desktop Fulcrum sends the shell a `screenshot` event for
a new capture or `edit_last_screenshot` for Shift+Print or Super+Shift+E.
The shell uses [`prepare_screenshot`](../compositor/tests/fixtures/shell-control/README.md)
to place the overlay on the pointer’s display. Its reply includes the
pointer and window bounds in output-local logical pixels. For a new capture
the shell freezes that output once. The guides, loupe, color sample and
final crop all use that frame’s native pixels.

Choosing what to capture and showing the result are parts of the shell
that any capture can host. The [picker](../apps/shell/src/picker.rs) takes
its modes, switches and words from its host and returns the part of the
display the person took. The
[result card](../apps/shell/src/result_card.rs) shows its host's thumbnail,
details and actions. Neither knows what is captured. Layers, undo history,
recent captures and pins stay in
[`screenshot`](../apps/shell/src/screenshot.rs), which alone offers Smart.

The preview stays on the capture display even if the pointer moves.
An empty recall inside the picker shows a message there. Standalone
messages use the `crowbaros-capture-status` layer on the pointer’s
current display, independent of any cancelled capture.

The shell keeps five editable captures in memory. Only an explicit output
action or quick capture exports a flattened picture. Locking clears the
recent captures and last region. Recall never opens a file.

The shell keeps pinned screenshots in memory on one transparent
`crowbaros-capture-pins` overlay per display. It stretches across that
display without reserving space. The shell draws and moves the cards
there, limiting the Wayland input region to the pictures and visible
controls. Fulcrum keeps this layer above windows on every workspace and
below the other overlays. It takes keyboard focus on demand. Closing a
card clears the input region before restoring the other cards’ targets.
Committing an empty region or closing the layer gives the keyboard back
to the previous visible window, even when a pending frame has to wait
for the GPU. The region has room for 255 cards and one strip
of controls within Fulcrum’s limit of 256 rectangles. Pins are part
of an ordinary screenshot. The shell unmaps them on lock and maps them
again on unlock.

### Screen recording

The [recorder](../base/recorder/README.md) makes one recording at a time,
as the person. It gets every picture from Fulcrum and writes the video.
The shell chooses what to record, counts down and shows the mark. The
`crowbar record` command starts and stops the same recorder, and so does
Lever [for a thread](#recording-for-a-thread).

Super+Print sends the shell `record_screen`. The shell hosts the
[picker](../apps/shell/src/picker.rs) with Region, Window and Display, counts
down and sends the recorder a target. A window goes by the ID that
`prepare_screenshot` gives beside its bounds. The shell holds a subscription
to the recorder, so the mark follows a recording started at a terminal and
clears when the recorder goes away.

Fulcrum decides what a recording holds. Its scene is what the display
shows, less the asks and the layers that the
[layer names](../compositor/tests/fixtures/shell-layers/README.md) call the
recording mark, the floating mark, its menu, the countdown, the preview of the
camera, notifications, the
capture and its notice. Screenshot's overlay is left out because the frozen
picture it shows can hold a notification card. A pinned screenshot stays in.
The bar's mark is a layer of its own over a space the bar leaves free, since
Fulcrum leaves out whole layers. A lock stops every capture before the lock
screen draws, and the recorder saves what it has. Every recording passes
through this scene, so nothing reads a display below Fulcrum.

The recorder takes the sound from PipeWire through `pw-record`, one for each
source it is to hear, as the person. Desktop sound is a copy of what the
default output plays and follows it to another output. The microphone is the
default one at the moment it is turned on, and no other takes its place: when
it goes, the recording says so and goes on without it. The recorder mixes the
two and gives `ffmpeg` one track beside the picture. A pause, a lock and the
end each end those programs, and nothing else holds a microphone. `setpriv`
has the kernel end them with a recorder that is killed.

One clock counts the recording for the picture, the sound and the mark. A
pause stops it, so paused time is in none of them. The sound is written 60 ms
behind it, for the sources to deliver, and up to 250 ms behind when one is
late. When an encoder falls behind, the sound waits with the picture, so
frames left out take their own sound along. Each source is read by when its
samples arrive and stretched by at most 0.4% to keep step, because a sound
card's clock drifts from the machine's.

The person's camera is the recorder's too. It reads it through an `ffmpeg` of
its own, started and ended as `pw-record` is, and draws the bubble into each
frame of the video itself. Fulcrum never sees the camera. To show the person
themselves, the recorder sends small pictures to the shell, and the shell shows
them in a layer:

```text
camera ─► ffmpeg ─► recorder ─┬─► the bubble in the video, in the GPU's memory or in ordinary memory
                              │
                              └─► pictures of the bubble's size ─► shell ─► a layer Fulcrum
                                  ◄── where the bubble is ────────         leaves out of the video
```

- **One connection on the shell's socket holds the camera.** The pictures go one
  way on it and the bubble's place the other. The camera is open only as long as
  the connection is, so a shell that goes closes it. One whose interface shows
  no picture for a few seconds loses it, and hears so once it reads again. The
  recorder hangs up once the camera is closed, so the end of the connection says
  that it is. Nobody but the shell can ask for one, and a recording that anyone
  else starts begins without a camera.
- **The sign is up from before the camera is opened until after it is closed.**
  `Seen` in `crowbar-protocol` states what each side does for it. The recorder
  says `opening` before every opening, after a pause too, and opens the camera
  only once the shell answers that it showed the sign for it, which a scene that
  is built and not presented does not. A shell that does not within two seconds,
  as one that stands still, loses the camera unopened. The recorder says
  `resting` or `lost` or hangs up only once the kernel has closed the camera,
  however slow its driver is. The shell keeps the sign up for a camera it lets
  go of until it hears that.
- **The camera the person chose is looked for at every opening.** Its ID says
  where it is plugged in and which one it is, and for one with no serial number
  also when it was plugged in: that one has to be chosen again once it was taken
  out. Its node in `/dev` may be another's after a pause. One that is not there
  is lost, and no other is taken for it.
- **The shell draws the preview, and the recorder draws nothing on the
  desktop.** A surface of the recorder's own would need layers and input on
  Fulcrum's recorder socket, which offers it nothing to act with. It would hide
  nothing from the shell's account, which can take a picture of the display.
  Fulcrum leaves the preview out of recordings, of a display shared with a
  thread, and of what other apps capture, and Screenshot's and a recording's
  result card out of the last two, whose picture may hold it. The person's own
  screenshot holds what they see, and a picture they pin stays. A thread with a
  share of the display sees the recording's mark, and so that the camera is on:
  that is no picture of the person. `LAYERS` in `compositor/src/model/layer.rs`
  says for each of the shell's layers whom it is kept from.
- **The pictures are copied, not shared.** Shared memory would need `unsafe`
  code in the shell to spare a copy of a few megabytes a second.
- **A place counts from what is recorded.** The recorder takes it through the
  same fit as the picture, so it holds for a region, for a window that takes
  another size, and for a video smaller than the display. The shell keeps the
  bubble inside. For a window it asks Fulcrum to `follow_window`, which tells
  where the window and each display are as they change. The bubble is on the
  display its middle is on, which need not be the one with the window's corner.
- **Before a recording the camera waits with a session.** The recorder opens the
  recording's capture session as the countdown begins, and the recording takes
  it over. A lock in the countdown is therefore answered as one in a recording.
  When the count is over and the camera gave no frame, the shell waits for up to
  five seconds before it starts the recording.
- **A thread's recording has no camera.** The recorder refuses one while it
  makes a thread's recording or redeems its ticket, and begins none for a thread
  while a camera waits with a session. A camera the person chose meanwhile is
  asked for again once their own recording runs.
- **Only the recorder can open a camera.** Camera nodes belong to the group
  `video`, which no login has. `recorder-run` gives it to the service, and no
  app of the person's gains a camera by it. The group also opens the display
  cards' own nodes. The programs the recorder starts inherit it, since only root
  can take a group from a process. `ffmpeg` gives the frames on a socket and not
  a pipe, which another program could open through `/proc`.

The camera's picture is as late as the camera makes it, which is not evened
out. Its frames are drawn as they come, and one that comes late or broken holds
up neither the picture nor the sound. One that gives nothing for three seconds
is lost.

When the desktop locks, Fulcrum stops the recorder's sessions and leaves every
display blank until the recorder has ended them, or for 300 ms. The recorder
lets go of the microphone and the camera first, so a lock screen that shows says
that nothing listens or watches, unless the recorder was stuck for those 300 ms.
A stuck recorder does not keep a person from the lock screen.

The recorder allocates the buffers Fulcrum draws into. It uses the first of
these routes that starts:

| Route | Where the picture goes | Copies through the CPU |
| --- | --- | --- |
| NVIDIA | dma-buf, through EGL and CUDA, to NVENC | None |
| Another GPU | dma-buf, converted to NV12 and read back, to `ffmpeg` with VAAPI | One a frame |
| No usable GPU encoder | The same readback, or shared memory where Fulcrum offers no dma-buf, to `ffmpeg` with x264 | One a frame |

A child `ffmpeg` writes fragmented MP4 into a private draft, so a recorder
that is killed leaves a playable file. The recorder's next run gives that
draft its name. A recording that ends in order is copied once, with its loudness
evened out, into an MP4
with its index at the front before it gets its name. Free disk space bounds
the person's recording, since it has no time limit.

#### Recording for a thread

Three programs take part, and each trusts only the one that decides.

1. The Agent calls Lever's `start_recording`. Lever asks the recorder whether
   it is free and, for the microphone, which one is the default.
2. Lever asks Fulcrum on the thread's own socket
   (`crowbar_agent_ops_v1.record`). Fulcrum
   [decides](../compositor/README.md#what-is-recorded-for-a-thread) from the
   shares it holds, and asks the person about the microphone itself. What it
   allows comes as a ticket: random, for one start, good for ten seconds.
3. Lever gives the recorder the ticket and nothing beside it. The recorder
   redeems it on its own socket. Fulcrum decides again, and tells the recorder
   the thread, the target, the sound, the microphone and the time limit.
4. The recorder checks that the microphone Fulcrum named is there, by its
   serial, and records into the thread's private files. It keeps the grant
   open. When Fulcrum ends that, it stops and saves.

So the recorder believes nothing of what Lever says, and Lever cannot record
more than the person allowed. A ticket that another thread learns starts the
recording it stands for, into the files of the thread it was given to.
The one rule is `decide_recording` in
[`compositor/src/shares/recordings.rs`](../compositor/src/shares/recordings.rs),
and it is asked again at every turn of Fulcrum's loop while the recording
runs. If any part of what allowed it goes, the whole recording ends. A share
for once pays for a recording only when it was given for one, and for a
capture only when it was given for that.

The recorder names a recording's file as it begins, and Lever keeps that name.
So Lever's next run finds the file of the recording it left, and takes no
other for it.

A start by the person ends a thread's recording. The recorder saves that one
first and then starts theirs. It takes no start from a thread while the
person's own is under way.

The recorder hides the person's recordings from a thread: it says that one
runs, and no more. It tells the shell that a thread's recording runs and for
which thread, for the mark, and nothing of its file. So no card and no
notification says that it is finished. Its thread shows it.

The recorder tells its followers when a recording has its file, with the
file's path and size and why it ended. A shell that follows shows the [result
card](../apps/shell/src/result_card.rs) on the display the recording was
started from, and the recorder sends no notification. It sends one when no
shell follows at that moment and when nothing could be saved. A shell told
while the desktop is locked shows the card on unlock. The recorder remembers
that recording until then, and sends the notification if that shell goes away
first. The card also waits while the shell has no display for it or has not
heard yet whether the desktop is locked.

The shell cannot read the file. Open sends its full path through the launcher
service's `OpenFile`, as for any other file. To ask whether the file is still
there, for Trim, for the Trash and for stills the shell names a recording instead, and
the launcher takes only the name of a file in the recordings folder, so the
shell can move nothing else to the Trash. For Trim the launcher starts
`crowbaros-viewer --trim` with the recording's path. The launcher has Viewer make the
stills and stops a Viewer that does not answer. `crowbaros-viewer --headless`
runs `ffmpeg` as the person under Viewer's limits on time, memory and output,
and answers with small PNGs and the length. The recorder does not make them,
because it alone can reach Fulcrum's recorder socket and a reader of files has
no use for that. The shell gets no path from Viewer and decodes no video. A
still that cannot be made is left out, and the card and the quote do without
it.

Ask puts the file's path, its length and up to four stills in Quote for
review. A Model that cannot read video still sees them.

### The sockets

Every arrow goes from the program that connects to the program that listens.
The diagram shows the main ones, and the table covers local sockets. The
[fleet](#paired-machines-in-lever) also uses direct connections between two
Levers when the person opens a pairing offer or a route.

```mermaid
flowchart LR
    shell["The shell"]
    apps["Apps"]
    clients["The Agent's clients"]
    crowbar["crowbar command"]
    harness["A thread's harness"]
    lever["Lever"]
    fulcrum["Fulcrum"]
    launcher["Launcher service"]
    notify["Notification service"]
    roothelper["Root helper"]
    unlock["Unlock helper"]
    identity["Identity service"]
    cad["crowbar-ctrl-alt-del"]

    shell -->|"Wayland and control channel"| fulcrum
    apps -->|"Wayland"| fulcrum
    harness -->|"its thread's Wayland socket"| fulcrum
    lever -->|"Agent's Wayland wire"| fulcrum
    crowbar -->|"actions socket"| fulcrum
    roothelper -->|"ask"| fulcrum
    unlock -->|"lock, unlock, identity checks and programs"| fulcrum
    identity -->|"identity checks"| unlock
    fulcrum -->|"reboot shortcut"| cad
    shell -->|"password"| unlock
    shell -->|"launch and settings"| launcher
    shell -->|"surface socket"| lever
    apps -->|"settings bridge"| shell
    notify -->|"notification link"| shell
    apps -->|"quote intake"| shell
    crowbar -->|"quote intake"| shell
    clients -->|"person socket"| lever
    harness -->|"tool bridge"| lever
    apps -->|"acts as root"| roothelper
    crowbar -->|"acts as root"| roothelper
    lever -->|"a thread's acts as root"| roothelper
```

Each listener checks the user ID the kernel reports for its peer
(`SO_PEERCRED`) and serves the account named here. The paths are the ones
on Base. `<uid>` is the person's user ID.

| Socket | Listens | Connects | The contract and where it is written |
| --- | --- | --- | --- |
| `/run/crowbar-trusted/compositor/wayland` | Fulcrum, for the shell's account | The shell | Wayland. [`policy.rs`](../compositor/src/policy.rs) says which globals the shell is offered |
| `/run/crowbar-trusted/compositor/control` | Fulcrum, for the shell's account | The shell, which `crowbar-shell-connect` hands the connection | The shell's control channel: [`compositor/src/control/`](../compositor/src/control/), held by the fixtures [`shell-control/`](../compositor/tests/fixtures/shell-control/README.md) and [`frames/`](../compositor/tests/fixtures/frames/README.md) |
| `/run/crowbar-apps/wayland-0` | Fulcrum, for the person's account | Apps, as `wayland-0` in the person's runtime directory | Wayland. `policy.rs` says what an app is refused |
| `/run/crowbar-trusted/agent/wayland` | Fulcrum, for the person's account, one connection at a time | Lever | The Agent's Wayland wire, `crowbar_agent_v1`: `fulcrum-wire`, generated from [`compositor/protocols/`](../compositor/protocols/README.md) |
| A socket for each thread, under `/run/crowbar-trusted/agent/threads/` | Fulcrum, at Lever's request, for the person's account | That thread's harness and what it starts | Wayland with the Agent's globals: `fulcrum-wire`, whose client side is `fulcrum_wire::client` |
| `/run/crowbar-trusted/recorder/wayland` | Fulcrum, for the person's account, one connection at a time, in a folder open to the recorder's group alone. It refuses a process in Lever's control group | The recorder | Wayland with the capture globals and `crowbar_recorder_source_manager_v1`: `fulcrum-wire`. `policy.rs` lists what it is offered |
| `/run/crowbar-apps/actions` | Fulcrum, for the person's account. It holds a caller in Lever's control group to a thread's rules | The `crowbar` command, Transfer, Viewer, Studio Settings and Lever Settings through `crowbar_actions::windows` | `crowbar_windows_v1`: `fulcrum-wire` |
| `/run/crowbar-trusted/root-helper/compositor` | Fulcrum, for root alone | The root helper | The ask channel: `crowbar_ipc::root_helper` on the helper's side, held by the fixtures [`root-helper-ask/`](../compositor/tests/fixtures/root-helper-ask/README.md) |
| `/run/crowbar-trusted/unlock/compositor` | Fulcrum, for root alone | The unlock helper | `lock`, `unlock`, an identity check, and which clients run an app only the person uses, held by the fixtures [`unlock-authority/`](../compositor/tests/fixtures/unlock-authority/README.md) |
| `/run/crowbar-ctrl-alt-del/socket` | `crowbar-ctrl-alt-del`, for Fulcrum's account | Fulcrum | One line, held by the fixture [`ctrl-alt-del/`](../compositor/tests/fixtures/ctrl-alt-del/README.md) |
| `/run/crowbar-unlock/socket` | The unlock helper, for the shell's account | The shell's lock screen | `crowbar_ipc::unlock`, with its messages in [`libs/crowbar-ipc/fixtures/unlock/`](../libs/crowbar-ipc/fixtures/unlock/README.md) |
| `/run/crowbar-identity/socket` | The unlock helper, for the identity service's account | The identity service | `crowbar_ipc::identity_check` |
| The system bus, as `org.freedesktop.PolicyKit1` | The identity service, for a program of the person's that asks about itself | An app whose check Base knows, such as 1Password | polkit's `EnumerateActions` and `CheckAuthorization`, for the actions in `crowbar_ipc::identity_check` |
| `/run/crowbar-root-helper/socket` | The root helper, for the person's account | `crowbar-actions`, in an app, the launcher service, the zone suggestions, or the `crowbar` command, and Lever | `crowbar_ipc::root_helper` |
| `/run/crowbar-launch/socket` | The launcher service, for the shell's account | The shell | `crowbar_protocol::launcher` |
| `/run/user/<uid>/crowbar-launcher/socket` | The launcher service, for the person's account | `crowbar-actions` for apps and theme trials, `crowbar-ui` for trial palettes, and Lever Settings | `crowbar_protocol::launcher` |
| `/run/crowbar-displays/socket` | The shell, for the person's account. It relays settings requests and `lock` to Fulcrum and shares the negotiated frame capabilities | `crowbar_actions::{displays, fulcrum}`, in an app or the `crowbar` command | The settings bridge: `crowbar_protocol::settings_bridge`, with the socket's place in `crowbar_ipc::settings_bridge`, held by the fixtures [`settings-bridge/`](../compositor/tests/fixtures/settings-bridge/README.md) |
| `/run/crowbar-notify/socket` | The shell, for the person's account | The notification service | `crowbar_protocol::notifications` |
| `/run/crowbar-quote/socket` | The shell, for the person's account | Apps, extensions (via `crowbar quote --native-messaging`), and `crowbar quote` | `crowbar_protocol::quote` |
| `/run/crowbar-lever/surface` | Lever, for the shell's account | The shell | `crowbar_protocol::lever` |
| `/run/user/<uid>/crowbar-lever/person` | Lever, for the person's account | `crowbar-agent`, `crowbar-remote`, Lever Settings and `crowbar-actions` from Theme Studio or `crowbar theme artwork` | `crowbar_protocol::lever`. [Agent artwork](appearance/architecture.md#agent-artwork) checks the peer UID. Personal requests use `capability-status`, `generate-image` and `cancel-capability` without starting a thread. An Agent checks the destination for its own writable turn with `thread-image-status`. |
| `/run/user/<uid>/crowbar-transfer/socket` | [Transfer](../base/README.md#nearby-transfers), for the person's account | `crowbar-actions`, the launcher and the [Transfer app](../apps/transfer/README.md) | `crowbar_protocol::transfer`. Both ends verify the peer UID with `SO_PEERCRED`. |
| `/run/crowbar-recorder/surface` | The recorder, for the shell's account | The shell | `crowbar_protocol::recorder` |
| `/run/user/<uid>/crowbar-remote/control` | `crowbar-remote`, for the person outside Lever and the buses | `crowbar-actions` for `crowbar remote` and Studio Settings | One versioned, length-prefixed request and reply, [local control](../libs/crowbar-protocol/src/remote/control.rs) |
| `127.0.0.1`, on the configured TCP port | `crowbar-remote`, disabled by default | Paired clients through the person's HTTPS proxy | HTTP/1.1 and WebSocket with key-bound authorization, [remote v1](../libs/crowbar-protocol/fixtures/remote/v1/README.md) |
| `/run/user/<uid>/crowbar-recorder/socket` | The recorder, for the person's account. It refuses a thread's process and a program one of the person's buses started, and takes from Lever only what a ticket of Fulcrum's stands for | `crowbar record`, through `crowbar-actions`, and Lever | `crowbar_protocol::recorder` |
| `/run/user/<uid>/crowbar-studio-settings/socket` | [Studio Settings](../apps/studio-settings/README.md), for the person's account | Later invocations of `crowbaros-studio-settings` | `crowbar_protocol::settings` (`crowbar_ipc::line`). Both ends verify the peer UID with `SO_PEERCRED`. The first process locks `socket.lock` before removing a stale socket on `ECONNREFUSED`. |
| `/run/user/<uid>/crowbar-lever-settings/socket` | [Lever Settings](../apps/lever-settings/README.md), for the person's account | Later invocations of `crowbaros-lever-settings` | `crowbar_protocol::settings` (`crowbar_ipc::line`). Both ends verify the peer UID with `SO_PEERCRED`. The window protects unsaved harness and Provider drafts. |
| A tool socket in Lever's state folder | Lever, for the person's account | Lever's tool bridge, which a harness starts | `crowbar_protocol::lever`, with the tools' names in `crowbar_protocol::lever::tools` |
| `/run/user/<uid>/bus` | The person's session bus | Apps, the notification service, the portal backend, Transfer, the zone suggestions and Lever | D-Bus |

One contract is a file and no socket: Base's service report, which root
writes at `/run/crowbar-monitor/services` and `crowbar-actions` and Lever
read. It is `crowbar_protocol::service_report`.

Fulcrum owns display scaling and display layout persistence (`--layout`): it
accepts fractional scales from `120` to `360` in steps of `6` (100%–300% in
5% increments) through `configure_output` and human-only `Super` + vertical
scroll over bare desktop space, pins the pointer to the same physical pixel,
debounces interactive layout saves (flushing on `Super` release or output
disconnect), prunes cursor caches to active scales, and sends the shell a
`display_scale` control event. The shell reflects scale changes in a passive
click-through OSD and in Quick Settings (reading `outputs` and applying
`configure_output`), while Studio Settings applies scale and position
immediately.

Text size is the person's and not a display's, so Fulcrum has no part in
it. It is a field of the [saved appearance](../libs/crowbar-theme/README.md#text-size)
beside reduced motion, and the same Undo reverses it. Studio Settings and the
`crowbar` command write it through `crowbar-actions`. The shell, which cannot
write the person's files, asks Base's launcher with `set_text_size`, and its
Quick Settings row and launcher command share the queue that orders its
other quick changes. Every reader follows the appearance it already watches:
apps scale each designed size through `crowbar_ui`'s palette, the portal
serves GTK's `text-scaling-factor` and the names of the two fonts, the
launcher gives GSettings the same factor and the fonts the person chose for the apps that read them there and gives back what was there before, and the generated foot settings and
a linked Ghostty's carry the font size a new terminal opens at.

Fulcrum owns floating window placement. Its private
[model](../compositor/src/model/window_placement.rs) resolves the outer frame
against the pointer display's usable area. The first free slot on the
workspace and display wins. Only visible floating windows count. A guide
opens at the target rule and occupies no slot. Version 7 of
`crowbar_windows_v1` reports placement state and geometry with the window
list. The guide identifies its window by both app ID and the protocol's
process ownership event. Captures use Fulcrum's fractions in whole basis
points, including when the guide moves between displays.

[`crowbar-actions`](../libs/crowbar-actions/README.md#window-placement)
owns schema 1 of `windows.json`, validation, locking, live application and
rollback. The Command Launcher sends a window ID and optional app ID to
the launcher service on the shell socket. The service calls the same
capture action as Studio Settings and the CLI under the person's account.
At startup the shell obtains the document from that service and validates
it before clearing the live rules. It replays one flat request per rule
over the existing settings bridge, within Fulcrum's 4096-byte request limit.

Studio Settings and the `crowbar displays` actions share one client,
[`crowbar_actions::displays`](../libs/crowbar-actions/README.md#displays).
It refuses a place over another display before Fulcrum is asked to change
anything. `displays configure` also refuses a mode the display lacks.

For resolution and refresh changes, that client sends `trial_output` with
the connector and exact mode. Fulcrum switches without saving, starts a
15-second timer and replies with the output name and a deadline in
nanoseconds on `CLOCK_MONOTONIC`. Settings uses that deadline for its
countdown and `displays configure` returns it as the trial's ID. Both echo
the two fields in `confirm_output` or `revert_output`. Fulcrum saves the new
placement only on confirmation before the deadline. It restores the previous
mode on Revert or expiry, even if the client exits. If the driver repeatedly
refuses that mode, Fulcrum tries other advertised defaults without saving
them or retrying the unconfirmed mode. A disconnect ends the trial and the
saved layout survives a restart. One trial at a time keeps other layout
writes from saving a temporary placement.

A saved mode takes precedence. On first connection, if the preferred
mode disagrees with the physical aspect ratio, Fulcrum tries the largest
matching mode at its highest refresh rate, then the preferred mode and
the first offered mode. It derives scale from the panel's density again
on each mode change until the person chooses a scale. The layout records
only scales the person chose.

Fulcrum's own channels (the control channel, the unlock authority's, and the
root helper's ask channel), the root helper's socket, the notification link,
the quote intake socket,
and Lever's sockets speak one framing: a length in four bytes, then JSON, with
the version stated first. On Lever's sockets alone, a message longer than
4 MiB goes in parts, each a frame that begins with the byte `0x1e`, which
`crowbar_ipc::frames` joins, and a reader's limit is the length of the whole
message. `crowbar_ipc::frames` holds the framing for the root
workspace, and Fulcrum holds its own in
[`compositor/src/frames.rs`](../compositor/src/frames.rs). The launcher's
sockets and the unlock helper's two take an initial JSON line
(`crowbar_ipc::line`). The shell's [appearance subscription](../base/launcher/README.md#what-it-serves-the-shell)
and native apps' [palette subscriptions](../base/launcher/README.md#desktop-previews)
receive bounded streams of JSON lines. The shell reports lock changes on
its open subscription. Every other request gets one reply. The shell's
`wallpaper_pixels` reply starts with a bounded JSON line. On success the
launcher writes the declared number of bytes from the verified wallpaper
record and closes the connection. The shell can drop that transfer when
the appearance subscription reports another change. A `desktop_font` reply is a
bounded JSON line with the size of each file, and then the files.

Transfer uses one JSON line per request and reply, or an acknowledgement
followed by a stream of events for a subscription. Each line is bounded
at 1 MiB including the newline. Only the service opens LocalSend network
sockets, and only while discovery is on. It pins the TLS certificate to
the SHA-256 fingerprint selected for an outgoing session. For an incoming
transfer the advertised name and fingerprint cannot grant trust. Automatic
acceptance requires a TLS client signature from a device the person has
trusted. Every other sender waits for review. The engine writes through
directory descriptors without following symbolic links. It publishes a
file without replacing an existing name only after checking the declared
length and any supplied checksum.

The Transfer window can start Browser Drop independently of LocalSend.
The service opens an ephemeral HTTP port on the selected interface.
The starting connection owns that listener and receives its private URL.
Only that connection can stage or remove downloads. The URL carries a
random 256-bit token. Anyone who has it can upload and get the staged
files over plain HTTP, so Transfer asks the person to use a trusted
network. Stop, disconnect and five idle minutes each close the listener
and revoke the link. Only the active flag and staged count appear in
session status.

## The trust model

CrowbarOS guards three things: an act as root, what the Agent may see and use
of the person's windows, and the locked desktop. Each is held by a program
that takes no other program's word for who is asking.

### Who a program is

- **Five accounts.** Fulcrum runs as `crowbar-compositor`, the shell as
  `crowbar-shell`, the identity service as `crowbar-identity`, and the root
  helper, the unlock helper, and `crowbar-ctrl-alt-del` as root. Everything else runs as the person's
  account: the launcher service, every app, Lever, every harness, and the
  `crowbar` command ([Base's accounts](../base/README.md#the-desktops-accounts)).
- **Local sockets use the kernel's account identity.** Each Unix listener reads its peer's
  user ID from the kernel and serves the account it is for, in a
  directory closed to the other accounts. In Fulcrum, a client's identity is
  fixed when the connection is made, from the socket it reached and that
  user ID, and nothing the client says changes it
  ([`identity.rs`](../compositor/src/identity.rs)).
  [`policy.rs`](../compositor/src/policy.rs) is the one table that says which
  identity is offered which global.
- **What a bus starts is not taken for the person.** Anything of the person's
  account can ask the session bus for a name, and the bus then starts the
  program behind it, as its own child and without saying who asked. So a
  thread could have one started outside its control group. The launcher
  service keeps the session bus and the accessibility bus in a group of their
  own, `/crowbar-bus`, made while it is still root and handed to nobody, and
  what they start inherits it
  ([`bus_group.rs`](../base/launcher/src/bus_group.rs)). The recorder refuses
  such a program, the launcher service refuses it Viewer offers and theme
  trials, and the root helper gives it no password prompt and no change of
  time zone without an ask. Google Chrome's start script refuses it the
  Agent's sign-ins, and a person's Viewer takes no jump from it. If the group
  cannot be made, the launcher logs it and starts the buses all the same, and
  what they start is then taken for the person. This closes one way round
  those checks and is not a boundary
  ([what is not separated](#what-is-not-separated)).
- **A trusted LocalSend device proves its key.** Transfer listens for LocalSend only
  when the person turns on discovery. It starts off. An announcement
  supplies a name and address for discovery. An outgoing transfer checks
  the selected fingerprint against the server's TLS certificate. A name
  saved with a trusted fingerprint cannot silently select a different
  certificate. An incoming sender needs the person's approval for that
  request unless it proves possession of a trusted certificate's key.
  A sender without that proof cannot gain lasting trust. A LocalSend device
  can offer items for the configured folder or send text for review.
  It cannot choose a local destination, read files or start a send.
- **A Browser Drop link grants access for one session.** The person starts
  this listener separately on a trusted network. Anyone who can read the
  link, including someone who can see the HTTP traffic, can submit files
  and text and download the files the person stages. A browser never
  becomes a trusted LocalSend device. Ending the session revokes the link
  and discards the list of downloads.
- **The shell is apart from the person.** It cannot read or write the
  person's home. The launcher service runs as the person. It reads and
  saves settings for the shell, opens files in their default app, clones
  repositories, runs the file chooser portal and inspects private attachment
  paths (metadata only for documents, magic-verified bytes for real images).
  The root helper refuses the shell's account, so the shell reaches power
  acts through the launcher service.
- **A font from the person's home reaches the shell as checked bytes.** The
  shell's text engine parses font files, and those come from the person's
  home, so they are untrusted input to it. The shell cannot open them. It asks
  the launcher service for a family by name with `desktop_font`, and gets
  only a font that the saved appearance uses. The
  launcher reads the files as the person, at most 6 and 64 MiB together,
  regular files that begin as a font does. Fontconfig's `fc-scan` parses the
  same bytes in a process of its own first. They must hold that family, and no
  font in them may go by the name of a bundled one in any language. The shell
  checks the count, the sizes and the first bytes again before it hands them to the text engine. There, off the window's
  thread, the font must have the family asked for, usable line heights and every character the shell's
  text needs, and even widths for the monospace font. A panic during
  that check counts as a failed one. Until a font passes, and whenever it fails, the bundled one is
  drawn, and Studio Settings says so beside the choice. The lock screen
  and Fulcrum's asks never use the person's fonts. A font that passes is
  still drawn by the engine in the shell's process, so a flaw in it is
  reachable from the person's account.
- **Command Launcher search stays local.** The shell ranks its catalog in
  memory. A worker reads [bounded history](../base/launcher/README.md#command-launcher-history)
  with `LauncherUsage` on the shell socket. It sends `RecordLauncherUse`
  with an item ID and optional single search term only when the person
  chooses a result. Base's launcher service owns the file in the person's
  state directory. Both ends use the decay and validation rules in
  `crowbar_protocol::launcher`. The shell keeps session choices while the
  read is pending or the service is unavailable. Window and workspace
  results follow Fulcrum's snapshot. Fulcrum handles focus, moves and
  close requests. The shell and Base use `crowbar_actions::apps` to
  discover declared desktop actions. The shell sends only the desktop
  entry path and action ID. Base checks the entry again and gives the
  selected action to GIO without invoking a shell. The launcher service reads
  the catalog's recipes as data and
  [names the apps that are not installed](../base/launcher/README.md#what-software-can-add-or-remove)
  in the reply that has the person's entries, with their icons drawn. Neither
  it nor the shell links the installer: a choice opens a link in Software.
- **Launcher controls share the Quick Settings queue.** Opening the
  launcher schedules a device read. Each change waits for its own reply
  from Base or Fulcrum. Slider updates may combine only while queued
  and without a waiting caller. The shell checks the display target
  before applying a scale. A second choice in the launcher is required
  for restart and shut down before sending a power request to Base.
  Fulcrum and the root helper keep their existing authority.
- **Agent results use the shell's local view of Lever.** Thread status
  comes from the drawer's thread list, activity and pending asks.
  The shell reads named actions with `ListProjects` on the surface
  socket in the background. After review, `RunProjectScript` names the
  project, action and expected revision. Lever checks the caller and
  owns execution. On this socket Lever takes a project's name, pin and
  icon, and runs actions already saved. It refuses changes to actions,
  starting choices and setup trust, refuses setup runs and runs in a
  thread, and leaves the saved trust out of the list. The person changes
  actions and trust in Lever Settings.
  The launcher and the drawer share the review's text and one list of
  runs in [`model/scripts.rs`](../apps/shell/src/model/scripts.rs). Each
  decides when its review has been read. The launcher starts on the first
  line and Enter steps through the rest. The drawer offers Run once every
  line has been in view. The list follows
  `project-script` events, so a run the Agent starts appears there too
  and a run outlives the drawer's window. A late or repeated event
  never moves a run back. The list stays in memory.
  Asking the Agent starts a separate draft with the person's defaults
  and no attachments or shares. Only a send gesture submits the text.
  Neither prompts nor thread visits enter launcher history.
- **The launcher and Quick Themes share one preview lifecycle.**
  Both browse the installed catalog in memory. The highlighted design
  gets a debounced connected trial from Base. Keeping or customizing a
  preview requires the current receipt for the design on the desktop.
  Leaving a preview releases its connection. Reconnecting invalidates
  old receipts and a different owner's preview stays in place.
- **The Model is not part of what CrowbarOS trusts.**

### An act as root

- **The root helper acts only on Fulcrum's word.** It
  takes callers of the person's account alone. For an act that changes the
  system it sends Fulcrum the exact act it will carry out, in the words its
  ask shows: a title, a sentence, and rows. It runs
  the act only when Fulcrum answers yes with the same act, every word byte
  for byte. A no, a dropped
  connection, or a mismatch runs nothing. Lever's word is never enough.
- **The person's own change of time zone needs no word.** `time-zone set`
  from a program of the person's account on the desktop, outside Lever's
  control groups and the buses', runs with no ask and no password. The root
  helper decides
  that itself, from the control group and login the kernel reports. The act
  can only point `/etc/localtime` at a zone the system ships, harms nothing
  and is undone the same way, so an ask would guard nothing. It also means any
  program the person runs could change the zone, and so could one a thread has
  the launcher service start, which runs outside both
  ([what is not separated](#what-is-not-separated)). A thread's own call raises
  Fulcrum's ask as every act as root does. So does one from a program that a
  bus started, whoever asked for it. One from a console or over SSH
  takes the password. So is the person asked when Lever runs with no control
  groups to tell a thread by. No other act is exempt, and neither is a list of acts.
- **Fulcrum draws every ask itself**, with text it shapes from system fonts
  root owns, and answers no at once when it has none.
  A yes counts only from the person's own keyboard or pointer, after the ask
  has shown for half a second. Input an app or the Agent's pointer made
  answers no ask ([`compositor/src/ask/`](../compositor/src/ask/)).
- **Fulcrum answers yes without drawing in two cases**: the thread holds a
  root allowance, or YOLO mode is on. Only a yes turns either on. Neither can
  answer for a change from a delegate's system copy.
- **Off the desktop the person's password stands in for the ask.** At a text
  console or over SSH, or with Fulcrum away, the person's own act takes their
  password at the caller's terminal. A thread's act never does: it waits for
  Fulcrum ([the root helper](../base/helpers/README.md#the-root-helper-crowbar-root-helper)).
- **No rule lets `sudo` run without a password**
  ([`base/desktop/sudoers`](../base/desktop/sudoers)), so no program running
  as the person restarts, powers off, or sleeps the machine without an ask
  or the password.
- **The root helper's dependency closure is pinned.** `crowbar-helpers` and
  the two libraries it links (`crowbar-person`, `crowbar-ipc`) are held to a
  fixed list of dependencies, and every crate Cargo resolves into
  `crowbar-helpers` is named in a list, so no change elsewhere adds code to
  the process that acts as root unseen
  ([the root helper's closure](#the-root-helpers-closure)). It links
  `crowbar-ipc`'s transport and its own contract, `crowbar_ipc::root_helper`,
  and none of the desktop's contracts in `crowbar-protocol`.
- **Root puts a vendor's files in place only from a list CrowbarOS ships.** The
  vendor-app installer runs as the person, and a recipe's root acts go to the
  root helper behind one ask. A recipe of the person's own, which the Agent may
  have written, can add Void packages. It runs no other command as root and
  adds no file as root. Nor is it a
  [Void app](../libs/crowbar-actions/recipes/README.md#a-void-app), whose services
  and setup commands only a recipe CrowbarOS ships names, or one with a next step,
  whose program would run outside the thread that wrote it. The ask comes after the
  download is checked, so a no, a cancel or a dead network leaves no package
  behind. Only the programs that install link the installer.
- **An app's system files are those of one release.** `system-files install`
  puts them in a folder of root's under `/opt`, for an app that checks that
  only root can change it ([how it
  goes](../base/helpers/README.md#system-files)):
  - The root helper takes nobody's word for what the files are. CrowbarOS ships
    a rule for each such app, which holds the SHA-256 of the whole list of its
    files. A request with another path, permission, group or content is refused
    before any ask. The hashes are checked again on root's own copies, which are
    never larger than the rule says.
  - No file is setuid, and no script or program of the vendor's runs as root. A
    rule can give a program a group of its own, which root makes for it. One that
    is there already is used only with an ordinary ID and no members, so the
    group opens nothing else. If someone has joined the app's own since root made
    it, the ask says so.
  - What the person chose is looked at before it is opened, so a file system
    that does not answer cannot hold up the acts as root. Nothing that is
    mounted in the app's folder is ever emptied.
  - The ask names every file. Fulcrum's yes covers those files alone.
  - The act leaves the app that was there or the new one, whole. One that is cut
    short is finished or taken back when the root helper next starts. The record
    tells the folders of the act from one that somebody made since, which is left
    alone. If neither release is whole, the folder goes. The recovery frees
    space before it writes, so a full disk does not stop it, and one app's
    record that cannot be read stops no other app's.
  - `system-files remove` takes the folder and the groups that were made for it.
    `system-files installed` says what is there for the one app it names, with no
    ask. What cannot be read is an error and never nothing.
- **A saved recipe is a stranger's words until the person installs it.** The Agent
  may have taken it from a page that means harm. Saving installs nothing. The app's
  page names the whole place the engine really asks, in the parts the engine gives
  (`TakenFrom`), and every command of the recipe's own. An address that a URL
  parser would change is no origin, and a release that names its file by one is
  not used. One gate holds the engine to what the page names. Every request of
  an install or an update, the first and each that a redirect leads to, is made
  through a `Place` of `fetch.rs`, which refuses any other address unasked. A
  `Release` makes that place from the same `TakenFrom` that the page shows. Only the
  look at a website that the person typed the address of goes another way (`website/`):
  it is for a name and a picture, reads public hosts alone, and nothing it reads is run. An
  install from a page carries the ID of the release it showed, and another one is
  refused. An install keeps the revision of the recipe it was made with and where
  its files came from. An update by itself uses a recipe of the person's own only as
  it was then, and only while its release names no new place. Otherwise the app is
  left as it is until the person installs it again, and a removal goes by the record
  once the recipe is another one. A recipe CrowbarOS ships changes with the system and
  is not held to this. One module (`install/names.rs`) says which name an app may
  take, when a recipe is saved, when an app is installed and when a website is added.
  None may take that of an installed app of another kind. A recipe of the person's
  own, a website's too, takes none in `~/.local/bin` or the launcher that would hide one
  of the system's, neither for the app nor for a file it says its install step makes.
  No other origin than a repository's releases (`origin.github`) may be on GitHub,
  which gives a file of anybody's fork under the project's own address. The thread
  a recipe names leads back to that thread, and nothing is decided by it.
- **A removal takes what it names.** `software remove` removes the named
  packages alone, and what XBPS says is still needed stays. Removing a vendor app
  takes only the packages that were installed for it, and none that Base lists
  in `/usr/share/crowbaros/base-packages`, that another installed app names or that
  a package which stays needs. A Void app also takes its own package and those of its
  other packages that need that one, whoever installed them. All are named before the
  yes. What cannot be read is unknown, never empty, and
  unknown takes nothing: no package goes, and nothing of the app goes to the Trash
  ([how it is told](../libs/crowbar-actions/recipes/README.md#packages-installed-for-an-app)).
- **A service is turned on or off by an act of its own.** `services enable` and
  `services disable` name a service, never a path. The root helper makes the link
  itself, and only to a folder of root's in `/etc/sv` that a package put there, so the
  act can start no program of the person's as root. It refuses to turn off what Base
  keeps up. A Void app's packages, services and setup commands go to it as one list of
  such acts, in order, behind one yes, so the ask shows each. Removing the app turns off
  only what installing it turned on, where no other app names it, and what goes with its
  packages. Who else names a service or a package is read from the recipes CrowbarOS
  ships, so no recipe of the person's own can hide it. What was there before stays, but for the
  parts of the app that need its own package: they go with it, and are named first.
- **Changes from a copy of the system reach the real one as one act.**
  `system-copy apply` and `system-copy undo` are the root helper's own typed
  acts, held to these rules
  ([what they check and record](../base/helpers/README.md#changed-files)):
  - The request carries both sides of every file. The root helper never opens
    the copy and takes nobody's word that a file may be changed. It takes plain
    text files below `/etc` that everyone may read, and none on its list of files
    that accounts, sign-in, SSH, startup or CrowbarOS depend on, or that root,
    Fulcrum or the shell runs or loads. The list holds those known in what Base
    ships and in some common software. Such a list cannot be complete, so what
    guards the rest is the ask, which shows every line. `system-copy changes`
    reads the same rules from `crowbar-ipc`.
  - Every real file has to be exactly what the change expects, before the ask
    and again after the yes. One that is not leaves the whole system as it is.
    The refusal is the same whatever the reason, so the act tells nobody about
    a file they cannot read.
  - The ask begins with every file and what happens to it, in an order the caller
    does not choose. Then it shows every line that goes or comes, worked out from
    the bytes that will be written. It never shortens them. More than 120 lines
    are refused before any ask.
  - A record that only root reads is on the disk before the first file changes.
    If the act is cut short, each file is wholly what it was or what it becomes.
    The root helper says which when it next starts, and neither goes on nor goes
    back by itself.
  - An undo is an act like any other, with the same checks and an ask of its
    own.

  A delegate's system copy carries its owner and `delegated` in its record.
  While holding the copy lock, `crowbar` reads that record and binds the
  copy ID to the act as `delegated_copy`, even when the person selects files
  from a retained copy. Refuse application if the record is unreadable
  or a delegated copy lacks a valid owner.
  The root helper names the copy in the ask and sets `require_person` on
  the batch. Fulcrum waits for the person's own yes even under a root allowance
  or YOLO mode. The helper checks the full echo and refuses an automatic yes.
  It takes no password in place of this ask, even from the person's terminal.
  With the person's yes and the lock on acts, the helper sends
  `check_selection` with the ID it will use for the recovery record.
  Lever checks the live assignment, repeats `--prepare` against its original
  digest and compares every edit. It records the ID before confirming that
  the selection is current. When the person selects from a retained
  delegated copy, `crowbar` compares its complete owner record, copy ID,
  digest and edits with those used for the ask. A missing or negative
  confirmation stops the act. The helper checks the originals once more
  before changing any file.
  If it cannot begin the record, `not-applied` confirms no writes began.
  A lost answer gives no such assurance.
  For other selections and undo, allowances still apply. A stop partway
  through an application can leave some files changed and others as they
  were. An undo can restore the files. A program may already have acted on
  them. Another program of root's could still change a file in the moment
  between the last check and the write.
- **An update of everything is one act.** `software update-everything` takes a
  snapshot, updates Void's packages and installs the Void packages vendor apps
  need, behind one ask with a title of its own ([what it does, in
  order](../base/helpers/README.md#a-whole-update)). The caller supplies only
  which parts there are and the names of apps and packages. The root helper
  writes the title from the parts it resolved, so a request that leaves the
  system alone is asked for as **Install packages for apps** and never as an
  update of everything. It writes every act and command itself too, and
  refuses a request that carries one. It alone picks the snapshots that go, by
  a label no other act gives, and shows them in the ask. No act deletes a
  snapshot a caller names. Its ask is for packages alone. So an app whose update
  has root change its system files, or run a command, is left to an update and an
  ask of its own, and the result says so.

  The same yes covers a clean-up of old kernels, unused packages and
  downloads. The root helper alone decides what may go, from files root owns,
  and shows it in the ask. XBPS knows nothing of CrowbarOS's own programs, so
  the root helper looks for each package's programs and libraries by name in
  `/usr/local`, `/etc` and `/opt`, and keeps a package it finds there. That keeps
  too much on purpose: a name can be in a file by chance. A package that holds
  anything found by its place and not by a name, such as firmware, a font, a
  driver or a plugin, always stays, and so does every package of a kernel that
  stays. What someone installs by name is marked as chosen, so it is never
  unused. The apps in the person's
  home are the caller's to read, so the caller names the packages they use, those
  noted as installed for them and those an install under way needs. Where it cannot
  read one of these it names every package. It can only add to what stays. Because an app's new release may use other
  packages, the clean-up waits for the caller to put the apps in place and say
  so. Then the root helper looks again and removes no more than the ask showed.
  Both sides tell a use the same way, by `crowbar_ipc::package_use`.
- **Software waits for the restart that goes back to a snapshot.** That restart
  undoes what changed on the system since. So while one waits, the root helper
  refuses each named act that changes packages, turns on a service or changes an
  app's system files, for every caller and before any ask. Whoever offers such an
  act says why it waits in the same words, `RESTORE_WAITS`.
- **Acting as root in a copy of the system is no act as root.** It needs no
  ask because it has no more authority than the person's account. The copy is
  a tree of files that account owns, and a command in it is user 0 only of a
  user namespace that maps to the account. No part of it runs as the
  machine's root, and the root helper takes no part. The `system-copy` actions
  in `crowbar-actions` make, use, compare and discard a copy
  ([what they do](../libs/crowbar-actions/README.md#copies-of-the-system)).
  They hold to this:
  - The copy shares the system's disk blocks. A disk that cannot do that is
    refused, and nothing falls back to a full copy.
  - `bwrap` gives the command its own user, mount, process, network, IPC, host
    name and control group namespaces, and no way to make another user
    namespace. Its options are fixed. `--unshare-all` is never one of them,
    since it can carry on with no user namespace.
  - The action checks from outside that the process is in those namespaces,
    with the copy as its root, before the command may start. If any part is
    missing, nothing runs and the answer says that isolation is unavailable.
  - `bwrap` starts the command from the copy's first process, which until it
    has finished holds capabilities, no filter and the real system's `/proc`.
    So the action holds the command until that process has given them up. It
    does so by filling the pipe `bwrap` writes to last, which exists only with
    `--json-status-fd`. If it cannot, nothing runs.
  - The command sees no home, no socket of the desktop and no network. A
    network would let it reach services on this machine, and abstract sockets
    on it, as the person's account.
  - A crash in the copy leaves no core. The kernel would give it to
    `crowbar-keep-core`, which runs as the machine's root outside the copy. It
    does not when the core limit is exactly 1, so the action holds the command
    and all it starts to that before the command may start.
  - A system call filter refuses what no namespace holds back: the keys of the
    person's session, sockets that are not Unix, IP or netlink ones,
    `io_uring`, Btrfs's own requests, `bpf`, `perf_event_open`,
    `userfaultfd` and another core limit. It also refuses the calls with which
    a program that has no capability makes the kernel load a module: a type or
    protocol of socket other than Unix's own, TCP, UDP, ICMP and route
    netlink, a request for a bridge or a VLAN, another line discipline for a
    terminal, and the TCP options for TLS and for authentication keys. The
    filter is for x86_64, the only architecture Base has. On another, nothing
    runs.
  - It changes no file or setting of the real system. Bringing changes there is
    the act above. One mark on the running kernel is known to be left. As any
    program of the person's can, it can ask over route netlink for a kind of
    traffic classifier, and the kernel then loads its own module for it
    (`net-cls-*`), which stays until the machine restarts. Base's Linux loads
    none for a program in a format it does not know. Linux before 6.14 did.

  A copy does not hold what the account cannot read, such as password hashes
  and saved Wi-Fi networks, nor home folders, logs, `/boot` and what `/run`
  and `/tmp` hold. It has no services, desktop or hardware. No file in it can
  belong to an account other than root, and it keeps no access lists or file
  capabilities. A change that works there can still fail on the real system.

  The command runs on the real kernel. It sees that kernel's version and
  settings, and the whole machine's memory and load, in `/proc`. Isolation
  cannot give back the time, processor use and disk space a command takes.

### Web apps

- **A web app is a launcher entry, and the browser holds the rest.** Its entry
  runs `crowbar web-app` with its address, which becomes the person's default
  browser when that is built on Chromium, and Chromium otherwise. The browser is
  chosen each time it opens, so changing the default moves every web app. A
  browser puts the site in the app ID of the window, after its own name and
  before its profile's, and `matches_app_id` compares the sites alone, so the
  dock finds the entry whichever browser it is. Nothing of a web app runs outside
  the browser, and CrowbarOS keeps none of its data. In a thread it opens only in
  a browser that gives the thread a profile of its own, so a thread never has the
  person's sign-ins through one. The caller's own control group says whose it is
  ([below](#which-thread-is-asking)), and a caller that a bus started, or whose
  thread cannot be told, is refused.
- **Reading a website for its name and icon reaches the public internet alone.**
  An address can come from a page the Agent read, so it must not lead this
  machine to something on the person's own network. Each request, after each
  redirect, goes only to a name whose every address is public, and to the very
  addresses that were checked. No proxy is used, since one would look the name up
  itself. A site on a private network can still be an app: it is not read, and
  its name comes from its address. No script runs. An icon is drawn into a PNG
  of our own from the site's PNG or ICO. A site's SVG is never drawn. One of a
  hundred bytes can take minutes, or more memory than the machine has, and only
  drawing it would tell. An SVG that the person chooses as the icon can do the
  same. For Software's form, `crowbar vendor-apps draw-icon` draws it in a
  process of its own, which ends after 20 seconds of processor time, at 1 GiB of
  memory, or when the person goes on without it.
- **A website is added as the person saw it.** Software hands the name and the
  drawn PNG to the job as part of its request, or says that there is no icon. The
  job reads no site and draws no file. The job's file leaves the picture out.
  `vendor-apps add-website`, which shows nothing first, reads the site for what it
  was not given.
- **A page that a website leads to speaks for it only on the same host, or where
  one host is below the other**, as `www.example.org` is below `example.org`. Two
  hosts below a third can have two owners, as those below `github.io` have.

### Which thread is asking

- **Each thread's processes are in a control group of the thread's own**,
  under the subtree Base hands Lever. An ungrouped thread uses
  `threads/<thread ID>`. A project thread uses
  `threads/.projects/<project ID>/<thread ID>`. Both names leave the
  thread as the unit of Stop and attribution. The reserved `.projects`
  component cannot be a thread ID. A project group or a bad ID alone
  gives a caller no thread. On Lever's client sockets an unrecognized
  path under the thread groups, a different project, or a replaced
  thread group gives the caller no person's authority either. Both
  readers understand the older layout
  ([`lever/src/cgroup.rs`](../lever/src/cgroup.rs)).
- **Project limits apply to a single shared group.** The kernel accounts
  for the whole subtree, including the harness, commands, native helpers,
  MCP servers and project actions. An action with no thread has its own
  run ID under the project. CPU quota and memory maximum belong on the
  parent. Lever checks both limits against the kernel and reports
  unavailable measurements as unknown. For each reading or change,
  Lever uses one open handle to the verified project directory.
  A replacement at the same path cannot supply part of a reading or
  inherit a limit.
  Processes keep their original group when a thread moves. New work
  must wait for the old group to empty. With only a POSIX process
  group, the harness can stay open.
  At each move Lever keeps the PID, start time and previous project of
  surviving processes. A child of a verified command inherits its
  project. Lever remembers that origin by PID and start time even
  after the parent exits. A shared MCP adapter can start a server
  on demand after the move. Its own project alone cannot identify
  the server’s project. A surviving session leader can identify an
  adopted child. The harness and its configured terminal helper can
  start new commands in the selected project. If Lever
  cannot establish the origin of a process, Activity reports its
  project as unknown. Accounting and enforcement stay unknown for
  projects sharing a session.
  Before starting work, Lever records the identities of the
  thread or action directory and its project directory in the thread
  store. An action records the managed copy it runs in, even when its
  thread works in a different folder. Placement, cleanup and checks for
  remaining work use one open handle to the action group. Review and
  automatic removal wait while the action has a worker or Lever cannot
  inspect its group. If recovery is interrupted, the project, copy and
  thread or standalone run IDs keep the copy reserved until Lever confirms
  that the action group is empty or gone. To watch the action, the
  manager verifies both the saved project and the owner directory
  before opening the group. It follows the open handle across renames.
  A replacement cannot release the original action’s copy.
  This reservation gives Lever no permission to signal a process or
  apply a limit.
  After a restart, a matching live thread group returns to Activity.
  Stop, archive and delete can still end its processes.
  When earlier workers remain, the next harness and its helpers start
  in a fresh subgroup of the same thread. A worker that replaces itself
  stays with the earlier work. A session wait can end only after Lever
  confirms that no other work is using that thread.
  Activity, Stop and copy removal apply the [same rules when checking
  earlier work](../lever/src/cgroup/observation.rs). The current session and a
  project action each have a separate scope. If a verified group has
  earlier work and the process list is incomplete, Stop can still reach
  that work and the count is unknown. An unreadable current session
  keeps its copy reserved. A Stop preview, confirmation and delivery
  each check ownership again. Delivery and retries within that operation
  use an open handle to the verified directory.
  A changed project choice leaves the original placement in force for
  those processes. A shared group with an unidentified live member gets
  no new limits. Lever ends an interrupted project action in the
  thread's nested `project-action` group or in the verified group of
  a saved standalone run. If the kernel cannot stop the group in
  one operation, Lever checks each process's membership before
  signalling it. It retries while the same action group needs cleanup.
  A replacement group or a new action gets no outstanding signals.
  With no placement record for a known thread, cleanup checks only
  its original `threads/<id>/project-action` path.
  Lever keeps the last verified placement for the life of the thread,
  even if the group empties or disappears. If recovery finds the group
  missing or replaced, it retires the recorded identity. Neither an
  empty replacement nor a missing leaf under a replacement project
  establishes that earlier work ended. When an unresolved placement
  becomes verifiably vacant, save that result before reporting the work
  finished or releasing its copy. A failed write keeps the placement
  unresolved until a later check can save it. Distinguish an empty
  group from one that disappeared. If the same group fills again,
  save that observation and show unresolved work in Activity until
  the group is verifiably empty or gone. A failed save or unreadable
  membership cannot erase this observation. The earlier placement
  gives no authority to signal the new occupant. Once the group
  disappears, a replacement cannot inherit its placement even if the
  device and inode match.
  Before inspecting the groups, recovery marks their records in the
  store. Use the same record for startup and for each retry. A failed
  write for one group must leave Lever free to save what it learned
  about the others. Clear the marks when the results commit. If a nested
  action ends while other work continues, retrying the release of its
  copy can complete recovery for that thread only while its original
  group and project are still verified. If Lever cannot mark the records,
  it stops before accepting work. An interrupted recovery leaves marked
  placements unusable. A mark on a previously empty group preserves
  that evidence for the next check. Keep the group unresolved while
  it cannot be inspected. A verified replacement retires the earlier
  identity. Once the kernel confirms the group is empty, new work can
  claim it and record a fresh placement. If Lever can read the thread
  groups but cannot create a new one, it still recovers the earlier
  workers. If the groups cannot be inspected, new starts in threads
  with saved placements must wait. A saved vacancy with no outstanding
  action still lets the person finish the thread, archive the project
  or review its copy for removal. Other threads can use process groups.
  [The manager](../lever/src/cgroup/budgets.rs) keeps these paths
  separate from permission checks and Stop.
- **Token and cost reports follow the harness session.** The adapter
  identifies the scope of a token count and separates reported cost
  from an estimate. Lever saves the latest report only when the live
  harness and the stored thread agree on the session. Changing sessions
  clears it. A session may span several projects, so these figures stay
  with the thread. The context window measures a separate quantity.
- **Each harness and each run of a project action leads a session of its own**
  (`setsid`, in [`lever/src/sys/spawn.rs`](../lever/src/sys/spawn.rs)). An app
  can remember a yes by the session of the process that asked: 1Password does,
  for its command line. In a session that threads share, a yes to one would
  count for all of them.
- **The root helper and Fulcrum read a caller's control group** to learn which
  thread it belongs to: the root helper to mark an ask as that thread's, and
  Fulcrum to hold a caller on the person's actions socket to that thread's
  rules. Fulcrum holds a caller elsewhere in Lever's control group, or whose
  group it cannot read, to a thread's rules too, as `(unattributed)`, since
  Lever's groups belong to the person's account and a thread's process can
  move between them. That account cannot move a process out of Lever's
  control group, but a thread can have a program outside it act for it, so
  this is no wall ([what is not separated](#what-is-not-separated)). Each
  reads it with code of its own, and both are held to the fixtures
  [`thread-cgroup/`](../compositor/tests/fixtures/thread-cgroup/README.md).
  The root helper's reader is `crowbar_ipc::cgroup`. The recorder, the launcher
  service, Lever and Viewer read a caller with it too.
- **A program that a bus started names no thread**, and `crowbar_ipc::cgroup`
  tells it from the person's own (`CgroupCaller::StartedByBus`). Its ask is
  drawn as the person's. Lever's person socket and Fulcrum's actions socket do
  not tell it apart, and take it for the person's.
- **A thread's ask is drawn over the Agent's surface alone** and names its
  thread. Fulcrum keeps room for the person's own ask however many of the
  threads' wait, and the root helper keeps connections free for the person's
  own acts.

### What the Agent may see and use

- **Each thread has a Wayland socket of its own**, which Fulcrum makes at
  Lever's request. A client there is checked against
  the person's account and tied to that thread. It is offered what an app is,
  less ordinary screencopy, and what no app is: capture under the thread's
  shares, the list of the windows it may see, the desktop context, the
  Agent's ops, the virtual keyboard and pointer, and the actions on windows. It is
  refused layer shell, session lock, security contexts, and Lever's own
  globals.
- **A thread's browser has a profile of the thread's own**, kept with the
  thread's files and deleted with them. The person's is never read, copied or
  changed. This holds for the browsers with a start program in Base: Chromium,
  Google Chrome, Brave, Microsoft Edge and Zen. Zen's launcher entry gives
  the AppImage the full path of the thread's profile. Only a running Zen
  with that profile can take a second link. Firefox and Vivaldi are the two
  browsers in the catalog that open the person's profile when a thread starts
  one or opens a link while it is the default browser. The Agent is told to
  start either only when the person asks for it. Google Chrome alone can start a
  thread with sign-ins the person saved for the Agent through a launcher
  action of their own. They are copied one way,
  when a thread first opens it. Only Google Chrome's windows of a thread have an
  app ID of their own, so the shell never takes one for the person's. Threads
  run as the person's account, so this keeps sign-ins apart and is not a
  boundary against a thread's processes.
- **A window a thread opens is the thread's.** The thread lists, captures, and
  uses it with no share. Another thread needs a share to reach it, as every
  thread does to reach one of the person's windows.
- **The person's launch brings the window that answers it.** An app a thread
  started may answer a launch from the shell. For each launch the shell
  announces, Fulcrum gives it a token that works once. The shell passes it to
  the launcher service, which sets it in the app's environment
  (`XDG_ACTIVATION_TOKEN`), and the app's process that answers presents it
  through xdg-activation. That window comes to the person's workspace and
  stays the thread's ([`compositor/src/activation.rs`](../compositor/src/activation.rs)).
  A window the person opens from one of the thread's windows on their own
  workspace, moments after their own key or button there, comes to them too.
  Studio Settings, Lever Settings and Software hand a second start to the running copy
  over their control sockets, and GPUI cannot present a token there. The second
  process finds the running window by its app ID and presents the token for it
  with `activate_window` on `crowbar_windows_v1`.
  Fulcrum never matches a window by its app ID. The launcher service takes a
  token on the shell's socket alone, and one a client asks Fulcrum for
  activates nothing.
- **Fulcrum holds every share and allowance and enforces them**
  ([`compositor/src/shares/`](../compositor/src/shares/)).
  The shell asks for one over its control channel, and Fulcrum takes the
  request only while the desktop is unlocked, the Agent's surface is showing,
  and it has just seen the person's own input there. Shares are kept in
  memory alone, and end when Lever or Fulcrum restarts.
  Version 3 of Lever's private `crowbar_agent_manager_v1` lets Lever ask
  whether one thread covers another's root and share allowances before
  a send or Stop. Fulcrum checks both threads and the destination's pending
  share alias together. It compares the resource, kind of access and pinned
  workspace, including one-use shares. The check grants, transfers and
  consumes no access. Lever accepts a reply only for the pending serial
  on the same connection, before its deadline.
  Version 4 lets Lever ask that a long-idle thread's windows close. Lever
  keeps the time and names the windows it takes to be unseen. Fulcrum asks
  only those of them that still are, since only it knows what the person
  sees now.
- **An app is offered what a program is on any desktop**, ordinary screencopy
  included. It is refused the capture and the list of windows that go by
  shares, virtual input, the actions on windows, and every one of the Agent's
  globals. It is refused layer shell and session lock too, so only the shell
  draws the bar, the dock, the launcher, the wallpaper, and the lock screen.
- **Recording is the person's, and a thread's through Fulcrum.** Fulcrum's
  recorder socket refuses every process in Lever's control group. The
  recorder's own refuses a thread's and what a bus started, and takes from
  Lever's only a ticket that Fulcrum gave. The catalog names the `record`
  actions in `person_only`, and
  Lever makes no tool of them: `start_recording` and `stop_recording` are
  Lever's own. The person's recording spends no share and draws no outline. A
  thread's does both, and the shell's mark shows for as long as the recorder
  makes either.
- **Only the person's hand gives the Agent the microphone.** Fulcrum asks for
  each recording that is to have it, and takes the answer from a real key or
  button as it does for an act as root. No share names a microphone, so there
  is none to give, keep or cover with YOLO mode.
- **The camera is the shell's to turn on, and never in a thread's recording.**
  The recorder takes a request for it on the shell's socket alone. It lets go of
  it before a recording begins that someone else asked for, and gives nobody one
  while a thread's is made or about to be.
- **Only the recorder reaches Fulcrum's recorder socket.** Its folder is open
  to a group that runit's script gives that service and no login has, so a
  program of the person's gains no way to capture a covered window or to
  record with no mark. Such a program can ask the recorder for a recording,
  as `crowbar record` does, and the mark shows. That includes one an app's
  launcher entry starts, whoever wrote the entry, and not one that a bus
  starts. The recorder still runs as
  the person, so the group stops no program that the kernel lets trace the
  recorder's process ([what is not separated](#what-is-not-separated)).
- **Lever's tool socket tells one thread from another** by a secret Lever
  gives each harness in its environment, never on a command line
  ([`lever/src/mcp.rs`](../lever/src/mcp.rs)).

### Where the machine is

[`crowbar-zone-suggestions`](../base/README.md#time-zone-suggestions) asks an
outside service where the machine is, with nobody asking it to.

- **The call goes to `https://ipapi.co/timezone/`** and nowhere else, through
  the lookup in `crowbar_actions::zone_suggestions`. It carries no key, cookie
  or name of CrowbarOS. The service sees the machine's public address and
  answers with a time zone's name.
- **It is made once for each new network.** A failed lookup is tried again
  after 5 minutes, then twice as long each time, up to a day. With the
  setting off, or in a file that cannot be read, no call is made and one
  under way is stopped. The lookup reads the setting itself, before it starts
  and while it runs.
- **A VPN or another tunnel is no new place.** The kernel says which link
  would carry the traffic. Only a gateway on Ethernet or Wi-Fi counts. An
  IPsec VPN with no link of its own is not recognised: its traffic leaves by
  the network's own link, so the network is looked up, from the VPN's public
  address.
- **The answer is not trusted.** It is at most 66 bytes, follows no redirect
  and is used only when it names a zone the system ships. It changes nothing.
  It becomes an offer, and only the person's press of Switch, on the same
  network and with the time zone unchanged, calls `time-zone set`.
- **What is kept says little.** A network is a salted hash of its gateway's
  address and link address, with its time zone and what the person kept. No
  address or network name is written. Two times are. While a network has no
  time zone yet, the file has when it may next be tried, from which the last
  try follows. The service's log dates each lookup, without naming the
  network.

### The lock

- **Fulcrum starts locked**, and while it is locked it shows the shell's lock
  screen and nothing else, and gives input to the lock screen alone
  ([`compositor/src/lock.rs`](../compositor/src/lock.rs)). The shell gives
  each display a layer surface of its own. A display without one is blank. The
  keyboard goes to one that asks for exclusive keyboard interactivity, or to
  nobody, and only the surface with the sign-in controls asks.
- **Only the unlock authority unlocks.** The unlock helper takes the
  password from the shell's account alone, checks it against `/etc/shadow`,
  and only then tells Fulcrum to unlock, at a socket only root may use. The
  shell's word does not unlock the desktop.
- **The person's programs may lock and never unlock.** `crowbar power lock`
  and **Lock Now** in Studio Settings send `lock` over the settings bridge,
  which carries no `unlock`. The shell goes by the caller's control group and
  refuses `lock` to an Agent's thread, to Lever, to a program that a bus
  started and to a caller it cannot identify. A thread that could lock the
  desktop over and over would keep the person from stopping it, since
  Super+Escape does nothing while the desktop is locked. The catalog names
  `power lock` in `person_only`, so Lever makes no tool of it.
- **Nothing of the person's is taken or used while the desktop is locked.**
  A thread goes on working in its own windows.

### An identity check

An app such as 1Password asks the system whether the person is at the machine
before it unlocks. That is no act as root, so it is [no
ask](../compositor/README.md#identity-checks), and it is no way round one.

- **Fulcrum draws the card and takes the password**, and gives it to the unlock
  helper alone. The person's CrowbarOS password belongs only on the
  compositor's own cards, an ask as root or an identity check. No app, no part
  of the shell and not the identity service ever has it. Nothing but the
  password answers: neither YOLO mode, nor a root allowance, nor the confirm
  chord. It never shows while the desktop is locked, and takes no password
  while no display shows it.
- **The identity service holds polkit's name and grants nothing.** It answers for the
  actions in `crowbar_ipc::identity_check` alone and refuses every other. It
  runs as an account of its own, and only that account may hold the name.
  Base has no polkit, no session tracker and no setuid file for this. The cost:
  an app that uses more of polkit than its two calls does not work.
- **The unlock helper decides.** It speaks no D-Bus. It reads for itself which program
  the asking process runs, which has to be the action's own, in place as the root
  helper's record of the app's system files says, and looks at both again once the
  password was right. The identity service asks it which apps are there, so that rule is in
  one place. A yes unlocks nothing
  and does not reach the root helper. After a card that ended without the password
  it refuses every check for a while, so no program can hold the desktop with cards.
- **A yes is no proof against another program of the person's.** It says which program
  asked, and that it was still there when the password was right. Another program of
  theirs can start the real app and have it ask. It can also choose the words on the
  card and read the answer, over a bus connection that a process opened before it
  became the real app, and a process can become another program after the last look.
  The card gives those words as the request's, not the app's, and an answer
  grants nothing on the machine ([what is not separated](#what-is-not-separated)).
- **What the app does with a yes is the app's own rule.** 1Password remembers one for
  a while and asks no more. For a thread that is right only as a root allowance is: for
  that thread alone, and for a time. CrowbarOS cannot enforce it. So it is a condition for
  listing an app, and is tried with an account before the app is listed. An app in which a
  yes to one thread or terminal serves another thread is not listed. 1Password was
  [tried so](development/1password-2026-12-27.md), and its yes to `op` goes by
  [session](#which-thread-is-asking).

### An app only the person uses

An app that keeps the person's secrets may ask for them in a window of its own, where
one click is a yes. 1Password does, before its command line gets in.

- **Only the person uses these windows.** No thread clicks, types, drags,
  pastes or takes a command or control act there, whatever share or allowance
  it has, with YOLO mode on, and in a window it opened itself. Fulcrum refuses it before it looks at
  shares, for Lever's ops and for the virtual pointer and keyboard on a thread's socket, and
  the refusal leads to no ask for a share
  ([how](../compositor/README.md#apps-only-the-person-uses)).
- **The program that runs decides.** Fulcrum cannot read which one it is, since it runs as
  another account, so it asks the unlock helper. The programs are those of
  `crowbar_ipc::identity_check`, and the list is written nowhere else.
- **Not knowing never lets input through.** Fulcrum asks as an app makes a window. Until the
  helper's word comes, input to that window is refused at once and never held for later.
- **It is no wall against a program made to get around it**
  ([what is not separated](#what-is-not-separated)).

### Art on the idle desktop

[Base](../base/README.md#murmuration-idle-art) bundles a pinned
[Murmuration](https://github.com/crowbaros/murmuration) player and The Fjord
for offline playback. The image builder sets Automatic once in the factory
home. Login and upgrades leave the person's choices alone. Fulcrum owns
the idle clock, waking input and the decision to show a picture.
The [launcher](../base/launcher/README.md#idle-art) checks the person's
preference and the installed pair and runs the player as the person.
The launcher starts before the person's shell. Studio Settings and
`crowbar idle-art` share its account file at `~/.config/murmuration/idle.json`
regardless of a terminal's `XDG_CONFIG_HOME`.

After two idle minutes Fulcrum can send the launcher a
[private invitation](../compositor/tests/fixtures/idle-art/README.md).
**Start Screensaver** in the command launcher asks Fulcrum for a single
manual invitation through the [shell control channel](../compositor/tests/fixtures/shell-control/README.md).
It can play with automatic starts off. The request changes no preference
or power deadline. Fulcrum waits up to two seconds for the activating
key or button to come up and checks eligibility again before dispatch.
Both routes require the same trusted launcher and verified pair.
The Wayland connection in that invitation identifies the player. A window's
title, app ID and user ID cannot grant that role. The connection offers
outputs and drawing, with no seat, clipboard, capture, idle inhibitor or
lock interface. This limits that connection. The player still runs with
the person's ordinary file permissions.

The launcher reads the wake choice before starting the player and can
request keyboard-only dismissal on the invitation stream. Fulcrum hides
the pointer and consumes the waking input. With **Wake on mouse** off it
also consumes pointer activity while the picture is visible, without
moving the idle clock or sending that input to a window. A key ends the
visit in either mode. A protected ask, a screenshot or stream, a visible
idle inhibitor, lock, switching away, the suspend deadline or unplugging
the last display showing the art always ends it. Each output drives its
own picture's frame callbacks.
Temporary blockers defer another offer by the art delay. A failed launch
waits for new activity. Fulcrum removes the picture and closes the
invitation without waiting for the player. The launcher closes the player's
input pipe and reaps it. A missing, failed or stalled player cannot move
the lock or suspend deadline. Only the shell can draw the lock screen.

### External credentials

A writable turn or one of its native subagents can use `request_secret`
on Lever's Crowbar bridge. A delegate limited to reading cannot.
The tool asks for external credentials only. Local acts as root still use
`run_as_root` or `run_as_root_in_order` and Fulcrum's protected ask.

Lever keeps the reason, link and field descriptions in memory while the
card is open. The person answers through `answer-secret` on the surface or
person socket. The first submission or decline settles the request for
every attached client. Asking for the same label, link and fields in the
same thread and goal returns the open card's ID and deadline. A request
key belongs to one turn and caller, including a caller that joins an
existing request. Reusing it for another form there fails. The bridge
waits 180 seconds by default and at most 200 seconds. If a second caller
joins, the wait ends early and both callers receive `pending`. Otherwise
the bridge returns paths for a submission during the wait and `pending`
when the wait expires. A pending card stays open for up to an hour from
when it opened. Both deadlines count time asleep.

After the call returns, the request belongs to the thread. It stays open
if that turn is interrupted while Lever is running. A late answer
goes to a working turn of the same goal if the harness can take it. If
the harness declines or cannot take it, Lever starts one turn when the
thread is free. Lever records submission, then marks delivery in progress
before sending paths. A retry returns `submitted` while delivery is
pending. The harness can confirm a follow-up by accepting the prompt,
answering, taking an action, calling a tool or finishing successfully.
A harness that can run its own turns must report acceptance or successful
completion of that prompt. A turn reference or unattributed output can
belong to a background report.
Once the harness takes the prompt, the same key returns `provided`
without paths. The Agent can ask for a correction with a fresh key
in that turn. A later failure does not reverse the delivery.

A follow-up that cannot start or that the harness explicitly refuses
is undelivered. If a steer or a sent prompt ends without confirmation,
Lever reports an uncertain delivery, erases the files and blocks
another request for that form in the receiving turn. Lever checks
the session, Model, folder, goal and write access before delivery. Only the
harness gets the file paths, in context held in memory. The follow-up
message names the requesting turn. The answer values stay out of the
thread record, broadcasts and logs.

Decline, Stop, archive, deletion, expiry, a change of recipient and a
restart close the card. Stopping current work closes every card in the
thread. A Stop scoped to an older turn affects only that turn. Stopping
a follow-up while it waits behind a report closes unsent input as
`stopped` and leaves the report running. History keeps the request
label, attribution and outcome. Lever skips harness commands and uses
the next ordinary prompt to tell the thread why input was unavailable
or delivery was uncertain. Only when the harness takes that prompt
does Lever clear the outcomes it included. A refusal leaves them for
the next ordinary prompt. Restart closes
unsent submissions as `restarted` and unconfirmed deliveries as `uncertain`.
Deleting the thread also deletes its pending outcomes. A delivery that
can start or is in progress holds off deletion. If the harness is off,
deletion erases the queued input.

The person can also attach a credential to a message with **Add a secret**
or `/secret`. The drawer saves only public names and attachment IDs with
a draft. It holds values in wipeable memory until delivery or removal.
A local check for a [short list of key formats](../apps/shell/README.md)
keeps a matching paste out of the draft until the person chooses.
Restarting the shell discards unsent values. Restored chips require a
new value or removal. Discarding a draft, Stop, archive and deletion clear
the corresponding values.

The `secrets` field of a person's `send` request travels in a private
frame. Lever requires writable access. It prepares the files before the
message or queue entry commits, then passes only the names and paths to
the record, clients and harness. A rejected write discards the files.
Lever refuses a send if its text, names or shared clipboard or selection
repeat an attached value. Stopping a send that awaits a history read or
a capture discards its values immediately.
A steered message and a queued message keep the same paths through
delivery. Taking back the queue entry removes its files. A change of
Model or harness retires delivered files. A message still waiting for
its turn or session keeps its own files until dispatch. Lever checks
the effective access and that the paths still name the files it created.
If the files are gone, the person must attach the values again in a new
message. Retry cannot replay a private attachment.

Lever writes one file per supplied field, mode `0600`, under
`$XDG_RUNTIME_DIR/crowbar-lever/secrets/<thread-id>/` on tmpfs in a
directory of mode `0700`. It offers no disk fallback. Lever overwrites
the files with zeroes and unlinks them on failed delivery, Stop, archive, deletion, Move
to another harness or Model, shutdown or expiry after 24 hours, whichever
comes first. Startup clears stale files. A Fork, Side or delegated thread
gets no file from its parent. A program can save a credential when the
person's task calls for it. Lever cannot erase a copy that program keeps.

An action that needs such a value takes the file's path, never the value.
`network connect` reads a Wi-Fi passphrase from its `passphrase_file` this
way, so Lever's record of the call holds a path.

Lever holds a wipeable copy of each masked value of six bytes or more
while its file exists. If Stop, archive, Move or a Model change clears the files
during a turn, matching continues until the turn and its subagents finish,
within the same 24-hour limit. Lever replaces exact matches in the
thread's text, thoughts and act output with `[redacted]` before saving or
broadcasting, including matches split across chunks. It treats paths
sent with late answers the same way in those streams. It refuses permission
requests that would show those values. Visible fields such as login
names, short codes, transformed values and output sent directly to a
harness can still be exposed. Use
standard input and keep credentials out of arguments, traces and output.

### What is not separated

Apps, Lever, and every harness run as the person's account, so file
permissions separate none of them from the person's files or from each other.
That includes the temporary files used for external credentials.
A thread is told from another by its control group and its socket, and by no
account of its own. A thread's process can move to another group of Lever's,
or have Base's launcher service start a program outside them, which then counts
as the person's. The apps' socket takes any program of the person's account,
so the shares bound what a thread is given on its own socket and are no wall
around a program that runs as the person. The vision keeps it so: the Agent
acts with the person's permissions, and compartments are not part of the
plan. See [the trade-offs](#trade-offs).

The checks that go by a control group tell a mistake or a simple detour from
the person's own act. A thread in full access still has ways to a program that
they take for the person's:

- `crowbar apps start --for person` starts any launcher entry, one the thread
  wrote included, through the launcher service. It runs outside Lever's
  control groups and the buses'. That is what the action is for.
- The person's startup files and `~/.local/bin` are the thread's to write, and
  run at the person's next terminal.
- A program of the person's that runs already and starts others when asked, such
  as a `tmux` server or an editor, starts them in its own group.
- SSH to the machine itself, once the thread has added a key to the person's
  `authorized_keys`, gives a login outside both.

[An app only the person uses](#an-app-only-the-person-uses) is kept from a
thread's input through Fulcrum, not from the person's programs. The kernel
names the process that connected to Fulcrum, so a program that hands its open
connection to another process is judged by the first, and a copy of the app in
another folder is another program. An app opened inside another compositor's
window, as in a nested Fulcrum, reaches Fulcrum as that compositor, so a click
in the outer window goes on to the app. The accessibility bus lets any program of
the person's act on an app's controls, and those acts do not pass Fulcrum. An
app may offer no controls there until whatever starts it asks for them.

The group of the person's buses has a cost for the person. An app of theirs
that the session bus starts, as it does for a launcher entry with
`DBusActivatable=true`, or that the portal opens for a link or a file, is not
taken for the person either, nor is what it starts. In such a terminal `crowbar
record`, `crowbar system-copy`, previewing or applying a theme with `crowbar
theme`, `crowbar viewer jump` to their own windows and a look into a Viewer
offer are refused, `crowbar time-zone set` asks first, and no act as root takes the password in place of the
ask. Super+Print, the shell and Foot, the terminal Base ships, are not
affected. Nor is any app that the launcher service starts by its command, unless
it hands its windows to a process that a bus started, as GNOME Terminal does.

A [copy of the system](#an-act-as-root) is separated from the real one, and
only while a command runs in it. Its files, its record of the system it was
made from and the name of the thread that made it belong to the person's
account, so any program of theirs can change them from outside. What
`system-copy changes` reports is therefore no proof for an act as root. The
root helper compares with the real files itself, and the ask shows what it is
about to write, wherever that came from.

PipeWire is another place where nothing is separated. It serves every program
of the person's account, so a harness whose own sandbox leaves it open can
listen to the microphone or to what the desktop plays without the recorder, and
no ask or mark of ours shows it.
[Lever's README](../lever/README.md#what-a-recording-holds-and-does-not) says
which harnesses were found to reach it.

## The action layer

`crowbar-actions` is where an act on the machine is written. An action has a two-word name (`<thing> <act>`, as
`power set` or `software install`), typed arguments, a typed answer, and two
facts about it: whether it changes anything, and whether it needs root.

A [window's tree](#a-windows-tree-of-controls) also describes acts on
controls and the app's own commands. GPUI reports registered command
names on the frame's focus path and at app scope. These names are
untrusted window content. A thread takes one through Fulcrum's window
input rules. It creates no entry in the machine's action catalog.

Three callers reach the same action:

- **The person's apps and the launcher service** link the library and call
  the action's function.
- **The `crowbar` command** (`crowbar-cli`, in
  [`libs/crowbar-actions/cli/`](../libs/crowbar-actions/cli/README.md)) is the
  library at a terminal, at a console, and over SSH. `crowbar describe` prints
  the catalog of every action, and `crowbar describe <thing> [<act>]` prints
  only the entries named.
- **The Agent** gets each action as a tool. Lever links no action: it runs
  `crowbar describe` and makes a tool from each entry. It runs the `crowbar`
  command to carry out one that needs no root, as the thread that called it,
  and sends one that needs root to the root helper, marked with the thread.
  For an action the catalog names in `prepared`, whose arguments do not hold
  the act, `crowbar <thing> <act> --prepare` first prints the act to send
  ([`lever/src/actions.rs`](../lever/src/actions.rs),
  [`lever/src/service/root_asks.rs`](../lever/src/service/root_asks.rs)). A
  new action reaches every harness with no change to Lever.

**A change that takes long runs as a job.** `crowbar_actions::job` starts the
`crowbar` command in a process of its own, in a process group of its own, so a closed
window, a closed terminal or the end of a thread's call leaves it running. It
stays in its caller's control group, so the root helper still tells a thread's
from the person's. What it does is a small file in the person's state folder,
written whole each time, that the app, the command and the Agent read alike. The job
holds a file lock for as long as it lives. The kernel lets go of that with the
process, so a job that was cut short is told from one that runs without a
service to ask. `software update-everything` runs as one. When a thread calls it,
the job ends with that call until the person says yes, so a Stop still takes the
ask back. One app or package that a program has installed, updated or removed for
the person runs as one too: `crowbar_actions::software::app_job` starts `crowbar
software job` with what to do as the first line of its input. No thread's call
starts it, so its ask stays when the program that started it goes
([their files](../libs/crowbar-actions/README.md#jobs)).

An action that needs root sends a named act to the root helper, and the trust
model above decides whether it runs. The caller supplies services that
depend on the host through ports in the dispatch's context (`DispatchContext`, in
[`dispatch/`](../libs/crowbar-actions/src/dispatch/mod.rs)): Fulcrum's
settings bridge (`FulcrumBridge`), Fulcrum's actions on windows
(`WindowsPort`), the vendor-app installer (`VendorAppsPort`), the
theme download and archive reader (`ThemePackagesPort`) and the prompt for a
Wi-Fi passphrase (`PassphrasePort`).
`crowbar-vendor-apps` implements the installer and the theme reader above the
actions library. The command supplies both, and asks for the passphrase at
its terminal. Theme Studio can install and review updates
from local folders through the actions library without linking an HTTP
client or archive reader. For an Omarchy theme from the marketplace or GitHub,
Studio and the command use the same [readers](appearance/architecture.md#local-color-imports)
in `crowbar-actions`. It needs only the palette, its attribution and
selected pictures, so it can skip release archives and the installer.

A harness's sandbox can hide the person's settings from a command in its
terminal. Every action takes its settings path through one check
(`visible_settings`), which refuses there, so
[hidden settings](../libs/crowbar-actions/README.md#settings-a-sandbox-hides)
never pass for a new account's. The Agent's tools run outside that sandbox.

The catalog's types are `crowbar_protocol::describe`, which `crowbar-actions`
writes and Lever reads. [The actions' README](../libs/crowbar-actions/README.md)
lists every action.

The [spelling actions](../libs/crowbar-actions/README.md#spelling) own
the switch and personal words. They validate one word with
`crowbar-spelling`. The catalog exposes only the preference in replies.
[Studio Settings → Input](../apps/studio-settings/README.md#input-and-power)
controls the default-on preference. Editor subscribes directly. The
[launcher](../base/launcher/README.md#spelling) subscribes for the shell
on its existing socket. Both apps keep drafts and checks local.
[The UI toolkit](../libs/crowbar-ui/README.md#spelling-settings) shares
a dictionary within each process. A change, disable or lost connection
invalidates outstanding checks. Each app supplies the way to save one
explicitly added or removed word.

The [time format actions](../libs/crowbar-actions/README.md#time-format)
save the choice of 12-hour or 24-hour time. `crowbar-protocol` holds its
file name, schema and formatter so Lever can read the saved choice for
reminders without linking the actions. An app that shows times subscribes
directly. The [launcher](../base/launcher/README.md#time-format) subscribes
for the shell. [The UI toolkit](../libs/crowbar-ui/README.md#time-format) holds
the current choice in each process and redraws its windows on a change.

## Appearance

The [Appearance plan](appearance/architecture.md) gives the person's
desktop one owner in `crowbar-theme`. It keeps a copy of the applied theme,
its wallpaper, the person's preferences and the lock screen's own wallpaper
in one record. A preview is
temporary. Only an explicit choice changes the saved record. Generated app
settings follow that record.

Appearance changes go through `crowbar-actions`. The shell reaches personal
state through the launcher service. Fulcrum receives bounded frame settings
and retains control of trusted surfaces. Lever discovers the actions in
the ordinary catalog. [A fresh account](appearance/architecture.md#storage-and-first-save)
uses the embedded defaults until the first save.

[Colors belong to a theme and every other choice to the person](appearance/architecture.md#which-value-wins).
Style, density, fonts, text size, icons, cursor and reduced motion hold for
every theme, so nothing has to be kept per theme or locked. High contrast
is a pair of themes. Editor subscribes to the desktop's palette. Foot and
Ghostty receive managed files after a change. Personal configuration and
edited palettes stay untouched.

[Display color resolution](../libs/crowbar-theme/src/accessibility.rs)
checks the ink on ordinary and selected surfaces. It can repair a role or
use the embedded palette for the same tone. Reduced motion or a high
contrast theme suppresses transitions. The shell, native apps and
generated app settings share these decisions. The [Settings portal](../base/portal/README.md)
reads the color scheme and contrast from the same record.

Every change is one call of the [appearance actions](../libs/crowbar-actions/README.md#concurrent-edits),
which takes a theme, a wallpaper, preferences, the lock screen's wallpaper or any
of them and merges it
with the latest desktop under one per-person lock. A caller that must not
act on a desktop the person has not seen passes the revision it read. Reads
take no lock. The record also holds the desktop before the last change, so
[Undo](../libs/crowbar-actions/README.md#undo) is one more save. An
interrupted save leaves the last published desktop in effect.

Clients subscribe before reading the initial choice. On the person's
account the [theme watcher](../libs/crowbar-theme/src/store/watch.rs)
uses directory notifications to follow the first publication and later
replacements. A worker takes one fresh snapshot after a burst or a queue
overflow. The portal signals changes to the color scheme and contrast
independently. Views in a native app share a subscription.

[The library](appearance/architecture.md#the-library) lists each theme once
by its ID, whether CrowbarOS ships it, the person installed it or they made
it. Every theme is edited in its place. The person's edit of a shipped or
installed one is a folder of its own over the untouched original, which a
reset uncovers. [Theme Studio](../apps/theme-studio/README.md) and the
[theme actions](../libs/crowbar-actions/README.md#make-and-edit-themes)
open a theme in memory and save it against the version they read. Saving
never changes the desktop. Applying is a separate choice.

For [color imports](appearance/architecture.md#local-color-imports)
the editor and `theme create` use the reader in `crowbar-actions`.
The reader applies the same conversion and image checks to local themes
and Omarchy themes from the marketplace or GitHub. It returns the palette, verified
pictures and a report for review. [Color plans](../libs/crowbar-theme/src/editing/)
resolve role links, opposite tones and corrections in `crowbar-theme`.
[Wallpapers](appearance/architecture.md#wallpapers) of every theme and the
person's own go with any theme. `crowbar-actions` lists, adds and removes
them for Settings, the terminal and the Agent. `crowbar-theme` says how one
is placed, dimmed and tinted, and the shell draws that on the GPU.
[Agent artwork](appearance/architecture.md#agent-artwork)
checks Lever's image generation capability without reading thread history.
Settings, Theme Studio and the terminal can request a wallpaper directly from
the displayed destination. Settings files it with the person's wallpapers.
The Agent uses its thread's generator and returns
one result, which becomes a new theme in the library.

[Portable export](appearance/architecture.md#portable-export) uses
`crowbar-theme` for resolving local parents, flattening palettes and
checking the standalone result. The shared `theme export` action owns
the review, confirmation and creation of a new local directory. Theme
Studio gets the proposed name from Files. The CLI follows the same
review and verification steps. Export leaves the desktop and the library
alone.

[Theme installation](appearance/architecture.md#installed-releases)
keeps downloads, author releases and the person's own themes separate.
`crowbar-actions` checks the package inventory, digests and catalog IDs
and publishes a complete family under the appearance writer lock.
`crowbar-theme` resolves local dependencies, verifies palettes and
artwork, and reads the installed indexes.
[Release updates](appearance/architecture.md#release-updates) use the
same writer. The shared `theme update` action compares releases and
requires a matching review code to change the selection or pin.
One atomic selection names the current and previous immutable releases.
A separate Apply chooses a variant for the desktop.

The shell opens one [launcher subscription](../base/launcher/README.md#what-it-serves-the-shell)
for appearance and library changes. It fetches preferences, active colors,
the library and the wallpaper header together on a separate request. The
launcher reserves a separate slot for the subscription. A sequence gap or
reconnect prompts a new snapshot. Idle clients do no timed checks of the
saved theme.

The launcher holds [desktop previews](appearance/architecture.md#apply-preview-and-recovery)
in memory. It identifies the owner from the socket peer and reserves a
sequence before staging pixels. A trial ID can keep only the reviewed
choice. Unsaved edits have no Keep action. A lock, loss of the shell
connection, expiry, loss of a connected owner or a new saved theme or
wallpaper clears the overlay. The shell applies the displayed palette and
style to [ordinary frames](#window-frames). When a
[protected ask](../DESIGN.md#trusted-surfaces) first opens, Fulcrum
classifies the canvas as light, neutral dark or dark. Only that choice
reaches the card. The three palettes, authority mark, text, layout and
input rules belong to Fulcrum. The choice stays with the question through
a theme change or a return to the queue. The portal and generated app
settings follow only saved revisions.

On an unlocked desktop without a protected ask, Fulcrum sends
`theme_switcher`, `background_switcher` or `appearance_settings` to the
shell for Super+Shift+T, Super+Shift+B or Super+Shift+A. The
[Quick Theme Switcher](../apps/shell/README.md#quick-theme-switcher)
reads bounded thumbnails and theme details from the launcher. Favorites
are private to the account and separate from the desktop. Enter keeps the
displayed connected trial. Customize ends it and opens the theme in Theme
Studio.

Fulcrum owns [Super+Ctrl+Shift+R](../compositor/README.md). The entire
chord must come from the person on an unlocked desktop with no live ask.
Fulcrum immediately restores its default frame and colors. The
`reset_appearance` event tells the shell to draw the embedded defaults
and ask the launcher for the same [recovery action](../libs/crowbar-actions/README.md#recover-a-readable-desktop)
the person can run from a terminal. The action keeps reduced motion and
needs neither a readable record, the previous picture nor the library.
Each later record keeps the latest reset number. A preview from before
that revision cannot overwrite recovery.

The theme ID and background identify the selected design. The
[wallpaper header](../libs/crowbar-theme/README.md) identifies the source
of the displayed pixels. Viewer marks a personal picture and the library
marks a bundled image. Applying a theme saves the bundled image's revision
as the optional `background_revision` in the record. A bundled background
is selected only while that revision matches the pixels.
When there are no separate pixels, the launcher reports which background
names in the active theme resolve to the shell's built-in artwork. A theme
can use one of those names for a picture of its own.
An unmarked image stays private until the person
chooses what to do with it. The launcher gives the shell the header and
bounded pixels for the same revision, and the same for a lock screen that has
its own wallpaper. It keeps personal paths out of both
replies. The [reader fixtures](../libs/crowbar-theme/tests/fixtures/saved-appearance/README.md)
hold the action library, theme store, launcher and shell to that contract.

For [original wallpapers](appearance/architecture.md#wallpaper-on-each-display)
the launcher reports the family supplying the active catalog entry.
On a bundled pixel transfer it decodes only the matching installed system
artwork to verify the picture. The shell requires both answers to agree
before it draws or reuses a native frame. The built-in painters belong to
`crowbar-theme`. The shell owns the bounded worker and cache. Its
[GPUI wallpaper layers](../third_party/gpui/patches/README.md#layer-pixels)
keep the display's physical pixels and Wayland's logical destination.

## The crates and their layers

CrowbarOS organizes its Rust crates into two Cargo workspaces:

1. **Root workspace** ([`Cargo.toml`](../Cargo.toml)): shared libraries (`libs/`),
   Base services (`base/`), Lever, its client and the remote bridge (`lever/`), desktop apps
   (`apps/`), and workspace tooling (`xtask/`).
2. **Compositor workspace** ([`compositor/Cargo.toml`](../compositor/Cargo.toml)):
   Fulcrum (`crowbar-compositor`), its protocol code generator (`fulcrum-codegen`),
   its low-level crates (`fulcrum-sys`, `fulcrum-wire`), and its test probe
   (`crowbar-probe`). Excluded from the root workspace with its own `Cargo.lock`
   and CI workflow.

### Root workspace layers

```text
  Layer 4 (leaf packages — no crate may depend on these)
    apps/*                 base/*                  lever/, lever/client, lever/remote
    libs/crowbar-actions/cli (the crowbar command: no UI crates)
      │                      │                       │
      │                      ├──► base/person        │
      │                      │    (helpers and       │
      │                      │    launcher only)     │
      ├──► crowbar-ui        ├──► fulcrum-wire       ├──► fulcrum-wire (lever only)
      │       │              │    (recorder only)    │
      ▼       ▼              ▼                       ▼
  Layer 2 (domain — headless, no UI crates)
    libs/crowbar-transfer (base/transfer only)
    libs/crowbar-markup ──► crowbar-theme
    libs/crowbar-spelling  libs/crowbar-vendor-apps (Software, Lever Settings, the crowbar command)
                             │
                             ▼
    libs/crowbar-theme     libs/crowbar-actions (also ──► crowbar-spelling, fulcrum-wire)
      │                      │
      ▼                      ▼
  Layer 1 (foundation — no UI crates, and no workspace deps but one)
    libs/crowbar-calc      libs/crowbar-fs        libs/crowbar-protocol
                                                    │
                                                    ▼
                                                  libs/crowbar-ipc
```

| Layer | Crates | Allowed dependencies | Forbidden dependencies |
| --- | --- | --- | --- |
| **Foundation** | `crowbar-calc`, `crowbar-fs`, `crowbar-ipc`, `crowbar-protocol` | External crates only (`crowbar-calc` has zero dependencies). `crowbar-protocol`, the desktop's wire contracts, may also use `crowbar-ipc`, the transport they travel over | Any other workspace crate, `crowbar-ipc -> crowbar-protocol`, `fulcrum-*`, GPUI/UI crates |
| **Domain** | `crowbar-markup`, `crowbar-spelling`, `crowbar-theme`, `crowbar-actions`, `crowbar-transfer`, `crowbar-vendor-apps` | `crowbar-markup` uses `crowbar-theme` for contrast. The other Domain crates may use Foundation crates. `crowbar-actions` may also use `crowbar-theme`, `crowbar-spelling` for word validation and `fulcrum-wire`; `crowbar-vendor-apps`, the installer engine, may also use `crowbar-actions`, whose vendor-app and theme package ports it implements | `crowbar-ui`, GPUI/UI crates, `apps/*`, `base/*`, `lever/*`, `crowbar-compositor`, `fulcrum-sys`; `crowbar-actions -> crowbar-vendor-apps` and `crowbar-actions -> crowbar-transfer`, so a program that links the actions and installs nothing links no HTTP client and no archive reader |
| **UI toolkit** | `crowbar-ui` | `crowbar-theme`, `crowbar-spelling`, Foundation crates, `gpui-pre` / `gpui-component` | `crowbar-actions`, `apps/*`, `base/*`, `lever/*`, `compositor/*` |
| **Apps** | `apps/*` (11 workspace crates) | `libs/*` except the `crowbar` command and `crowbar-transfer`, GPUI crates | Other `apps/*`, `base/*`, `lever/*`, `compositor/*` |
| **Command** | `crowbar-cli`, the `crowbar` command (`libs/crowbar-actions/cli`) | Foundation and Domain crates except `crowbar-transfer`. It hands `crowbar-vendor-apps`'s engine to `crowbar-actions`'s dispatch. Its tests alone use `fulcrum-wire`, to stand in for Fulcrum | `crowbar-ui`, GPUI/UI crates, `apps/*`, `base/*`, `lever/*`, `compositor/*`; no crate may depend on it |
| **Base** | `crowbar-helpers`, `crowbar-identity`, `crowbar-launcher`, `crowbar-notify`, `crowbar-portal`, `crowbar-recorder`, `crowbar-transfer-service`, `crowbar-vendor-updates`, `crowbar-zone-suggestions`, and the library `crowbar-person` | Foundation crates. Only `crowbar-transfer-service` may link `crowbar-transfer`, the LocalSend engine. `crowbar-recorder` may also use `fulcrum-wire`, to capture. `crowbar-helpers`, `crowbar-identity` and `crowbar-launcher` may also use `crowbar-person`, the one library in Base, which holds the person's account and the environment their programs start with, and itself takes Foundation crates only. `crowbar-launcher`, `crowbar-notify`, and `crowbar-portal` may also use `crowbar-theme`, and `crowbar-launcher` uses `crowbar-actions` for power, spelling, time format, desktop entries, how many updates are ready, Transfer discovery and applying a theme. `crowbar-vendor-updates` uses `crowbar-actions` for the check's answer and for what is ready, and starts the `crowbar` command for the check instead of linking `crowbar-vendor-apps`. `crowbar-zone-suggestions` uses `crowbar-actions` for its setting, the lookup, the time format and `time-zone set` | `crowbar-ui`, GPUI/UI crates, `apps/*`, other `base/*` but for `crowbar-person`, `lever/*`, `compositor/*`; `crowbar-helpers`, which holds the root helper, and `crowbar-person` also take no Domain crate and never `crowbar-protocol`; nothing outside `crowbar-helpers`, `crowbar-identity` and `crowbar-launcher` may depend on `crowbar-person` |
| **Lever** | `crowbar-lever`, `crowbar-agent`, `crowbar-remote` | Foundation crates. `crowbar-lever` also uses `fulcrum-wire`. `crowbar-lever`'s tests alone use `crowbar-agent`'s library, to build the terminal client they start against Lever | `crowbar-actions` (it discovers actions dynamically via `crowbar describe`), `crowbar-theme`, `crowbar-ui`, GPUI/UI crates, `apps/*`, `base/*`, edges between Lever packages except `crowbar-lever -> crowbar-agent` in tests, `crowbar-compositor`, `fulcrum-sys` |
| **Tooling** | `xtask` | Standard library and workspace metadata parsers | No crate may depend on `xtask`, and Base never builds it |

### Compositor workspace layers

| Layer | Crates | Allowed dependencies | Forbidden dependencies |
| --- | --- | --- | --- |
| **C0 — Codegen** | `fulcrum-codegen` | Standard library only | All external and workspace crates |
| **C1 — Low-level** | `fulcrum-sys`, `fulcrum-wire` | `fulcrum-sys`: `rustix`, `libc`; `fulcrum-wire`: `rustix` | Mutual deps between `sys` and `wire`, UI/GPUI crates, root-workspace crates, Smithay-org crates |
| **C2 — Compositor & Probe** | `crowbar-compositor`, `crowbar-probe` | C1 crates (`fulcrum-sys`, `fulcrum-wire`); `crowbar-compositor` uses `cosmic-text` without `fontconfig` and `crowbar-probe` in `dev-dependencies` | Smithay-org crates, PNG/image crates, `fontconfig`/`freetype`, UI/GPUI crates, root-workspace crates |

### Cross-workspace boundary

`fulcrum-wire` is the only crate in `compositor/` imported by the root workspace
(`crowbar-actions`, `crowbar-lever` and `crowbar-recorder`, and the tests of `crowbar-cli`), so
`fulcrum-wire` remains dependency-minimal (`rustix` only) and `unsafe`-free.

### `unsafe` isolation

- Inside `compositor/`, `unsafe` code is permitted **only** in `fulcrum-sys`. Every other compositor crate sets
  `#![forbid(unsafe_code)]`.
- Outside `compositor/`, `unsafe` is quarantined in low-level syscall and FFI
  modules (such as `crowbar-ipc::{peer, secret, frames::connect_sys}`,
  `crowbar-fs::inotify`,
  `crowbar-person::account`, `crowbar-helpers::{crypt, sys}`,
  `crowbar-launcher::sys`, `crowbar-recorder::gpu`, `crowbar-agent::sys`, `crowbar-lever::sys`, and
  the `crowbar` command's `terminal`). `crowbar-protocol` has none and sets
  `#![forbid(unsafe_code)]`. `crowbar-actions` has none either: the password
  prompt at a terminal is the `crowbar` command's, which it registers as the
  library's `PasswordSource`.
- `UNSAFE_FILES` in [`xtask/src/hygiene.rs`](../xtask/src/hygiene.rs) names
  every file that holds any, with the reason each must
  ([`unsafe` code](#unsafe-code)).

### Viewer actions

The Viewer types in `crowbar-protocol` carry the seven actions through
`crowbar-actions`, the CLI and Lever's discovered tools. For info, frame,
page and text, the action starts `crowbaros-viewer --headless` before any
display setup. One JSON `Read` on standard input gets one bounded
`Result<Report, ActionError>` on standard output. Viewer owns the readers
and the no-replace PNG writer for both uses.

Thread launches announce the app to Fulcrum and use that thread's
Wayland socket. A person launching from the CLI or activating **Inspect
in Viewer** goes through Base's launcher. The launcher checks the peer's
control group on the person's socket and refuses Viewer requests from
Lever's subtree, from a program a bus started or from an unidentified peer. The
shell uses its own
socket when the person activates the card. When a tool targets the person,
Lever records the offered presentation as a completed act in the calling
turn. The drawer renders the act without moving focus. Arguments cannot
assert that the person approved a launch.

Viewer opens one top-level window per process. Version 6 of
`crowbar_windows_v1` marks windows whose kernel peer PID and thread match
the listing connection. Viewer binds only when exactly one of those
windows has its app ID. The stable ID survives title and focus changes.
The event carries only a window ID. The command checks the workspace before
routing a jump. The request goes to
`viewer-person-<window>.sock` or `viewer-thread-<id>-<window>.sock` under
the runtime directory. `crowbar_actions::viewer::jump_socket` checks the
names. A jump presentation carries the citation and a digest of the person
socket's device, inode and change time. The sender checks this identity
before and after connecting. This binds a saved card to the lifetime of the
window even if Fulcrum later reuses its ID. The launcher refuses expired
cards before sending any citation. Each connection carries one JSON line of `JumpArgs` and one line
of `Result<(), ActionError>`, each bounded to 4096 bytes. A missing response
fails the action. There is no fallback to a new window or another workspace.

A per-window listener checks the peer UID and control group. A thread
window listens for both scopes so the person can bring it to a numbered
workspace. Only the owning thread can jump directly while it is in the
Agent's workspace. Only a peer outside Lever's subtree and the buses' group can
use the person socket on workspaces 1 to 9. A Viewer that the portal opened for
the person is in the buses' group itself, and serves jumps as any other does.
Viewer verifies the current window and workspace
with Fulcrum for each jump and again after a PDF lookup. The listener
delivers the typed location to the window without requesting focus. Closing
the window stops the listener and removes its own socket entries.

### Viewer originals

Viewer opens regular files through `crowbar-fs`. A file's length alone
does not decide whether it can open. The window, the folder grid and
`crowbar viewer` use bounded readers. The window can hold an oriented
overview and a source for a higher resolution read. Viewport requests
share a 12 million pixel allowance across a comparison. Moving outside
the prepared area replaces the old request. Reads of pinned files check for
cancellation and changes to the open file.

Viewer owns `vipsheader` and `vips` for examining, cropping, reducing
and exporting large pictures. The decoder receives an open descriptor,
a private output and a fixed set of options. A per-process queue limits
concurrent libvips and Poppler rendering. The child runner enforces
address space, CPU, output and elapsed time limits. Native bitmap rows,
SVG drawing regions and animated frames can also supply one region at
a time. For a large unrotated crop with contiguous rows and columns
or a whole rotation that fits in one stream, Viewer reads the decoder's
PNG output through a private socket in strips
of at most four million pixels. It applies the marks to each strip before
writing a full-resolution copy or reducing the pixels for Quote. A single
stream has 512 MiB for the encoded rows. Larger crops use successive
streams. Rotated crops and spliced regions can request strips separately.
The clipboard sink refuses any write beyond 128 MiB. Disk exports
can use libvips directly with a 512 MiB output limit.

A program that shows a picture it cannot decode sends `Read::Preview` to
`crowbaros-viewer --headless` through `crowbar_actions::viewer::preview`, as
Files does for HEIC. The reply holds a PNG turned as Viewer shows it, with
the size of the original. The PNG is at most the edge asked for, and smaller
when it would not fit in 2 MiB. The caller can cancel. Viewer and the decoder
it started are then killed, as they are after 20 seconds. Files checks the
size in the file's header first and the size in the reply after, and runs one
read at a time in each window.

GIF and animated WebP have separate cursors for frame headers and pixels.
Opening reads up to 2,048 frame headers for files up to 256 KiB and two
for larger files. Playback reads ahead by one frame. A backward step
from the start finds the end on demand. Header reads and frame decoding
share the operation's cancellation flag, file checks and time limit.

PDF workers read a copy-on-write snapshot when available, a private
copy for files up to 8 MiB otherwise, or a pinned descriptor with a
version check around each read. Poppler uses `pdftoppm` for ordinary
renders and `pdftocairo` for crops when the full page at the requested
resolution would exceed 64 million pixels. The viewport, page action
and signed-copy writer share the same source rules.

### Viewer media

Only opening local media starts a playback thread. It holds a regular file
descriptor checked by `crowbar-fs`. The player and the readers reopen that
descriptor through procfs, so renaming or replacing the path cannot redirect
a frame capture. Viewer is the one program that starts `ffprobe` and `ffmpeg`
to read media, for stream and chapter information, grid thumbnails, preview
strips and full-resolution PNGs. It also writes video, for
[Trim](#trim). Their command lines, their limits and the
readers of what they print are
[`crowbar_actions::ffmpeg`](../libs/crowbar-actions/src/ffmpeg.rs), which starts
neither. A program that needs pictures from a video without showing it sends
`Read::Stills` to `crowbaros-viewer --headless`. It asks for up to four, spread
from the first frame to the last, and gets those made within 20 seconds. The
launcher asks for the stills of the person's recordings. Lever asks when a reply
embeds a local video, once nothing more is written into the words that embed it.
It starts Viewer on a worker thread, one video at a time, ends it with the turn's
Stop, and keeps a single still
([`videos.rs`](../lever/src/service/action_worker/videos.rs)). The
[recorder](#screen-recording) owns the command lines that write a recording.
Closing or replacing the grid cancels its thumbnail readers. The readers accept
local file input and a bounded list of containers. They share the Poppler
child runner in `apps/viewer/src/child.rs`, whose only unsafe operation sets
address space, CPU and file size limits before exec, and has the kernel end the
child with Viewer. On timeout or cancellation the runner kills and waits for the
child.

[mpv_ffi.rs](../apps/viewer/src/mpv_ffi.rs) is the sole libmpv exception in
`UNSAFE_FILES`. It resolves the C ABI of `libmpv.so.2` on first use. Only the
owner thread uses the client and render context. Both callbacks wake that
thread through a stable pointer held until context release and synchronous
player destruction. Events are read before the next poll invalidates their
data. The software renderer writes into aligned four-byte pixels with a
matching stride. The player asks FFmpeg to apply an MP4's edit list, as
`ffprobe` does, so both leave out what the file hides and give a frame
the same time. libmpv 0.37 turns that off unless it is asked for.
Viewer keeps only the latest GPUI image. Captures use
the source at the playback position, independent of display scaling.
Explicit captures and background previews each have a bounded queue and
a dedicated reader. Attaching a frame to Quote gives the queue, timestamp
lookup and extraction four seconds together. This leaves two seconds for
encoding and delivery. The reader scales large attachments to Quote's
1920-pixel edge limit. Save and copy keep source resolution. Closing the
session cancels both readers and joins them and the playback thread.
The grid uses the same bounded frame reader for one hovered tile at a
time. It checks the tile's file identity before and after reading, drops
stale results and never opens libmpv. Subtitle discovery pins up to 32
regular sibling files of at most 8 MiB each and skips symbolic links.
The player opens them by descriptor with the SRT, WebVTT or ASS demuxer
for the extension.

Each media window serves MPRIS on the session bus. The first uses
`org.mpris.MediaPlayer2.crowbaros_viewer`. Further players add an instance
suffix from their unique bus name. Switching tracks keeps the window's
connection and publishes a fresh track ID and navigation controls.
Commands wake the player even when it is paused. Status, title, duration
and volume changes signal the desktop.
Position is read on demand. A separate worker holds a
`crowbar_actions::windows::IdleInhibitor` only during playback, even if
the session bus is unavailable. Pause, end of file, replacement and close
release it. Pictures and PDFs own neither service.

Fulcrum accepts `inhibit_idle` from `crowbar_windows_v1` version 5. It
requires an unlocked desktop and exactly one mapped app window matching
both the caller's positive kernel peer PID and its Lever thread attribution.
The request takes no window or process identifier. Destroying the operation
or closing the connection removes the inhibitor. The same visibility check
as Wayland idle inhibition keeps only outputs showing that surface awake.

Viewer stores up to 128 resume positions in
`$XDG_STATE_HOME/crowbaros-viewer/positions.json`. SHA-256 keys cover
path, size and modification time, keeping raw filenames out of the file.
A worker coalesces outstanding saves, locks the state directory to merge
other windows' changes and publishes a private file by atomic rename.
It drops the position at EOF and skips positions for recordings of five
minutes or less. Volume and language preferences survive completion.

The playback worker selects libmpv's PipeWire output in channel mode.
Up to 100%, `ao-volume` sets the stream level and software gain stays at
unity. Above 100%, the stream stays at unity and only the player boosts the
signal, up to 150%. Until the audio output offers a stream level, the
player applies the requested level in software. It assigns the two levels
again when the output becomes available or changes. No control selects
a system sink or another stream.

### Trim

Trim writes a shorter copy of a video as an MP4. Its command lines are
[`crowbar_actions::ffmpeg::trim`](../libs/crowbar-actions/src/ffmpeg/trim.rs).
[Viewer](../apps/viewer/src/trim/save.rs) runs them.

**There is no plain stream copy.** One can begin only at a key frame, so a cut
between two keeps the frames back to the one before and hides them behind an
edit list. They play again in any program that ignores the list, and a person
may be trimming to take something private out. A cut is made in one of two ways,
and neither leaves anything of what was cut in the file, in picture or in sound:

| Way | For | What it does |
| --- | --- | --- |
| Join | A recording that the recorder encoded on the CPU, with a key frame inside what is kept | Encodes the frames before that key frame, copies the rest and encodes the sound |
| Encode | Every other video | Encodes picture and sound. Eight-bit color becomes H.264, deeper color ten-bit HEVC. No frame is out of order, so that the last one keeps its length. |

Every frame keeps its own time, to within a millisecond, and the last one stays as
long as it did. An MPEG file or a transport stream is entered a second before the
key frame that a decoder needs, since a seek in it lands late. Frames that a file
gives no time get theirs from the decoder. An AVI with frames out of order has no
times that players agree on, so Trim is not offered for it.

**A joined file has one set of H.264 parameters.** Some players take them from
the head of the file alone and would garble one part of a file that holds two.
The first frames are encoded with the recorder's own options, which give the
same sets byte for byte. Viewer compares a hash of both before it joins and
again in the finished file, and encodes in full when they differ, as they do
for a recording made on an NVIDIA or VAAPI encoder. An option changed in the
recorder and not in `head_args` costs the fast way and nothing else. The guest
check fails then, since it expects a join.

The sound is always encoded, because a copied AAC packet can hold 21 ms of what
was cut. Every track keeps its language. One that `ffmpeg` knows no decoder of, as
the spatial track of a phone, is left out, and Trim says so. Red, green and blue
become BT.709 and are tagged so. Subtitles, chapters and the file's own
tags are left out.

**The original is only ever moved, and last.** The steps are in this order, and
what goes wrong at one leaves what the steps before it made:

1. Write into a file in the original's folder that has no name
   (`crowbar_fs::Unfinished`). It is gone if Viewer or the machine stops. A
   filesystem that has no such files, as FAT, gets a hidden temporary one.
2. Read it back: its first and last frame, its length, its tracks. Sync it.
3. Check that the original is the file that was opened. One that changed ends
   the save. One that was moved or deleted does not.
4. Pass the one point after which Cancel no longer stops the save, and is gone.
5. Name the file `<name>-trimmed.mp4`, or the first free name after it. A long
   name is cut short.
6. To replace, move the original to the Trash, then rename the new file. If
   another file has that name, it keeps `-trimmed`. Viewer holds the new file
   open, and before each of the two checks that its path still leads to it and that
   nobody wrote to it. So nothing else takes the original's name.

A Trash on another disk gets a copy. The original goes only after that disk has
written the copy and its record out (`crowbar_fs`), as for every Delete.

A writer may use 6 GiB of address space, which a 4K encoder needs, and no other
child of Viewer's may. It has no limit on time. It is stopped after 30 seconds
in which `ffmpeg` reports nothing new, longer only while a large file's index is
moved to its front. A file can say that it is a day long and hold two frames, so
processor time and the size of the new file are bounded by what the original
holds. A late start of a track and a gap inside it are filled with silence in full,
within those bounds. A track that ends early ends early in the copy too, and one with
no sound in what is kept has a second of silence, since a track cannot be empty.

The handles stand on frames read with `ffprobe` a few seconds around them, so a long
video opens as fast as a short one. A time given to `ffmpeg` or the player lies
between two frames and never reaches the one before, however close they are
(`trim::margin`).

## Inside Fulcrum and inside Lever

Fulcrum and Lever are the two long-running programs with the most state, and
they are built the same way.

### The loop and the struct

| | Fulcrum | Lever |
| --- | --- | --- |
| The loop | One thread waits on `epoll`, with its timers in the loop ([`event_loop.rs`](../compositor/src/event_loop.rs)). `State::turn` in [`dispatch/turn.rs`](../compositor/src/dispatch/turn.rs) is one turn: each descriptor that is ready and each timer that is due goes to the code that carries it out, and then what is queued is sent | One thread waits in `poll` on its listeners, its peers, each harness's standard input and output, and its watchers (`run_service` in [`server.rs`](../lever/src/server.rs), which `main.rs` calls after it reads its options) |
| The struct | `State` ([`state/mod.rs`](../compositor/src/state/mod.rs)) holds everything Fulcrum keeps, and the backend it draws through | `Service` ([`service/mod.rs`](../lever/src/service/mod.rs)) holds the record of every thread, the harness processes, the control groups, and one coordinator for each part |
| Work that would block | Another thread does it and hands the result to the loop through `Remote`, which wakes it | A worker thread runs the `crowbar` command for an action and wakes the loop through a pipe ([`service/action_worker.rs`](../lever/src/service/action_worker.rs)) |

### How a part keeps its state

- **A part's state is a type of its own with private fields.** In Fulcrum,
  each part's state is defined in [`model/`](../compositor/src/model/), below
  the one `State` that holds it all, and keeps its fields inside its own file
  or folder behind methods (the lock, asks, Shares, seat, Agent input and
  workspaces, captures, trees, clipboard, data devices, redraws, and the
  rest). In Lever, each part is a file or folder of
  [`lever/src/service/`](../lever/src/service/) whose state type (the
  coordinators, `FulcrumLink`, `PeerState`, `ShareLedger`,
  `WriteBehindJournal`, and the rest) opens no field outside its part, and
  every other module asks through methods.
- **The modules of one directory extend the shared struct with `impl`
  blocks.** A module of Fulcrum holds the `impl State` block for its part, and
  a module of [`lever/src/service/`](../lever/src/service/) holds the
  `impl Service` block for its own.
- **The parts call one way.** In both programs a part does its own work and
  returns what should happen next, and a step above the parts acts on it. In
  Lever a handler returns `Effects` or a `RequestOutcome` (the replies and the
  events to send), and the loop sends them. Each step above the parts of
  `Service` is a module of its own:
  [`service/dispatch.rs`](../lever/src/service/dispatch.rs) routes a peer's
  request to the part that answers it,
  [`service/harness_io.rs`](../lever/src/service/harness_io.rs) reads and
  applies what a harness sends, and
  [`service/wake.rs`](../lever/src/service/wake.rs) holds the steps of the
  loop that are neither. What follows a harness that is gone is one step
  above the slots, the turns, the queue, the shares, and the waits
  ([`service/harness_gone.rs`](../lever/src/service/harness_gone.rs)), and
  the person's Stop is one step above the turns and the queue
  ([`service/stop.rs`](../lever/src/service/stop.rs)). `service/mod.rs` holds
  the struct, how it is built, and the methods that call none a sibling
  defines. In Fulcrum, [`dispatch/`](../compositor/src/dispatch/) is above
  the modules it calls, the Shares call nothing above them, and what follows
  a share's end is a step of whoever ended it.
- **Two structs in the apps are built the same way.** The steps above the
  parts of the shell's Agent controller, on an event from Lever and on what
  the person does, are
  [`controller/handle.rs`](../apps/shell/src/agent/controller/handle.rs), and
  those of Lever Settings' state are `confirm.rs` and `preload.rs` in
  [`apps/lever-settings/src/state/`](../apps/lever-settings/src/state/).
  The shell's `AgentState` in
  [`apps/shell/src/agent/state/`](../apps/shell/src/agent/state/mod.rs)
  keeps every field private and changes only through its own methods, with
  test setters under `#[cfg(test)]` in
  [`state/test_support.rs`](../apps/shell/src/agent/state/test_support.rs).
- **The plain questions every module asks are kept below them all.** In
  Fulcrum they are in [`state/`](../compositor/src/state/): whose a surface
  is, where a window is, whether the desktop is locked. Nothing there calls a
  module above it.

The checks on [modules and shared structs](#modules-and-shared-structs) hold
this: no cycle among modules, a list of the modules that name each field
of `State` and `Service`, and the fields of the types that hold a part's
state kept inside its part.

### Where a port is

- **Fulcrum's backends.** `Backend` (in `state/mod.rs`) is where frames go: a
  backend draws an output and says what became of the frame.
  [`backend/tty`](../compositor/src/backend/) draws on a virtual terminal,
  `nested.rs` in a window on a host session, in a build with the `nested`
  feature, and `headless.rs` for the tests.
  On a virtual terminal only the [main graphics card](../compositor/README.md#where-it-stands)
  owns logical outputs, client buffers and the desktop layout. Fulcrum
  chooses it at startup by the person's stable device preference, then
  the firmware boot display and bus path, skipping cards without a display.
  Other cards mirror the first lit output. Each has a worker that handles
  its own connectors, scaling into dumb buffers and page flips. It asks
  for the latest scene when it can accept a frame. The compositor draws
  that scene with the pointer and the person's recording exclusions,
  or the lock screen or idle art when those cover the desktop. Workers
  report their displays’ modes so one draw can serve the largest fitted
  picture the ready cards need, up to the source resolution. A change
  of mode requests a fresh copy even on an idle desktop.
  The last worker to release a copy returns its pixels and damage history
  together. Fulcrum redraws the visible bounds of each changed surface
  so texture filtering includes neighbouring pixels. Changes confined to
  a small area need only that part of the image read back.
  On an unlocked desktop, GPU readback can wait for one pending main
  draw. The draw wakes the mirror even if it needs no page flip.
  A mirror contributes no frame callbacks or pacing deadlines. Its first
  locked flip counts toward the same bounded wait before suspend as the
  main display.
- **Lever's harness adapters.** `Harness`,
  `HarnessFactory`, and `HarnessKindSpec` in
  [`harness.rs`](../lever/src/harness.rs) are the one interface. Each adapter
  — [`acp/`](../lever/src/acp/) for the Agent Client Protocol,
  [`opencode/`](../lever/src/opencode/) for OpenCode's dialect and store on
  top of it, [`antigravity/`](../lever/src/antigravity/) for Antigravity's
  ACP mode mapping and settings folder,
  [`claude/`](../lever/src/claude/) for Claude Code's JSON and
  [`codex/`](../lever/src/codex/) for Codex's app-server — owns a
  `HARNESS_SPEC` describing its defaults,
  sign-in and version probes, title timing, startup sweep, and spawner.
  [`factory.rs`](../lever/src/factory.rs) maps a `HarnessKind` (carried on
  `HarnessConfig`) to its description and discoverer in one `match`
  (`describe`, `ALL_HARNESS_SPECS`), and Lever's core (`probe.rs`,
  `settings.rs`, `service/`, `server.rs`) asks that description without
  naming a kind or an adapter. No harness protocol's types, method names, or
  IDs cross into Lever's service or its record. What every program knows of a
  kind (its word, monogram, accent, default arguments, isolated settings
  folder, and install recipe) is a method on `HarnessKind` in
  `crowbar_protocol::lever`, so the shell, Lever Settings, `crowbar-ui`, and
  the terminal client ask the kind and do not branch on it.
  Lever sends Antigravity prompts to the CLI through `agy acp`. The CLI
  owns authentication and every Model call. For ordinary sessions an
  instance supplies the same launch arguments to ACP and terminal login,
  with `--login` appended for sign-in. The session's mode selector must
  confirm the requested mode before Lever sends a prompt. A delegate
  limited to reading runs with a private home and agent, inherited
  customizations disabled and only `read_file` enabled. Before sharing each
  message with it, Lever matches a fresh check to the
  [CLI's local session record](development/lever-council-isolation-2026-12-14.md).
  For delegation, the bridge reads who called from the IDs the CLI puts in
  `_meta`. Only a conversation that is its own root and has no parent can
  stand for the thread, and only while it is the thread's session. Any other
  caller becomes a value that matches no session. Missing IDs turn delegation
  off for that process.
  Antigravity enforces its own permissions. It has no Full access mode, so
  Lever provides one. `Service::mode_allows_request` alone decides whether
  Lever answers a request with the one-time choice. The saved mode and the
  session's confirmed mode must agree, no change or move may be pending, the
  turn must have finished setting up its session, and the adapter must say
  that the mode covers the request. Full access covers
  all but the CLI's own image generator. The other modes that can change things
  cover Lever's own guarded tools. Any other request goes to the person.
  The adapter identifies its tools by the CLI's structured call and a server
  name for that thread, never by the title. A tool that the CLI's own `deny` or
  `ask` rules name still waits for the person. A mode the CLI changes itself
  ends Full access until the person chooses it again. For
  [giving work](#delegation-between-threads) it is Full access like any
  other harness's.
  Lever scopes continuation to the instance and folder.
  Neither identifies an account. Separate settings folders can use the
  same sign-in through the desktop keyring.
  Codex runs one private app-server per active thread. Its process group,
  control group and Fulcrum connection belong to that thread. The adapter
  talks JSON lines over pipes. Codex owns its sessions, Model calls, tools
  and subagents. Separate processes handle discovery, probes and titles.
  Only the live session gets the private CrowbarOS MCP bridge. Lever checks
  the owner again when a person answers a pending OS action. A harness
  request cannot grant a share or answer an ask from Fulcrum.

  A harness offers its own access choices and commands. The record keeps
  the effective restrictions and the folder they covered. Lever compares
  these before continuing a thread. An incomparable move needs a person's
  choice. A wait or queued message cannot supply it. Planning can be a
  separate command on harnesses that keep the same access while planning.
- **The actions' ports**, in [the action layer](#the-action-layer).

Fulcrum's wire is `fulcrum-wire`: the codec, one end of a connection, and
the protocol code `fulcrum-codegen` writes from the XML in
`compositor/protocols/`. Every binding to the kernel and to C is in
`fulcrum-sys`. [Fulcrum's README](../compositor/README.md#layout) and
[Lever's](../lever/README.md) say what each module holds.

### Shared MCP servers

Studio Settings manages [the list in Lever](../lever/README.md#shared-mcp-servers)
over the person socket. Only a person process can list, check or change
servers. Lever runs keyring work and checks off the service loop. It
compares the saved entry again before committing an edit. Public setup
goes in Lever settings. Environment variables and HTTP headers have
their values in the person's keyring, bound to the server, destination
and revision. A replacement gets its own entry before the settings file
changes. Failure discards the replacement. After a file reload Lever
retires keys whose server, revision or destination has gone away.
Cleanup runs off the service loop, retries after unlock and drops
pending removals for keys the file uses again.

Only the person's **Import** action asks the adapters to read their
instances' MCP configuration. Each adapter knows its own paths, formats
and options. Lever compares the entries including their private values.
The preview carries names, sources, a summary and any reason an entry
cannot be copied. Lever keeps a random preview ID and a private digest
of the source entries for ten minutes. On confirmation it reads them
again, checks the digest and validates each selected entry against the
preview and the current list. It stages the keyring entries and saves
the selection in one settings change.
Import never writes a harness file.

Lever takes a snapshot when it starts a thread's harness. It omits
disabled servers, excluded instances and delegates limited to reading.
The adapter registers each server separately, with a stable name for
permission rules. No shared server gets the bridge's identity, authority
or action permissions. Setup and launch leave the harness's own MCP list
to the harness. The existing adapter checks on permission rules still
apply.

Lever discovers tools independently of threads for enabled servers that
start on demand. It keeps checked definitions and masked instructions
beside the settings in a private directory, one file per server setup
and keyring revision. A worker refreshes missing lists, lists older
than a day and lists whose program changed. A failed probe suppresses
automatic retries for the same setup and program for a day. Save and
Check can try sooner. Workers serialize changes to the cache directory
and check for cancellation before publishing. Removing the old file
also stops a running session from publishing to it again.

For each registration the harness launches `crowbar-lever mcp-server`.
The adapter reads the registration’s keyring values at startup. It keeps
those values and the offered tools in memory so a settings edit leaves an
open session usable. If the read failed, the adapter can still answer
discovery and tries the keyring again on a call. By default it starts the
command or connects over Streamable HTTP on the first tool call, checking
the live list before forwarding the call. A changed list reaches the harness and the saved copy. A missing
tool fails the call. Lever never retries a call to refresh the list.
**Start with each session** connects at launch for servers that need
their full initialization exchange with the harness.

Each thread owns its adapters and local servers in the harness control
group. Stop, archive and idle shutdown end them together. Only the
configured command gets its variables and only the configured endpoint
gets its headers. A locked keyring can prevent a server starting while
the thread continues. A running server keeps its own values.

### Paired machines in Lever

The [fleet contract](../lever/fleet.md) keeps each thread, its record and
its policy on the machine that owns it. Only a person process on Lever's
person socket can pair machines or open a route for a peer. No listener
starts with Lever. Cancellable workers in [`fleet`](../lever/src/fleet/)
own the network connections, private state and deadlines. They wake
Lever to inspect or settle a request on its service loop.

- Each Lever owns a private static key and a local list of confirmed peers.
  Its public key is its machine ID. Names help the person recognize the
  machines. Addresses say where to try the selected ID. Neither grants
  trust. A one-use, five-minute random code authenticates a Snow Noise
  `XXpsk0` handshake. The person compares both IDs and confirms on each
  original local connection. Each Lever saves the peer and the handshake
  binding locally.
- Each contact uses a fresh Noise `KK` handshake with the two pinned keys
  and that pairing's binding. A changed address still has to prove the
  same identity. Removing a pairing closes its local routes and prevents
  further use. Pairing the same keys again gives a new binding.
- The [wire types](../libs/crowbar-protocol/src/lever/fleet.rs) separate
  the person socket from the network. Each route has one destination and
  an explicit purpose. A question route serves one owning thread. The
  peer may verify it, ask for a waiting question or answer the exact
  question offered. The owner checks the live turn and request again,
  then uses its usual answer path. Protected decisions stay local.
- A [thread route](../lever/paired-threads.md) lets one peer see the
  owner's thread list and read ordinary messages. The visitor keys
  cached rows by pairing and local thread ID. An owner without a route
  remains visible offline. Only a person can initiate a reviewed move
  from the source, and the receiving route must allow it. The source
  rechecks the thread and commits a read-only archive and pending
  delivery before sending history. The destination commits ordinary
  text and a receipt under a fresh local ID in one transaction. The
  same transfer can recover the receipt after interruption. A received
  thread starts with no project or granted access. Protected decisions,
  local authority and harness sessions stay on the original machine.
  Thread and project routes show status while a turn or its subagents
  work and withhold the text until they finish. A durable mark keeps
  turns with private files, Lever's desktop tools or root requests off
  both routes after resolution or restart. A direct shell command can
  use a thread's Wayland socket without notifying Lever. Shell output
  quoted in an ordinary answer is free text.
  Lever applies the same Share and image filters to whole messages
  and answers before projecting titles, search results or excerpts.
  The Model's title records the last turn in the history used for its
  prompt. A changed harness title covers all turns known when it is
  saved. A repeated title keeps its source. A title with unknown inputs
  or a withheld turn in that range stays local. An Agent's title for a
  new thread and a newly discovered session's title have unknown inputs,
  even when the thread has no turns. Rewriting a title with unknown
  inputs or a Share keeps it local. A person's own title keeps the
  first-turn check.
  Pairing removal checks the reviewed set of pending moves and discards
  those deliveries. Their archives stay read only and can be deleted
  locally. On startup Lever checks both the caches and pending moves
  against the saved pairings in case removal stopped between saving
  the trust record and updating the database.
  The saved departure changes the meaning of an archived thread. A
  build without that rule must open a [different database](../lever/README.md#which-databases-lever-opens).
- A [project route](../lever/linked-projects.md) serves the chosen
  project's primary folder. A person using the terminal or drawer can
  inspect it, explicitly associate it with a local project and visit it
  through the saved link. A repository suggestion grants no access.
  Match the confirmed pairing, both project IDs and the owner's checked
  folder identity. On a visit the owner projects shared text for reading
  or search, checks a reply or independent launch under its own policy,
  or stops the named working turn. It keeps history and commits the
  submission key's receipt with the turn. The visitor keeps its own draft
  until confirmation and never binds another conversation. A peer cannot
  submit arbitrary Lever requests, move a thread, or acquire a command or
  root allowance.
- A [definition route](../lever/fleet-home.md) offers only named,
  committed files and recorded removals from one revision of the Agent's
  home. Keep project links local and use the exact saved link to map
  project scope. Other scopes retain their IDs. Bind the review to the
  pair, route, selected versions and local person connection. Before a
  save, read the same offer again and check the link. Use the normal
  versioned save for that one local file. Applying project preferences
  remains a separate local choice. No pairing or link initiates a transfer.
- A separate [assignment route](../lever/fleet-tasks.md) lets one peer
  give read-only work in one selected local thread. The origin saves a
  fixed group before sending. The destination checks its own folder,
  delegation policy, capacity and exact target. It records the original
  member and its local child in one transaction. Duplicate starts recover
  that child. A prior Stop or refusal also survives a retry. The owner
  remembers when it withheld an answer. Deleting a finished child leaves
  its thread ID, turn, attachment and outcome so the owner can return a
  deletion notice. Deleting the destination retains the binding that
  prevents another start. An independent child keeps its origin machine
  and assignment IDs. The parent cannot be deleted while an attached
  assignment has no outcome and its local wait remains open.
- A [linked goal assignment](../lever/fleet-tasks.md#send-part-of-a-project-goal)
  binds the original project conversation, goal and revision to the
  member, confirmed pairing, offered thread, project folder identity
  and optional managed copy. The assignment route checks those folders
  on the receiving machine. An address can change without changing the
  member. The originating machine commits the goal route with the
  outbox entry and rechecks the revision and link before starting work.
  A status request can only read a receipt, even after a link is restored.
  The original message identifies the goal's source. At assignment,
  `goal_routes` records the latest completion sequence for this goal in
  its conversation and the IDs of requests already declined there.
  A retry keeps both. Lever saves a delegation proposal's target in
  `requests.proposed_goal` with the request. A single message without
  a goal of its own can propose work for several goals. Each decline
  belongs to the goal named by that proposal.
  Before returning the report and before dispatch,
  Lever checks for later interruptions by completion order and for
  newly declined requests by ID. Either holds the result. A helper's
  request can outlive its turn, a newer report can finish before a
  waiting prompt and a harness can reopen a finished turn. Thread
  Stop still applies. Local groups and waits keep their source checks.
  The receiving machine keeps its own task and decision records. Its
  receipt can report a test command's state from the exact child turn.
  That observation stays separate from checks in the originating project.
- The person can offer one verified assignment route to a named parent
  with [handoffs](../lever/fleet-tasks.md#let-the-agent-hand-off-a-task).
  Only its verified ordinary main session can select the temporary offer.
  It chooses one read-only target and supplies the brief. Lever checks
  the caller, route and source limits before asking the person. Local
  approval binds that work to the offer. Lever checks those limits again,
  saves the member, then contacts the destination through the same
  assignment protocol. The destination owns the child and checks its
  current limits. The open route follows that parent's
  contacted handoffs for this pairing and thread. After reconnect it sends
  only status checks and pending Stops. An explicit sync can retry a start.
  A busy destination can defer a status check without interrupting
  another task's Stop. If it has no room to check an incoming start,
  it returns busy and leaves the same task ID available for explicit sync.
  If a start or status check loses contact, Lever hides the offer.
  A valid receipt updates the route's capacity even when the owner has
  no record of that task. An incoming assignment needs a read-only target
  on the destination itself. Discovery and approval both require a free
  delegate place and, for a project, a place after queued work. Closing
  the route, revoking the local pairing or failing verification invalidates
  the offer. No address, ticket or right to answer requests goes to the Agent.
- Stop ends unsent members locally. Once contacted, a member's Stop stays
  unconfirmed until the destination responds. The person can close an
  unconfirmed member locally with an unknown outcome. This releases its
  place and ends further contacts without claiming the work has stopped.
  Each assignment question belongs to its child and requires the current
  destination limits and a live ticket. Only the origin collects the
  group's attributed results for the usual single parent report. The
  parent's task reader pages through the saved answer or its current
  notice. A remote child ID never opens a local thread.

### Projects in Lever

This is the design for [projects](VISION.md#projects). The
[projects plan](development/lever-projects.md) distinguishes what works
today from the deliveries that establish these guarantees.

- **Lever owns project identity.** Its local store relates a durable project
  ID to a name, a primary folder and any additional folders. A thread has
  at most one project ID. Keep its actual working directory, machine and
  any copy separately. A terminal can start in a subfolder. A copy can
  live outside every project folder. Neither changes the project's identity.
  The shell never reconstructs membership by grouping paths or titles.
- **One project conversation per local project.** The drawer and launcher
  open it by project ID. The terminal resolves an exact name or ID and
  requires an ID for namesakes. Only the ordinary main thread that Lever
  marked in [`list`](../lever/README.md#list) and its updates can be the
  conversation. A [resume](../lever/README.md#resume) from a project
  carries both IDs, including after reconnect. Lever checks the binding
  before reading the saved record and starts no harness for this read.
  Keep both IDs in the drawer's saved selection and return paths.
  Open a catalog only to check a choice or send a message.
  Neither reading the project nor staging an app selection
  creates a thread. **+**, **New thread**, independent launches, links,
  requests and search results keep their own destinations.
- **The first accepted message binds the conversation.** Only the person
  can name the project in [`send`](../lever/README.md#send) on either
  client socket. Lever checks the destination, folder or managed copy,
  access and starting choices, then rechecks the binding after deferred
  work. Save the project and thread IDs, first turn and draft receipt
  together. Each ID is unique in the binding table. A competing first
  send with compatible choices joins the same thread. When it is busy,
  store the message and its receipt together in the ordinary queue,
  preserving acceptance order. A mismatch leaves the draft with its
  sender. Both clients include the access shown in `expected_mode`.
  On an existing conversation they also send the displayed working
  folder or copy ID and path in `workspace`, including on retry.
  A move within the project keeps the association. Check the displayed
  place and access before starting or queuing work and again after
  deferred checks. Each key identifies one project message across
  restarts. Replaying it returns its saved destination without another
  prompt, even after a move within the project or a change of access.
  Taking back or dropping a queued message closes its key as unsent.
- **The association follows project identity.** A rename, missing folder,
  archive or restore keeps it. Restore sends nothing. A message that names
  a thread must still match the association at commit. Deleting the thread
  or changing its project drops the association and retires its keys
  atomically. A [retired receipt](../lever/README.md#resolve-draft)
  confirms acceptance without a destination, so the drawer keeps only
  later edits. Moving the thread back leaves it independent. Keep goal
  tracking separate from conversation identity, turn state and access.
- **A goal belongs to one project conversation.** Only the person can
  [read or change goals](../lever/README.md#project-goals-and-change-goal)
  on either client socket. Use the same project and thread IDs as a
  conversation read. Check the recorded owner, including a pending
  deletion or old session, and recheck the live binding in the store
  transaction. A hidden or archived owner makes even a receipt unreadable
  until restored. No operation opens a Model catalog, resumes a harness,
  starts a turn, assigns work, changes access or writes a project note.
  An independent thread, a fork and a Side have no claim on the goals.
- **Route through the verified main session.** Offer `project_goal`
  and the optional `goal` field of `delegate` in the bound conversation
  to adapters that can identify that session. Claim each call against
  the live session, turn and arguments. Derive the owner and source
  from the turn the person started. Reject a helper, report, scheduled
  job, child, Side or stale caller. The Agent can list the goals, add
  an outcome and correct an open goal. Planning allows only the read.
  Keep source excerpts, private input and shares out of tool results.
  Use ordinary delegation checks and limits. A goal cannot approve
  anything. Ask the person about a material ambiguity before acting.
- **One message can be the source of several goals.** Give each goal a
  stable ID and creation order. Reference both the `project_conversations`
  binding and the person's original turn. The source is its opening
  message, even if the person steers the turn later. Check the exact
  source turn when restoring a draft. A later turn cannot establish
  that an earlier one is still available. Dropping either reference by
  deletion, a move out of the project or detachment removes the goal,
  all its revisions and readable receipts together. A rename or a move
  within the project keeps them.
- **Each accepted change appends one revision.** Record the wording,
  optional completion and stopping conditions, state, action, time and
  actor at each revision. Take the person's client from the socket.
  Record an Agent change with the verified source turn in
  `goal_requests`. Scope the Agent's change keys to the conversation
  and keep them separate from the person's keys.
  The highest revision is current. Check the expected revision of an
  existing goal at commit. A stale edit leaves every goal untouched.
  Save the change and its receipt in one transaction. A retry with the
  same key, owner and change returns the original revision, even across
  restart. Keep only a digest of a retired key to prevent reuse. A key
  for a goal and a draft receipt have separate lifetimes.
  Tell project watchers which conversation to reread on first acceptance.
- **Project status is a read of the current goals.** Use the stored
  turn and assignment links to find the work behind each goal.
  Record completion order when a turn ends and index recognized test
  commands when Lever saves them. Read evidence with the current
  revision and Stop scope. Match a pending request by thread, turn,
  kind and request ID. Keep its question in the owning thread.
  A closed generation cannot supply live requests
  after Resume or Reopen. Group the complete listing by attention in
  both clients, preserving creation order among peers. The drawer
  rereads on change and reconnect, outside rendering. Opening a goal
  link on the surface checks the owner, revision and exact destination
  again before reading saved history. Keep the return address and
  draft in the drawer.
- **Build the project account when it is read.** Use the latest revisions,
  actual work and decisions in the bound conversation. A fresh parent
  gets a bounded selection of open goals, with the chosen goal first.
  Leave excerpts and project notes out of the handoff. The Agent can
  request details through the same main-session check as goal routing.
  Record a file wait's root identity and observation with its return.
  Recheck metadata beneath that root without following links. Bound the
  displayed evidence separately from the notes that protect the work.
- **Track which notes each turn received.** Record the project, note ID
  and revision for each match returned by `find_notes`, even in an
  ordinary thread. Leave the search and note text out of that record.
  Each turn accumulates a flat set of sources and the threads that
  received them. A brief, sent message or wait plan keeps the
  set at acceptance, even when empty. Later reads on the same turn
  cannot change it. A missing source or reader fails the check.
  Index wait plans by source. Check a plan on save, on source changes
  and on restart. Clear an unavailable plan even after its wait fires
  and notify wait watchers. Check a brief before making copies or
  starting children, on a start retry and again at dispatch.
  Carry the sources of text actually delivered in a report, prerequisite,
  message, history page, `task_result`, `list_waits` or `wait_thread`
  preview, after applying size limits and offsets. Omitted, empty and
  withheld answers add none. Give the title writer the same filtered
  history as a fresh harness.
  Reusing a child's session carries its checks through waits and later
  assignments. A separate parent turn starts with its own inputs.
  These rules govern what Lever replays. A running harness can remember
  what it has already seen.
- **The drawer keeps unfinished goals in memory.** Keep the project,
  conversation and source turn with the wording and both conditions.
  A correction also names its goal and revision. Keep an unconfirmed
  save with its exact request and key, even when the drawer closes.
  An unavailable conversation or a storage error can prevent a
  receipt lookup. Keep the same key through either failure, including
  archive and restore. A definitive refusal releases the edit.
  Read the owner and source again before showing a returning draft or
  offering a retry. Keep a stale correction separate from a new edit.
  Keep failed and interrupted pastes with their fields. Until the
  person edits each affected field or pastes into it successfully,
  neither save action can submit the earlier wording.
  Discard only the chosen draft on cancellation. Retire drafts when
  their conversation loses its binding.
- **Goal state changes independently of work.** Add starts at revision
  one, open. Edit keeps it open. Only the person can finish an open goal
  or reopen a finished one. Both require the conversation to be idle.
  Check live work and pending requests, waits, sends and unsaved endings
  as for finishing a thread. Include attached Sides and task children
  recursively, stopping at independent threads. Recheck stored work and
  queued messages for that same branch in the transaction. A goal with
  attached work cannot finish. Stopped and awaiting review remain
  distinct from finished. A reply, a thread's finished mark and a
  Model claim change no goal. Reopening alone sends nothing.
- **A turn has at most one controlling goal.** A person can name an
  open goal and its expected revision on a [conversation
  send](../lever/README.md#project-goals-and-change-goal). Check the
  owner, destination, access and revision on acceptance. Bind a whole
  turn or its queue entry in the same transaction as the message and
  receipt. Include the choice in the receipt digest. Keep separate
  turns for other messages. Neither a common source, a reference,
  matching words nor a shared folder transfers control.
- **Each assignment group has one origin.** A turn without a goal can
  give separate groups to different goals. Resolve all groups through
  `goal_group_origins`. An explicit `goal_routes` row supplies the goal
  and revision. Otherwise inherit the giving turn's `goal_turns` row,
  including any enclosing assignment. A person’s chosen goal binds
  the whole message, even when the Agent omits the choice. An explicit
  route needs the current open revision. An inherited route keeps the
  turn’s revision through a wording edit. Check the route, owner and
  any continued child at admission and again when saving the group.
  Continue a child only within the same goal, or when neither side
  has a goal. Include the goal and revision in the assignment receipt
  digest.
- **A dependency can return once per match.** Use the existing
  assignment reports and durable waits. Keep the goal revision and
  original destination with each dependency. Queued messages go
  first. Check access, the folder or copy and the goal again before
  claiming a return. Record the claim and its turn together. Keep the
  original revision on the receipt and supply current instructions to
  the conversation. A correction, Stop, denial or loss of access can
  still prevent delivery. Mark dispatch before handing the prompt to
  the harness. Leave an interrupted return for inspection, including
  one that may already have reached the harness. Never replay it on
  startup. Bound automatic turns and failed starts per
  [the goal contract](../lever/README.md#project-goals-and-change-goal).
  Keep the observed event or file comparison separate from the
  Agent's answer. Neither establishes success in the original folder.
- **Correct replaces instructions.** Edit keeps earlier work. Correct
  appends an open revision and closes the earlier work in the same
  transaction as a scoped Stop. Withdraw pending assignments for that
  goal, including approvals and copy preparation on a shared turn.
  Refuse an Agent correction if a newer message from the person is
  queued for the goal. A targeted turn can take the new revision only
  before giving work or leaving requests, waits or helpers behind,
  including helpers whose ownership is unresolved. A correction and
  its receipt send no new prompt. Record a targeted message’s dispatch
  before handoff and confirm it after. Keep the actual copy and last
  delivered turn with the assignment through retries and promotion.
  Mark sent and uncertain work from superseded revisions for review.
- **Keep the drawer target with the draft.** Save the project, goal
  and displayed revision under its conversation thread. Save a
  targeted message's key before sending. Resolve the key on reconnect
  without replaying the message. Clear only the submitted material
  and matching target. A reply cannot select a different thread.
- **Carry the origin with each effect.** Use the group's origin and stable
  assignment ID for each task, including a delayed start or recovery.
  Each return takes its origin from that group. Later
  groups and attached descendants follow that origin, even after the
  conversation moves on. Deliver notices and count results as read only
  within the same open goal or between two turns without a goal. Apply
  that same rule to the running and waiting task counts in each notice.
  Keep the origin of a verified harness report in the session separately
  from permission to act for the original request. A new message or Stop
  can revoke that permission while the report still belongs to the turn
  that started its work. Carry the same origin through work the report
  starts. Jobs scheduled in a harness session and the work they start
  belong to that session. Bound the wait for an announced report without
  expiring its origin. Keep a verified report separate from a goal's
  message during preparation and until the harness acknowledges that
  message. Preserve the original message, its turn and its own access
  checks. Keep turn numbers in opening order. Record which prompt
  continues after a report so Stop, Retry and queued messages follow
  that prompt, including across a restart. Show both turns in the Stop
  scope when a single goal owns both. A late callback with no verified
  source follows the last turn the harness ran, including its Stop. A
  message held or stopped before dispatch cannot own a callback. A
  session without prompt IDs is assumed to work on one prompt at a time.
  Once Lever sends a prompt, a new root call without other evidence
  belongs to that prompt. Keep the original turn on a wait or parked
  answer. A correction sent to a working child follows
  its assignment even when queued. Promotion releases the independent
  branch and its queued corrections.
  Reusing a child for another assignment gives its new turn its own
  origin. Keep the existing access, folder, confirmation and return checks.
- **Identify the run before giving it control.** A native helper session
  can work more than once. The adapter reports the sender of each call
  and which calls could have started each run. The Service records the
  sender as it reads the call, in stream order. A nested call follows
  the run that made it. A later reply can identify a run's sender once.
  Neither a new prompt nor the end of a batch can change it. Keep the
  turn where a helper appears separate from its confirmed owner.
  If several calls could own the run, show it outside goal counts until
  they agree on a turn or the harness identifies the sender. Stop thread
  still reaches it. Apply an earlier Stop for its turn or goal as soon as
  the owner is known. Keep uncertainty through restart. A title, the
  order of replies and the passage of time cannot establish ownership.
- **Close admission before asking work to stop.** In one transaction
  append the stopped revision, stop attached assignments and pending
  starts, suppress outstanding reports, hold the goal's waits, retire
  pending asks and drop its queued messages. Then cancel only the
  matching live turns and their work. Preserve completed results and
  warn that actions may already have taken effect. Edits keep the same
  work attached. Stop and finish close all earlier origins permanently,
  through restart, retry and late replies. Only the person can resume
  a stopped goal. Resume appends an open revision without releasing
  earlier work or reusing an approval. A new message goes through the
  usual checks. A late command update keeps the turn of its original
  call. A goal Stop can end an unresponsive harness only when no
  independent work still needs it. Group, parent, project archive and
  global Stops retain their own scope.
- **Visibility controls new destinations.** Lever keeps the folder registrations,
  preferences and existing thread membership of a hidden project. Verified
  threads retain access to their project. Forks and side conversations inherit
  that membership. A new conversation started from a folder or project list
  cannot select a hidden project.
  While clients watch the list, Lever checks each saved path and directory
  identity off the service loop. A project becomes missing when every folder
  is gone or replaced. Each returning folder triggers a membership check.
  A project the person removed stays hidden until they reopen or recover it.
  Recovery of a shared folder requires review of all owners, including hidden
  projects.
- **A folder has one identity.** `DirectoryIdentity` in `crowbar-protocol`
  makes the text that Lever, the shell, Lever Settings and the launcher save
  and send. Equal texts name one folder. An identity holds the filesystem, the
  inode and, where the filesystem keeps one, the creation time. Btrfs gets a
  new device number at each mount, so an identity there holds the filesystem
  ID instead.
- **Lever owns the archive.** A finished thread remains listed. Only the
  person can mark it finished and a new message reopens it. The shell
  presents Lever’s review of project work and returns its revision on
  confirmation. Lever checks the membership, work and pending decisions
  again. It records the project archive and its member threads, holds
  waits and suppresses queued work and returns in one transaction, then
  uses Stop to end live work. Attached work stops even outside the
  project. Before an archive or a delete ends a thread's processes, Lever
  has Fulcrum ask the windows they have on the person's workspaces to
  close, and changes nothing while one is open. Only the person ends
  such a window anyway, and their answer counts for no other end and no
  other windows than they were shown. Once they cancel what an app asks, or a window
  stays open for a minute, only their answer ends the thread. Restore
  needs the same archive ID and shows only its members.
  A removed project has no archive ID and its threads keep working.
  The shell keeps one immediate Undo for organization or draft discard.
  Neither Undo nor restore can supply consent, restart work or replay
  messages.
- **Project notes live beside the threads they come from.** Lever keeps
  them in its own database, so forgetting one deletes it at once. A thread
  finds the notes of its own project alone, where it can read that
  project's threads or works for one of them with its parent's access. Both
  tools ask one rule, which opens no thread to such a child. A child can
  suggest a note only in a turn the person starts there or in work that
  such a turn gave it, so no automatic turn reaches the person through it.
  They are not in the Agent's home, whose Git history would keep what the
  person forgot, nor in the project's folder, where they would join the
  person's repository. A lookup scans the saved notes without a separate
  text index. Lever puts nothing about notes into a prompt. The Agent
  learns of them from the tools `find_notes` and `keep_note`.
  The person confirms each suggested note in every mode, since text
  from a web page or a file would otherwise reach later threads through
  it. A correction names the revision it read. Lever refuses a stale one
  and returns the note as it stands.
- **Check lookup, relay and history access separately.** An attached Side
  can look up notes and read its parent. It stays private and cannot be
  a note's source. A read-only delegate cannot receive work that used
  notes. Before reusing a note, check the visible project, current
  revision, every reader and sender, the recipient and the continued
  existence of any linked message in that project. A brief or wait plan
  can use a note without opening the message. To pass an answer or
  discussion on, the recipient must also be able to read each ordinary
  source thread. A note the person kept from an assignment can support
  a report without exposing the assignment's link or opening its history.
  Check history access separately before showing a goal's source link.
- **Opening a project folder is a desktop action.** Lever supplies the
  saved paths and their directory identities with each project. The
  shell checks the selected project and folder against that list.
  `apps open-folder` rechecks the path and identity in the account that
  starts Files or the terminal. Starts for the person go through Base's
  launcher. A thread's own starts stay on its Wayland socket and in its
  control group. Neither opening a folder nor arranging its windows
  authorizes reading the person's window contents.
- **The shell owns a quote's destination.** Files, Editor, Transfer and Viewer
  provide selected paths, text or images over the quote intake socket.
  A bare Viewer quote offers the selected version on the same connection.
  Only an explicit attachment request prepares and transfers the pixels. The shell
  never opens a supplied path to make a preview. Screenshot uses the
  same request validation, image normalization and floating Quote window
  in process. Screenshot and Viewer flatten edits and crops with
  `crowbar-markup` before handing them to Quote. The
  [shared attachment policy](../libs/crowbar-ui/README.md#visual-attachments)
  sizes and encodes a separate PNG. The protocol checks the envelope
  and the shell checks the encoded length, format and decode budget
  independently before making the preview. Page, millisecond and
  pixel coordinates stay with the source through review and staging.
  The shell previews each attachment and lets the person choose a
  project, draft or thread. An app can suggest an existing thread. The
  shell resolves that suggestion against the available destinations.
  It rechecks the destination and its support
  for images when the person confirms staging. Only
  Send delivers it. A link back to the source is local to the shell
  session and follows a successful send to that thread. It needs a
  matching personal window ID and app and grants no access to contents.
- **An app asks for the Agent over the quote intake socket too**
  (`crowbar_protocol::quote::agent`). Its words open a new thread in the Agent's
  surface, by the Command Launcher's own path and with its reasons when Lever
  is offline or needs setup. The shell does this only for the person's own
  program, told by its control group. It refuses a thread's program, one a bus
  started and one that cannot be told, since the surface would take the keyboard
  with words in it that the person's next Enter sends. `crowbar quote`
  and the browser extension take a quote alone, so no page can ask. Opening a
  thread that is there changes nothing in it, and is held to the same rule.
- **A thread quote carries its place.** When the person quotes words
  from a thread, the shell records the thread, the message by its deep
  message link, and up to 32 characters of that message's text on each
  side of the words, cut on character boundaries
  (`agent::quote_place` in the shell). The text is the message as the
  drawer shows it, where a selection maps exactly, without what the drawer
  adds: a link's host, a thread link's current title and status, and the
  place of a quote the message itself carries. A reply's text is all of
  its parts in order. One range of that text decides a quote's words: the
  words the card shows, the words the place records and the words sent
  all come from it. A thread link it touches is taken whole. Prose keeps
  no space at either end. Code keeps the indentation of its first line
  and drops the blank lines before it and the space after it. When the same
  words with the same text around them appear more than once in the
  message, the place also says which one it is. The harness receives a line before the quote that
  names the thread and message and gives the text before and after as
  escaped strings on that one line, apart from the selected words. The
  words follow on the next line as a blockquote, or as fenced code when
  they are code, then the person's comment:
  `From thread "Release plan" (message: crowbar-thread://t-51c79fa368ab#turn-3-reply, text before: " could ship the first option or ", text after: " and wait for the review."):`.
  The drawer reads back only a line the shell writes itself, and only with
  the words under it. The place goes with **Ask in Side** and **Add to
  conversation**, and is saved with the draft. The link is text and gives
  the Agent no access to another thread. A quote from an app carries no
  text from around it.
- **Lever prepares its own [managed copies](../lever/README.md#create-project-copy-project-copies-cancel-project-copy).**
  Each copy starts from one registered folder. A bounded worker verifies
  its identity and builds a private directory in Lever's state. Ordinary
  files use copy-on-write where available. Git copies have independent
  worktrees, indexes and filtered object stores. Preparation leaves
  source refs and worktree registrations alone and runs no project code.
  For current work and Git revisions the copy has what is committed,
  whatever its name, and never an edit to a file with a sensitive name.
  A change during a read of current work starts the copy over.
  A recovery start reads one saved pre-turn snapshot of the selected
  folder. It keeps the snapshot's exclusions, checks current ignore
  rules and leaves out Git history. Its private Git root commit holds
  only the recovered files. The service rechecks access to the source
  thread and the identity of the point and project before publication.
  The service records the project, request key, starting choices and
  both folder identities before the worker publishes by a rename that
  cannot replace another entry. Until it is complete, a copy's folder has a
  name that no record knows, so a start removes a half-made copy by that
  name alone and never decides from a missing record. A complete copy
  stays by default. If publication fails, Lever removes the copy and its
  record. A copy made for a delegate is
  recorded as held for its task, and no launch, direct start, fork or project
  action can use it until the task takes it. If none does, Lever removes it
  at once or at its next start, after checking that no thread or launch uses
  it and that the folder is the one it made. If a check fails, the copy stays
  and the hold ends. Before Lever deletes anything in a copy's folder, it
  gives the folder a name that no one takes for a complete copy. If it can't
  rename the folder, it deletes nothing and keeps the record.
  [Removal on request](../lever/README.md#review-copies-remove-copies)
  binds the person’s decision to the copies, their users and their work.
  A bounded worker measures disk use and compares files and Git objects
  without running project code. A turn, command or waiting task keeps its
  copy. Unique edits or commits need a second decision. Lever commits the
  intent to `project_copies` before moving a folder, excludes new work and
  rechecks the group before deleting anything. It works from open directory
  handles, checks the recorded identity and crosses no links or mounts.
  A restart finishes an approved removal. The record marks the copy gone
  so its threads can still be read and cannot start work there.
  A copy ID grants no authority.
  The person can set [retention after integration](../lever/README.md#copy-storage-set-copy-retention)
  for independent and delegated copies. The recovery store links a complete
  application to the copy’s starting point and the revision compared at
  apply time. It saves a fingerprint of the selected edits, the resulting
  files and the recovery entries. The period starts at successful application.
  A new application retires the earlier link before writing.
  Only a current receipt, complete file coverage, unchanged ownership and
  turn history, and a clean removal review can authorize automatic removal.
  Before inspection and again before automatic removal, Lever checks
  for a return to a teammate who uses the copy. It keeps the copy while
  checking the message, capturing an attached Share, rechecking the
  folder, reading roles, waiting for approval or preparing the assignment.
  The reservation transaction checks queued messages and
  working turns for that choice, even when the parent works elsewhere.
  A worker checks the project result and recovery files again. It holds
  the recovery lock and excludes changes to the retention period through
  the rename that commits the copy to erasure. Settings reloads that arrive
  during that step wait for the worker before announcing a new period.
  Both reviews check Git metadata against file fingerprints saved with
  the starting point before publication. They cover configuration,
  references, objects and pending work. The index is compared by its
  entries so a refresh of file timestamps alone is harmless.
  The person socket reports
  the period in instance snapshots independently of the storage walk.
  A restart returns an automatic review to the original name for a fresh
  decision, or resumes an erasure from its saved inventory. A separate
  bounded walk measures allocated blocks under the copies directory,
  including hidden folders with no record. Measuring grants no authority.
  An independent launch can prepare a copy or claim an available one
  from the selected project. When approval is required, ask before
  preparation and again with the actual folder and harness choices.
  Recheck both folder identities, the Git branch and every applicable
  limit before starting. Use the working folder for the catalog, session
  and prompts. One thread at a time owns a copy. Check for direct users
  before claiming it. While reserved or owned, keep direct starts and
  `make-project` out of that folder and its descendants, including
  aliases. Moving or deleting the thread leaves the copy and its work
  available.
- **Resolve the destination before acting.** Match known roots by path
  components and verified folder identity, accounting for aliases and
  nested or overlapping roots. Ambiguity needs a choice. Recheck the
  destination and all applicable limits at dispatch, including enclosing
  limits and the source rules for a copy. Hold work on a missing or replaced
  folder. An explicit creation can make a folder. A retry cannot substitute
  a different folder, machine, harness or level of access.
- **One operation serves each entry point.** Use the existing Lever ports
  and typed contracts in `crowbar-protocol` for the drawer, terminal,
  Lever Settings and bridge. Check caller authority separately from who
  requested the work. A drawer start sends the chosen project ID and
  folder together. A terminal start sends its exact working
  directory for Lever to match. What applies when the person chose neither
  the folder itself nor a copy is resolved in Lever, in
  `Service::resolve_workspace`, for every client. Naming a folder is not
  that choice. Keep Model, mode and effort lookups with
  the draft or thread's working directory. Discard late answers after
  the destination or harness changes. Commit the verified destination
  and first turn together before launch.
  Reconcile retries by request identity. Publish changes to authorized clients.
  Opening a draft, project or saved record starts no harness session.
- **Cloning and opening are separate operations.** The drawer confirms the
  remote and destination together. A shell worker sends them over the
  [launcher service's shell socket](../base/launcher/README.md#cloning-a-repository),
  first to check the destination and then, once confirmed, to clone.
  Lever and the Git action check a new folder's parent with the same code,
  [`crowbar_fs::new_folder`](../libs/crowbar-fs/src/new_folder.rs), which also
  holds the default parent, `~/Projects`.
  The launcher runs the [Git action](../libs/crowbar-actions/README.md#clone-a-git-repository)
  as the person, who owns both the private staging folder and the checkout.
  Closing the write half cancels work until publication. Only a successful
  reply to the current attempt lets the drawer open the reviewed destination
  through Lever's `open-project` with creation off. The action takes the
  directory identity from the private checkout before publication. The
  launcher returns it to the shell, which supplies it on the first open
  and every retry. Lever's folder worker verifies the reviewed path and
  identity before registration. A moved or replaced checkout needs a
  deliberate choice. The remote stays out of the project definition.
- **Independent launches have a receipt.** Scope a retry key to the
  originating thread across turns or to the person across client sockets.
  For a new copy with a retry key, reserve the request digest and copy
  ID together before publication. Matching retries share the worker.
  Release the reservation if publication fails. If Lever stops between the commit
  and the rename, a retry can publish the saved staging directory after
  verifying its identity, the source and the Git branch. Use the same
  no-replace rename. Leave an unverified directory untouched. Keep a
  published copy reserved for the caller across interruptions and
  failed launch checks. The same caller can claim it with different
  choices through `existing_copy`. Retire the original key in the
  transaction that gives the copy to the new thread.
  Commit the launch origin, destination identity, receipt and retry
  key with the new thread and optional first turn. Keep the key
  reserved after deletion without retaining the deleted receipt. Check
  current project membership before returning a receipt. Pin the
  destination folder and its ancestors from catalog selection through
  approval, retries and the first prompt, including after a restart.
  Recheck the caller's working folder and live session before launch.
  Verify the receiving session and access before the first prompt,
  even when the launch began idle. Preserve whether access
  came from the folder's configuration so that a cached default cannot
  override a later restriction.
- **A catalog records offers.** Lever saves Models, modes, switches and known efforts
  per harness instance and working directory. Check the launch settings
  and detected version before using saved offers. When Lever checks a
  working folder, reuse offers only if the canonical paths and identities
  of the folder and its ancestors match the ones checked for those offers.
  A switch is a setting of one Model that is on or off, apart from effort.
  The adapter reports it with a name and its cost, so clients draw it with
  no code for one harness. Only the person changes one.
  Keep credentials out of the catalog. A live session or a probe can
  update its own folder's offers. Search a snapshot off the service loop,
  then recheck the caller, folder and offers before returning results.
  Validate explicit choices in the destination folder.
  The catalog grants no access and cannot establish review eligibility.
- **Starting choices belong to the project.** Lever stores the person's
  optional [preferences](../lever/README.md#set-project-start) against
  the project ID in its local database. The person socket accepts a
  change against the choices the editor read. The drawer and Lever
  Settings watch the project list. The terminal uses the single project
  matching its working folder, if there is one. First messages and
  [independent launches](../lever/README.md#launch-thread) read the same
  choices from the project record. Resolve an explicit pick first, then
  a compatible project preference, then the person's defaults. Verify
  saved catalogs and the destination before choosing an implicit harness.
  Keep the choices read by the client separate from explicit picks and
  check them again before starting. A project preference can narrow
  access. When an idle launch inherits a mode, keep the folder's access
  at launch with its receipt for the live check at the first message.
  Preferences grant no authority and cannot change existing threads or
  the limits on assignments.
- **Project definitions belong to Lever.** The person's
  [project operations](../lever/README.md#list-projects-and-update-project)
  and the Agent's tools share the same project record and validation.
  The record holds the pin, icon, named actions and local setup grants.
  A revision covers the registered folders, preferences, actions
  and grants. Check the revision on replacement and compare the whole
  record in the write transaction. A folder check runs off the loop and
  covers the caller and each affected destination, including enclosing
  restrictions. A main session can propose an action. Only the person
  can trust its exact command for a managed copy. Bind the grant to the
  source and copy identities, their paths and any recorded Git branch.
- **Run the named command in its verified destination.** The person
  and the Agent reach the same [Lever worker](../lever/src/actions/project.rs)
  through [`PendingActions`](../lever/src/service/action_worker.rs).
  Lever resolves the action by ID. It runs the saved command with
  `/bin/sh` in an open, verified directory, in its own session and process
  group under the caller's control group. A standalone run gets a fresh group.
  Refuse a start if placement fails. Use only the thread's own display
  and keep bridge credentials out. OS actions within a command still
  go through `crowbar` and the usual Asks. A project definition grants
  no new OS authority. Bounded pipe reads and control group cleanup run
  on the worker. The service relays progress to person project watchers,
  rechecks the bridge caller and handles cancellation by run, peer or
  turn.
- **Setup belongs to the copy launch.** Both launch operations reserve
  the new thread ID before running setup. Require the person's saved
  grant for each exact command and destination or a one-time decision
  on the complete launch request. Run the matching actions in order in
  the reserved thread's group. Recheck the caller, project, catalog,
  access, source, copy and branch before each step and before starting
  the thread. Record the review, attempted run and first use
  on the copy. Reserve a supplied request ID and record each attempt
  before starting its worker. An attempt blocks direct starts in that
  copy even without a request ID. Mark the copy used in the same
  transaction as the receipt, thread and optional first message. A retry
  returns that receipt or reports unfinished setup. Keep the files and
  require a deliberate [idle recovery](../lever/README.md#setup-during-launch)
  when an attempt has no receipt. Keep command output out of the store.
- **Project labels belong to Lever.** The person and surface sockets
  change a project's name, pin and icon by stable ID through the same
  [`update-project`](../lever/README.md#list-projects-and-update-project)
  operation. The person's label edits skip the folder check when sent
  without actions, setup trust or new starting choices, so a missing
  folder never blocks them. Only the person
  chooses the icon, and the revision leaves it out. A label change leaves
  folder identity, membership and access intact. Refresh the label on
  an open draft without replacing its destination.
- **The local record serves navigation.** The shell writes independent
  drafts and staged material atomically in its private state directory.
  Save explicit choices separately from inherited defaults. Keep live
  shares, root allowances and queued messages out of that record.
  Before a first send, save its key, text and staged item IDs. Lever
  records the key and thread ID in the first turn's transaction. After
  a disconnect, [settle the key](../lever/README.md#resolve-draft) before
  retrying. A lookup that finds no turn closes the key against delayed
  delivery. Retire only acknowledged material and keep later edits
  with the saved thread. The same private record keeps manual and recent
  project order, focus, folds, pages, selections and reading positions
  by stable identity. A visit to a waiting request preserves the return
  destination. Read bounded pages and activity summaries. Include
  requests outside the focused project, filter and visible page in
  those summaries.
  Keep filesystem discovery, copies and long searches off the service
  loop so that Stop and waiting requests remain responsive.
- **Compare the project across a turn.** A worker reads the registered
  folders before Lever sends the prompt and again when the turn ends,
  including Stop and failure. Finish the comparison or mark it unavailable
  before sending the next prompt on that thread. Apply the same folder
  identity and file exclusions used for copies. Leave the working files
  and Git index alone. Keep the snapshots in memory and save only the
  bounded result with the turn. The second snapshot shares equal text with
  the first. It holds large contents only when the turn has a recovery point,
  and skips those the first snapshot already has the same digest for. Edits by
  other writers count too.
  The drawer asks for [the file list and individual diffs](../lever/README.md#read-changes)
  separately. Lever checks the thread's current project on every read.
- **A request belongs to one turn.** The surface list carries a
  `RequestLink` with the owning thread, turn, request ID and whether
  this is a Share. Use the same link from any entry point, including
  for attached work. Lever checks it against live requests before
  [opening the record](../lever/README.md#open-request). The shell
  checks that the person still wants that link and the record still
  contains the waiting request before changing selection or focus.
  A list update alone never summons the drawer.
- **A decision link is read-only.** Derive the person's
  [decisions across projects](../lever/README.md#decisions) from live
  requests, desktop asks, blocked task starts and held groups. Use
  the same ownership checks as project status. Keep request bodies,
  results and private fields out of the list. A held result remains
  reachable at its owner even after that thread's own assignment ends.
  Check the group, turn, kind and recovery revision or the exact task
  and start need on both sides of a visit. Only the original controls
  can answer, resume work or return results. Keep the previous draft
  and reading position for Back.
- **Check access before returning history.** Apply one visibility decision
  to lists, counts, snippets, direct reads, links, search and handoffs.
  A person's search can find their Side threads. Ordinary Agent lists
  stay within the caller's project and exclude attached Sides. For a
  [search across projects](../lever/README.md#search-across-projects),
  verify the main session of a turn the person started. Full access can
  search directly. Otherwise ask once before scanning, including in Auto.
  Keep that decision and the matches in the working turn. Bind them to
  the live caller, access, harness, Model and project. Scan saved messages
  off the service loop. Exclude assignments and attached Sides. Recheck
  each match, including its project notes, before returning a bounded
  page. Only the delivered threads become readable. Record the search,
  disclose where the text goes and link each thread read. Neither search
  nor a choice allows sending, waiting or stopping.
  A reference from the person authorizes only the material they chose.
  Keep the separate request when the
  [person chooses the thread](../lever/README.md#a-thread-the-person-chooses).
  The request carries no title, project or count. Clients list the threads
  the person already sees. Keep that access with the working turn, in
  memory, for reading alone, and recheck both threads on every page. A
  refusal is the same for a thread that is missing and one that is
  withheld. A link in a Model's output grants no access. Two threads
  without a project have no common project authority. An attached Side can
  also reach its own parent, with or without a project. That gives the
  parent no access to Side. Preserve the narrower rules for assignments. Recheck
  at use after a move, archive or deletion and invalidate stale results.
  Verify the live bridge, session and turn. The [store](../lever/src/store/threads/projects.rs)
  checks both threads against the same saved membership before counting,
  paging or reading. Keep pending deletions and retiring sessions out of
  results. After authorizing each `read_thread` page, apply the note
  checks in every view, including a thread the person chose. Withhold
  generated messages, answers and activity that fail them. Preserve the
  person's own request and leave their saved history intact.
  Do not replay earlier history or task tool payloads through
  activity or a handoff. On client sockets, keep the person's broad reads
  and subscriptions out of thread processes. These [history checks](../lever/README.md#who-can-read-a-thread)
  govern what Lever supplies under the [shared account](#what-is-not-separated).
- **Move an idle conversation in one transaction.** The person reviews
  both destinations and the change in history access. A folder worker
  verifies the destination. Lever rechecks outstanding work, the thread,
  turn count and registered folders, then saves the owner, working path,
  retired session, pending handoff and held waits together. Revoke the
  thread’s shares and root allowance before admitting more work. Refresh
  the list and check history access against the saved owner. Undo reverses
  the reviewed locations and goes through the same checks. A fresh draft
  takes only the person’s excerpt through the shell’s quote facility.
- **Recover a folder without creating one.** Retry checks the saved path
  and identity. Locate requires the same identity at the chosen path.
  Change requires the identity seen during review. Update all reviewed
  owners of a shared folder together. Preserve relative working paths
  under that registration and leave separately registered roots alone.
  A changed path or identity requires idle threads and retires their
  sessions just as a move does.
- **Wait on the observed turn.** Lever keeps a `wait_thread` call with
  the caller's in-turn waits. Its deadline bounds the service loop's
  sleep. On every wake, check the live caller and both threads through
  `Recorded::agent_history_access` before returning a link or a bounded
  excerpt. Require the same access the call began with. Keep the target
  turn number even when a queued message starts another turn. The bridge
  watches standard input alongside all pending tool sockets so cancellation
  or disconnect can release a wait without stopping the target. A self
  check returns immediately. Fulcrum reports the threads with queued
  or visible Asks on version 2 of the private Wayland manager. Use that
  set for pending root decisions. A helper connecting or an automatic
  allowance needs no answer from the person.
- **A thread action needs a live caller.** Bind the bridge call to its
  process, authenticated harness, main session and turn. Require the
  same project membership as a history read and verify both folders and
  their enclosing limits. Neither a launch receipt nor an action grants
  access to history. Fulcrum's version 3 manager checks root and share
  allowances. A Request covers one action with its exact destination,
  settings and message. Recheck after approval, at restart, before steering
  or queueing and before handing a prompt to the harness. Recheck the
  message's original note inputs at delivery. Bind them to the receiving
  turn when the message starts it or the harness accepts a steer. Keep
  authority in memory. Mark queued messages that depend on it so recovery
  drops them.
  See [Lever's thread tools](../lever/README.md#sending-and-stopping-another-thread).
- **Fork at a fixed message.** Fork and Branch from here use one operation.
  Resolve the latest completed reply or the selected message when the
  person invokes it. Persist the source thread and message IDs with the
  independent thread. A later reply, retry or delayed first send cannot
  advance that boundary. Keep drafts, queues, pending requests and running
  work with the source. Choose the working folder or copy separately.
  In one transaction, `thread_forks` records the request key and origin
  and Lever saves the conversation text through that point under the new
  thread ID. A follow-up is identified by its position among the turn's
  saved follow-ups. Retain the receipt after deletion so a retry cannot
  recreate a deleted thread. A fork of a project thread in a managed
  copy starts in the registered source folder. This includes a Side
  made independent. A fork of a thread without a project keeps the
  same working folder. If that folder is in a managed copy, the fork
  checks the original folder’s harness limits too.
  Until the first send in a project, the person can choose
  an available copy of that folder. Launches and forks claim copies
  through the same unique `threads.copy_id`. Save the verified folder
  identity and fingerprint in `thread_forks` for Undo. A move releases
  ownership and keeps this evidence. Recheck the source, copy, Git
  branch and applicable limits before each prompt. A fork that claims a
  copy or shares an independent Side’s copy uses a bounded handoff naming
  its current working folder. A fork of a thread opened directly in a
  copy can continue natively in that folder.
- **Origin, control and delivery are separate.** A fork and an independent
  launch record their origins. Neither adds a Stop link. Side adds a
  Stop link and no result delivery. An assignment
  uses the [delegation rules](#delegation-between-threads). Promotion
  removes control without rewriting history or broadening access. A new
  thread gets its own session, control group and thread socket under the
  person's account. Shares and root allowances never follow a link, a
  project move or a restored draft.
- **Keep Side separate from assignments.** The drawer owns an unsent
  Side draft and its source. On [first send](../lever/README.md#ask-side),
  Lever checks the source again and records the Side link, parent turn,
  bounded text and draft receipt with the first child turn. The
  [Side store](../lever/src/store/threads/sides.rs) supplies a fixed
  boundary to the adapter. From then on Side is an ordinary session that
  takes the ordinary turn, approval, queue and recovery paths.
  In a managed copy, record the copy ID and the fingerprint of the exact
  working folder in `shared_copy_folders` for Side, threads opened
  directly in the copy and forks and delegates sharing that folder.
  A move into or within a copy records the verified destination with
  the move. Check the saved fingerprint even when the same path is
  spelled differently. Only the owner claims `threads.copy_id`.
  Recheck the copy, branch, source and applicable folder limits at
  Side admission, before each prompt and before steering, including
  task notices after promotion. Retry an unanswered check or a check
  whose rules changed while it ran. Check before claiming a report so a
  denied result stays on hold. For a held goal report, distinguish a
  changed folder from a harness restriction. Recheck both before
  clearing the warning or returning the result. A direct thread keeps
  the ordinary rules for the person’s messages, private input and
  reports from allowed delegates. A Side or fork that inherits the
  copy checks the original folder’s limits even on queued messages.
  Keep the binding through promotion and parent deletion. Check current
  bindings as well as paths when counting users for claims and removal.
  [One module](../lever/src/service/sides.rs) holds what an attached link
  adds. It caps Side's access at the parent's on each turn and whenever
  either changes, and compares the mode of the live session, not only the
  saved one. Work that would exceed the cap stops, whether a turn or a
  subagent. The Side's own mode is saved for when the parent allows it
  again, and any other change to its mode replaces it. Its bridge refuses every tool that would start other Agent work,
  and a terminal in the thread is refused as in any thread. A message to
  the parent takes the ordinary thread message path, names the Side and
  records the Side turn that sent it. Record whether the session got
  verified native history or a text handoff, then discard the temporary
  text. Keep Side out of task groups and returns. The recursive Stop query
  and its live fallback follow attached links. Promotion preserves the
  link as provenance, removes the cap and restores ordinary project
  visibility without widening session access.
- **Verify what the harness offers.** Keep native Side and fork support
  behind `Harness`. Verify the history boundary, actual access, isolation
  of replies and independent cancellation. Otherwise use a separate
  session with a bounded handoff if it can meet the same required limits.
  Report missing context and refuse an unsafe start. A prompt cannot
  enforce a read-only session. At the first ordinary send, the Codex
  adapter can verify a short prefix of plain messages against the
  source's account, folder, saved turn references and text. Check the
  same prefix on the detached session and rule out an inherited goal
  before sending. The fallback reads the fork's own saved turns,
  including when the source has since changed or disappeared.
- **Let harnesses move ahead of Lever.** A harness has a minimum version and
  never a maximum or an exact one. Check each ability on the live session.
  When one is missing, turn off that ability alone and name it. Read-only and
  permission checks fail closed, whatever the version. Ask the session for
  what is in effect, because a harness can echo back a setting it no longer
  knows. Where it lists its features, turn off the ones Lever does not know
  before a restricted session gets its brief.
- **Keep portable choices apart from execution.** The Agent's home holds
  portable definitions and preferences. Each Lever owns its local folder
  associations, credentials through the existing secret store, permissions,
  threads, copies and execution records. A link names the owner and target.
  Resolve it there and enforce that machine's limits. A project action uses
  the [action layer](#the-action-layer) for acts on the machine. Record
  trust for the actual command and destination before running supplied
  code. Pairing or opening a folder grants no such trust.
- **Resolve personal definitions once.** Lever owns the
  [Agent's home](../lever/README.md#personal-instructions-and-skills).
  A definition is one readable file keyed by scope, kind and name. Resolve
  a saved revision with explicit IDs. For one kind and name, project takes
  precedence over harness instance, then machine, then global. Keep the
  other matching paths and whether their contents differ. The person can
  inspect each source at that revision. Build a save from the previous Git
  tree and the one requested change. Preserve unrelated local edits and
  refuse to replace an edit the person has yet to review. A definition
  grants no permission and leaves repository guidance alone.
- **Give instructions through the harness's own channel.** Resolve them
  once for each session, just before it opens, and hand them to
  `Harness::prepare_instructions`. The adapter puts them where that harness
  reads added instructions and makes a later change reach a resumed
  session. Its `InstructionChannel` says whether a session's history keeps
  the earlier text. Where there is no such place, use `Missing` and [say so](../lever/README.md#what-a-session-is-given). Keep them out of
  the person's message. Include the names and descriptions of personal
  skills from the same revision. The read-only `read_personal_skill` tool
  can return only a skill listed for the calling session. Verify the
  caller before and after each read. Keep every page on the version that
  session received, separate from the harness's own skills and the
  project's files. Record the revision and paths a session was
  given, never the text. Describe a harness's own guidance files in
  `guidance_files`, and folders of skills in `also_reads_skills`, only after
  checking which ones it reads.

### Which work belongs to a run

These rules guide the work in [#2223](https://github.com/crowbaros/crowbaros/issues/2223).
[Lever’s reference](../lever/README.md) describes what it supports today.
A run here is the work a thread starts for a turn, including commands
and helpers that can outlive it. One thread can have several runs.

Use the [thread record](../lever/src/service/record.rs) to decide what
belongs to a run. `Recorder` writes through the [store](../lever/src/store/).
`Recorded` reads those decisions together with the work still in memory
and the writes waiting in the [journal](../lever/src/service/journal.rs).
A pending Stop can hold back new work. Acknowledge only a saved Stop.
Apply these rules at each step of a
[delegation](#delegation-between-threads).

- **Claim an assignment once.** In the [store](../lever/src/store/schema.rs),
  `task_groups` identifies the parent and the turn that gave the work.
  Each row in `tasks` identifies one assignment. Save the project, choice
  of copy and access at admission. A queued task can wait for a child.
  Claim the start in the transaction that binds the child and its turn
  to the task. An [automatic retry](../lever/src/store/threads/retries.rs)
  before dispatch counts another start on the same turn. When the
  person resumes or sends an interrupted assignment again, give it
  a new turn. Promotion changes who controls the work and
  preserves the origin and limits on access. Match an answer to the
  thread, turn and any assignment that asked. For a live harness
  also match the [slot generation](../lever/src/service/slots.rs),
  even when two starts share a turn. Drop late answers for a replaced run.
- **Keep a process with the work that started it.** The
  [control group manager](../lever/src/cgroup.rs) owns placement.
  Before launch, have `Recorder` save the owner, project and verified
  control group identity in the thread store. A thread move changes the
  project for new work. Leave the old placement intact. A control
  group holds work for one project at a time. After a move, new work
  waits until Lever confirms that the old control group is empty.
  With only a POSIX process group, the manager tracks survivors by PID,
  start time and project at the move. A command and its later children
  count once against the original project. If that evidence is lost,
  show the project as unknown.
- **Keep one generation of each fallback group.** In memory, the control
  group manager records the harness PID and its start time. A newer
  launch with the same PID permanently ends discovery and retries
  for the older group. Removing a registration invalidates pending
  Activity reads. Before the first signal, verify that the process
  still belongs to the group or descends from a verified member.
  A child already held for cleanup keeps its own PID, start time and
  original owner even if it changes groups. A new harness with the old
  leader’s PID cannot cancel retries for that child. For live processes
  and reaped exits, [Lever’s process checks](../lever/src/sys/process.rs)
  require the recorded leader’s exact start time and a member born no
  earlier. Apply the same check when excluding another harness’s
  processes. A harness starts a private session. For a group in a
  shared session, record the session ID with the verified leader.
  Check that a member belongs to that session even after the leader
  exits. A worker in another verified harness session stays with
  that session even if its process group has the old number. A new
  group leader within that session stays with its workers. A departed
  leader can leave members behind. Check for an empty group even
  when the adapter reaped its own transport or another thread
  received the exit.
  Remove the registration when the last member exits. An unreadable
  leader cannot confirm membership.
  A verified control group determines the owner of an exit and takes
  precedence over a pending fallback Stop.
- **Check what the operating system can confirm.** Activity,
  accounting, project budgets, Stop and copy cleanup must use the
  same observation. Verify each process and its start time or the
  identity of the saved control group. Check membership again before
  signalling. A process or group number alone proves neither.
  If a leader exits, a group changes or the list is incomplete, keep
  unresolved work visible and its copy reserved. Show an unknown
  count when it cannot be measured. A verified, populated group can
  have an unknown count. If even membership is uncertain, keep the work
  in Activity and refuse a Stop preview for that thread. A direct Stop
  can still end a separately verified current session. Leave the
  uncertain earlier work alone. When a parent has independently
  verified work, leave an attached thread with only
  unverified work out of the Stop targets. Include its status when
  checking that the preview still matches. Recheck the same evidence
  on confirmation and at every restart.
  Signal only verified members.
  Stop the whole group only when every member falls within the scope
  the person chose.
- **Pause before the next start.** A running operation can finish.
  Before releasing held work, check the original assignment, pause
  revision, access and destination again. Stop wins over a pending
  release. Save promotion and the release of inherited pauses in
  one transaction. Check the current assignment to authorize promotion.
  Release inherited pauses under every assignment of that thread,
  including work it gave out before a continuation. For Pause, Resume
  and promotion, use the task summaries from that transaction to update
  pending copy creation, wake notices and publish the result. A nested
  group with a pause of its own stays paused. Restore the retry deadline
  for a busy creation only for the matching child and turn when its
  pause ends.
- **Apply only the reviewed changes.** Bind the protected ask to the
  assignment, owner, system copy, paths and digest of the comparison.
  Check them and current permission again before applying anything.
  If access was revoked, refuse. If the selection or the compared
  contents changed, ask for a new decision. Keep the root helper’s
  receipt even for a partial result.
- **Retry a Stop write without repeating the cancellation.** The
  [turn tracker](../lever/src/service/turns.rs) keeps the first Stop
  time for each working prompt and remembers which waiting prompt
  the person selected, even if the harness exits. Retrying that
  numbered Stop leaves the other goal’s queue alone. A goal Stop
  leaves a later thread Stop free to drop the queue. Before replying,
  retry any pending turn Stop writes for that thread, including the
  write for a prompt restored after a report.
  The [session](../lever/src/service/turns/launches.rs) remembers the
  scope of each cancellation by turn. Keep a numbered request even
  when it can reach only a helper. A shared parent interrupt covers
  the request in either order, even while the parent is finishing.
  Stopping a report sends the same interrupt as stopping an idle
  parent. It covers the numbered request. An interrupt aimed at
  another prompt alone does not count.
  A whole-thread Stop also covers the confirmed turns of the helpers
  it stops. Stopping the latest turn alone leaves an older helper
  that the person has not selected free to keep working.
  Stopping a single prompt or report still allows a later Stop of the
  whole session. A session Stop covers both the report and its waiting
  prompt. If a report starts after a session Stop, a numbered request
  can still share that interrupt while the prompt is on the wire.
  Either can finish first. The new report can receive its own Stop.
  A hold on replies during the report cannot narrow the Stop that
  already reached the prompt. A retry spares the idle parent even if
  another report or message ran in between. A new run gets its own
  cancellation. When a run ends without a hold, another turn can still
  ask the idle parent to stop.
- **Recover the outcome separately from cleanup.** Record Stop for the
  affected working turns and subagents before replying. A subagent can
  outlive its turn. Keep each completed outcome. On harness loss,
  shutdown or restart, a saved Stop means `stopped` and an unexpected
  loss means `interrupted`. Reconcile surviving processes separately.
  Finding one cannot reopen a turn. Losing sight of one cannot
  establish that cleanup finished.
- **Deliver once.** The saved claim identifies the recipient and the
  attempt. Use `task_arrivals` for a delegate’s result. It can return
  even when the parent has less access. For a queued message, a reply
  to a desktop request or a wait, check the original recipient, claim
  and access at delivery. Record the task that asked the question in
  `queued_assignment:` when its reply is queued. Record the task that set
  a reminder in `wait_source:` when the wait is created. A pause controls
  delivery and never establishes ownership. The store resolves both links
  through `assignment_messages` and `assignment_waits` for Pause, Stop,
  startup and delivery. When the person stops a group, save each
  selected message ID in `stopping_queued:` in the same transaction.
  A marked message cannot start. At startup finish dropping those
  messages before draining the queue in order. Check each entry
  against its own source. Claim the input and bind its turn to the
  same task in `task_input_turns` in one transaction.
  Follow `task_groups.within_task` up to the first independent thread.
  Delivering an inner report ends that report’s wait. It leaves the
  chain of permissions in place. Before sending a reply, reminder or
  report bound to an assignment, check each attached parent under
  the access it was given. Wait for any parent session still opening.
  Check the folders together, then read the chain again. Promotion
  ends the former parent’s authority. Check the remaining assignments
  afresh before sending an input that was waiting for the old check.
  Recover known unsent work only while it is still authorized.
  Retire stale claims and leave an uncertain delivery for the person
  to decide. Repeating Stop or recovery must never send a second prompt
  or perform an act twice.

### Delegation between threads

Design for [threads working together](VISION.md#when-threads-work-together).
The [Lever plan](development/lever-plan.md) separates the proposed work
from what [Lever supports today](../lever/README.md#delegate).

- **Lever owns the [assignment](#which-work-belongs-to-a-run).** A task
  connects a particular parent turn to work in an ordinary child thread.
  The child has its own record, harness session and process group. A task's
  origin stays fixed even if the child becomes independent. A harness
  owns its subagents. They stay in the owning thread's record.
- **The person can make a branch independent.** Track control by child
  thread and origin by assignment. Confirm the current assignment before
  changing control. Stop follows attached links and ends at an independent
  thread. The change keeps the original delivery decision and the child's
  access limits. Those limits survive deletion of the former parent.
- **One part decides what may run.** A private part of Lever checks ownership,
  limits, access and readiness. The steps above the parts start turns, apply
  Stop and publish results. The part never calls back up to dispatch. The
  person and surface sockets and the `crowbar` MCP bridge use the same
  operations with different caller authority. The parent and its skill
  decide whom to ask and what the answers mean.
- **Access follows the assignment.** Lever verifies the caller on the
  connection. A delegation tool call also needs proof of the main session
  and its live turn. Before sending the assignment, Lever checks that the
  child's effective access fits the parent's for that folder. A requested
  mode alone is insufficient. Repeat the check when access or ownership
  changes. An automatic turn cannot choose access, lift a Stop, change the
  person's defaults or carry another thread's allowances. The
  [trust model](#what-is-not-separated) still applies.
- **Save instructions separately from assignments.** Keep [roles and
  teams](../lever/README.md#named-teams) in the Agent's home. Resolve a
  team for the giving harness and each role for the receiving harness,
  under the same project and machine. Read one revision off the service
  loop. A role contributes instructions to one ordinary assignment and
  can require capabilities the child already has. Check all members
  before accepting a team. Keep the person's exact choices, including
  access and any return, through the queue and confirmation.
- **A retry belongs to one member in one placement.** For a choice on a
  message, keep the source turn and member position in `message_member:`.
  For a task, keep its ID, target, access, role and definition revision
  when named, and whether it uses a system copy. A retry links the old
  task to the new one in `task_retry:`. An ordinary assignment and
  a system copy have separate retries, even for the same role and Model.
  A system experiment always needs a fresh copy. A request to return
  to its child cannot reserve that retry.
  Treat the original and its retries as one chain when matching a
  replacement. Reserve the chain of an explicit return before calculating
  access or assigning retries to fresh starts, in either order on the
  card. Use the same child, role, target and placement to match a
  replacement, even if a sibling has narrowed the child’s access.
  Keep the chain available if the child is busy. An unnamed continuation
  can only use the retry for that child. When a named member was chosen
  to start fresh, returning to its child still needs approval.
  A refused return has no active mode. Check the saved mode when a named
  member retries in the ordinary folder. For a system copy, check
  the approved placement and the read-only session outside it.
  A fresh start can still use a sibling’s retry.
  Match other starts before refusals. Prefer an exact retry,
  then the same role and placement, the same role, and finally the same
  target. Leave a closer match for a refusal when a spare chain can
  cover the start. A member already refused on the card takes no retry.
- **Keep an access limit independent of a retry.** The
  [selection](../lever/src/service/delegation/selection.rs) uses the
  saved grants to calculate access for the proposal, confirmation and
  admission. Each proposed start reserves the grant used to calculate
  its access, even when a change of mode requires confirmation.
  A second start cannot use the same grant. An eligible system-copy
  retry can set aside an ordinary limit for that copy alone.
  Message and report limits still apply.
  If another member takes a refused reader’s place, link the limit to
  its source task in `message_member:`. Only a reader with the same
  original grant can carry that limit. When several limits apply,
  keep the narrowest one. Prefer an identical reader that still
  stands. A wider grant for one assignment leaves the limit in
  force unless the person replaces that member in place.
  Record the first such successor in
  `task_replaced_by:`. Its group’s admission order (`task_groups.seq`)
  determines which grants can be retried without the old limit. The
  successor and matching grants admitted from that group onward can
  use their approved access. On the replacement turn, an older
  sibling’s retry and a fresh assignment still take the old limit
  unless the person approves wider access. On the next report,
  recheck the sibling’s grant against the limits that still stand.
  A fresh system copy needs permission to edit, even when the person
  approved a writer in the ordinary folder. Keep the original grant
  for comparisons. A sibling’s narrower limit can change effective
  access without changing that grant.
- **Check the selection the person saw.** Keep the source tasks for
  each placement offered on the card. An outstanding folder check,
  a result waiting for the service loop and a copy being prepared
  all reserve their retries. Recheck the selected placement, grants,
  pending Stops and unsaved endings after approval and at admission.
  Read both the turn and position of a message member. Verify each
  displaced limit against its source task, including the original
  target and grant. Check even the grants a refusal keeps outside
  the replacement list. Verify the final link before saving it and
  again when reading it. Refuse incomplete or inconsistent choices.
  Ask again if the authority changes, another retry extends a chain
  being replaced or a failure brings a new choice into scope. Check
  for new choices on local assignments and paired handoffs even if
  the card offered no replacements. An unrelated failure from a
  previous turn can leave a local approval valid when the card
  covered no earlier choice and none of its assignments match the
  failed target. The earlier choice stands. The new assignment
  cannot inherit it. If a child becomes busy during the checks,
  verify the original selection and every surviving start.
  Record each refusal from the final plan and start the independent
  assignments. A refusal leaves its retry, replacement source and
  linked limits in place. An extra assignment the Agent proposed
  gains no new grant if it cannot start. A refused member chosen
  on a message keeps its position available for a later start.
  When the person directly assigns work, their choice still covers
  the refused member and its placement.
  [Recheck the saved evidence](../lever/src/store/threads/delegates.rs)
  inside the transaction that records the group, its retry links and
  any replacements. A failed check leaves all of them unchanged.
- **Return by thread identity.** A saved name carries no history. Keep
  the role and sources on the task. Only the same parent in the same
  project can explicitly continue an idle member with the same role,
  harness, Model, effort and access. Check the child again when recording
  the new assignment. Preserve both results. Give independent work a
  fresh thread even when the team and choices match.
- **A report can carry on the person's request.** Keep a turn the harness
  begins separate in the record. To accept a main-session call on it,
  require a live link from the person's turn to the work the main session
  left running and from its completion to the new prompt. Claude Code
  supplies this evidence for background commands and subagents. A session
  ID, report text or a scheduled job cannot establish the link. Consume
  each completion once. Keep the original folder, access, target choices,
  limits and confirmations. Recheck the live link before acting. Stop, a
  newer message or the loss of the session ends it. Side and native
  helpers gain no authority. A turn Lever starts to deliver delegate
  results can itself give work.
- **Check effects separately for a delegate given less access.** The parent
  can narrow its standing authority for each assignment. Check file
  visibility, changes to the original or a copy, temporary writes, command
  execution and network access independently. A harness connection to a Model
  gives commands no network access. Enforce the boundaries on the process and
  its descendants through OS isolation and the adapter's verified settings.
  Keep ordinary thread launches separate. Discovery describes what can be
  verified. Reject a missing requirement before sending text, including after
  a restart or change of settings. Give exactly the limit that was asked for
  or refuse it. Only where Lever can verify the session's exact tool list
  may it add its task tools or, for a system experiment, the three tools
  for the assigned system copy. Never give a session both.
- **Bind the access to the child.** Record with each task whether its
  delegate has the parent's access or which limit it has, in the assignment
  transaction. That record alone decides which session opens. A value Lever
  can't read opens none. The adapter factory reports [what a restricted
  session offers](../lever/README.md#access-of-a-delegate) in the checked
  folder. Resolve a named target once, including the access the person saw.
  Carry that choice through the queue. A continued child keeps its access.
  Recheck the offer and verify the live session separately. Discovery starts
  no harness.
- **Isolate Claude Code commands.** The [Claude
  adapter](../lever/src/claude/sandbox.rs) starts the trusted CLI for a
  delegate limited to reading through Bubblewrap with a read-only working
  folder, private temporary storage, process and IPC namespaces and a fresh
  environment. It exposes the CLI's account for session data. The CLI retains
  its provider connection. Its own Linux sandbox isolates Bash and its
  descendants, denies network access and hides the account and provider
  variables. The adapter verifies the live sandbox, settings and exact tool
  list before releasing a message. It refuses contradictory evidence,
  including a change during work. Background commands are off, and a report of
  running work counts only when it matches a tool call the session is waiting
  for. The outer process dies with its parent. Scratch files live only for
  that process. Keep ordinary sessions on their existing launch path.
- **Coordination carries no authority.** A collaborator can ask the parent for
  context and engineering decisions. Start a fresh child for an independent
  opinion. Sharing context never transfers a protected decision, a credential,
  a share or private reasoning. A parent can replace an automatic choice
  within the same limits. Preserve a person's explicit instance, Model and
  effort.
- **A delegate runs in an ordinary session under the parent's access.** There
  is one [delegate](../lever/README.md#delegate), whatever its brief asks for.
  It takes the ordinary turn, approval and Stop paths, with the tools and MCP
  servers its harness has in any thread. It opens and uses windows in its own
  workspace. It shares one rule with Side, held in [one
  module](../lever/src/service/sides.rs). Check each link against the
  parent's current access, planning included, and any permission the
  person gave that parent for delegates without review. Lever compares the
  live sessions after every request and harness event and stops work that
  exceeds the limit. Check
  the parent, folder, project limits, access and Model again right before
  sending the brief. Refuse the child's calls that would launch an independent
  thread, read or send to another thread, change the project's settings or run
  its actions. Its own delegates and [messages in its
  group](../lever/README.md#task-messages) are left open. It can look up the project's notes and suggest one. Leave out
  the parent's shares and root allowances. The child asks for its own. The
  answer returns even if the parent has less access by then.
- **Fulcrum owns window placement.** The drawer and Lever match the current
  attached assignment to the owning thread in a fresh Fulcrum snapshot.
  Only that child’s windows on workspace 0 qualify. Fulcrum reports the
  visited thread even after its last window closes. Visit and return leave
  the conversation in place. The Agent uses the calling thread’s socket and
  the ordinary window and workspace actions with the expected owner, home
  workspace and visit. The drawer sends the same expectations over shell
  control. Fulcrum checks them and the window’s placement when it acts.
  Bringing a window over restores it and ends the visit in one operation,
  preserving its owner and granting no share. Lock and typing checks apply
  before the move. A confirmation stays bound to the original caller,
  mode, assignment, visit and connection. Its details stay out of history.
- **A workspace preview is for the person in the drawer.** The drawer
  checks the same attached assignment as Visit. A real press on the
  Agent’s surface lets Fulcrum grant a preview on this shell connection,
  bound to the surface, Lever session, owning thread, workspace and an
  unminimized window there. Each visible tile asks for one small frame
  at a time. Fulcrum checks the grant again and draws only the child’s
  windows. A hidden tile stops asking and drops the image. In a
  popped-out window the shell reports the clipped rectangle of each
  picture so Fulcrum can tell it when other windows cover or uncover
  that picture. An ask, the screensaver or an unresolved program check
  pauses delivery. A foreign dialog or protected program ends the grant.
  Closing the tile, lock, Stop, revocation or loss of the binding ends it
  even if the window returns before the next frame. A late frame cannot
  reopen it. No preview enters a thread’s shares, tools or history.
- **A child never stops asking because its parent changed.** A mode the person
  picks in a child or a Side holds beside the parent's limit. Two modes can
  differ in when they ask the person, so that no mode keeps to both. Keep that
  child idle and refuse its next message with the reason. Made independent, it
  only reads and still asks.
- **A branch is bounded.** A delegate is an ordinary parent to the threads it
  gives work to, through the same tools, checks, results and Stop. The
  originating thread is the first one upward that nobody holds as a child. Its
  delegates are the first level. Lever allows new work while the giver is above
  the last level and has a place, and the branch has one. Both counts and the
  level are read in the transaction that saves the work, with the limits in
  force then. Lowering a limit stops nothing. [One
  module](../lever/src/store/threads/branches.rs) walks the tree, so that no
  other code decides who is above or below. A thread made independent takes its
  branch along and starts its own counts. A child's parent never changes, so no
  request can make a loop.
- **One rule decides a delegate's access.** It is [a pure
  function](../lever/src/service/delegate_access.rs) of the parent's confirmed
  mode, the two harnesses and the access asked for, and the target list, the
  person's card and the launch all use it. A delegate on the parent's own
  harness gets the parent's exact mode, whether or not that instance lists it.
  Full access matches Full access across harnesses. Auto matches Auto
  across Claude Code, Codex and Antigravity. Only Codex's exact
  `AccessMode::AUTO` qualifies. A harness without Auto can take Full
  access from an Auto parent only with the person's permission. A policy
  that blocks Auto never triggers this exception. When no permitted mode
  matches, use a restricted session that can only read, or refuse the
  assignment where the harness has none. Two generic ACP programs don't share modes, so
  there only the same instance counts as the same harness. Where the parent or the
  delegate works, in a folder or a copy, makes no difference. An assignment that
  says it needs the parent's access is refused instead of getting less. A
  restricted session is the floor. It fits under every mode Lever knows, and
  nothing fits under one it doesn't. Rules in a harness's own settings limit
  that harness alone.
- **Say what a delegate will have before it gets the brief.** Whoever gives the
  work sees the access of each target and, when it is less than the parent's,
  the reason. Lever asks the person first when a delegate would have less and
  nobody asked for that, and when the parent must ask before it acts and the
  delegate would get the parent's access or run commands. The answer covers
  the access and the work it showed. The person's choice of when the
  Agent may delegate still applies. Tell the delegate its own limits
  with the brief, so that it doesn't take a blocked network for a broken one.
- **An exception stays with the thread that asked.** For the first
  unreviewed assignment, show what will run with Full access and explain
  that nothing will review it. Wait for the person. Record permission by
  thread ID only after rechecking the proposal. It survives a restart,
  never transfers to another thread and ends in the transaction that
  leaves Auto. Recheck it at admission, at a delayed start and while the
  child works. A child that got Full access this way can pass on at most
  Auto or a restricted session.
- **Check the destination before skipping a question.** Moving between
  harnesses with Auto preserves Auto. Without a match, require the person
  to choose access. For a launch, message or Stop from Auto, compare the
  actual destination mode with Auto on its harness. Ask if the destination
  has more access or the modes can't be compared. Keep checks on the main
  session, folder, setup, shares and root allowances. Auto still asks for
  saved project actions and image generation.
- **A system experiment stays in the child's system copy.** Check authority
  for a fresh local assignment that can edit, then give the child a verified
  read-only session. It can run a command as root in its own disposable
  system copy, compare files and ask to apply a selection. Create the copy
  under the child's identity. Verify ownership and isolation before sending
  the brief. Make one copy at a time. Retry only a busy store, with a delay.
  Count the deadline from the first attempt. Check it in the queue and at
  launch. While the parent opens its session or changes Model or access,
  hold the next step until access can be checked again. Repeat any selection
  check that succeeded during the wait. Discard the isolation result for an
  unsent brief as soon as the parent starts changing Model or access.
  After a hold or a child restart, verify ownership and isolation of the same
  copy again. Resume only work known to be unsent with no selection or
  application history. Return the saved results of any other interruption.
  Keep the owner, copy ID, selection and outcomes with the assignment through
  Stop, restart and deletion of the child.
  [Applying files](#an-act-as-root) requires the person's own answer. Bind
  the selection to the live main session and repeat the access and file
  checks after the yes. Save the helper's record ID before authorizing it
  to begin. Never replay the selection. Recover only the matching journal
  entry for this owner and these paths. Leave discard to the person.
- **A project copy is ready before its child starts.** A delegate shares the parent's
  folder or works in [its own copy](../lever/README.md#where-a-delegate-works)
  of the project. [One rule](../lever/src/service/delegation/place.rs) decides
  which, once and before the person sees a card. Later checks ask only whether
  that place is still possible. For immediate starts, the card comes first,
  then a check of the folder, the copies, a second check of folders, limits
  and settings, and one transaction that saves the tasks and gives each
  starting child its copy. [One entry](../lever/src/service/instances/projects/preparing.rs)
  for each request holds its copies and places through these checks, including
  those for any reader that gets a place during preparation. A task waiting
  for others or for a project place keeps the path and identity of the
  registered source and any managed copy it reads from. Verify them again
  when the task is due, including after restart. Exclusions stay relative to
  the chosen folder even if another folder is registered. An older order
  without a saved source needs an unambiguous folder. Show preparation
  through the final folder check and keep the task withdrawable until it
  starts. If it loses its place, release its unused copy and make a fresh one
  when the place opens. A failure, Stop or restart can also leave unused
  copies to remove. Giving up a request answers the caller and hands those
  copies over for removal. The child's folder comes from the copy it was
  given. If that copy can't be made or verified, refuse
  the assignment. Never fall back to the shared folder.
- **Alternatives start together and a choice belongs to the person.**
  [Two or three versions](../lever/README.md#trying-alternatives) use the
  same delegation checks, one new writable copy and one attached thread
  each. Count waiting project work first. If the whole group cannot start,
  refuse it before ordering copies. Recheck room at admission. Compare the
  prepared working trees and Git state in the folder worker before saving
  any assignment. Require the same observed starting files, project, source
  and exclusions. Save the starting path fingerprints once with the group.
  A later ignore rule cannot hide a copied file, including settings left
  out of Git. Keep the source observation and the identities of each copy
  and its starting point with its task, including after a revision.
  Visits change no ownership or permissions. The [comparison](../lever/README.md#versions)
  keeps assigned outcomes separate from later work. A successful revision
  of interrupted work can be chosen and compared for a goal while the
  group remains on hold. The hold still prevents removal. A promoted
  child keeps its original assignment in the record. The person can
  select its copy independently. Its former choice gives no authority
  over later work in that thread.
  Verify ownership, outcomes and working files again before saving a
  choice. Save the entire selection together, naming the exact turn and
  revision of each version. For a goal, bind the review and the choice
  to the current instructions. Keep the original assignment revision
  with the group. An older event cannot reverse the decision.
  When bringing back alternatives for that goal, require the whole
  saved choice for each group in the comparison. Bind the change IDs
  and preview to every group's decision, even if only one group
  contributes changes. While applying, hold those decisions until the
  worker finishes. Check for an active application when recording the
  choice, including when the review started earlier. Recheck the attached
  turns and working files after a restart and before each write. Read
  the chosen files in full before the first write. For later writes in
  that application, walk each copy again and check its Git state and
  ignore rules. Reuse a file digest only at the same path in the same
  copy with the same device, inode, size, mode, modification time and
  change time. Read the selected inputs and destination again for each
  write. Check the chosen copies on both sides of the last request for
  permission to write. A copy can change while the worker waits for
  the reply. Stop, a goal revision or a closed connection can withdraw
  permission even after the service grants it. Withdraw it when a
  chosen child starts another turn, becomes independent, is archived
  with or without its parent, or is deleted. On shutdown withdraw all
  grants before closing connections or waiting for workers. Check for
  withdrawal after reading the staged file and the destination, just
  before each forward rename. The worker can still put a displaced
  original back and clean up its temporary files.
  Keep the decision with each contributing source in the receipt.
  A correction, a new choice or a change to a chosen version
  invalidates the earlier selection.
  Selecting grants no authority to integrate or discard. Use the existing
  review and confirmation for removal, including a separate decision for
  unique work.
- **Only an explicit revision updates a returning child's copy.** Use the
  same copy worker and folder checks as for new work. Verify the saved branch
  and commit, the index and the working files. Keep ignored output, the
  original comparison commit and untouched files in place. The worker
  [keeps the old files](../lever/src/project/copies/git/review.rs) until
  the task and updated copy details are saved together. Giving up an update
  restores the files it replaced and never removes the child's copy. The child
  and the copy stay reserved through acceptance or rollback. Shutdown waits
  for the worker to finish. If the process dies and leaves the update folder
  in Git without its live lock, Lever refuses that copy and keeps its files
  for inspection. Use a new copy for further work.
- **A copy lifts no limit and adds none.** It keeps edits apart. It is no
  boundary, so with Full access a child can still reach the original. The
  original project folder stays the source of a copy at any depth, and a copy
  lists every folder the work was given in on its way. The limits of all of them
  hold in the copy, by path where a folder is gone. The settings files that can
  limit a harness come from the parent's folder as it is now, whatever commit
  the copy starts from. Each adapter names those files beside its other facts.
  Where Lever can't show that a limit holds in the copy, or that the harness
  follows nothing new there, it [refuses the
  copy](../lever/README.md#what-refuses-a-copy). Codex gets the project's trust
  with the session. Never write it to the person's settings.
- **Task evidence says where the work happened.** Compare the files a child
  changed inside its copy and overlaps by full path. Evidence compares the
  folder the work was given in, seen right before the copy was read. A task
  result grants no right to bring edits back or discard a copy. Only the
  person can discard one.
- **One [operation](../lever/README.md#integrate-copies) brings back selected
  changes.** The original registered project folder is the destination for
  both independent and assigned copies. A verified parent in Auto or Full
  access can act without a question. It may take only reversible,
  conflict-free edits with current authority and unambiguous evidence for
  its own assignment. The person chooses alternatives. Check the selected
  inputs, destination and authority again before each write. A changed
  selection needs another preview. The receipt identifies the sources,
  selection, actual destination and recovery point even after the copies
  are gone. A check in that destination uses the ordinary project action
  path and records its own outcome. Applying an edit authorizes no further act.
- **Verify a goal at its destination.** Bind the preview to the goal
  and revision. After the recovery store reserves the point, link it to
  that revision in the conversation before allowing the first write.
  The link commits with SQLite's `FULL` synchronization, making the
  revision durable too. Each later revision of a linked goal commits
  with `FULL` before a check can use it. A goal without a link uses
  the ordinary conversation transaction. Check for links while holding
  the writer lock.
  The recovery worker reports expired receipts and checks the links
  again on restart so the conversation can drop any it missed.
  Keep the instructions in the conversation. An interruption can leave
  a point with no writes. A status read inspects the saved result without
  applying it or settling recovery. Only the latest completed check can
  verify the result, and only while its saved command, project files,
  destination and open goal revision match. Keep the selection revision
  when a person checks the result again for new instructions. Stop reaches
  that goal's application and command. A check in a copy, a file event
  and an Agent's report carry no evidence of a pass in the project.
  A turn can leave a displayed pass in place only when the comparison
  covers the checked inputs and finds them unchanged. History counts
  content changes separately. Keep work proposed when the comparison
  covers only part of the assignment. Match each edit to the application
  that wrote it, including separate edits in one file. Selecting an edit
  already in place keeps its original recovery point responsible for it.
- **Only an explicit assignment deadline sets a due time.** Store it
  with the task when it is admitted. The approval, assignment context,
  parent result and Activity read the same time. A deadline gives no
  authority to stop a turn, repeat an action or change access. Measure
  elapsed time from the recorded turn start to its end or the time of
  the reading. The [work_limits tool](../lever/README.md#time-and-limits)
  resolves its caller through the existing live turn or native helper.
  It reports the caller's own turn and shared limits without exposing
  another thread's record. A context threshold or idle timer can never
  supply a deadline.
- **Project places are shared by parents.** Count attached assignments under
  the originating thread's project, including work in copies. All goals and
  ordinary parents share this queue. A conversation turn needs no place.
  Both clients read the current limit, its source, counts and wait reasons
  from the same records that govern starts. A refusal takes no place or
  position. Count each assignment once. A task waiting for its first or
  return prompt, an answer from the person, a retry or confirmation of
  a remote start still holds its place. Count it as waiting. A running
  harness can confirm a send for this count even if saving its receipt
  failed. Recovery after a restart still relies on the saved evidence.
  The decision list, goal status and queue count only questions that
  still need an answer. Lever tracks answers and withdrawals it could
  not save on the open connection and retries them through the same
  journal as other requests and Stops. Stop and Finish also check the
  work that could return on restart. Archiving withdraws questions only
  if the archive commits.
  A delegate waiting only for its own delegates yields its
  project place. Keep parent and branch places for the whole assignment.
  A fresh task can
  [wait for a project place](../lever/README.md#waiting-for-a-project-place)
  only after the ordinary checks and approval. Bind the group to its
  project and save the limit that held the task back alongside the
  assignment. The request and its retry key keep their meaning. No queued
  message can turn into an assignment. Consider eligible tasks in saved
  group and member order within each project. The scheduler records which
  starts it is checking and which it deferred in the open connection.
  Read these decisions with the goals to show queue positions. Each
  restart checks eligibility afresh. Recheck the project, policy
  and approved access at launch, including for orders saved without a
  project binding. Work held for a decision, message or unlock reserves no
  project place. [The store](../lever/src/store/threads/project_queue.rs)
  checks the binding and room in the transaction that starts or resumes
  work. For a goal, check the owning conversation and the revision that
  authorized the work. An edit keeps the assignment, while a correction
  or Stop prevents a late start even after the goal reopens. Check the
  goal and the originating parent's project again just before sending
  the first prompt, including on an automatic retry. Returning saved results
  starts no assignment. Withdrawing a pending start ends the task, so no late
  check can create its child. Removing a project from the list keeps its
  assignments and limits. An admitted copy can use its original unarchived
  project only after a fresh check of the source folder, even if the list
  still marks that folder missing. An explicit **No project** choice leaves
  the parent and branch limits in force, along with every applicable folder
  rule.
- **An order is part of the assignment.** A task can come after others of the
  same request, which are listed before it, so [no order](../lever/README.md#starting-after-other-tasks)
  runs in a circle. The person approves the order with the work. Lever saves the
  task with its approved assignment and no child. Only the saved outcome `done`
  lets the next task start. Lever never reads an answer to decide that. [One
  module in the store](../lever/src/store/threads/order.rs) says which tasks are
  due and which can no longer start. One transaction ends the waiting and
  creates the child, so a task starts at most once. The start gives the approved
  access or nothing. It never asks the person, and it checks the parent, folder,
  limits, Model and policy again. The parent must still fit under every thread
  above it. A waiting task takes one of its parent's places, and one of the
  branch's, from the request until it ends. So a full branch never holds it up, and
  its level counts when it is given. It keeps the task of the child that gave it
  open like any work below. It would keep it open for good behind an interrupted
  task, so it ends once the turn that answers has read that result. Under a child
  whose own task ended early, nothing starts before the person decides about that
  task or about the group.
- **An overlap is a warning, with its evidence.** Threads that share a folder or a
  copy have no lock. [One
  module](../lever/src/store/turns/overlap.rs) finds the files that a delegate
  with its parent's access and a related thread both touched while both
  worked. Related threads are the whole branch, up to the originating thread and
  down again. A result covers the work given below it, so none of that overlaps
  with the thread that got the result. Keep its three sources apart: what the parent expected, what a
  harness reported, and what differs with nobody to account for it. A harness
  names each file it finished changing in one event, whatever its own protocol
  calls that. Never guess an author from the comparison alone, and never hold
  back or undo a write because of a warning.
- **A brief is text, and a change is a fact.** Lever doesn't read a brief to
  learn which files a delegate should leave alone. It reports to the parent and
  the person every file a delegate changed, and each one that changed meanwhile
  with nobody to account for it. A file that a related thread reported belongs
  to that thread's report. Say when the comparison is partial or missing.
- **A handoff preserves the owner.** When a parent changes harness, keep
  the task origins and the authority to stop attached work with the
  thread. Verify the destination session, folder and access before
  disclosing results. Save the directory’s identity with each group. Keep that
  identity and the assigned turn with a promoted child even after source
  deletion. Refuse task evidence when the identity differs. Bind an access
  confirmation to the session that gave it. A failed move cannot transfer a
  confirmation.
  Keep a goal return's original instance, Model, access, folder and copy
  intact. A verified move chosen by the person can name a new recipient
  for live returns that still match the source. Accept it only when the
  receiving message succeeds. Check the effective recipient again at
  dispatch. A failed or interrupted turn, a settings change and a move
  while work is held cannot redirect that work.
  Record the need for the person’s decision with the pending move so a
  restart cannot release queued messages when it holds a report.
  A request relayed by another thread keeps its origin. The thread that
  relays it cannot answer for the person.
- **Messages follow an assignment.** Independent work has no discussion. Any
  group can ask for [task messages](../lever/README.md#task-messages) when it
  is given, and only its members and the parent can use them. A delegate
  limited to reading keeps its restricted tools. Verify membership separately
  on each read and send, including after a wait. Require the active attached
  turn and its live main session, the saved folder identity and compatible
  access. Promotion ends membership. The verified parent and the person can
  reopen the discussion. A child sees group messages and its own direct
  exchanges. Keep the sender, original requester and their turns with every
  relay. Messages are evidence only. Keep protected decisions, shares and
  allowances with their owner. Bound the size, count, reply depth and wait.
  Stop ends pending waits. A message starts no turn and never bypasses the
  single writer. Publish one versioned record per group in parent task
  summaries. Keep it out of automatic reports and handoffs. Deleting a
  participant removes its direct exchanges, its own messages and replies that
  depend on them.
- **The record determines delivery.** Lever commits the task and child
  turn together before sending a prompt. It commits the claim on the
  results and the parent's return turn together. A return turn has its
  own origin. Each task records the parent turn that was told of it, read it
  or got its report, so [each result arrives once](../lever/README.md#when-results-return).
  The `task_arrivals` view in the [schema](../lever/src/store/schema.rs) alone
  decides whether a result has arrived, goes in the next report, comes later,
  waits on hold or never comes. Reports, notices, handoffs and what the clients
  show all read it. A task stays open while results of work given under it can
  still come back. The turn that brings one becomes the assigned turn, and the
  answer of the last such turn goes to the parent. Only the assigned turn takes a
  result for the assignment, since the answer of any other turn stays in the
  child. An interrupted result keeps the task open until the assigned turn has read
  it. In a group that reports together it holds the other results until then too.
  A result coming back needs no new parent or branch place. A delegate
  that yielded its project place needs one again to answer. Lever
  considers waiting starts first and checks that a place is free before
  starting the answer. The task shows the project limit while it waits.
  A target the person chose
  [stands until the outcome was reported or read](../lever/README.md#delegate)
  and the person wrote since. Each turn records whether the person wrote its
  message, set where the message arrives. Never infer that from a missing origin
  or sender: Lever's own messages can lack both. Don't end the choice because of
  another way in which a parent can learn that work ended: one that nobody
  recorded then asks once too often, and never replaces the choice unasked. A
  choice that has ended stays ended. An approval ends only the choices its card
  named, in the transaction that saves the approved work. Each group also
  records the last parent turn that Lever told about it.
  [One module](../lever/src/service/notices.rs) tells a working parent. Record
  a notice only when the harness took it, and send it again in a later turn
  otherwise. Keep it out of the person's messages: it is a note with a place in
  the turn. The group records which results wake a waiting parent.
  The person's queued messages go first. A stopped parent
  keeps the results without waking. A restart cannot establish that an
  external program never acted, so uncertain work needs the person to
  resume it. Retry only a known safe operation with bounded backoff.
  Record the attempt and let Stop cancel it. Distinguish a lost process
  from work still running or waiting on a decision.
- **A reminder follows the task that set it.** For an ordinary one-time
  reminder on a local assignment, [one decision](../lever/src/service/reminder.rs)
  takes the state, an event and verified facts. The service runs the effect
  and brings its result back as an event. Save the wait with its task ID
  and the assignment link in one transaction. Acknowledge the wait only
  if both inserts succeed. If its link is missing or names another task
  at admission, hold the wait, even after a restart or a failed hold write.
  When a personal message releases an eligible wait from a finished,
  stopped assignment, clear the task ID and the link in one transaction.
  An assignment refusal stays held.

  Check the destination before claiming the due wait. In one transaction,
  consume that occurrence, start its turn and bind the turn to the original
  task and child. A failed claim leaves the wait pending. Admission and
  the claim read the same `reminder_admissions` view. A wait that already
  needs a fresh session or a move to another harness at admission uses
  the existing handoff path. Missing or mismatched assignment evidence
  cannot release the wait to that path. Verify a refusal is saved before
  taking the wait off the pending list. Before claiming a handoff for an
  independent teammate, check the folder identity saved on the promotion,
  even outside a project. Carry the task, assigned turn and folder identity
  through the handoff. Check them against the promotion and a fresh folder
  result before committing the move and sending. Record the call only
  after the adapter returns.
  For a completed move, the promotion identifies the task and child.
  The thread and its live session identify the current harness.

  If scheduled jobs retire the session after the claim, keep the same
  unsent turn. Save the harness instance on the claim, mark the handoff
  and clear the old session in one transaction. Verify all three writes.
  Rebuild the thread history for the new session, including when Lever
  restarts again before sending. A failed history read leaves the claim
  available for retry, including while the person chooses access. The
  intent write requires that same instance and the matching handoff.
  Never resume the session with scheduled jobs.

  Check pending Stops against the owners of the wait even
  after the teammate finishes. A group Stop must be able to hold the same
  occurrence. Include the group's pause revision in the admission check
  so a reply from before Pause cannot claim or hold the wait after Resume.

  Check the live session, the child's folder and the attached chain of
  delegated access before sending. Each folder check has its own number.
  A reply for another check, turn or harness slot gives no authority. If
  the parent advances on the same assignment, check again as needed.
  A pause or the harness starting its own turn invalidates a pending
  check. Recheck on resume. A due retry wakes the service as soon as
  the check can run. A pending Stop blocks the work it covers.
  A replacement, a retry on the attached chain or withdrawn access ends
  the attempt. If the person makes the recipient independent, discard
  the old check at either stage. Keep the pending wait or the claimed
  turn only for a saved promotion matching the original child, task and
  assigned turn. The new claim keeps that identity without attaching
  the child to its former parent. Check the child's own access and the
  folder recorded by the promotion, including after restart.
  Require the saved session to agree with the live one. If a session
  read fails, recheck the same unsent turn when the store is available.
  The service verifies the session's access and Model, any
  inherited notes and the availability of private inputs. It supplies
  these facts to the decision and preserves the reason for a refusal.

  Only a successful [conditional write](../lever/src/store/waits/reminders.rs)
  of intent lets the service call the harness. Make that write after the
  final guards, immediately before the call. If the write skips a still
  eligible turn, repeat the checks before trying again. Only a saved
  intent lets Lever mark the turn's event baseline, update context usage
  and begin tracking the prompt.
  On return, save the prompted receipt separately. If that write fails,
  the journal retries only the receipt. At startup, recheck a working
  claim with no intent or Stop. Before reading thread details or history,
  keep the thread, turn and any waiting access request of each such claim
  in the turn tracker. Stop and Stop All cover these turns during a read
  retry. Only the matching Stop or successful restoration takes the claim
  off that list. If the ending cannot be saved, verify the Stop marker
  before acknowledging Stop. The journal retries failed writes.

  Keep a waiting access choice with its saved request. Confirm the chosen
  mode on the thread before recording the answer. The same Stop decision
  covers the reminder while it waits behind a harness turn. A pending
  Stop makes the choice unavailable in the running service. Only save
  the withdrawal after the turn ends or its Stop marker commits. If
  neither write succeeds, report a storage error. A crash before retry
  leaves the question waiting on restart. Losing a Stop must never let
  a reminder start with automatic access.

  If Lever restarts after an answer but before the harness confirms
  access, ask the harness for the chosen mode again. Require the latest
  access answer on this unsent turn to match the mode on both the turn
  and the thread. A saved choice cannot confirm access. Check the current
  session and folder before dispatch. A late report cannot widen the
  chosen access. When Codex withdraws access, mark the reminder with
  the number of the running turn, which may be a scheduled turn ahead
  of it. Clear the confirmation and set `choose-access` on the thread,
  the reminder and the running turn. Verify those writes before clearing
  the marker. If saving the marker fails, try the mode writes together.
  The journal keeps a failed withdrawal visible, blocks new messages
  and retries it. Finish saving any withdrawal on that thread before
  accepting an access choice or saving the old mode for a harness
  switch. If saving still fails, report the storage error and leave
  any waiting question open. Switching back cannot restore a withdrawn
  choice. At startup, finish any marked withdrawal and honor a
  withdrawal on a working reminder even if the thread still has its old
  mode. A new message needs a fresh choice. If neither the marker nor the
  mode writes reach storage, a crash loses the withdrawal.
  Explain a delay if the harness is unavailable.
  Intent without a receipt puts a note about uncertain delivery in the
  thread. Keep the turn's ending separate. At startup, recover turn
  endings, uncertainty notes and request withdrawals in one transaction.
  Verify that only unsent reminders can still be working, that each
  unconfirmed attempt has its note and that only held access choices
  can still be waiting on reminder turns. An incomplete recovery rolls
  back and fails to open the store. The next start retries it.
  Neither an uncertain attempt nor a recorded dispatch sends again on
  restart. A receipt establishes a call to the adapter. Only the harness
  can say what happened beyond it.
  [Replay the cases](../lever/src/service/reminder/README.md) with a
  scripted harness.
- **Start again only what never left Lever.** An adapter or Lever marks a
  failure that [can pass by itself](../lever/README.md#starting-an-assignment-again)
  with a typed reason. Text from a harness never decides it, and an unmarked
  failure is final. One [statement in the store](../lever/src/store/threads/retries.rs)
  checks that the first dispatch of the assignment left no evidence and
  that nothing stopped it, and counts the start. The assigned turn stays
  open while it waits, so Stop, the child's queue and a restart treat it as
  any unsent turn. When the starts run out, the task fails and the group
  reports. The parent then knows that giving the work again is safe. An
  attempt the person approved in recovery never starts again by itself.
- **Recover only on the person's decision.** A harness lost after dispatch
  or a restart holds an unclaimed group. Interrupted work wakes no parent.
  In a group that reports each result, the others still return while Lever
  runs. The group records whether its hold waits for the person or only until the
  parent can take the results. The views `releasing_tasks` and `released_groups`
  in the [schema](../lever/src/store/schema.rs) alone say which endings and
  readings lift one. A hold that waits for the person is lifted only by work they
  sent on since the last restart, at any level. Silence alone leaves a command or request
  active. Only a delegate that was limited to reading can be resumed or sent
  its brief again. Lever can't know which effects one with its parent's access
  had, so it offers the saved results, and the parent checks the folder and
  gives what remains. A task that never started isn't interrupted work: nothing
  of it began and its approval is saved. Lever can start or end one by itself
  after a restart, but that never lifts the hold on its group's report. The
  [recovery operation](../lever/README.md#recover-tasks)
  checks the held revision and current ownership, session, folder,
  capacity and access. The store records all selected turns and the
  group's delivery decision in one transaction. Preserve every earlier
  turn, task ID, brief and condition. Only the assigned turn can advance,
  on the same attached child with no later work. Keep completed answers
  fixed. Check the live restricted session before each dispatch.
  Once a Codex assignment limited to reading passes its policy and capacity
  checks, check the chosen account, workspace and store on the background
  worker. Allow time for the version and account checks on each distinct
  instance in addition to the folder check. Save the opaque continuation
  key with the child before opening its first session. If the check
  cannot identify the account, the last known key can restrict the first
  start. The live session must match that key. Without a saved key, refuse
  recovery of the brief.
  Recheck the parent and selected Codex children at the recovery
  decision and before each recovered prompt. Recheck a Codex parent
  before claiming the report. Bind each answer to its instance and
  pending operation. Discard it on Stop, a settings change or a newer
  sign-in check. A readiness snapshot alone cannot authorize delivery.
  If the worker is busy, a required account check cannot finish or the
  working parent loses its harness before dispatch, interrupt the approved
  attempt and hold the group for a fresh decision. Preserve uncertainty
  about earlier attempts. A confirmed mismatch fails the attempt without
  sending the prompt.
  For Claude Code, bind each new assignment limited to reading to the
  effective session folder before opening its session. Resolve links on the
  worker at admission, recovery and dispatch. Compare that key with the saved
  binding and the live adapter. Keep a fingerprint when the keyring
  supplies the folder. An instance ID alone cannot identify the folder,
  and a display name cannot identify a sign-in within it.
- **Record the boundary before sending.** Each assigned turn records
  how the person or parent started it. Recovery requires a live, attached
  assignment at dispatch, even if the former parent has gone away.
  Lever saves the source observation before it calls the
  harness with a prompt. Only a known unsent attempt with no evidence
  of work can join a group continuation. Missing admission history or
  any earlier uncertain attempt requires a separate confirmation. On a
  repeat, save the source turn of the assignment’s last progress with
  the new attempt. Use it only when the repeat was interrupted, failed or
  stopped before dispatch with no evidence of work. A saved Stop takes
  precedence even if the turn was interrupted during shutdown. Failed and
  stopped repeats stay closed. Preserve earlier uncertainty even if there
  is no progress to show. Attribute progress to its turn in both clients,
  the report and handoffs. When deleting a child, save the dispatch flag
  on each assignment in the same transaction that clears the link and
  progress reference. Never infer a repeat from a leftover turn number.
  A group can report a failed or stopped assignment automatically unless
  its return was suppressed. Tell the parent to leave uncertain effects
  for the person to decide. The person can also release a held report.
  Keep a completed assigned answer readable in pages even when an
  interrupted helper or harness continuation holds the group. Bound
  unfinished replies separately from the single-line preview and mark
  any truncation. Leave questions and request details out of the report.
  A Stop that suppressed delivery or an existing claim closes recovery.
- **Pause at a boundary Lever controls.** Save a [group pause](../lever/README.md#pause-group-and-resume-group)
  with the parent and group ID. Follow attached assignments through their
  nested groups until promotion. Keep the order, outstanding requests and
  saved results. Hold new starts, retries, unsent messages, result reads
  and automatic returns. Leave paused answers and progress out of a
  handoff. A harness that already has the brief can finish its turn.
  Show that limit even when another helper needs an answer. Resume checks
  each request's own turn and the current session against the original
  assignment. When a person must choose access, check live helpers against
  the mode the harness confirms and the new prompt against the mode the
  person chooses. A deferred private request can outlive an idle session
  or a later turn. Check its saved recipient. Withdraw requests belonging
  to an interrupted turn before offering recovery. Recheck the folders
  together before releasing any request. Keep unsent messages, due waits
  and submitted private input with the assignment when its turn ends.
  Use the saved queue and waits even when the harness is unavailable
  at restart. An ask that has reached Fulcrum stays with Fulcrum. Save the
  asking turn and its assignment when the question opens. On restart and
  on every retry, check its Stop and the current access of the thread
  and its parents. For an assignment, check the original project, the
  folder and current delegation rules as for Resume. For a nested
  assignment, check every attached owner even after the inner report
  arrives. Recheck their folders together. Then read the question and
  its owners again before contacting the helper. Retry if a read fails,
  a parent’s move is pending or a rule changes during the check. If
  authority has ended, withdraw only that question. Once the parent
  receives a report or reads the result with `task_result`, stopping
  the reading turn leaves the child's earlier question alone. A Stop
  on the whole thread reaches its attached children. If removing a
  question fails, record its ID under `ended_desktop_ask:` in the store.
  Exclude those questions from pending decisions and retry their
  removal after restart.
  Keep the answer or the operation's outcome with its task, even when
  a nested report advances the assignment or the task ends before Pause.
  Check the asking task even when a pause on a later assignment holds
  the answer.
  A person's group Stop withdraws the question and drops its queued answer.
  Use the assignment that owns each question, reply and reminder so a Stop
  on a reused child leaves the other groups' inputs alone. An Agent's
  cancellation withdraws that assignment's questions and keeps queued
  answers and future reminders. Hold a reminder already due when its
  assignment or group is cancelled. Suppressing a report leaves the
  group's remaining inputs open to Stop, including those of attached
  groups. Use the same attached groups and inputs for Stop and for
  `group_work_pending` on each task in the drawer. Only a person can
  stop the pending release of a held reminder. Refresh all members
  when the last attached turn or reminder ends or becomes independent.
  Keep replies and reminders with a cancelled assignment until
  it ends and the person has a message that survives Stop. Whichever
  happens last saves the release in the same transaction. Look back
  to the turn the assignment began on, even when a later report
  continues it. Count a person's message if its turn failed or was
  interrupted. Exclude a stopped turn. Record a personal message
  accepted during an automatic turn in `personal_steer:` with that
  turn’s ID. While a Stop is pending, mark the turn in `deferred_steer:`.
  Record the holds and scheduled retry in effect when the harness
  accepts that message. Use the turn ID and the wait’s sequence number
  in `deferred_wait:`. A later Stop by the person supersedes the message
  for the turns it covers. A new hold on a reminder supersedes the
  earlier release for that reminder alone.
  The saved ending determines whether the message counts. If it does,
  keep the marker until the store ends the scheduled retry and releases
  the eligible holds. Retry a failed release on the journal’s timer.
  If a Stop for the owning group or parent turn is waiting to be
  saved, settle it before recording an ending that would release a
  queued reply or reminder. Keep held reminders with their owners
  until the hold lifts. Apply the same Stop check before lifting it,
  even after the task ends.
  Record which assignment requested private input when the request opens.
  Keep pending delivery in the scope of Stop and recheck the assignment
  even after its turn ends. A person's own turn between
  reports keeps its questions and reminders separate from the assignment.
  Hold the task's reminders even if they fall due after it finishes.
  Check the task that set the reminder, even if a later assignment on
  the same child was interrupted while paused.
  Keep the link to the task when a held input becomes a turn. Another
  Pause or Stop still reaches it before the prompt goes out. After dispatch,
  report the running turn and keep its unanswered requests with the group
  even after that turn ends. Reminders set in that turn belong to the
  same task. Follow a harness report back to the turn it names, even
  when a nested result has moved the assignment to another turn. Check
  saved and pending Stops up to the last attached parent. When a Stop
  names the turn that gave the work, keep each stopped report with its
  assignment even if the parent already has the result. Do the same
  when stopping whole threads or the report turn in the child. Keep
  the Stop with that turn when another turn in the child is working.
  Ask each session to stop once and save the Stop without changing
  the result or holding the child's next turn.
  Check each request against its own turn once the assignment ends.
  A command still running for the group leaves the person's next turn
  free to receive answers. Stop the group's remaining work by turn.
  Remember personal messages held by a pause for the startup queue check.
  Keep their ownership separate from the assignment that held them.
  Recheck the assignment at dispatch for these turns, goal waits and
  nested reports, even if the turn begins after Resume. Promotion discards
  outstanding assignment checks. Neither a restart nor Resume answers a
  request or repeats an uncertain prompt. Refuse Agent cancellation that
  would end a pause. Save when stopping another turn suppresses only the
  report. Nested work still inherits a pause through a suppressed report.
  Keep queued and unsent work for Resume, even through a restart.
  Carry a revision on both pause and release so
  a late event cannot reverse the person's choice.
- **Stop one group by its ID and parent.** Save the [group Stop](../lever/README.md#stop-group),
  the scope on each unfinished attached assignment and suppression of
  the unsent report in one transaction. Promotion ends the parent's control
  of a child. The group can still cancel its report even when every child
  is independent. Stop covers native helpers and any turn the harness
  began while the assignment remained open. A parent's cancellation
  keeps the person's queued messages.
  A person's group Stop drops only messages already queued behind the
  stopped assignments. The first Stop sets that boundary. On a shared
  queue, save the selected message IDs with the Stop so a retry or
  restart drops only those messages. A held report can still be stopped
  after all assignments have ended. Until the queue write succeeds,
  report the pending Stop on each enclosing group and turn. Keep
  the affected group IDs with the pending write even for a Stop on
  a turn. Follow the attached assignments through delivered reports
  and stopped groups. A continuation still belongs to that assignment
  after it ends. A later personal turn has its own scope.
  Keep the receipt, completed outcomes and links to the assigned turns.
- **Clients read the same record.** Parent events and history carry
  bounded task summaries keyed by task ID, including at most a single-line live
  activity preview while working, the last act or partial answer after
  interruption, or a bounded single-line excerpt of a finished answer.
  A failed task gives the parent a short reason and a next step from
  Lever’s own vocabulary.
  Keep the child's brief, raw failure and full transcript out of summaries.
  List watches carry none of these excerpts. Opening a child reads its
  thread. A client never has to infer relationships from tool text or
  subscribe to every child's output to know what needs attention.
- **A copy preserves the person's choice.** Keep the starting state and
  evidence of which changes belong to which work. Before integration or
  undo, check that evidence against the current state. Preserve unrelated
  edits and a recovery point. Stop for a decision when attribution is
  uncertain. A filesystem restore cannot reverse an external effect.
- **Recovery points stay out of the main database.** Lever keeps the files
  from before each turn in [`recovery.db`](../lever/README.md#preview-recovery-point-and-restore-recovery-point),
  which only worker threads open, so saving a large project never holds up
  the service. The main database holds the ID of each turn's point, which
  decides whether its files are kept. The copy worker saves starting files
  before publication. Keep those files with the copy. Integration saves the
  state immediately before writing and keeps its receipt and recovery files
  independently of turn retention. Both operations use the same file store,
  conflict checks and staged, recoverable file swaps.
- **Undo follows the selected work.** Resolve tasks through their parent
  and assigned turns, groups through their tasks and threads through
  their own turns. Check each saved folder against its current project
  or copy. A comparison establishes which files differ. Ownership needs
  a reliable edit report too. Use the recorded order of point starts
  and ends to separate later work from concurrent edits. Combine the
  verified edits in memory, starting with the earliest turn. Compare
  each intervening edit with the whole change up to that point. Preserve
  independent edits and permissions the person changed between turns.
  Check the result against the file as it stands.
  Leave the whole file in place if the edits cannot be separated. Bind
  the preview to the selection and every file checked. Journal a restore
  under that selection before writing. Keep each source point until the
  restore is settled. Review a retained receipt through its original
  selection, limited to folders that still belong to it and pass verification.

### Capabilities and specialized Models

Design for [capabilities and specialized Models](VISION.md#capabilities-and-specialized-models).
The [capabilities plan](development/lever-capabilities.md) and
[delivery checks](development/lever-capabilities-issues.md) separate the
proposed work from what Lever supports today.

- **Separate Providers from Capability slots.** `lever.json` holds configured
  **Providers** (protocol, `base_url`, optional Model list and keyring secret
  reference) separately from **Capability** slots (starting with
  `image_generation`, pointing to `auto`, a Harness instance, a Provider +
  Model or `off`). Provider API keys live in `gnome-keyring` through Lever's
  `SecretServiceKeyring` seam, never in `lever.json`, SQLite or logs.
- **Explicit routing, no silent fallback.** Global Off and every applicable
  folder limit constrain requests, including overrides. Lever's project
  worker checks the thread's recorded folder, each symbolic link and any
  copy's original folder. With folder limits, session startup records the
  working folder identity even outside registered projects. Tool discovery,
  generation and approval verify that identity and the settings revision.
  The Provider worker repeats the check after keyring access. A Harness
  waits for the project worker's last check after confirming its Model.
  An unavailable folder or stale check stops routing.
  The intersection of the matching `project_capabilities` rules can pin a
  Provider and Model or Harness, narrow the eligible IDs or turn the slot
  off. Absent a project pin, the global default applies within those limits.
  `auto` resolves only when a single allowed backend is ready. A missing or
  disabled backend stays in the folder rule. Failures return the specific
  error without silently trying another Provider.
- **Two execution paths behind one Lever operation.**
  - Direct Providers (`openai-images` with configurable `base_url` and
    `google-gemini`) run on a cancellable worker thread off Lever's event loop
    using workspace `ureq` + `rustls`, with strict input and output image
    validation and atomic private writes (`0700`/`0600`).
  - Image-capable Harnesses (declared on `HarnessKindSpec`, starting with
    Antigravity `1.6.1` or later and its native `generate_image` on `gemini-4-neon`,
    retaining the `image-generator` capability label) run in an ephemeral,
    unsaved headless session in a private `0700` staging directory (modeled on
    [`titles.rs`](../lever/src/service/titles.rs)), with reference decoding,
    staging setup, output verification, atomic publication, and staging cleanup
    off Lever's event loop, writing no thread record and tearing down on
    completion, timeout or Stop. The [verified Antigravity adapter](development/lever-antigravity-images-2026-12-19.md)
    requires Linux Landlock ABI 3 or later. Its child can execute the
    resolved CLI and its loader, read runtime dependencies and staged
    references, and write files only in private runtime and output folders.
    It keeps network access and the session bus and runtime directory for
    Secret Service sign-in. The file restrictions do not isolate the CLI
    from other desktop services on the same bus or other same-user sockets.
    Lever verifies the selected Model and destination before sending the
    brief. `capability-status` discloses each Harness's
    product capability label and verified underlying model, and
    `generate-image` accepts an explicit `backend` (`provider` or `harness`) so
    colliding IDs fail closed instead of guessing.
- **In-thread native deferral.** Lever waits for pending Provider key
  checks before listing tools. The thread's effective project default
  controls MCP tool discovery. Lever hides `generate_image` when that
  default is the calling Harness and names a different selected backend
  for a native caller. Each call checks explicit overrides against the
  same limits and verifies the Model. When the resolved destination is
  the caller itself, Lever defers to that Harness's native tool, even for
  an explicit override.
- **One operation across sockets, gated by mode and Stop.** Agent threads call
  `generate_image` through `crowbar-lever mcp-bridge`; apps (including Theme
  Studio via `crowbar-actions`) and `crowbar-agent` call `generate-image`,
  `capability-status` and `cancel-capability` over Lever's person socket.
  On that socket an Agent process can ask for `thread-image-status`
  for its own writable turn. Lever discloses the resolved destination
  for a wallpaper offer and keeps the full settings private.
  `generate_image` stays out of `AUTO_ALLOWED_BUILTIN_TOOLS` so `ask-first`
  and `accept-edits` show the Provider/Harness, Model, prompt, any
  `reference_images` and output path before running; read-only and `plan`
  threads are refused. Thread Stop, `Super+Escape` and caller
  cancel abort in-flight work and discard late results.
- **Shell isolation for inline previews.** Lever generates bounded PNG
  thumbnails (≤240 px) and sends them over the surface socket on the thread
  act/turn so `crowbar-shell` renders previews inline without reading personal
  paths directly; opening the full image in Viewer goes through Base's
  launcher. Pictures the Agent looked at take the same way. An adapter reports
  them in `HarnessEvent::ActImages` as a path or returned bytes, neither read
  nor decoded. The service holds them until the act is done. One worker thread
  ([`viewed.rs`](../lever/src/service/action_worker/viewed.rs)) then reads and
  encodes them, and the event loop writes the files and rows and sends the act
  again. The larger copy travels only when the drawer asks for it, by thread
  and picture ID over the surface socket. Lever's captures of windows the
  thread opened go through the same worker, once the capture worker has found
  the window listed as the thread's in the desktop Fulcrum described just
  before. Lever keeps neither a picture
  the person shared nor a copy it can recognize
  ([the rules](../lever/README.md#pictures-the-agent-looks-at)). A video that a
  reply embeds reaches the drawer as a name, its place in the reply and a PNG
  still. Lever and the drawer find the embeds with the same function,
  `crowbar_protocol::video_embed::media_embeds`. A [picture in a reply](../lever/README.md#pictures-in-a-reply)
  uses the same placement and the same private copies as a viewed picture.
  The thread keeps both sizes for as long as the reply refers to them.
  The drawer opens a video by
  thread and ID, and Lever compares the file's recorded identity first
  ([the rules](../lever/README.md#videos-in-a-reply)).

### Remote access

The [remote access plan](development/remote-access.md) and
[delivery checks](development/remote-access-issues.md) describe the
[host service](../lever/remote/README.md) and the work that follows it.
[Studio Settings](../apps/studio-settings/README.md#remote-access) and the
[local command](../lever/remote/README.md#use-remote-access) use the same
person-only actions to set up Serve and manage paired devices. The mobile
client lives in a separate repository.

- **Dedicated companion service.** Remote access runs as a separate service,
  `crowbar-remote`, under the person's account rather than adding HTTP,
  WebSocket or device-auth handling to Lever's event loop. It connects locally
  to Lever's person socket (`/run/user/<uid>/crowbar-lever/person`) and
  binds strictly to `127.0.0.1` when enabled. The runit service keeps only
  local control available while remote access is off, including on a fresh
  install. Enabling starts the listener and Lever connection. Disabling
  closes the listener and live streams, cancels outstanding grants and
  tickets and keeps paired devices for the next time.
- **Transport without cloud relays or Base bloat.** `crowbar-remote` exposes
  its loopback listener through the user's installed `tailscale` CLI via
  `tailscale serve` on a configurable HTTPS port (avoiding silent port-443
  collisions). The service records its own HTTPS origin and local port.
  It only removes the matching Serve handler. If that fails, the listener
  stays off and the person can retry cleanup. Base does not bundle Tailscale,
  v1 permits no plain-HTTP LAN fallback and no cloud relay sits between the
  phone and the machine.
- **Wire types in Foundation.** [`crowbar_protocol::remote`](../libs/crowbar-protocol/src/remote.rs)
  defines the v1 routes, identity, scope rules, authentication payloads and
  stream envelopes. Its Lever allowlist is separate from the local socket
  messages. The bridge translates between the two and owns authentication,
  durable machine identity and replay state. The shared crate has no listener
  or session store. The mobile client can check its codecs against the same
  [JSON fixtures](../libs/crowbar-protocol/fixtures/remote/v1/README.md).
- **Versioned remote contract and replay.** `crowbar-remote` serves a narrow,
  versioned HTTP and WebSocket surface (`/api/v1/auth/*`, `/api/v1/lever/*`,
  `/ws/v1`, reserving `/api/v1/system/*` for v2 OS controls) with explicit
  capability negotiation, an allowlist of v1 Lever operations and an in-memory
  monotonic-sequence ring buffer that replays brief disconnects by cursor and
  falls back to an authoritative snapshot on gaps or Lever restarts. One
  worker owns the persistent person connection and updates the snapshot
  and ring together. Model discovery uses up to two separate connections,
  and delegation lookups two more, so a harness probe or a folder check
  cannot block Stop. Searches, deletes and messages with attachments use up
  to two each, projects and their folders six, and copies, first messages in
  one and saved actions four. The host stages attached files in its private
  state until Lever has copied them. Each WebSocket reads from its
  own cursor. Requests never enter the replay buffer. A session names the
  [features](../libs/crowbar-protocol/fixtures/remote/v1/README.md#features)
  its decoder reads. The host leaves everything else out of replies and
  events, so a client that asks for none receives v1 as it was first shipped.
- **Key-bound device sessions and scopes.** Tailscale supplies the encrypted
  network route, never device authorization. Single-use, 5-minute pairing
  grants (hashed at rest) exchange for P-256 DPoP key-bound sessions
  (in-place renewal for active sessions, 30-day inactivity expiry, individual
  revocation) with explicit scopes (`lever:read`, `lever:operate`,
  `lever:secrets`, `remote:manage`, reserving `os:read` / `os:operate`).
  WebSocket upgrades use short-lived, single-use, proof-key-bound tickets
  minted over HTTP so long-lived tokens never appear in socket URLs.
- **Host authorization.** [`crowbar-remote`](../lever/remote/README.md)
  checks the public HTTPS origin, proofs and scopes before handing the
  bridge a typed operation. One writer commits grant consumption, session
  changes and replay records together in private state. Tickets and live
  connections stay in memory. Revoking a device closes its connections
  without disturbing another device or waiting for its next request.
- **Agent isolation and desktop trust boundary.** Lever's person-only
  `remote-status` read identifies the prompts a phone can answer and the
  threads waiting on Fulcrum, a share or a question from one of Lever's own
  tools that only the drawer can answer. A desktop wait carries no answer ID. The local Unix control socket checks the person's UID
  with `SO_PEERCRED` and refuses callers inside Lever's control group or
  the buses', as `crowbar-recorder` does. If the peer cannot be identified
  the service closes the connection before reading a command.
  `crowbar-actions` marks every `crowbar remote` action `person_only`
  so Lever never exposes them as Agent tools. Fulcrum and `crowbar-root-helper` remain unchanged in
  v1: root asks display read-only as *"Waiting on desktop"*, desktop window
  shares stay desktop-only, and remote access continues working while the
  desktop is locked.

## Hone

[Hone](development/hone-plan.md) starts on the developer's side of the
boundary. It lives in [`hone/`](../hone/README.md), with a separately locked Python
environment. Base installs none of it. The desktop, Lever and the
[Void lab](../lab/void/README.md) need none of its dependencies.

### Who runs and who judges

A coordinator can run a declared experiment with no Model directing it.
Hone owns the definitions, input identities, budgets, evidence and decision
rules. An adapter translates them for a replaceable evaluation engine.
[H0](development/hone-h0.md) tests Inspect AI for that job. The coordinator
prepares a fresh environment, runs the chosen executor and records the
result. An evaluator can work from retained artifacts where the case
permits. Analysis and reporting can run again without invoking the Agent.
These are responsibilities within a program. Split them when a second
implementation needs the boundary.

Use [the terminal client](../lever/client/README.md) first, then Lever's
documented channels if needed. Lever owns its database, its harnesses and
the checks on who may do what. Do not add a privileged research path.
A direct harness trial runs separately and records which conditions differ.
Base owns guest images. Reuse the Void lab's guest drivers, serialize
shared builds and respect its rules for what counts as evidence.

A thread, a worktree and a separate directory each leave resources of the
person's account reachable. See [what is not separated](#what-is-not-separated).
Isolate the whole executing process tree from the developer's home, other
trials, the coordinator's records and protected evaluation material.
Give it only the case inputs and explicitly authorized access. A verifier
that runs candidate code needs isolation too. Keep the rules, answers and
final verdict beyond that code's reach. An Agent may propose an experiment
or a change. It cannot grant access, raise a limit, alter the independent
check or promote its own result. Stop reaches all attached work.

### Who keeps the evidence

Choose the [research domain](development/hone-plan.md#whose-work) before
preparing inputs. Keep private runs under `.lab/hone/` with access limited
to the researcher. Apply the domain's restrictions to native logs, indexes,
exports and derived work. Keep credentials out of all records. Never mount
the run directory in the executing environment. Enable external services
only for an authorized purpose and destination.

A completed record stays as written for as long as it is retained.
Corrections, rescoring and reproductions get linked records of their own.
A domain's deletion rules apply to copies and derivatives too. Only
reviewed, sanitized definitions and evidence belong in the public project.
Any installed capability needs its own design for access, storage and
removal before it ships.

## Patterns to follow

Each pattern is the rule, an example in the code, and the check that holds
it. Where no check does, a reviewer holds it.

1. **An act on the machine is an action.** Write it in `crowbar-actions`:
   its types and its `ActionId` in `src/describe/`, its arm in
   `src/dispatch/`, its flags and help in `cli/src/`, and a rule for it
   among the parity rules. An app calls the library, and never writes a
   settings file or runs a system command with code of its own where an
   action exists.
   - Example: `power get` and `power set`, in
     [`libs/crowbar-actions/src/power.rs`](../libs/crowbar-actions/src/power.rs).
   - Held by: the parity rules
     ([`xtask/src/parity.rs`](../xtask/src/parity.rs)), which fail when an
     action has no rule or an app goes around one
     ([acts, adapters, and frames](#acts-adapters-and-frames)), and the test
     in `crowbar-actions` that holds each action's input schema to the type
     that decodes its arguments.
2. **An act as root is a named act of the root helper.** Add it to
   `RootAction` in `crowbar_ipc::root_helper`, with its request and its
   result, and carry it out in
   [`base/helpers/src/root_helper/`](../base/helpers/src/root_helper/). Never
   run `sudo`, open a terminal for a password, or add a second program that
   acts as root. The repository's developer-only live-apply script
   ([`base/crowbar_dev.py`](../base/crowbar_dev.py)), which Base does not
   ship, is a deliberate exception: it invokes the root helper's explicit
   command act (with an off-desktop `sudo` fallback) so developer iteration
   never widens the shipped root helper's pinned closure or adds a shipped
   root service.
   - Example: `services start` and `services enable`.
   - Held by: the parity rules, which forbid `sudo` in the apps that call
     the acts as root, and
     [the root helper's closure](#the-root-helpers-closure).
3. **A contract inside the root workspace is types in a shared crate.** Put
   it in `crowbar-protocol`, and have both ends use its types. Put it in
   `crowbar-ipc` only when the root helper or `crowbar-person` must link it.
   - Example: `crowbar_protocol::launcher`, which the launcher service reads
     and the shell, `crowbar-actions`, and Lever Settings write.
   - Held by: the layer rules, which keep `crowbar-protocol` out of the root
     helper, and [contracts and fixtures](#contracts-and-fixtures).
4. **A contract that crosses to Fulcrum is a directory of fixtures.** A
   fixture is a file that holds one message, written once. The two workspaces
   share no code, so write every message of the channel under
   `compositor/tests/fixtures/<channel>/` with a README, give each end a test
   that reads the files, and name the root workspace's readers in
   `CONTRACT_READERS` in [`classify.py`](../.github/workflows/classify.py).
   - Example: [`root-helper-ask/`](../compositor/tests/fixtures/root-helper-ask/README.md).
   - Held by: the test at each end, and the classifier's own test, which
     fails when a fixtures directory is not in `CONTRACT_READERS` or a crate
     that names one is not listed as its reader.
5. **A Wayland protocol of Fulcrum's is XML, generated code, and a line of
   policy.** Put the XML in `compositor/protocols/`, write the code with
   `fulcrum-codegen` and commit it, and say in
   [`policy.rs`](../compositor/src/policy.rs) who is offered each global. A
   global no list names is offered to the shell, to apps, and to a thread's
   clients.
   - Example: `crowbar_windows_v1`, offered on the person's actions socket
     and a thread's socket alone.
   - Held by: the tests in `policy.rs`.
6. **A part of Fulcrum or Lever owns its state and reports what happened.**
   Give it a type with private fields, held by `State` or `Service`, reached
   through methods. Return what should happen next, and let a step above the
   parts act on it. Never call a module above yours.
   - Example: `Lock` in
     [`compositor/src/model/lock.rs`](../compositor/src/model/lock.rs) and
     `Redraws` in
     [`compositor/src/model/redraw.rs`](../compositor/src/model/redraw.rs),
     and `HarnessSlots` in
     [`lever/src/service/slots.rs`](../lever/src/service/slots.rs) and
     `service/harness_gone.rs` in Lever.
   - Held by: [modules and shared structs](#modules-and-shared-structs),
     where `PART_STATE` names the types whose fields stay inside their part.
7. **Work that would block leaves the loop.** Hand it to another thread, and
   bring the result back through the loop's waker.
   - Example: `PendingActions` in Lever's `service/action_worker.rs`.
   - Held by: no check.
8. **A harness is an adapter behind `Harness`.** Give it a module of its own
   with a `HARNESS_SPEC` (`HarnessKindSpec`), and register its `HarnessKind`
   in [`factory.rs`](../lever/src/factory.rs); Lever's core asks
   `factory::describe` and needs no branch for the kind. Its protocol's names
   stay inside its module.
   - Example: [`lever/src/claude/`](../lever/src/claude/).
   - Held by: the adapter rules
     ([`xtask/src/adapters.rs`](../xtask/src/adapters.rs)), which fail when
     an adapter names another harness's module, when Lever's core outside
     the adapters and `factory.rs` names a `HarnessKind` variant or an
     adapter module, and when any other crate names a variant outside the
     uses `WORKSPACE_HARNESS_KIND_KEPT` lists with their reasons.
9. **What only some programs may link goes behind a port.** Define the port
   in the crate everyone links, and implement it in a crate above, which only
   those programs depend on.
   - `crowbar-vendor-apps` implements `VendorAppsPort` and
     `ThemePackagesPort` from `crowbar-actions`.
   - Held by: [layering and dependencies](#layering-and-dependencies).
10. **A name is spelled in one crate.** A runtime path under `/run/crowbar`,
    an environment name that starts `CROWBAR_`, a settings file's name, and
    words that carry a meaning between programs are each a constant in the
    crate that owns it, and every other crate takes it from there. So is the
    place and the environment of a program from outside, as OpenCode's. What
    CrowbarOS knows of XBPS's tools, `wpctl`, `pw-mon`, `gsettings`, iwd,
    BlueZ, the type and default app of a file, and reading and trimming media
    with `ffmpeg` and `ffprobe` is one module of `crowbar-actions` for each:
    its name and path, its command lines, the names it answers to, and the readers of what it prints. A
    caller runs the program or reaches the bus itself, and takes the rest
    from that module. Fontconfig's `fc-list` and `fc-scan` are
    `crowbar_theme::fontconfig`, which also writes its settings. The names of the Secret Service on the bus are
    `crowbar_ipc::secret_service`, which Base and Lever share. The root
    helper, which links no Domain crate, spells
    XBPS's tools, `/usr/bin/sv`, `visudo`, and the keyring daemon itself; the power
    programs (`/usr/bin/reboot`, `/usr/bin/poweroff`, `/usr/bin/zzz`) are
    named by `crowbar_ipc::root_helper::PowerAct::program`, which the root
    helper and the action catalog both use. Who spells an outside program and
    who starts it are tracked apart (`spelled_by` and `started_by`): a start
    through another crate's constant belongs to the crate that starts it, and
    a new program gets a row.
    - Example: `DEFAULT_SOCKET_PATH` and `PowerAct::program` in
      `crowbar_ipc::root_helper`, `crowbar_actions::wpctl`, and
      `crowbar_actions::pw_mon`.
    - Held by: [names with one owner](#names-with-one-owner), and for what
      the service scripts state too, [Base's tests](#bases-tests). No check
      holds the person's launcher-entry, program, and icon folders
      (`PERSONAL_APPLICATIONS`, `PERSONAL_BIN`, and `PERSONAL_ICONS` in
      `crowbar_actions::apps`) or their captures' folders
      (`crowbar_fs::capture::Kind::dir`), which are named the same way.
11. **`unsafe` code is in a file named for it.** Outside `compositor/`, put
    it in a small module behind a safe interface, declare it with
    `#[expect(unsafe_code, reason = "...")]`, and name the file in
    `UNSAFE_FILES`. Inside `compositor/`, put it in `fulcrum-sys`.
    - Example: `crowbar_ipc::peer`.
    - Held by: [`unsafe` code](#unsafe-code).
12. **What exists only for tests is no part of what ships.** A program that
    exists only for tests is an example or a test of its crate. A program
    the lab's checks run in the guest is named in `LAB_PROGRAMS` and keeps
    its code in a module of its own program, never in a library that ships.
    Every other program Cargo builds is one Base installs. A function, a
    type, or a field that only tests use is declared in test code, or under
    a `cfg` that requires `test` or the crate's `test-support` feature,
    which has that one name in every crate, is off by default, and is turned
    on by no default feature and no dependency that ships.
    - Example: Lever's stub harnesses and the terminal client its tests
      start, in [`lever/examples/`](../lever/examples/), the lab's tree
      driver, in
      [`lever/src/bin/tree_driver/`](../lever/src/bin/tree_driver/),
      `Secret::backing_for_tests` in `crowbar-ipc`, and `crowbar-ui`'s
      window-tree checks in `tree_check`.
    - Held by: [Base's tests](#bases-tests) and [test hooks](#test-hooks).
13. **A new crate joins a layer.** Classify it in `classify_crate` in
    [`xtask/src/layers.rs`](../xtask/src/layers.rs), keep its dependencies
    within its layer, opt it into `[lints] workspace = true`, and take a
    crate from outside that another member uses from
    `[workspace.dependencies]`.
    - Example: `crowbar-vendor-apps`, a Domain crate.
    - Held by: [layering and dependencies](#layering-and-dependencies) and
      [lints and formatting](#lints-and-formatting).
14. **An exception is scoped and says why.** Use
    `#[expect(..., reason = "...")]`, never `#[allow]`. Outside tests, return
    an error where `unwrap` or `expect` would panic.
    - Held by: the workspace lints.
15. **A decision that is hard to reverse amends the plan of record.** A
    change to what CrowbarOS does that departs from the vision, or to how it is
    built that departs from this guide, amends that document in the same pull
    request and gives its reasoning there. A refactor or a fix that keeps both
    needs none.
    - Held by: review ([`AGENTS.md`](../AGENTS.md)).
16. **One waiting control above the composer, scoped Stop, and visibility-gated
    drawer animation.** Durable Lever waits, Claude Code jobs and in-turn
    waiting commands share one inline `Waiting` control above the drawer
    composer. `Stop` cancels the narrowest individually cancellable target
    (`EndWait` for a Lever wait or all
    [Claude Code jobs](../lever/README.md#claude-code-jobs) in one process,
    child `Stop` only when a wait explicitly identifies that child, or active
    turn `Stop` for an in-turn harness command). Live status animations tick
    only while a live row is rendered in an open, connected drawer and stay
    steady under reduced motion, while `ShareAudit` redaction holds across
    live and settled details.
    - Example: `waiting_bar` in
      [`apps/shell/src/drawer/render/chrome.rs`](../apps/shell/src/drawer/render/chrome.rs)
      and [`apps/shell/src/drawer/render/shimmer.rs`](../apps/shell/src/drawer/render/shimmer.rs).
    - Held by: unit and GPUI render tests in `apps/shell/src/drawer/render/tests.rs`.

## Trade-offs

Each of these is a choice with a cost. A change that would undo one needs a
record.

- **The compositor is written from the ground up.**
  Fulcrum writes the wire protocol, the event loop, mode setting, input, and
  the renderers itself, and takes no crate from the Smithay organization. The
  cost: every layer is ours to write and to prove, and the code must earn the
  trust a mature library already has. What it buys: Fulcrum owns the wire, so
  it limits what each client may make it hold and decides for each client
  what it is offered, and its `unsafe` code is one crate of bindings.
- **Fulcrum shares no code with the rest, so its contracts are written on
  both sides**. The compositor workspace takes no
  root-workspace crate. Each message of a channel that crosses is read and
  written twice, by Fulcrum's own code and by the other end's, and held
  together by fixtures. The cost: a fixture and a test at each end for every
  message, and a table in CI's classifier to keep. What it buys: Fulcrum's
  dependencies stay few, and it could be built apart.
- **Apps and the Agent are not isolated from the person.** Every app, Lever,
  and every harness runs as the person's account, so a harness can read and
  write whatever the person can, and can connect wherever an app can.
  CrowbarOS guards an act as root, what a thread is given on its own socket,
  and the locked desktop, and nothing else. The [vision](VISION.md) leaves
  the rest: if the Agent's reach makes a real risk, a new record decides
  what to do about it.
- **CrowbarOS builds no harness.** Lever drives the
  harnesses a person has, each through its own protocol. The cost: an adapter
  for each protocol, and a harness that changes what it speaks can break its
  adapter. Lever offers the person what a harness can do and no more.
- **Lever reaches the actions through the `crowbar` command.** It may not link `crowbar-actions`. The cost: a
  process for each call, and a catalog read at run time. What it buys: Lever
  writes no tool for an action by hand.
- **Lever reads one version of its database.** [The file's
  name](../lever/README.md#which-databases-lever-opens) holds
  `SCHEMA_VERSION` and a fingerprint of the schema's text. With any change to
  either, Lever starts an empty database and leaves the others alone. Raise
  `SCHEMA_VERSION` when the format or meaning of a saved value changes while
  the tables don't, as with the JSON in a column or an encoded folder identity.
  Otherwise an old value reaches a reader that doesn't know it. The cost: the
  person's threads and projects are not in the new one, though the old file and
  every work folder stay. A session its harness still lists can come back as a
  new thread, without its project or the access it had. What it buys: the schema
  is one statement of what is there, and no reader has to know an earlier one.
  An index that only makes reads faster goes in `LOOKUPS` beside the schema.
  Lever adds it when it opens the database, and the name stays the same. A
  unique index is a rule about what may be saved, so it goes in the schema.
  Every write to the table pays for an index, so measure both before adding
  one. SQLite can also choose a new index for a read that was better without
  it. `acts(thread_id, seq)` would make a read of one turn go through the whole
  thread, so that index has `WHERE seq > 0`, and only a query that says the
  same can use it. No read may need one of these indexes to be right, because
  Lever opens the database without them when the disk is too full.
- **Some outside programs are driven by reading what they print.** XBPS's
  tools, `wpctl`, `pw-mon`, and `sv status` have no interface but their
  text, so one module reads each. `crowbar_actions::software` holds XBPS's
  programs and paths, asks for the installed packages, builds the dry runs,
  and holds the readers of what its tools print (its error
  markers and inventory row split included).
  `crowbar_actions::wpctl` holds every command line of `wpctl` and the
  readers of a volume and of its status, with the volume's ceiling a
  parameter each caller passes. [Sound](../libs/crowbar-actions/README.md#sound)
  in `crowbar_actions::sound` reads the device lists and checks a device's
  kind, ID and name before changing it for Studio Settings or `crowbar`.
  The launcher keeps the shell's controls for the default devices.
  [Network](../libs/crowbar-actions/README.md#network) in
  `crowbar_actions::network` reads the interfaces through `ip` and Wi-Fi
  through iwd, and is the one place that joins a network for Studio Settings,
  `crowbar` or the Agent.
  `crowbar_actions::pw_mon` holds the name and
  the arguments of PipeWire's monitor and tells which of its lines name a
  change. `crowbar_protocol::service_report` reads the service report, and
  `crowbar_actions::meminfo` reads `/proc/meminfo`.
  `crowbar_actions::iwd` and `crowbar_actions::bluez` hold each service's
  names and tell which of its known errors a message names.
  [Bluetooth](../libs/crowbar-actions/README.md#bluetooth) in
  `crowbar_actions::bluetooth` reads BlueZ's objects and makes every call for
  Studio Settings or `crowbar`, behind a port that tests replace. BlueZ ties
  a scan and a pairing agent to the connection that asked for them, so one
  value holds that connection for as long as either lasts.
  `crowbar_actions::dbus_props::watch` tells an open page that a service's
  objects changed. The launcher keeps the shell's own switch and its own
  transport, and Studio Settings keeps its own for Wi-Fi. XBPS's package database is XML, and Software
  reads it as such
  ([`apps/software/src/calls/database.rs`](../apps/software/src/calls/database.rs))
  for what each installed package takes, needs and stands in for. From that it
  says why a package is there, and offers to remove none that CrowbarOS, an app
  or another package needs. `crowbar-actions` reads the same
  database to look past an update of XBPS itself. It cuts entries out as lines of
  text, since XBPS writes one key or value to a line, and refuses a file
  written otherwise, so it links no XML reader. The cost: a change in what one of
  them prints breaks its reader, and the reader's tests know only the text
  they were written against. The check that gives each program an owner
  reads names, so it cannot tell when a program changes what it prints.
- **The shell cannot reach the person's files.** It runs as an account of its own.
  The shell asks the launcher service to act on the person's settings, save
  screenshots, read the wallpaper and clone repositories.
  For the Transfer switch in Quick Settings it asks for availability and
  discoverability. The launcher changes discoverability as the person.
  Only the [Transfer app](../apps/transfer/README.md) shows incoming offers
  and lets the person accept, decline or trust a device.
- **The helpers are one binary.** The root helper shares the snapshot and
  password code with `crowbar-snapshots` and the unlock helper in one
  process image, with no second program, lockfile, or CI job. The cost: the
  code of every helper is in the binary that acts as root, which is why its
  whole dependency closure is pinned.
- **One loop on one thread in Fulcrum and in Lever.** The state is one
  thread's alone, and every change to it happens in order. The cost: no handler may wait,
  so anything slow is another thread's work or a child process's.
- **The coupling inside the shared structs is listed, not removed.** The
  modules that name each field of `State`, `Service`, and seven more structs
  are written down in `xtask`, directory by directory, and the list may only
  shrink. The cost: the
  list is long, and a change that names one more field must say so there.
- **The interface is built on a pinned, patched GPUI.** The apps and the
  shell use exact versions of `gpui-pre`, `gpui-base` and `gpui-component`,
  with patches of ours under
  [`third_party/gpui/`](../third_party/gpui/). The cost: the patches are ours
  to carry to each new version, and the source is prepared before a build.
- **Some values are stated in several places and held together by a test.**
  The person's user ID and each socket's path are written in the service
  scripts, in `base/image.py`, and in the Rust defaults. The cost: a change
  is made in each place, and [a test](#bases-tests) fails until they agree.
- **Apps are told the desktop is GNOME as well.** `XDG_CURRENT_DESKTOP` is
  `CrowbarOS:GNOME`, set in `crowbar_person::app_environment`. `CrowbarOS`
  comes first, so the portal reads CrowbarOS's own backends file. `GNOME`
  follows because Electron chooses its password store by the first desktop
  it knows, and for `GNOME` chooses the person's keyring; with `CrowbarOS`
  alone it chooses its basic store, which reports encryption unavailable.
  The cost: a library that knows GNOME but not CrowbarOS takes the desktop
  for GNOME. Qt picks its GTK theme, or its GNOME theme without that; GLib, where a program lists apps with it, shows an
  entry with `OnlyShowIn=GNOME` and hides one with `NotShowIn=GNOME`, while
  `crowbar-actions`, which the shell and `crowbar apps` list apps with,
  matches those keys against `CrowbarOS` alone; and a program may look for a
  GNOME service, such as its session manager, that CrowbarOS does not run.
- **No pull request waits on a drawn desktop.** CI boots Base on `main` alone, and the lab's checks
  run when the person asks. The cost: a change that breaks what the desktop
  draws can merge, and is found after.

## Guardrails

The checks below run with no judgment. `cargo test --locked -p xtask` runs
most of them, over both workspaces, from `cargo metadata` and the sources
([`xtask/src/`](../xtask/src/)). CI's `Guardrails` job runs it on every change
to code ([running the checks](#running-the-checks)).

Several checks keep a list of exceptions, each entry with its reason, so
that a pattern holds everywhere else and what departs from it is written in
one place. A failing check is fixed in the code, and adding to a list is the
person's decision at the pull request ([`AGENTS.md`](../AGENTS.md#checks)).

### Lints and formatting

- **Workspace lints** (`[workspace.lints]` in `Cargo.toml` and
  `compositor/Cargo.toml`, kept identical, and opted into via
  `[lints] workspace = true` by every member): deny `unsafe_code`, so a
  module, a function, or a test that needs it carries
  `#[expect(unsafe_code, reason = "...")]`; deny `unreachable_pub`,
  `unsafe_op_in_unsafe_fn`, `unused_must_use`, `unused_lifetimes`,
  `unused_macro_rules`, `clippy::all`, `clippy::dbg_macro`, `clippy::todo`,
  `clippy::unimplemented`, `clippy::unwrap_used`, `clippy::expect_used`,
  `clippy::allow_attributes`, `clippy::allow_attributes_without_reason`, and a
  targeted subset of Clippy `pedantic` lints; and declare `cfg(kani)` under
  `unexpected_cfgs` so `#[cfg(kani)]` proof harnesses compile cleanly without
  Kani installed. Exceptions require a scoped `#[expect(..., reason = "...")]`.
- **Disallowed patterns (`clippy.toml`)**: `allow-unwrap-in-tests` and
  `allow-expect-in-tests` are enabled for tests; `std::process::exit` (return
  `std::process::ExitCode` from `main`), `std::process::abort`,
  `fontdb::Database::load_system_fonts` and the two constructors of
  `cosmic_text::FontSystem` that load every system font, `new` and
  `new_with_fonts`, `std::collections::LinkedList`,
  and `std::sync::Once` are disallowed, and so are the inotify calls of
  `libc` and `rustix` outside `crowbar_fs::inotify`, the one wrapper.
  `compositor/clippy.toml` is held byte for byte to the root's.
- **One watcher of a directory that may not exist yet.**
  `crowbar_fs::dir_watcher::DirWatcher` is built on that wrapper, and the
  actions' watcher
  ([`watch/inotify.rs`](../libs/crowbar-actions/src/watch/inotify.rs)) and
  Lever's store watcher ([`watcher.rs`](../lever/src/watcher.rs)) each run
  on it with their own events: the first through `DirWatcher::keeping`,
  which follows one directory and keeps the watch it has until a better one
  is placed, or for the folders of launcher entries and their icons and for
  the catalog's through `DirWatcher::replacing`, and the second through `DirWatcher::replacing` with
  `crowbar_fs::dir_watcher::Target` directly, which follows
  several and places every watch again when one must move. The parts of its
  loop are private to `crowbar-fs`, so no other crate can build another.
- **Formatting**: a single [`rustfmt.toml`](../rustfmt.toml) at the repository
  root governs both workspaces (note: if `compositor/` is ever split out via
  `git subtree split`, restore a local `rustfmt.toml`
  at that point).
- **Dependency bans, licenses, and advisories**: [`deny.toml`](../deny.toml) and
  [`compositor/deny.toml`](../compositor/deny.toml) enforce `cargo deny check`.
- **Unused dependencies**: `cargo machete` runs on both workspaces.
- **How SQLite is built**: [`.cargo/config.toml`](../.cargo/config.toml) turns
  off SQLite's memory statistics and the page-cache pool all its connections
  share. Nothing here uses either, and each makes every connection in a process
  take turns at one lock. Lever's tests open many stores at once and would
  spend most of their time waiting for it. Cargo reads the file when it starts
  inside the repository, so the Base build and `crowbar_dev.py` name it with
  `--config`. A Lever test fails when SQLite was built without it.
- **One pin for each outside crate**: a crate from outside that two members
  of a workspace use is named once, in that workspace's
  `[workspace.dependencies]`, with its version and the features every user
  needs, and each member takes it with `workspace = true` and adds only the
  features it alone needs. `cargo test --locked -p xtask` fails when a member
  gives such a crate a version of its own, or when two members each declare
  the same outside crate.

### Layering and dependencies

- **Layering & hygiene tests**: `cargo test --locked -p xtask` validates every
  layer boundary, acyclicity, `[lints] workspace = true` opt-in, identical
  `[workspace.lints]` in both workspaces, a single `rustfmt.toml`, and
  `gpui-pre` feature hygiene directly against `cargo metadata`. It also fails
  when the root workspace no longer excludes `compositor`, and when a
  workspace crate has no layer. Wherever `xtask` reads `[workspace] members`
  directly from a manifest, [`xtask/src/manifests.rs`](../xtask/src/manifests.rs)
  expands glob patterns and applies `[workspace] exclude` as Cargo does. A
  crate may name itself under
  `[dev-dependencies]`, which turns a feature on for its own tests
  ([test hooks](#test-hooks)), and in no other way.
- **One place decides the layers.** `xtask` owns the layering policy: which
  workspace crate may depend on which is decided by its edge rules and
  nowhere else.
- **`deny.toml` restricts crates from outside the workspace.** Each
  `wrappers` list for `gpui-pre`, `ureq`, `backhand`, `liblzma` and `ruzstd`
  must match the direct workspace dependencies on that crate. Only
  `crowbar-vendor-apps`, `crowbar-transfer` and `crowbar-lever` may use
  `ureq`. The installer fetches releases, and reads a website's page and icon for a
  [web app](#web-apps). The LocalSend engine registers with
  a nearby device over HTTPS, pins its certificate and disables proxies and
  redirects. Lever calls configured direct Providers on cancellable workers
  with redirects disabled. Only a worker reads the selected API key.
- **Omarchy imports, the time zone lookup, and fonts and icon packs use Base's `curl`.** Only
  `crowbar-actions` starts it, in its `curl` module, for bounded HTTPS reads:
  from the [Omarchy Marketplace's published files](appearance/architecture.md#the-marketplaces-files),
  from GitHub's API and raw file host at one revision, from the
  [time zone lookup](#where-the-machine-is), and for a font or an
  [icon pack](appearance/architecture.md#fonts-and-icon-packs) the person asked
  to install. The reader clears the
  environment and disables user configuration. It refuses redirects, except
  for a pack, whose size and digest `crowbar-actions` ships and checks before
  Base's `tar` or `unzip` opens it. This lets
  Theme Studio preview individual files, and the zone suggestions look a
  network up, without linking an HTTP client, the installer or its archive
  readers.
- **Only `crowbar-transfer-service` links `crowbar-transfer`.** The engine
  takes Foundation crates for private files and the shared contract.
  The actions and desktop clients use the local socket. This keeps the
  TLS identity, transfer settings and network listeners in one process.
- **Only the programs that install may depend on `crowbar-vendor-apps`.**
  These are the `crowbar` command, Software and Lever Settings. The shell,
  launcher, root helper and Lever cannot link the installer. The installer
  is a library. `crowbar vendor-apps` installs vendor apps at a terminal.
  The resolved graph check restricts the installer's three archive crates
  to programs that link it and restricts `ureq` to those programs, Lever,
  the transfer engine and its service. The `crowbar` command names the archive
  crates directly only in tests that pack releases to install from.

### The root helper's closure

The test holds `crowbar-helpers`, which contains the root helper, and the two
libraries it links (`crowbar-person`, `crowbar-ipc`) to a fixed list of
dependencies, so the root helper links `crowbar-ipc`'s transport and its own
contract and none of the desktop's contracts in `crowbar-protocol`; and it
pins every crate Cargo resolves into `crowbar-helpers` when the whole
workspace is built, so a feature another crate turns on cannot add code to
the root helper unseen. It follows packages by their IDs, so a crate that
only another version of one of the helper's dependencies links is not
counted. The lists are `ROOT_HELPER_DEPENDENCIES` and `ROOT_HELPER_CLOSURE`
in [`xtask/src/layers.rs`](../xtask/src/layers.rs), and the closure is
checked with each crate's default features, as Base builds, and with every
feature on, as CI does.

### Modules and shared structs

- **No module cycle.** Inside every crate of both workspaces, the test reads
  the source outside tests and fails when the modules directly inside the
  crate root, or inside any module at any depth, depend on each other in a
  cycle, printed as `a -> b -> a`. A module declared with `#[path]` is the
  node of the name it is declared by, not of its file, and glob re-exports
  (`pub use child::*;` and `use child::*;`) are followed to the child module
  that exports each item ([`xtask/src/modules.rs`](../xtask/src/modules.rs)).
  No module is excused:
  `MODULE_KNOTS` in `xtask`, the list of exceptions, is empty.
- **Calls through a shared struct.** A struct that several modules of one
  directory extend with `impl` blocks, as Fulcrum's `State` and Lever's
  `Service` are, hides a dependency no path shows: a call from one module's
  block to a method another module defines. The test finds every such struct
  in both workspaces by itself and follows those calls too. A call or a field
  is seen on `self` in the struct's own blocks and on any name written with
  the struct's type: a parameter of a function, of another type's method, or
  of a closure, a `let` written with the type, and a `let` that gives one of
  these another name. A call spelled `Type::method(…)` counts wherever it is
  written. The directory's own file is a module too, named as the file is
  (`mod.rs`, `lib.rs` or `main.rs` at a crate root, or a file beside its
  directory), so a cycle from a module through a helper there and back is
  seen. No module in either workspace is on a cycle of such calls: the list
  in [`xtask/src/struct_knots.rs`](../xtask/src/struct_knots.rs) is empty,
  and no module may join it.
- **One way to call**, and where each part's state is kept:
  [how a part keeps its state](#how-a-part-keeps-its-state).
- **A part's state stays in its part.** `PART_STATE` in
  [`xtask/src/parts.rs`](../xtask/src/parts.rs) names the state types in
  `compositor/src/model` and `lever/src/service` and the shell's `AgentState`.
  Each entry explains why that part alone manages its fields. For example,
  Fulcrum's `Cursors` keeps desktop and protected images separate and
  advances the redraw serial when it replaces the desktop theme.
  A part is a file or a folder directly inside its
  directory, and the test fails when a field of one of these types has a
  visibility that reaches outside its part, so a field made private cannot be
  opened again (`PART_STATE_STILL_OPEN` is empty).
- **Who names each field.** For each directory and struct that `FIELD_REACH`
  in [`xtask/src/structs.rs`](../xtask/src/structs.rs) names, the test also
  lists, in [`xtask/src/field_users.rs`](../xtask/src/field_users.rs), the
  modules directly inside the directory that name each field, and no module
  may start naming one. A struct with `impl` blocks in four or more modules
  of one directory must be listed at that directory, whether or not a
  directory above lists it, and a struct written with generics or a `where`
  clause has its fields read like any other. There are nine structs at
  sixteen directories: Fulcrum's `State`, at `compositor/src` and at
  `agent_input`, `ask`, `capture`, `dispatch`, `state`, and `surface` inside
  it; Lever's `Service`, `Store`, and `AcpHarness`; the shell's
  `AgentController`, `AgentState`, `Shares`, and `AgentSurface`, the last at
  `apps/shell/src/drawer` and at `render` inside it; and `LeverSettingsState`
  in Lever Settings. `FIELD_REACH_CEILINGS` in
  [`xtask/src/structs.rs`](../xtask/src/structs.rs) also pins the row count
  for Fulcrum's `State` at `compositor/src` (213) and Lever's `Service` at
  `lever/src/service` (108), failing if a change exceeds either ceiling or
  shrinks the table without lowering the ceiling.
- **The lists are printed from the code** (`cargo run -p xtask -- knots`,
  `-- fields`, and `-- shared` for the structs found). The list of field
  users may only shrink.

### `unsafe` code

The same test holds every crate of both workspaces to no `unsafe` code
outside tests, except in the files `UNSAFE_FILES` names with the reason each
must: the compiler refuses `unsafe` code that no `expect` declares, and this
register is the one place that shows every file that declares it. An entry
that holds none must leave the list.

A file is test code when the module that declares it is under
`#[cfg(test)]` (or `#[cfg(kani)]` for formal verification harnesses, which are
never compiled into shipped binaries), whatever it is called, and every source
check decides it that way.

### Test hooks

- **No test hook is compiled into what ships.** In every crate of both
  workspaces, a function, a method, a type, a field, a constant, or a static
  whose name ends `_for_test` or `_for_tests`, and a type whose name ends
  `TestState`, is declared in test code or under a `cfg` that requires `test`
  or the `test-support` feature
  ([`xtask/src/test_hooks.rs`](../xtask/src/test_hooks.rs)).
- **The feature has one name.** A feature that turns test hooks on is
  `test-support` in every crate of both workspaces, and a feature named for
  tests in any other way fails the test
  ([`xtask/src/manifests.rs`](../xtask/src/manifests.rs)).
- **The feature is off by default.** `crowbar-compositor`, `crowbar-lever`,
  Calculator, Monitor, Software and Theme Studio each enable it for tests
  by taking themselves as a dev-dependency. The layer rules let a crate
  depend on itself only that way. The four apps enable GPUI's test support
  and the [window tree checks](../libs/crowbar-ui/README.md#window-tree-checks)
  only when the UI is selected. Interface checks the headless apps' test dependencies for GPUI
  before compiling them. `crowbar-compositor` enables it on `fulcrum-sys`, which
  holds two test constructors and `skip`, what a test says when the machine
  cannot run it. `crowbar-ipc` has it for one accessor on
  `Secret` and `crowbar-protocol` for a table of lines its readers' tests
  share: `crowbar-actions` turns both on for its tests, and `crowbar-lever`
  the second. Transfer uses `crowbar-protocol`'s test support to exercise
  Browser Drop over a private socket pair. Studio Settings and Theme Studio enable `test-support` on
  their `crowbar-actions` dev-dependency. Both use `artwork_fixture` to stand
  in for Lever's image generation without contacting a harness.
  Theme Studio also uses `preview_fixture` to receive a desktop preview and
  check when the editor releases it.
  `crowbar-vendor-apps` has it for the points a test stops an
  install at, and the `crowbar` command's turns that on. No dev-dependency
  turns the command's on, so the tests that need it run with every feature
  on, as CI runs them. `crowbar-ui`'s turns on GPUI's and its window-tree
  checks, and `quote::Intake`, which receives a test's quotes in place of the
  shell. It also enables `crowbar-spelling`'s `test-support` for
  in-memory dictionaries and the same verification path with synthetic
  files and test pins. `crowbar-theme` shares saved
  appearance cases and a revision comparison helper with the readers' tests.
  No crate's default features
  turn on `test-support`, its own or a
  dependency's, and no dependency outside `[dev-dependencies]` does; the
  manifest test fails when one does.
- **CI lints what ships as well.** Every lint that takes the test targets
  turns the feature on, so the `Rust` and `Interface` jobs each also run
  `cargo clippy --locked -- -D warnings` over the libraries and programs
  alone, and the compositor's workflow does the same as "Lint what ships".

### Names with one owner

These hold for the crates of the root workspace, outside tests. The tables
are in [`xtask/src/hygiene.rs`](../xtask/src/hygiene.rs), and the reader of
the programs a crate starts is
[`xtask/src/programs.rs`](../xtask/src/programs.rs).

- **Runtime names.** A runtime path under `/run/crowbar` or an environment
  name that starts `CROWBAR_` is spelled in one crate.
- **Settings files.** The test holds each file the person's settings are kept
  in (`active.json`, `appearance.lock`, `library.json`, `input.json`,
  `spelling.json`, `spelling.lock`, `time-format.json`, `time-format.lock`, `power.json`, `windows.json`, `windows.lock`, `zone-suggestions.json`, `drawer.json`,
  `lever.json`, `transfer.json`, `dock.json`, `files.json`) to one crate that names it. Any
  other crate that spells the name outside tests, as a whole part of any
  path, fails the test.
- **Folders.** The person's settings folder (`.config/crowbaros`, named by
  `crowbar-fs`), the system's themes folder and the shell's assets folder
  (named by `crowbar-theme`), the shipped recipes folder and the
  folder with the names and icons of Void's apps (named by `crowbar-actions`),
  the folder of system files rules (named by `crowbar-ipc`) and the spelling
  dictionary folder
  (named by `crowbar-spelling`) are held the same way.
- **Words that carry a meaning between programs**: the words the root helper
  reports a no at Fulcrum's ask with, which only `crowbar-ipc` writes and
  reads, and the prefix of the names a harness calls the Agent's tools by,
  which only `crowbar-protocol` writes.
- **A harness's place and environment.** The place of OpenCode's program and
  the environment names `OPENCODE_CONFIG_DIR` and `CLAUDE_CONFIG_DIR`,
  matched as whole words, are named by `crowbar-protocol` alone.
- **Outside programs and bus names.** `OUTSIDE_INTERFACE_OWNERS` names what
  CrowbarOS drives from outside, keeping who may spell it (`spelled_by`)
  apart from who starts it (`started_by`). Entries with `spelled_by` are held
  wherever a string spells them as a whole word: `xbps-query`,
  `xbps-install`, `xbps-remove`, `xbps-pkgdb`, and `/var/db/xbps`
  (`crowbar-actions` and `base/helpers`); `curl`, `wpctl`, `pw-mon`, `fjord`, `mimetype`, `net.connman.iwd`, and `org.bluez`
  (`crowbar-actions`); `update-desktop-database` (`crowbar-vendor-apps`);
  `fc-list` and `fc-scan` (`crowbar-theme`); `ffprobe` (`crowbar-actions`) and `ffmpeg`
  (`crowbar-actions` to read and trim, `base/recorder` to record); `/usr/bin/reboot`, `/usr/bin/poweroff`, and
  `/usr/bin/zzz` (`crowbar-ipc`, through `PowerAct::program`); `/usr/bin/sv`,
  `visudo`, `vkpurge`, and `/usr/bin/gnome-keyring-daemon` (`base/helpers`); and `org.a11y.Bus`
  (`crowbar-protocol`, in `crowbar_protocol::buses`).
- **Every program a crate starts has an owner.** Every program a crate starts
  by a string or constant is listed with its starters in `started_by`:
  `xbps-query` (`base/helpers`, `crowbar-actions`, `crowbar-vendor-apps`),
  `update-desktop-database` (`crowbar-vendor-apps`),
  `curl`, `mimetype`, `xdg-mime`, `fc-scan`, `tar`, and `unzip`
  (`crowbar-actions`), `fc-list` (`crowbar-actions`, `crowbar-ui`),
  `wpctl` (`crowbar-actions`, `base/launcher`), `pw-mon`
  (`apps/studio-settings`), `pdfinfo`, `pdftoppm`, `pdftocairo`, `pdftotext`, `qpdf`,
  `ffmpeg`, `ffprobe`, `vips`, `vipsheader`, `heif-dec`, `heif-convert`, and `djxl`
  (`apps/viewer`, and `ffmpeg` in `base/recorder` too), `btrfs`, `sha256sum`, `groupadd`, and `groupdel` (`base/helpers`), `fjord` and `dbus-daemon`
  (`base/launcher`), `crowbaros-viewer` (`crowbar-actions`, `base/launcher`, and
  `lever` for stills), and the rest. A start through another crate's constant
  belongs to the crate that starts it. A program with no row fails the test,
  and so does a `started_by` crate that no longer starts its program.
  `PROGRAMS_ANYONE_RUNS` names any program any crate may start, each with
  why; it is currently empty.
- **What the test reads as a start.** A program is started where
  `Command::new` is given its name, or a function that hands a parameter on
  to such a start is called. The name is read where it is a string, a
  constant (in its own crate or another's), or a `let` of the same function;
  a program path string not passed to a start is not read as a start. A start
  given anything else (a setting, a recipe's step, a struct's field, a path
  built as it runs) names no program to the test:
  `PROGRAMS_NAMED_AS_THEY_RUN` lists each such start with where its name
  comes from, and no other start may be one. A program named only among
  another program's arguments, as one handed to `timeout` or `sh -c`, is not
  seen.
- **The strings that stay.** `OUTSIDE_NAMES_KEPT` lists each string that
  needs to appear outside its owner's crate. The shell's design gallery
  shows a sample command. Lever recognizes `curl` in [shared definitions](../lever/fleet-home.md)
  to distinguish form fields from a database password containing `&`.
  Neither use starts a program. An entry with no reason, or one its file
  no longer holds, fails the test.
- **Code can have an owner too**: `ServerMessage::Reply(`, which tells one of
  Lever's replies from its events, is written outside tests only in
  `crowbar-protocol` and in Lever, and is looked for among the code's tokens,
  so a comment or a string that holds it is not it. Every client of Lever's
  socket reads a reply through the one reader `crowbar-protocol` gives and
  says what it does with the events it meets on the way.

### Acts, adapters, and frames

Three rules about what the sources may say are checks of `xtask`, read with
its one reader of Rust source ([`xtask/src/source.rs`](../xtask/src/source.rs)).

- **Acts go through actions**: the parity rules
  ([`xtask/src/parity.rs`](../xtask/src/parity.rs)) scan the sources of every
  app in the workspace and of Base's launcher for a setting written or a
  system command run where an OS action exists. Every action's id is read
  from `crowbar-actions`' source, as the variants of `ActionId` in
  `src/describe/`, and each must have a rule. A rule that asks a surface to
  call an action's function is met by the call: a file that keeps its `use`
  and drops the call fails. Each exception is named beside the rules, and a
  stale one fails.
- **An adapter keeps to its own harness, and Lever's core names none**
  ([`xtask/src/adapters.rs`](../xtask/src/adapters.rs)): each adapter
  keeps its protocol inside its own module. Only OpenCode's dialect names
  another adapter, ACP, on which it builds. Outside the
  adapters, `factory.rs`, and tests, Lever's core names no `HarnessKind`
  variant and no adapter module (`CORE_STILL_NAMES_HARNESS` is empty).
- **A frame is built from and read through the contract's types**
  ([`xtask/src/wire.rs`](../xtask/src/wire.rs)): Lever builds no reply,
  event, or request from a JSON literal and reads no frame by its key. The
  shell's control channel, every file of
  [`apps/shell/src/compositor/`](../apps/shell/src/compositor/) outside
  tests, builds no request from a JSON literal and reads no frame by its key:
  [`protocol.rs`](../apps/shell/src/compositor/protocol.rs)
  decodes Fulcrum's messages into `IncomingMessage`, `WireEvent`,
  `IncomingReply`, and their payload types, held to the `shell-control`
  fixtures, with hand-written readers where lenient decoding is required.
  The nine other channel ends in `OTHER_ENDS` (Lever Settings' backend, the
  shell's settings-bridge relay in
  [`apps/shell/src/control_server.rs`](../apps/shell/src/control_server.rs),
  its launcher client and notification link, the unlock helper in
  [`base/helpers/src/unlock.rs`](../base/helpers/src/unlock.rs),
  [`identity_check.rs`](../base/helpers/src/identity_check.rs) and
  [`programs.rs`](../base/helpers/src/programs.rs), the
  notification service's link, and `crowbar-agent`'s connection) are held to
  both. The relay reads each request with
  `crowbar_protocol::settings_bridge::Request::read`, which names what it
  refused as a `Refusal` for the shell to put in its own words; the keys a
  settings-bridge frame names its op and reply by are private to that
  module. The frame that states a version is built by
  `crowbar_ipc::frames::version_frame` alone, in every crate.
  `STILL_FROM_JSON` is empty, and `READS_KEPT` names the two reads by key
  that stay, each with its reason: the reader of the unlock authority's
  reply, which is written by hand, and the terminal helper's, which takes the
  first frame after its request for the reply.
- **Lever's own tests** fail when a request its wire defines has no
  handler
  ([`wire_requests.rs`](../lever/tests/in_process/wire_requests.rs)). They
  are three programs: [`tests/suite/`](../lever/tests/suite/) starts Lever
  and its stub harnesses as processes,
  [`tests/in_process/`](../lever/tests/in_process/) runs `Service` in the
  test's own process and starts none, and
  [`tests/terminal_client.rs`](../lever/tests/terminal_client.rs) runs the
  terminal client against Lever.

### Contracts and fixtures

- **One owner for each shared contract**: the desktop's wire contracts are
  `crowbar-protocol`, where Lever's protocol is `crowbar_protocol::lever`,
  with the names of the Agent's tools in `crowbar_protocol::lever::tools`,
  the words for a Share's kind, which the shell writes on Fulcrum's control
  channel too
  ([`protocol.rs`](../apps/shell/src/compositor/protocol.rs)), the break
  between parts of a turn's answer (`ANSWER_BREAK`), and the built-in
  instance IDs (`OPENCODE_INSTANCE_ID`, `CLAUDE_CODE_INSTANCE_ID`); the
  launcher's
  requests, replies, sockets, and limits are
  `crowbar_protocol::launcher`, the notification link is
  `crowbar_protocol::notifications`, the quote intake socket is
  `crowbar_protocol::quote`, the Transfer service and clients share
  `crowbar_protocol::transfer`, and the catalog `crowbar describe`
  prints is `crowbar_protocol::describe`; the root helper's contract,
  with each named act's request and result, is `crowbar_ipc::root_helper`;
  Base's service report is `crowbar_protocol::service_report`; the settings
  bridge's ten requests and their replies are
  `crowbar_protocol::settings_bridge`, which the clients in
  `crowbar_actions::{displays, fulcrum}` build from and the shell checks
  against. The saved appearance is `crowbar_theme::store::SavedAppearance`.
  A client's session on Fulcrum's
  Wayland wire is `fulcrum_wire::client`, which Lever, the actions library,
  the probe, and Fulcrum's nested backend all sit on; and the text ranges an
  input method asks for are `crowbar_ui::text_input::ime`, which `TextInput`
  and the shell's composer share.
- **The catalog matches the code.** A test over every action holds its input
  schema in the catalog to the type that decodes its arguments.
- **Fixtures across the two workspaces.** What crosses between the two Cargo
  workspaces cannot share code, so each such channel is a directory of
  fixtures under `compositor/tests/fixtures/` that both ends are tested
  against: the settings bridge, the root helper's ask channel, the unlock
  authority's channel, the shell's control channel, the names of the shell's
  layers and the two app IDs Fulcrum treats apart, the limits on the text of a
  node in a window's tree, offers and acts on that tree, the request
  Ctrl+Alt+Del sends the root helper,
  the frame format, and the control group file that names a thread.

| Fixtures | What they hold | The root workspace's readers |
| --- | --- | --- |
| [`settings-bridge/`](../compositor/tests/fixtures/settings-bridge/README.md) | The nine display, input and power exchanges | `crowbar-actions`, `crowbar-protocol`, the shell |
| [`root-helper-ask/`](../compositor/tests/fixtures/root-helper-ask/README.md) | Every message of the root helper's ask channel | `crowbar-helpers`, `crowbar-ipc` |
| [`unlock-authority/`](../compositor/tests/fixtures/unlock-authority/README.md) | `lock`, `unlock`, an identity check, which program a client runs, and a refusal | `crowbar-helpers` |
| [`shell-control/`](../compositor/tests/fixtures/shell-control/README.md) | The shell's control channel, including the shared `frame_capabilities` query | `crowbar-actions`, `crowbar-protocol`, `crowbar-theme`, the shell |
| [`shell-layers/`](../compositor/tests/fixtures/shell-layers/README.md) | The names of the layers Fulcrum treats apart | The shell |
| [`app-ids/`](../compositor/tests/fixtures/app-ids/README.md) | The two app IDs Fulcrum treats apart | The shell, Lever Settings |
| [`tree-limits/`](../compositor/tests/fixtures/tree-limits/README.md) | The limits on the text of a node in a window's tree | `crowbar-lever` |
| [`tree-acts/`](../compositor/tests/fixtures/tree-acts/README.md) | Offers, revisions, commands, control acts and answers on the app and Agent wires | `crowbar-lever`, `crowbar-ui` |
| [`ctrl-alt-del/`](../compositor/tests/fixtures/ctrl-alt-del/README.md) | The one line Ctrl+Alt+Del sends | `crowbar-helpers` |
| [`frames/`](../compositor/tests/fixtures/frames/README.md) | The bytes of two frames | `crowbar-ipc` |
| [`thread-cgroup/`](../compositor/tests/fixtures/thread-cgroup/README.md) | What `/proc/<pid>/cgroup` can hold, and the thread each names | `crowbar-ipc` |

The boot check runs only on `main`, so what the portal serves is held to it by
one more file, [`portal_settings.json`](../base/checks/portal_settings.json),
which a test in [`crowbar-portal`](../base/portal/README.md) and one of Base's
Python tests both read on a pull request.

### The CI classifier

Every run checks the [workflow tests](../.github/workflows/test_ci.py) in
`Workflow`. Beside it, `What changed` runs
[`classify.py`](../.github/workflows/classify.py), which reads the root
workspace's manifests and selects the other jobs. A missing entry for a file read by
another crate can therefore fail the run that introduces the reader.

- **Fixtures run both ends.** CI's classifier names the crates that read each
  directory, so a change to a fixture runs both ends' tests. Its own test
  ([`test_ci.py`](../.github/workflows/test_ci.py)) holds that table to the
  directories there are and to the crates whose sources name each.
- **A change runs what depends on it.** A change to a crate runs that crate
  and every crate that depends on it, by any chain.
- **Interface tests keep Cargo's shared features.** Interface selects all
  GPUI packages together. For a pull request where every affected package
  has just one testable binary of the same name, it runs those binaries.
  Any other target, including a separate integration test, keeps the whole
  suite. On `main` and weekly runs, Interface always runs the whole suite.
  The [desktop spelling check](development/spelling-plan.md#checking-the-desktop)
  also runs when a change affects the launcher, shell, Editor or Studio
  Settings. The classifier test checks the participant list against the
  programs the driver starts.
- **Files a crate reads from outside its own directory** are named with the
  crate that reads them: a file a crate embeds, a directory a crate's tests
  read, and a README a crate's tests read.
- **A Rust source a script's test reads** runs `Lab scripts` as well as its
  crate's job (`SCRIPT_TEST_SOURCES`), as a change to
  `compositor/src/policy.rs` does.
- **Python files outside documentation** run `Lab scripts` even inside a
  crate. [The Python check](../.github/workflows/check_python.py) compiles
  the tracked sources and runs Ruff. The [workflow](../.github/workflows/ci.yml)
  pins the release.
- **Hone has its own job.** Changes to code, experiments or the lockfile
  under `hone/` run the [offline checks](../hone/README.md#verify-offline).
  The job also runs for changes to the workflow or classifier and on full
  runs. Only this job installs Hone's dependencies.
- **Base shell scripts** run `Lab scripts` even inside a crate. The
  [shell check](../.github/workflows/check_shell.py) finds tracked scripts
  by their `.sh` suffix or `#!/bin/sh` line. It checks syntax with `sh -n`
  and unquoted arguments with ShellCheck (SC2086).
- **A file the classifier does not know** runs every crate and the lab's
  scripts.
- **Formal verification runs on affected verified crates.**
  [`.github/workflows/verify.py`](../.github/workflows/verify.py) discovers
  crates with `#[kani::proof]` harnesses across both workspaces. The classifier
  selects `verify_packages` when one of those crates, any dependency it builds
  on, or `verify.py` changes, and on weekly or full runs. See the
  [formal verification guide](development/formal-verification.md).
- **Documentation changes** run only `What changed`, `Workflow` and `CI passed` unless
  the files are inputs to code or tests. For example, `LICENSE` runs the
  theme checks and their dependents. Shipped skills run `Lab scripts` and
  select the boot check on `main`.

### Base's tests

Base's unit tests are
[`base/test_void_base.py`](../base/test_void_base.py).

- **One value wherever it is stated.** A base unit test holds the person's
  user ID, every socket path, and the snapshot helper's mount point to one
  value across `base/image.py`, the service scripts, and the Rust defaults.
  It also holds each environment name the shell's service script sets to the
  one the Rust that reads it names.
- **Every program is one Base installs.** Another holds every program Cargo
  builds in either workspace to be one Base installs (`PROGRAMS` or
  `LAB_PROGRAMS` in `base/image.py`) or a tool the test names with its
  reason, so a program that exists only for tests is an example of its crate,
  built by `cargo test` and by nothing that builds the product. The two tools
  are `xtask` and `fulcrum-codegen`.

## Running the checks

Run these before a push for each crate a change touches and each crate that
calls an API it changed:

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -p <package> -- -D warnings
cargo test --locked --all-features -p <package>
```

Fulcrum is its own Cargo project, so run the same three from inside
`compositor/`.

Viewer renders one page at a time in each process, so its whole suite finishes
much sooner under [nextest](https://nexte.st), as CI runs it, which gives each
test a process of its own:

```sh
cargo nextest run --locked --all-features -p crowbaros-viewer
```

The lint above takes the test targets, which turn `test-support` on. To lint
a crate as it ships, as CI also does ([test hooks](#test-hooks)):

```sh
cargo clippy --locked -p <package> -- -D warnings
```

The guardrails:

```sh
cargo test --locked -p xtask          # layering, hygiene, modules, shared structs, part state, names, test hooks, source rules
cargo run -p xtask                    # the same checks, one error to a line
cargo run -p xtask -- shared          # the structs the modules of a directory share
cargo run -p xtask -- knots           # struct_knots.rs, as the code gives it
cargo run -p xtask -- fields          # field_users.rs, as the code gives it
cargo deny check
cargo deny --manifest-path compositor/Cargo.toml --config compositor/deny.toml check
cargo machete
cargo machete compositor
python3 .github/workflows/check_python.py
python3 .github/workflows/check_shell.py
python3 .github/workflows/verify.py -p <package>   # when the crate has #[kani::proof] harnesses
python3 -m unittest discover -s base -p "test_*.py"
python3 -m unittest discover -s lab/void -p "test_*.py"
python3 -m unittest discover -s .github/workflows -p "test_*.py"
```

### Sharing a machine

Several checkouts on one machine share its processors and memory through
[`base/capacity.py`](../base/capacity.py). Put it before a command that builds,
tests or proves:

```sh
python3 base/capacity.py run -- cargo test --locked --all-features -p <package>
python3 base/capacity.py status   # what is reserved, and what waits and why
```

The Base build, `crowbar_dev.py`, `verify.py` and every lab check reserve their
own room, and work started inside a reservation shares it.

- **Jobs.** Each build takes as many jobs as fit, from one up to the number of
  processors. Together, builds, tests and proofs may have a quarter more jobs
  than processors, rounded down with at least one extra. The count reaches
  Cargo and the test runners as `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS` and
  `RUST_TEST_THREADS`. A job count you set there, with Cargo's `-j` or with
  `--jobs` is used as it is.
- **Idle processors.** A build that links, runs its tests or waits for one crate
  keeps its jobs and leaves processors idle. When at least a quarter of them
  were idle on average over the last 3 seconds, the first request in line may
  take as many jobs as there were idle processors, up to three jobs for each
  processor in all. A new start, or a change in the processors it may use,
  begins the 3 seconds again, so each start shows in the next measurement.
  Other programs' work counts as busy, and so does waiting for a disk. The
  measure covers the processors the command may use and the quota of every
  control group above it. A reading that is missing adds no room.
- **Available memory.** Take the smallest of Linux's `MemAvailable` and the
  room under `memory.high` and `memory.max` in the command's control group and
  each parent. From `memory.current`, discount clean active and inactive file
  cache. Shared memory, dirty pages and pages being written back stay charged.
  Builds, tests and proofs wait if the ten-second average of full memory
  stalls reaches 10%. A missing reading is unknown and holds nothing back.
- **Reservations.** Subtract what running work has reserved and has yet to
  use. Count only resident anonymous memory in each process tree as used, so
  mapped files cannot count twice. Use the proportional share of anonymous
  pages where Linux reports it, so a fork does not count shared pages in
  full for both processes. A build or test asks for 2 GiB plus
  0.75 GiB per job, a proof for 1 GiB plus 1.5 GiB per job. `--memory`
  replaces the estimate. A guest asks for its configured memory plus 0.5 GiB
  (4.5 GiB in all). Until one asks, builds can use all the available memory.
- **Order.** Requests start in the order they asked. A checkout runs one
  guest at a time. A guest waiting for its checkout lets others pass. When
  a guest asks during a build, test or proof, eligible guests go first, in
  order, ahead of even the builds already in line. When no work of those
  kinds is running, a new guest lets the oldest queued build, test or
  proof start first. It keeps its place ahead of all the others.
- **Guest wait.** With its checkout free and earlier guests served, a guest
  that asked during a build starts on the first check with room. If the work
  already running gives back enough memory within T seconds, the bound is
  T plus one half-second poll, apart from scheduling, taking the lock and
  reading the machine. No queued build can extend that wait. A running
  command has no time limit unless it was given a `--deadline`.
- **Outside work.** When only outside work is in the way, the first request
  starts after a minute, with one job for a build unless given a count.
  A guest inside a reservation skips the queue and its parent's reservation
  and waits at most a minute for memory.
- **Ending.** Room comes back when the command ends, fails or is stopped. If
  only the owner was killed, it comes back when its command ends. Nothing here
  stops work it did not start.

`--wait SECONDS` gives up after that long with exit code 75.
`CROWBAR_CAPACITY=off` turns reservations off, and GitHub's runners never use
them. Each person's work is shared among that person's checkouts. Anyone else's
counts only through the memory it takes.

`--deadline SECONDS` limits the command itself and ends everything it started.
Use it for a check that may hang, such as a negative control, which runs a test
with its fix taken out to see it fail:

```sh
python3 base/capacity.py run -- cargo test --locked -p <package> --no-run
python3 base/capacity.py run --deadline 60 -- cargo test --locked -p <package> <test>
```

- **Clock.** It starts once there is room and covers all the command does,
  compiling too, so build first.
- **What it owns.** The command starts in a control group of its own
  ([`base/owned.py`](../base/owned.py)). A child stays in it after `setsid`, a
  double fork or the death of its parent. No process is found by its name, and
  no process outside the group is signalled. Work the command hands to a service
  that already runs, such as systemd or a container daemon, is outside, and so is
  a process that moves itself to another group.
- **Stopping.** At the deadline the command gets `SIGTERM`. A hang-up, an
  interrupt or a `SIGTERM` to `capacity.py` reaches it as usual. When the command
  ends, for any reason, or 5 seconds after it was asked to stop, the kernel kills
  the whole group. The room and the temporary directory are kept until the group
  is empty. `SIGKILL` to `capacity.py` itself cannot be handled, so then the
  command runs on.
- **Result.** A timeout exits with 124, whatever the command returned, and never
  shows that a negative control found its defect. For that, look for the test's
  own failure: 101 from Cargo, which a build error returns too, and the expected
  assertion in the output. The last line gives the command's own exit code, the
  processes killed and remaining, and the processor time of them all. The
  command's output is passed through untouched above it.
- **Where it works.** It needs Linux 5.14 and a control group the person may
  divide, as a desktop session has. An SSH session or a container often has none.
  The command is then not started, and the exit code is 75.

A test run also gets a temporary directory of its own, checked before anything is
compiled: a short path, free space and inodes, quotas, and real socket and SQLite
writes. It is in `/var/tmp`, or in `/tmp` when that fails, and a line says so.
Set `CROWBAR_SCRATCH` or `TMPDIR` to choose the place. A place you choose that
fails a check stops the run. The directory is deleted when the run ends. If
the owner is killed it stays. Build output stays in Cargo's target directory.
`--scratch GIB` changes the space asked for, which is 2 GiB for tests. Tests that
need a memory mount make or name their own, so they run as before.

#### Releasing build outputs

A Cargo command started through `capacity.py` marks the target and
intermediate folders it creates, wherever Cargo's settings put them, with the
checkout that made them. [`base/outputs.py`](../base/outputs.py) lists them
and releases the ones you name, so a finished worktree need not leave its
builds behind:

```sh
python3 base/outputs.py list
python3 base/outputs.py release <ID>...            # says what would go
python3 base/outputs.py release <ID>... --remove   # removes it
```

- **Marked.** A folder is marked only while it is new or empty. One that
  already held a build stays unmarked and is never released. A folder still
  empty when the command ends loses its mark, and help, version and list
  commands are not marked at all. `cargo clean` removes the mark, and the next
  recorded build makes a new one. GitHub's runners and `CROWBAR_OUTPUTS=off`
  record nothing. Neither does a build started without `capacity.py`, nor the
  Base build in its container.
- **Kept.** An output stays when a build, Cargo or another program is using
  it, its checkout holds or waits for a reservation, a second checkout has used
  it through `capacity.py`, its mark or folder is not the recorded one, or a
  link is in its path. These checks run under the lock a recorded build takes,
  and the search for running programs is repeated once the files are set aside.
  If it finds one, or a file is new or has another size or modification time,
  they all go back. Cargo's locks move only after that, and from then on the
  release goes through and is not undone.
  Programs of another user and the few that hide their files from their own
  user cannot be seen.
- **Removed.** Cargo's own folders, its locks, and finished programs and
  libraries. Those need the name of a workspace target, and a dependency list
  that names them or the same file in Cargo's folders. Everything else stays
  and is named, `doc` and test records in `tmp` included. With a separate
  intermediate folder, `cargo test` leaves programs no list names. They stay
  too, and can go after a `cargo build` lists them.
  Put nothing of your own inside `deps`, `build`, `incremental` or
  `.fingerprint`. They go whole, unless they hold a checkout, another marked
  output, another user's file or a mount.
- **Stopped partway.** Release the same ID again to finish. A folder whose
  mark is gone is left alone, and `--remove` drops only its record.

The size shown counts each file once. On a filesystem that shares extents
between copies, less may come back. Nothing is chosen by size or age, and a
missing checkout is only reported.

#### A compiler cache

[sccache](https://github.com/mozilla/sccache) can reuse compiled dependencies
between checkouts. It is optional and nothing here sets it up. In [the
trial](development/build-reuse-2026-12-29.md), a second checkout's Lever build
took about 31% less processor time, and the first build into an empty cache
took about as much more as that saved. Two checkouts come out about even, so
try it only when you build three or more. To try it, install sccache, set these
in the shells you build from, and start its server before the first build:

```sh
export RUSTC_WRAPPER=sccache SCCACHE_CACHE_SIZE=10G SCCACHE_IDLE_TIMEOUT=0
sccache --start-server
```

Start the server yourself, also after a restart of the machine. Otherwise the
first build starts it, and it keeps that build's temporary directory.
`capacity.py` deletes a test run's directory when the run ends, and later builds
then fail with `Failed to create temp dir`. To mend that, run
`sccache --stop-server` and start it again. `SCCACHE_IDLE_TIMEOUT=0` keeps the
server from stopping when it is idle, and `Address in use` means it already
runs. `sccache --show-stats` shows the hits.

`RUSTC_WRAPPER` replaces a `rustc-wrapper` in your Cargo settings. Cargo's
target and intermediate folders stay private to each checkout, and the cache
drops its oldest entries at the size you set. Unset `RUSTC_WRAPPER` and run
`sccache --stop-server` to go back. The compilers run under sccache's server,
which `capacity.py` does not count as the build's memory.

Never start a checkout from a copy of another's target folder. Cargo compares
file times, so it can run the other checkout's code.

`knots --prune` and `fields --prune` rewrite a list with the rows it has that
the code still gives.

CI is [`.github/workflows/ci.yml`](../.github/workflows/ci.yml). Its jobs are
`Workflow`, `Lab scripts`, `Guardrails`, `Rust`, `Interface`, `Compositor`, `Verify`, and,
on `main` alone, `Base boots`. `CI passed` passes when the jobs a change needs
do. In `Rust`, `Lint` lints every crate and saves the build cache, `Crates` tests
every crate but Lever, and Lever's tests are shared between runners of their own.
`Crates` also checks the sandbox that CI tests downloaded harnesses in. That
check needs no Rust, so on a pull request that selects no crate but Lever and
`xtask`, whose tests run in `Guardrails`, `Crates` runs it without installing
Rust or restoring the build cache.
`Interface` starts only the legs a change needs:

| Leg | What it runs |
| --- | --- |
| `Lint` | Clippy on every app, the apps that build without GPUI, and on `main` the build cache |
| `Apps` | The tests of every app but the shell and Viewer |
| `Shell`, `Viewer` | The tests of that one app |
| `Desktop` | The saved appearance and spelling checks |

On `main`, one run after merges goes at a time. While it runs, only the newest
merge waits, and GitHub cancels the waiting run it replaces. So that no change
goes untested, `What changed` compares a run with the newest earlier commit that
a run of `main` passed on, and prints it. A run that failed or was cancelled is
not such a commit, so its changes stay in every run until one passes. When
GitHub lists no such commit, everything runs. A pass from before this rule covered
one merge alone and does not count. The weekly run and a run started
again each have a group of their own, so neither can replace the waiting one.
GitHub does not promise the order of waiting runs. If an older merge's run ever
replaces the newest one's, `CI passed` fails on it and names the run to start
again.

Every leg installs the libraries GPUI links. Only `Viewer` also installs the
PDF, picture and video tools, since no other app names them. When the code of
another app names one, `test_ci.py` fails until the legs that run that app
install it. It reads the apps' own code. A shared library that starts a tool, or
the one Viewer test `Desktop` runs, shows only in that leg's tests.

Every job uses GitHub's runners, which are free for a public repository.

Jobs that build or check CrowbarOS leave design archives and captures out of
their checkouts. The patterns are `CI_SOURCES`, which `ci.yml`, `compositor.yml`
and `harnesses.yml` each state, since a called workflow does not see its
caller's environment. A test in `Workflow` keeps the copies the same and fails
when they leave out a file a build or a test is known to read.

[`prune_builds.py`](../.github/workflows/prune_builds.py) removes the builds that CI's
own commands no longer use before `main` saves a cache.

[`Harness releases`](../.github/workflows/harnesses.yml) runs every day, apart
from CI. It tests Lever on the latest release of each harness and reports what
fails [on an issue](development/lever-harness-releases.md).

[`Void apps`](../.github/workflows/void-apps.yml) runs every week, apart from
CI. It collects the [names and icons of Void's apps](development/void-apps.md)
from their packages and publishes them as one archive. Base pins an archive and
ships it.
