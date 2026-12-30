# GPUI patches

Before running Cargo in the root workspace, run
`python3 third_party/gpui/packaging/prepare-gpui.py` from the repository root.
Base and CI run the same command.

## Our copy of GPUI

Every GPUI app of ours and the shell build on one copy of GPUI, made in
`third_party/gpui/gpui-source` by `packaging/prepare-gpui.py`. It is `gpui-pre`
0.3.15 from crates.io, the snapshot of Zed's GPUI at zed@a36d485 (November 29,
2026) that the component library our apps use, `gpui-component` 0.12.0, is
built on. It has AccessKit, so GPUI can give a window's tree.
It needs Rust 1.100, which is why Base builds the desktop with a pinned Rust
([Base's README](../../../base/README.md)).

The workspace's `[patch.crates-io]` takes five GPUI crates from the prepared copy.

| Crate | Directory | What it is |
| --- | --- | --- |
| `gpui-pre` | `gpui-source/gpui` | The framework |
| `gpui-pre-linux` | `gpui-source/gpui_linux` | The Wayland and X11 backends |
| `gpui-pre-wgpu` | `gpui-source/gpui_wgpu` | The renderer and the Linux text system |
| `gpui-base` | `gpui-source/gpui_base` | Input state and controls |
| `gpui-component` | `gpui-source/gpui_component` | Styled components including Editor's Find panel |

`gpui-pre-platform`, which picks the backend when an app starts
(`gpui_platform::application()`), is used as published.

The script downloads each crate once, checks it against its SHA-256, unpacks
them side by side, and applies the patches below in order with no fuzz.
It leaves a copy it made before from the same crates and patches as it is, so
Cargo does not rebuild GPUI, and makes a copy that differs, as one edited by
hand, again. The copy is an ignored build input. Apache-2.0 notices are kept.

The tests of the copy are in `libs/crowbar-ui/tests/`, the library every
interface takes GPUI through. `gpui_copy/source.rs` fails when the prepared
copy loses a patch. `gpui_copy/scroll_axis.rs` and `gpui_copy/clipboard.rs` compile
the patched axis and clipboard code with GPUI's real types. A test that needs
GPUI's test window, as `pointer_leave.rs` does, builds GPUI with it.

## What became of the patches the 0.2.2 copy carried

The copy before this one was the crates.io `gpui` 0.2.2 with ten patches.
Against zed@a36d485:

| 0.2.2 patch | Now |
| --- | --- |
| The layer-shell backport | Upstream (zed#35610, with output and exclusive-edge work since). Its fix for a stretched axis is not, and is carried as `layer-shell-stretch`. Its 1×1 first allocation is not needed: the renderer makes every surface at least 1×1 |
| still-frames | Upstream: the Wayland render loop asks for a frame only when one is wanted (zed#60690) |
| closed-windows | Not needed. blade is gone, and the wgpu renderer ignores a resize, a change of transparency, and a draw once it is released. A dropped window now leaves the client's list at once |
| builds-without-warnings | Upstream: the float literals say `f32`, `stacksafe` is 1.0 and optional, and `selected_text_range` is public |
| image-clipboard | Carried |
| optional-axis-source | Carried |
| emoji-families | Half upstream: an emoji face stays in the font database as a fallback (zed#65269). Asking for it by name is carried |
| path-words | Dropped. Upstream breaks lines by UAX #14 (zed#64624), which never breaks before a `/`, so `~` and `/.bashrc` stay together. A long path can break after a `/` |
| run-backgrounds | Carried |
| file-clipboard | The drag is upstream (zed#61947), as `start_external_drag`. The clipboard's several formats are carried |

## The patches

The script applies the `gpui-pre-0.3.15-<name>.patch` files in this order,
then `gpui-component-0.12.0-named-inputs.patch`. Paths start at `gpui-source`.

### optional-axis-source: pointer axes work without an optional source

Wayland permits pointer `axis` events without `axis_source` or a discrete
wheel event. GPUI started its source as Wheel and discarded continuous axes
for that source, so Fulcrum's valid Axis + Frame sequence did not scroll a
window. Viewer's distant-thumbnail check exposed the failure (#362).

Every axis now adds to that frame's continuous delta. At Frame, a discrete or
value120 delta wins when there is one; otherwise GPUI uses the continuous
pixels. Both are used up, and only one scroll event is sent. Wheel line units
and fractional high-resolution steps keep their accompanying continuous motion
from counting twice. The choice is in `gpui_linux/src/linux/wayland/axis.rs`,
which `libs/crowbar-ui/tests/gpui_copy/scroll_axis.rs` compiles.

### run-backgrounds: a run's background is as tall as its letters

GPUI fills the background of a run of text to the whole height of its line,
so code in a sentence that wrapped showed as one block: its piece on one line
touched its piece on the next. With the patch the background is as tall as the
line's letters, its ascent and descent, and has a small radius, so each line's
piece stands alone. Only the drawer's code in a sentence gives a run a
background.

### emoji-families: an emoji face asked for by name

GPUI's Linux font loader refuses a face with no Latin `m` as a primary font.
A color emoji face has none by design, so the shell's emoji picker, which asks
for Noto Color Emoji by name, got nothing. The patch lets a known emoji face
through, as GPUI's own known-emoji check names them, and keeps the guard for
other fonts. The desktop check opens the Thinking face result and asserts
colored glyph pixels.

### layer-shell-stretch: a stretched layer stays stretched

A layer surface asked for at zero width or height is stretched by the
compositor along that axis. GPUI fed the configured size back as a fixed size
whenever it set its geometry, which froze the bar at its old width after an
output mode change in our VM check. With the patch an axis asked for at zero
is asked for at zero again.

### image-clipboard: image copies offer image bytes

GPUI's Wayland backend offered only text MIME types when copying, and sent
only text. Viewer could report an image copied, but another application could
neither ask for nor receive its PNG (#362).

The clipboard now offers each image's own MIME type and sends its encoded bytes
when that type is asked for. It still offers the three text aliases for text,
joins text entries as before, and keeps clipboard metadata local to GPUI.
Mixed items offer both kinds, without duplicate types. Paths offer their
text, as GPUI does. The primary selection keeps its text behavior.
Nothing is encoded or decoded in the clipboard callback. The choice is in
`gpui_linux/src/linux/wayland/clipboard/data.rs`, which
`libs/crowbar-ui/tests/gpui_copy/clipboard.rs` compiles.

### file-clipboard: file selections on Wayland

A clipboard owner can offer several MIME representations of one selection
(`ClipboardEntry::Mime`), and a receiver can open a format of its choice and
read its stream on a worker (`App::open_clipboard_mime`).
`App::clipboard_revision` changes whenever the selection's owner or offer
does. Files uses these to exchange file URIs and cut markers with other
windows. `Window::start_external_drag` starts a native drag from the press
held now, with upstream's Wayland drag source, which builds the URI list.
Ordinary text and image reads use GPUI's own clipboard reader.

Three changes to upstream's transfers come with it. A drag offers Copy alone,
as Files' did: upstream also offers Move, which would leave the source to
remove the files once the target has them, and nothing does. Upstream keeps
one drag, so a new drag replaced the list of one whose target had not read it
yet, and an earlier drag ending ended the new one. Now each drag keeps its own
list until its source finishes. And the event loop wrote each transfer to the
receiver's pipe as the receiver handed it over, blocking or not, so a slow
receiver of a long list could hold every window; the pipe is now made
non-blocking first.

### server-decorations

Fulcrum negotiates server-side decorations with ordinary windows. On a
desktop without that protocol, GPUI draws the window controls. Shell
layers and popups never negotiate a frame. They keep their requested
decoration mode so a client shadow cannot shrink the panel or popup.

When leaving maximized mode, the compositor supplies the window’s floating
size. GPUI uses its saved size only if the compositor sends none. The saved
size can describe a tile that the window occupied before maximization.

### a11y-tree: Wayland root window bounds, disabled state, and test tree capture

Upstream GPUI leaves `a11y_update_window_bounds` as a no-op on Wayland
(zed#67304), so AccessKit's AT-SPI adapter reports invalid extents for the
window frame and Lever's bridge cannot match the window by size. The patch sets
AccessKit's root window bounds to `(0, 0, width * scale, height * scale)` on
Wayland init, resize, and scale changes; adds `.aria_disabled(bool)` to
`StatefulInteractiveElement`; and lets `TestWindow` / `VisualTestContext`
activate accessibility and read the `accesskit::TreeUpdate` GPUI produces so
our shared tree audit test can inspect any app's window in unit tests.

### a11y-scroll-clip: a node's place is the part of it that is drawn

GPUI gave each AccessKit node its element's whole layout box, even where a
scroll view, or any other ancestor that clips, cut the element off. A control
scrolled partly out of view reported a centre outside what was drawn, so a
click there missed it or landed on the chrome beside it, and a control
scrolled wholly out of view was still reported as showing (#646).

With the patch a node's bounds are its box clipped to the content mask its
ancestors set, and the place an assistive technology's Click goes to is the
centre of that clipped box. A node wholly outside the mask is marked hidden,
so AccessKit leaves it and what is in it out of AT-SPI, and Lever leaves out
what is not showing. AccessKit still shows a hidden node that has focus, so a
hidden node has no bounds at all, rather than a box at the scroll view's edge,
and a Click on it does nothing rather than land beside it. A box with no area
is never hidden, as what overflows it may still be drawn.

Upstream tracks the hidden half as zed#66730; nothing upstream clips the
bounds yet. `TestWindow` and `VisualTestContext` gain `simulate_a11y_action`,
so `crowbar-ui`'s `tree_check` tests can send a Click as AT-SPI's DoAction
does.

### pointer-leave: nothing is hovered once the pointer leaves a window

When the pointer leaves a window, Wayland says `wl_pointer.leave` and GPUI
gives the window a `MouseExited`. GPUI kept the pointer's last position and
went on hit testing at it, so the element under that spot stayed hovered. An
`on_hover` that `MouseExited` turned off was turned on again the next frame,
and a tooltip, which did not listen for `MouseExited` at all, stayed until the
pointer came back to the window (#615). A mouse is seldom on an element as it
leaves, since it moves across the window first; an absolute pointer, as a
VM's tablet, can jump straight from the element to another window.

With the patch the window keeps that the pointer left, until the next event
that places it, and nothing is under it meanwhile. A drag of files that
leaves the window counts as the pointer leaving; one that ends, or a change
of pressure, places nothing. The window draws again, so hover styles go, and
a tooltip goes, or is not shown if it was waiting to show.
When a file drag enters, moves over or lands in a window it places the
pointer too. That lets a person type a draft name in Theme Studio, then
drop a picture from Files without moving the mouse in the editor first.
`libs/crowbar-ui/tests/pointer_leave.rs` drives it through GPUI's test window.

### layer-shell-map: a layer window can unmap and map again without recreating its surface

GPUI's Wayland layer-shell windows had no hide operation, so closing and
reopening the shell's launcher destroyed and recreated the Wayland surface,
the GPU swapchain, and the window's glyph and icon atlases on every open (#759).

With the patch `Window::set_layer_mapped(bool)` and `Window::is_layer_mapped()`
unmap a layer-shell window by setting keyboard interactivity to `None`,
clearing any pending frame callback or remap sync, attaching a null buffer,
resetting the frame loop to `Unconfigured`, and committing (preventing any
configure resize, draw, or frame scheduling while unmapped). Mapping it again
re-applies its configured size, anchor, keyboard interactivity, margin,
exclusive zone, and exclusive edge, pipelines a `wl_display.sync` barrier right
before the initial commit so stale pre-remap configures are ignored until the
compositor processes the remap, and matches `wl_callback::Done` by callback ID
so a stale pre-unmap frame callback cannot clobber the post-remap callback.
`TestWindow` tracks `layer_mapped` so shell tests can assert the mapped state
directly.

### display-size

`PlatformDisplay::physical_size` gives the current mode in device pixels
when the platform reports it. Wayland supplies the size in `wl_output.mode`
and the transform in `wl_output.geometry`. Quarter turns, including flipped
ones, exchange width and height. This keeps the exact extent even when
`wl_output.scale` rounds up or a fractional scale rounds a layer's logical
size. A change to the extent reaches `App::observe_displays` even if the
logical bounds stay the same.
The logical display bounds also follow the oriented width and height.

GPUI's test windows honor `WindowOptions::display_id`. The
[shell tests](../../../apps/shell/src/chrome/background/tests.rs) vary
bounds and mode independently with
`TestAppContext::simulate_display_geometry_change` and count requests to
draw with `TestAppContext::frame_wake_count`.

### layer-pixels

`Window::set_layer_pixel_size` requests an exact backing size for a
decorative layer covering one Wayland output. The shell sets it on
wallpaper layers at creation and on mode changes. GPUI sizes the drawing
surface in device pixels and derives its layout viewport from that size
and the scale. The window bounds and Wayland viewport destination keep
their configured logical dimensions, including at fractional scale.

The request needs layer shell, viewporter, fractional scaling, a version
6 or newer surface and a size within the GPU's texture limit. On older
surfaces or without fractional scaling, GPUI can set an integer buffer
scale that requires the dimensions to be multiples of that scale. Passing
`None` restores normal sizing. A false result tells the shell to keep the
ordinary picture. Other windows retain their default sizing.

### wayland-parent

`Window::set_wayland_parent` lets a dialog import an exported toplevel
from another process through `xdg-foreign` v2. Files uses the handle from
the file chooser portal. Its lifetime is tied to the dialog. A destroyed
export requests window closure, including when the handle has already
expired. The call returns false on platforms without an importer, on
surfaces without a toplevel and when an import is already in place.

### app-tree

GPUI binds [`crowbar_app_tree_v1`](../../../compositor/protocols/crowbar-app-tree-v1.xml)
on the window's Wayland connection (#544). The Linux backend generates its
client from that XML with `wayland-scanner`. A toplevel activates AccessKit
on its first frame without waiting for the bus. Other surfaces, windows
beyond the connection's limit and desktops without the protocol use the
usual `accesskit_unix` adapter. A connection can send trees directly for
32 surfaces. A window beyond that limit can share a title with one of
those windows in the same process. If the bus has fewer windows with
that title than Fulcrum sees, Lever refuses the read to avoid giving
the Agent a different window's controls.

Each GPUI frame gives a full `TreeUpdate` and the names of commands
available on its focused dispatch path or through app listeners. Looking
up those names neither constructs nor runs an action. The adapter keeps
only the latest undrawn frame. The renderer calls it after a successful
render, immediately before `present` commits the surface. On a skipped
draw no tree requests leave the app. If presentation itself fails after
the callback, the renderer gives no result and the staged changes can
wait for a later commit.

The adapter maps AccessKit IDs to stable nonzero wire IDs, clips controls
to the window in logical coordinates, omits hidden subtrees and password
values, and limits the tree in breadth-first order. Text runs stay out
of the control tree. For an explicit value the adapter sends the first
2,048 bytes, ending at a character boundary. Scrolling a document leaves
that prefix unchanged. A field or document without a value can supply
up to 2,048 bytes from its direct text runs. The adapter skips hidden
runs and runs with bounds outside the window. It sends only changes
since the last presentation, removing and shrinking nodes before growing
others to stay within the bounds throughout.

When updating GPUI, check that `end_frame` still supplies a full tree and
that no surface commit can intervene between the callback and presentation.
[The adapter tests](../../../libs/crowbar-ui/tests/gpui_copy/app_tree.rs)
read the requests from a socket pair, check skipped frames, limits and the
bus fallback, and render a test window whose controls and commands change.
The [compositor check](../../../lab/void/README.md) reads Calculator after
an input op waits for its frame.

### tree-acts

Version 2 of the app tree protocol lets GPUI offer a presented tree for
acts (#1675). Each change has a fresh stamp. GPUI redraws a dirty window
before the Wayland adapter resolves the request. A hover repaint can leave
the controls unchanged. A changed tree, size or scale, a different surface
or stamp, or a blocked or removed window refuses the act. GPUI builds a
named command without arguments and checks it on the current dispatch
path or among the app listeners. A control act
goes to the original AccessKit node through GPUI's accessibility dispatch.
For a button with an ordinary click listener, GPUI calls that listener
directly. Another element covering its center cannot receive the click.

Keep the callback synchronous so the answer goes with the dispatch. The
[adapter tests](../../../libs/crowbar-ui/tests/gpui_copy/app_tree.rs)
check the version 2 wire against Fulcrum's fixtures and dispatch a command
and a button in a rendered window. The compositor check exercises both
in Calculator.

### layer-margin

A layer's margins were fixed when its window opened, so the shell could not
move one. `Window::set_layer_margin` sets them on an open layer and commits,
and the shell moves the camera's bubble with it. `Window::layer_margin` gives
those set last. `TestWindow` keeps them, so the shell's tests can assert where
a layer is.

### presentations

GPUI builds a scene that it may not present: the first of a new window, or any
while the GPU is recovering. `Window::presentations` counts those the renderer
gave to the compositor. The shell says that the sign of the camera is up, and
that a picture of it was seen, only once the scene that holds it was counted.
`VisualTestContext::simulate_presentation` runs one turn of a test window's
frame loop, which nothing else does in a test.

### protocol-error: an app whose connection has ended exits

A compositor ends the connection of a client that breaks a protocol's rules.
`wayland-client` reports that to GPUI's event loop as no events, and the closed
socket stays readable, so the loop turned without end: the program held a core,
wrote the same error to its log each turn, and never exited. The desktop was
left with no bar, dock or drawer, because runit restarts only a shell that
exits. The event loop now ends with the error, so the program does too. `gpui_linux/src/linux/wayland/dispatch.rs` holds the
check, which `libs/crowbar-ui/tests/gpui_copy/protocol_error.rs` compiles.

### fonts-again: a face given again takes the place of the one before it

`TextSystem::add_fonts` kept every face it was ever given, and drew the first
one of a family and weight. A font whose files changed while a program ran was
drawn as it was before until the program started again. A face of the same
family, style, weight and stretch now replaces the earlier one. The test in
`libs/crowbar-ui/src/typography/tests.rs` gives a font twice and measures it.

### portal-keyring

`gpui-base` and `gpui-pre-linux` share the `ashpd` 0.14 portal client with
the `oo7` 0.7 keyring client. Both use `zbus` 6. This keeps `cipher` 0.4
and `inout` 0.1 out of the dependency tree. GPUI passes
`InhibitFlags::SUSPEND` directly to prevent sleep. The power profile
proxies report invalid names and paths through `build()`.

### layer-keyboard

A layer's keyboard interactivity was fixed when its window opened, so the lock
screen could not take the keyboard to another display.
`Window::set_layer_keyboard_interactivity` changes it on an open layer and
commits, and an unmapped layer has it once it maps again.
`Window::layer_keyboard_interactivity` gives the one set last. `TestWindow`
keeps it, so the shell's tests can assert which lock surface asks for the
keyboard.

### window-cursor

`Window::set_cursor_hidden` keeps the pointer hidden over a Wayland window
until that window asks for it back. Only the window under the pointer can
change the cursor. Entering a hidden window clears the previous cursor shape.
Mapping a window or refreshing focus at the same coordinates leaves the
pointer still. Crossing between two live hidden windows counts as motion
even when the compositor sends only Leave and Enter. Button presses and
motion still reach the window. The lock screen uses this
on every display, so the pointer can stay hidden during keyboard-only
reveal and come back with the card even when the mouse stays still.
`Window::cursor_hidden` reports that choice on Wayland and in tests.

### key-composition

`Window::reset_key_composition` clears the focused Wayland window's pending
XKB sequence and pre-edit text, just as leaving the window does. The shell
calls it as the sign-in card appears, so a dead key used to wake the card
cannot accent the first letter of the password. Dead keys typed while the
card is visible still compose normally.

### modifier-press

`Window::on_modifier_press` lets the lock screen hear a Wayland modifier
press without treating a focus report or a key release as a press. Num Lock
can leave GPUI's modifier state unchanged, and Caps Lock can turn off on
release. Only the press wakes the card. The usual modifier reports still
drive the Caps Lock indicator.

### clipboard-sources

A person and several Agent threads can each have a copy from the same
Wayland connection. Each clipboard or primary selection source carries a
fresh random MIME marker. Fulcrum offers the marker only to the connection
that created it. It begins with `application/x-gpui-`, followed by the
connection and source IDs, each 32 lowercase hexadecimal digits, with a
hyphen between them. GPUI uses that marker to find the original item when
Wayland asks it to send a format or offers the item back to the app.
A local offer must match the source's formats. Cancelling a source releases
its item. A connection can hold 128 live sources of each kind, enough for
the person, all 64 threads and pending replacements. At the limit GPUI
refuses a new copy until a source is cancelled.

`App::write_to_clipboard_with_local_data` keeps app state alongside the
source. Only `App::local_clipboard_data` on that source's own offer can
retrieve it. Files uses it to track which cuts have been used or dismissed,
even when two cuts contain the same files. For its own cuts, Files takes
the paths and file identities from the current source's local state.
For cuts from another Files client, it reads them from the offered bytes.
`App::refresh_on_clipboard_change` keeps the cut marks and an open Paste
menu current when the offer changes.

For a write that will finish later, call `App::clipboard_writer` during
the input and use its writer once the bytes are ready. Files uses this
writer to clear a completed cut if the clipboard revision still matches.
The writer keeps the initiating Wayland serial and a weak reference
to the connection. The writer reports whether it submitted the request.
Only the compositor knows whether it accepted it.

The [clipboard tests](../../../libs/crowbar-ui/tests/gpui_copy/clipboard.rs)
use socket pairs for delayed sends, restored offers and cancellation.
They also check a delayed write across a change of input.

### named-inputs

The input state in `gpui-base` publishes its disabled flag on the node
that carries the text and receives focus. [Monitor](../../../apps/monitor/src/tree_tests.rs)
checks that the search field becomes disabled while Force Quit is open.

The `aria_label` builder on `TextView` names the document node that carries
the rendered text runs. Editor uses it for Markdown preview.

The Find panel belongs to `gpui-component`. It supplies the names of its
fields, buttons and match count at the point where it builds them.
[Editor](../../../apps/editor/src/tree_tests.rs) exercises the panel with
keyboard and pointer input, including replacement and no matches.
