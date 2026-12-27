# How an appearance reaches the desktop

[Appearance](README.md) · [Architecture guide](../architecture.md#patterns-to-follow) · [Theme format](theme-spec.md)

## The model

There are two things, and each has one owner.

- **The library** holds every theme the person can use. A theme is one
  design in one tone, dark or light: a palette, credits and wallpapers.
- **The desktop** is one record: a copy of the applied theme, its wallpaper,
  the person's preferences and the lock screen's own wallpaper, if it has one.
  It holds the desktop before the last change too, for Undo.

Editing changes the library and never the desktop. Applying copies a theme
from the library to the desktop and never changes the library. A theme that
was edited, updated or deleted since it was applied leaves the desktop as
it is, and `theme_changed` says so.

```text
theme edit ──► library ──► theme apply ──► desktop ──► shell, apps, Fulcrum,
                                             │         portal, Foot, Ghostty, GTK
appearance set ──────────────────────────────┤
appearance undo ─────────────────────────────┘
```

[`crowbar-theme`](../../libs/crowbar-theme/README.md) owns the files of
both. [`crowbar-actions`](../../libs/crowbar-actions/README.md#the-saved-desktop)
owns the operations. Studio Settings, Theme Studio, Viewer, Files, the
launcher, the `crowbar` command and the Agent all call the same ones.

## Pinned wallpapers

Any wallpaper can be pinned: a picture of a theme or of the person, a solid
color, a gradient or the built-in artwork. The theme's background stays
recorded underneath the pin, and so does the theme the wallpaper came from.
A theme change or a preview without an explicit background keeps the
wallpaper. An automatic cycle cannot release the pin.

A [personal picture](../../libs/crowbar-actions/src/appearance/pictures.rs)
from another app saves normalized pixels without a source path and starts
pinned. Unverified pixels have the same protection.

The record remembers the last background chosen for each of up to 128
themes by filename. A returning theme uses that file if it still lists it.
Follow theme wallpaper checks the pinned wallpaper and applied theme before
it saves. The person's [other wallpapers](#wallpapers) are read from their
folder each time. A built-in wallpaper must decode from the same asset the shell
draws. Missing or damaged artwork leaves the pin in place.

## The lock screen's wallpaper

The [lock screen](../../libs/crowbar-theme/README.md#lock-screen) follows the
desktop's wallpaper and its adjustments, or has its own. Its own is saved like a
pinned one, with its own Fit, Dim and Tint, and no change of the desktop reaches
it. The launcher sends its header and pixels beside the desktop's, also before
anyone has unlocked. Its layout is a preference. Undo returns both with the
desktop they were saved with. A damaged picture falls back to the desktop's
wallpaper, because nothing about a picture may keep a person from unlocking.

The [actions](../../libs/crowbar-actions/README.md#lock-screen) change it apart
from the desktop's. An app that replaces or releases it checks that it is still
the one the person saw.

## Wallpaper on each display

The [shell](../../apps/shell/src/chrome/background.rs) opens one background
layer per connected display. The layers share the selected artwork.
The launcher sends one set of bounded pixels for a custom wallpaper.

Each layer targets the display ID on the current Wayland connection.
Fulcrum stretches the layer to the whole output in logical units. For
artwork at native resolution the shell keeps the oriented mode size in
device pixels from [GPUI](../../third_party/gpui/patches/README.md#display-size).
For example, at 150% a 2560-pixel output spans 1707 logical units. Scaling
that rounded width back would give 2561 pixels. Moving a display leaves
the target size alone. Reconnecting it creates a new layer.

The launcher identifies an original only when the theme the picture belongs
to, applied or not, resolves to
the system collection and the bundled revision, selected file, dimensions
and normalized pixels agree. It sends the theme ID, family and filename
with the bounded picture. The catalog separately reports the family
supplying the active artwork, and the one supplying the lock screen's own.
The person's edit of a theme
removes that family even when the picture revision stays the same. Theme packages contain
data only.

The shell shows those pixels immediately. Its [worker](../../apps/shell/src/wallpaper/native.rs)
draws [supported originals](../../libs/crowbar-theme/src/procedural/mod.rs)
at the oriented physical size. Equal sizes share a frame. Each full-output
layer can request an [exact backing size](../../third_party/gpui/patches/README.md#layer-pixels)
and keep its logical Wayland destination. Native pixels stay in the shell
account and never cross the launcher's photo transfer.

The shell cancels obsolete work and checks the selection and dimensions
again before showing a result. The
[resource limits and cache](../../apps/shell/README.md#native-wallpapers)
bound the cost of extra displays and failed draws.

## Ownership

| Owner | Responsibility |
| --- | --- |
| `crowbar-theme` | Own the library, the saved desktop, preference types, file names, theme validation, readable display colors and config renderers. Keep GPUI and Wayland out |
| `crowbar-actions` | Implement each named change, coordinate conflicts, trials, recovery and app integration. Provide typed queries and notifications |
| `crowbar-ui` | Map a resolved snapshot to native controls, typography and component themes. Subscribe once per client and redraw affected surfaces |
| Studio Settings, Theme Studio, Viewer and other apps | Call actions, display results and errors, and hold in memory what is not saved yet. No competing writers |
| Launcher service | Serve the shell on behalf of the person's account. Send bounded metadata and decoded pixels with no personal paths. Coordinate desktop trials through the same actions |
| Shell | Draw and inspect shell surfaces, including the Agent drawer. Ask the launcher service for personal state. Forward validated frame and cursor choices to Fulcrum |
| Fulcrum | Own frame rendering, system cursors, effects support and the recovery gesture. Choose a fixed system palette for each ask from the canvas tone. Keep the mark, input and confirm gesture outside theme control |
| Portal and app integrations | Project committed state into supported preferences and generated files. Report reload limits |
| Lever | Discover the action catalog through `crowbar describe` as usual. No theme library dependency or separate theme implementation |

Use existing services and the [action layer](../architecture.md#the-action-layer).
No separate appearance daemon runs. Share typed messages within the
root workspace through `crowbar-protocol`. Keep the shell away from personal
paths, including font and icon locations. Use bounded, validated asset
transfers where those processes need artwork. Run decoding, rendering of
thumbnails, filesystem work and downloads off the event loops. Galleries in
the person's apps take their pictures from one
[thumbnail cache](../../libs/crowbar-actions/README.md#small-pictures).

## Which value wins

Nothing is resolved per theme. Colors and wallpapers come from the applied
theme. Every other choice is the person's and holds for all themes.

| What | Comes from |
| --- | --- |
| Colors and tone | The applied theme |
| Wallpaper | One the person keeps, else a solid color or gradient, else a picture chosen since the theme was applied, else the background chosen for the theme, else built-in artwork |
| Fit, dim and tint of the wallpaper | The person's choice, for every wallpaper |
| Style, density, corners, window borders, bar and dock size | The person's preferences. **By style** and **By density** follow the first two. The shadow belongs to the style |
| Fonts, text size, icons, cursor | The person's preferences |
| Lock screen | The person's layout. Its own wallpaper with its own fit, dim and tint, else the desktop's |
| Reduced motion | The person's preference. A theme cannot turn motion back on |
| Protected asks | Fulcrum. It takes only the canvas tone |

[Display colors](../../libs/crowbar-theme/src/accessibility.rs) follow the
same rule for the saved desktop, a switcher tile and a live trial. Check
ink on the canvas, both surfaces and their tinted rows. Repair individual
roles where possible. If the design has no readable ink or its backgrounds
cannot support a common foreground, use the embedded Nullkeel palette for
its tone. Keep the author's colors in the library and the record.

High contrast is a pair of themes,
[High Contrast Dark and Light](nullkeel.md#high-contrast). Programs
recognize the palette, whichever theme carries it, and then draw opaque
materials, a two-pixel frame edge and no shadow, and skip transitions.
Reduced motion skips transitions with any theme.

A font or icon pack that is missing falls back for display. The
saved choice stays, so it returns with the font or the pack. The [client](../../libs/crowbar-ui/src/typography.rs)
checks local faces and metrics before it draws a family. The shell keeps
font settings out of the frame protocol, and protected prompts retain
their own typography.

[The shared icon catalog](../../libs/crowbar-ui/assets/icons/README.md)
supplies each native symbol in three treatments. Apps choose a symbol by
purpose and the palette supplies its drawing and ink. The shell sends a
treatment to Fulcrum when the connection advertises support. Other apps
show their own artwork, or that of an [icon pack](#fonts-and-icon-packs) in
the launcher, dock and window switcher. The Agent retains its mark. The preview renderer
and Fulcrum share the same [cursor drawings and click points](../../libs/crowbar-ui/assets/cursors/README.md).
App-supplied cursor images stay under app control. The lock screen and
an ask that owns the pointer use a fixed system cursor.

The shell caches Fulcrum's [frame capabilities](../../compositor/tests/fixtures/shell-control/README.md#window-frames)
for the connection. After a timeout it asks again on the next frame
update. It resolves the saved style against those capabilities and sends
colors, measurements and any supported icon and cursor choices in one
request. A fallback never changes the saved choices. Fulcrum owns the
titlebar height, resize targets and tile bounds.

## Fonts and icon packs

A font choice is the name of any installed family, held as text that no
settings file can misread. [`crowbar_actions::packs`](../../libs/crowbar-actions/src/packs/mod.rs)
asks Fontconfig what is installed, off the window's thread, and tells
monospace families from the rest. A program loads only the two it shows.

One save carries the choice everywhere. CrowbarOS apps follow the record and
read the font as the person. The shell follows it too, and gets the font's
files from the launcher service, [checked on both sides](../architecture.md#who-a-program-is),
since its account cannot read the person's folders. Both look again when a
font folder changes. The portal and GSettings carry it to GTK. A Fontconfig file of
ours puts it first for sans-serif and monospace. Foot and a linked Ghostty
get the monospace font. Each of these files is ours alone, known by its
[receipt](../../libs/crowbar-theme/README.md#application-settings), and a font
the person names in their own files, or in files those include, wins there.
GSettings holds no font until the person chooses one, and gets back what was
there when the choice goes.

A few fonts and app icon packs can be installed for the person without
root. The catalog is code: a fixed release, its address, size, SHA-256
digest and license for each. Only an explicit install reaches the network,
through the [one reader of `curl`](../architecture.md). The bytes are checked
before `tar` or `unzip` sees them, only the files the catalog names are
kept, each within a bound, and the folder is moved into place once it is
whole. Nothing downloaded is run. A receipt in the folder names each file with its
digest, and [only those files](../../libs/crowbar-actions/README.md#fonts) are
ever removed.

An icon pack is a freedesktop icon theme. The launcher service reads it as
the person and hands the shell bounded pixels, as it does with every icon.
A pack changes how apps look from the outside. It is never set as the icon
theme of GTK.

## Storage and first save

The person's CrowbarOS configuration directory, `~/.config/crowbaros`,
holds everything.

| Place | Holds |
| --- | --- |
| `appearance/active.json` | [The desktop](../../libs/crowbar-theme/README.md#saved-revisions): schema version 5, its revision, the desktop before it, the last background for each theme and the themes applied last |
| `appearance/wallpaper-<sha256>.rgba` | The pixels a desktop in the record names |
| `themes/<id>/` | [A theme](../../libs/crowbar-theme/README.md#the-theme-library) the person made, or their edit of a shipped or installed one with that ID |
| `themes/library.json` | Favorite and hidden theme IDs |
| `theme-releases/`, `theme-downloads/` | [Installed releases](#installed-releases) and downloads |
| `appearance.lock` | The lock every writer of these takes |

An account without a record reads the embedded defaults as revision zero:
Nullkeel Dark, Signal Feather and reduced motion on. Starting the desktop,
opening a theme and asking for the active theme write nothing. A record with
an older schema version counts as nothing saved. One that is newer or
damaged blocks saves until [recovery](#apply-preview-and-recovery).

1. One writer holds `appearance.lock` across the edit. It reads the record
   and checks what the caller expected of it.
2. Write any new picture under its SHA-256 digest and verify it.
3. Publish the record by atomically replacing `active.json`. Readers take no
   lock. They see one complete desktop across a restart or interrupted save.
4. Remove pictures that neither this record nor the one before it names.

A theme is saved the same way. New pictures go in first, then `theme.json`
replaces the old one, then pictures it no longer lists are removed. A new
theme arrives as one folder with one rename. A theme's version, sixteen
hexadecimal digits over its contents, changes with every edit. A writer
that read an older version is refused and keeps its edits.

The [revision](../../libs/crowbar-theme/tests/revisions.rs) and
[Undo](../../libs/crowbar-theme/tests/undo.rs) tests cover the first save,
interruptions, concurrent readers and writers, restarts and damaged files.

## Apply, preview and recovery

**Apply.** One operation, [`apply`](../../libs/crowbar-actions/src/appearance/change.rs),
takes a theme, a wallpaper, preferences, the lock screen's wallpaper or any
of them together. It decodes and checks pictures first, takes the lock, checks that the theme and its
files are still the ones it read, merges the change into the latest desktop
and saves one revision. Two callers changing different settings both
succeed. One that must not act on a desktop the person has not seen passes
the revision it read, and is refused if another was saved since. A change
that leaves the desktop as it was saves nothing.

**Notify.** The [store watcher](../../libs/crowbar-theme/src/store/watch.rs)
subscribes before the first read. It follows the first save when the
configuration directory is absent, rearms after a directory moves and
requests a fresh snapshot after overflow. The [shared worker](../../libs/crowbar-fs/src/dir_watcher/snapshot.rs)
waits without an idle timer and groups changes over 60 ms. The
[native UI](../../libs/crowbar-ui/src/theme.rs) keeps the latest pending
choice for the app's views. A separate channel on the same subscription
reports saved picture changes even while a preview supplies the colors.
The portal announces changes to the color scheme and contrast
independently.

Studio Settings subscribes to the desktop and the library before it loads
its gallery. A single pending snapshot carries the latest update. A person
browsing other themes keeps the keyboard on the same theme when something else
changes, even if themes come or go. A choice there is one [change](#storage-and-first-save), written in
the background as soon as it is made. The window shows it at once, sends one
write at a time and keeps only the newest choice waiting behind it. A refused
write returns the window to the saved desktop and keeps the choices that do not
depend on it. A change of the wallpaper or of Keep across theme changes, also
together with a theme, names the revision it was chosen on, so it never
replaces a wallpaper the person has not seen. A theme alone, the fit, dim and
tint, or a preference merges with what another program saved.

The [shell](../../apps/shell/src/theme_catalog.rs) subscribes to
`watch_appearance` on the existing launcher socket. Each notification
fits in 192 bytes. The sequence advances on catalog edits even at the
same appearance revision. A notification also tells when an icon pack came or
went, and the shell then reads the icons of its apps again. It asks for its fonts again when a font did. On subscription, a change, a gap or reconnect,
the shell asks for one path-free `appearance` snapshot within 512 KiB.
A separate transfer carries the bounded pixels for the observed picture
revision. The shell watches for changes while reading the binary record
and closes an obsolete transfer before reading the next snapshot.
Dismissing a preview also closes its transfer without waiting for a notice.
Duplicate notices and older revisions cannot redraw a newer choice.
The [launcher contract](../../base/launcher/README.md#what-it-serves-the-shell)
describes the limits and the behavior on damage. During a trial the
snapshot gives the committed revision alongside the temporary sequence,
effective palette and picture. A native app subscribes separately to
the saved choice and to the current trial palette. A failed read keeps
the last verified native palette. The shell can
discard a trial on a newer notification even if the saved revision in
that notification is stale.

The [wallpaper layers](../../apps/shell/src/chrome/background.rs) share a
240 ms clock for a settled picture change. The shell installs every role
of the new palette together. Each participating output holds its old
picture over the new one at decreasing opacity. A deadline releases the
old frames even without a redraw. Native painting resumes within the
existing frame budget. A newer choice retires the outgoing frames.
Rapid browsing, reduced motion, high contrast, trial cancellation, the
shell recovery shortcut, lock, compositor disconnection and outputs without
an exact backing size skip the fade. The shell checks
opacity once per decoded wallpaper from the launcher. If any outgoing pixel is translucent
or transparent, the shell switches directly to the new picture.

A second rapid key press stops any fade in progress, even when it
returns to the live tile. While the next choice waits to start, the live
preview can still arrive without motion. A later trial from another app
can fade normally.

The launcher can announce a switcher preview before its reply reaches
the shell. It marks that snapshot with `requires_receipt`. The shell
waits for the matching [receipt](../../apps/shell/src/theme_catalog/previews.rs)
before downloading the wallpaper or writing frame colors and style.
If the notice came first, the receipt triggers a fresh read through the watch's lock
report. A refused replacement leaves the displayed preview available.
A rapid reversal can reuse a live receipt until the next request is on
the wire. After that the switcher requests a fresh preview.

The shell tracks the highest retired trial sequence on each subscription.
Publication or acceptance of a replacement retires earlier sequences.
Dismissal and the deadline for an unseen picture retire the receipt
without waiting for a draw. The wallpaper worker, frame writer and shell
reject retired updates, including pictures already in the queue. When
the switcher cancels an installed preview, the shell restores the latest
committed desktop it has for that revision or a newer one. A missing
save uses the same protected fallback as a lost subscription. The counter
resets on disconnect, before the wait to reconnect. A fresh launcher can
reuse a sequence even when a previous request is still finishing.
A preview worker checks the subscription before opening the socket and
again after connecting, before sending the request.

Keep holds the receipt and owner connection until the
launcher answers. Success leaves the installed choice in place until
the save arrives through the watch. A warning about an
application does not undo the save. If the request fails, an open
switcher retains its live preview. A closed one releases it and
restores the saved desktop.

Each layer records the image it rendered. Only a matching image can fade
out on that layer. A layer checks the receipt again when it draws. If a
replacement retired an installed preview, the layer can keep the exact
image it already drew while the replacement loads. A layer that never
drew the preview uses the committed wallpaper. Neither a late native
frame nor a built-in image completing its decode can introduce a retired
picture. The layer releases its temporary image when the selection arrives.

Built-in pictures load through GPUI. A fade requires both images to be
ready and holds the decoded outgoing image for its duration.

**Preview.** The [launcher](../../base/launcher/README.md#desktop-previews)
keeps one temporary overlay per desktop. It verifies the caller, reserves
a sequence before decoding, and holds the [selected design and pixels](../../libs/crowbar-actions/src/appearance/trials/theme.rs)
in memory with their base revision. Two choices can be prepared at once
so a new selection can overtake a canceled decode. Only the newest pending
choice can replace the displayed one. If staging fails, the last good preview stays
until canceled or expired. A person can interrupt an unattended trial.
A different client cannot take over a personal trial.

A terminal or Agent thread gets up to 30 seconds. A connected editor
gets up to two minutes and loses its preview on disconnect. Locking,
losing the shell's subscription, a reset or restarting the launcher ends
all trials. So does saving another theme or wallpaper, because the trial
would no longer show what the person would get. A change to another
preference, such as text size, shows in the trial and leaves it running.
Cancel reveals the latest saved desktop. A preview and its cancellation
leave the record, portal settings and external app files untouched.

[`theme apply ID --trial TRIAL_ID`](../../libs/crowbar-actions/README.md#desktop-previews)
checks ownership and the current preview, then rechecks the theme and
the picture under the writer lock. It commits the staged choice once. A
stale ID fails even if the same theme has been previewed again.

The [Quick Theme Switcher](../../apps/shell/README.md#quick-theme-switcher)
browses with a connected shell trial. A separate guide supplies private
favorites, recent ranks and remembered backgrounds. The launcher checks
the design fingerprint, saved revision and any reviewed thumbnail digest
before displaying a choice. The shell waits for the matching trial
sequence before enabling Keep. Enter commits that receipt. Escape or
dismissal closes the connection. A wallpaper of the applied theme can be
previewed and kept without applying its palette again. **Customize** ends
the trial and opens the theme in Theme Studio.

**Live edits.** Theme Studio sends an in-memory
[edit](../../libs/crowbar-actions/src/appearance/trials/live.rs) on
the person's existing preview connection: a palette and optional
wallpaper pixels, with no path. One worker per editor prepares
the latest request. Replacing an edit interrupts a pending transfer. The
same connected editor can reuse its last wallpaper by revision. The
launcher checks the base revision before it shows an edit. A pinned wallpaper
stays in place while a theme is edited. An edit receipt cannot publish a
revision. The normal Save or Apply action does, under the writer lock.
Expiry and disconnection leave the editor's unsaved work available.

**Project.** After publication, verify the active revision and write
[managed files](../../libs/crowbar-theme/README.md#application-settings)
for Foot, Ghostty, GTK 3 and GTK 4 under the same lock. Preserve unrelated
configuration. Release the lock before asking an existing Ghostty instance
on the person's session bus to reload. Report writes, reload failures and
restart needs per app. A failed update leaves the desktop committed.
At session start and on [`appearance sync`](../../libs/crowbar-actions/README.md#retrying-application-settings),
use the latest revision under the lock. A retry publishes no revision.

**Undo.** The record holds the desktop before the last change. Undo saves
it as a new revision and keeps the one it replaces, so a second Undo brings
the change back. It covers every way the desktop changes: a person, an
Agent, a wallpaper, a preference or a reset. It never touches the library.
Undo restores how the desktop looked even if the theme was edited or
deleted since. It verifies the picture first and refuses if it is missing
or damaged. The record says whether an Agent thread made the last change.

**Recovery.** Fulcrum handles a physical Super+Ctrl+Shift+R while
unlocked and outside a live ask. It restores Fulcrum's default frame and colors before
sending the shell [`reset_appearance`](../../compositor/tests/fixtures/shell-control/reset_appearance.event.json).
The shell switches to the embedded appearance immediately, then asks the
launcher to reset the account. A reset retires outstanding snapshot
requests and pictures. The shell records each revision before loading
its artwork and tracks notifications while a reset is pending. After any
outstanding frame command, the shell sends the embedded colors and
style before waiting for the launcher. If Fulcrum refuses the update
and its color-only fallback, the shell retries once.

The launcher says whether the applied theme is in the library. The
switcher marks it and offers its background controls only then. A pin
replaces these controls with Follow theme wallpaper. That request names
the saved appearance revision, active theme ID and displayed pixel
revision, if there are pixels. A newer picture or a different theme survives a stale request.

When a reset fails, the launcher reports the saved revision it can
verify at refusal. The shell keeps the embedded appearance through that
revision. If the launcher is unreachable or cannot verify the record,
the shell uses the latest revision it has observed when recovery ends.
The worker includes notices waiting in the watch socket and its reader,
taking the same lock as the appearance worker. Neither worker holds that
lock during snapshot or picture transfers.

An old snapshot request can read a subsequent save. The shell discards
that reply without extending the range of rejected revisions. After
recovery the shell reports the current lock state again. Each report
prompts a fresh notice, so the shell can pick up a newer save or a reset
whose notice arrived before the reply.

[`crowbar appearance reset`](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
calls the action directly and works without a GUI. A reset saves a fresh
revision with the default preferences, keeps reduced motion and pauses
automatic changes. The record's `last_reset` is zero until recovery. It
survives further saves and Undo. The launcher drops older trials, even if
the visible design is unchanged. The library stays as it is.

A reset works whatever state the record is in. One that could be read
becomes the desktop to Undo to. One that is damaged or newer is set aside
as `active.unreadable.json`, in place of an earlier one.

## The library

`ThemeStore::library` lists each theme once by its ID with its origin,
`shipped`, `installed` or `personal`, and whether the person changed or hid
it. System themes and the embedded fallbacks come first, then
[installed releases](#installed-releases), then the person's folder. A
folder with the ID of a shipped or installed theme is the person's edit of
it and stands in for the original, which stays untouched beneath.

[Theme Studio](../../apps/theme-studio/README.md) and the
[theme actions](../../libs/crowbar-actions/README.md#make-and-edit-themes)
share these operations in [`appearance::library`](../../libs/crowbar-actions/src/appearance/library/mod.rs).

| Operation | Result |
| --- | --- |
| Open | A working copy in memory with its colors, pictures and version. Nothing is written. Its pictures come from the [thumbnail cache](../../libs/crowbar-actions/README.md#small-pictures) |
| Save | A new theme under a free ID, or the edit of an opened one at the version that was read |
| Save and apply | The same save, then one desktop revision. If the desktop refuses, the theme stays saved |
| Go back | An earlier state of the open copy over the version saved last, so Undo reaches past a save |
| Duplicate, counterpart | An unsaved copy, or the same hues in the opposite tone |
| Reset | Removes the edit of a shipped or installed theme and uncovers the original |
| Delete | Removes a personal theme. Hides a shipped or installed one and removes its edit |
| Restore | Lists a hidden theme again |

Deleting the applied theme moves the desktop to embedded Nullkeel in the
same tone in one revision. If the person deleted that one or hid it before,
the next embedded theme in the tone takes its place, so the library always
lists what the desktop shows. Undo brings back the look and not the theme.

[Color studies](../../libs/crowbar-theme/src/extract.rs) use up to eight
deterministic samples of a picture. A vivid color ranks above a duller one
that covers more, and shades of one hue count once. The study, tone and
chosen accent generate the palette locally. An opened theme and a copy start
from their own colors and no study. A study, Natural included, the other
tone, an accent or a picture's colors replaces the whole palette, colors set
by hand and repairs included, in Theme Studio and from the command alike.
Every pair of the new one passes. Adding a wallpaper leaves the colors alone.

The [color plan](../../libs/crowbar-theme/src/editing/plan.rs) holds the
colors chosen by hand over that palette. The rest follow their source, such
as Keyword following Focus. A new palette starts with an empty plan. A saved
theme holds only its colors. When it is opened again, a color that is not
what its source would give counts as chosen by hand, so setting its source
leaves it alone. Relinking lets it follow its source again.

[Measurements](../../libs/crowbar-theme/src/editing/contrast.rs) use
the author's colors, including selection after compositing. The three
simulations use the [Machado, Oliveira and Fernandes matrices](https://www.inf.ufrgs.br/~oliveira/pubs_files/CVD_Simulation/CVD_Simulation.html)
at full severity in linear RGB and convert the result to sRGB. The preview
and numbers are illustrations. They cannot predict an individual's vision.
A correction repairs every failing pair. It moves inks first. Only when no
ink can be read on all three surfaces does it move a surface, which keeps
its hue and gets darker in a dark theme or lighter in a light one.

A picture passes the same [reader](../../libs/crowbar-actions/src/appearance/library/pictures.rs)
wherever it comes from. It checks identity, size and format, decodes with
the desktop wallpaper limits and records a SHA-256 digest. The working copy
keeps an open handle, a thumbnail and the digest. Saving checks the bytes
against that digest, so a file replaced at the same path cannot change what
the person saw. After a save the handle is the library's copy.

A picture gets a filename that the theme has not used while it was open and
that the desktop, the desktop before it and the last background chosen for
this theme do not name either, also if they show it with another theme. A theme is compared with the desktop by its
colors and that filename, so a new picture always shows as a change.

### Wallpapers

The [saved desktop](../../libs/crowbar-theme/README.md#wallpapers) says how
every wallpaper is shown. Fit, Dim and Tint sit in the record beside the
pixels, so the pixels on disk never change with them and moving Dim writes no
picture. The shell lays the picture out and draws one translucent layer over
it on the GPU. The switcher's trial, the previews in Settings and Theme
Studio and every display use the same `Placement` and `Veil`.

A solid color or gradient is two colors in the record. The shell draws it at
the size of each display, with dither, so it has no steps and follows the
theme without a new picture.

[The gallery](../../libs/crowbar-actions/README.md#wallpapers) is read from
the theme library and one folder, `Pictures/Wallpapers`. The folder is the
list: there is no index that can disagree with it, and the person can open
it in Files. Adding copies through the same picture reader. Removing moves a
file to the Trash.

A picture from the Agent takes the path of [Agent artwork](#agent-artwork).
The request holds the person's description, a sentence with six theme colors
if they keep **Match current theme colors** on, and one reference picture if they
choose it. Opening the page asks Lever, on this computer, which Model would
make it and sends nothing else.

### Local color imports

[Theme Studio](../../apps/theme-studio/README.md)
runs the [palette reader](../../libs/crowbar-actions/src/appearance/library/imports/)
on a worker. The file picker sends `colors.toml` to the
[Omarchy reader](theme-spec.md#omarchy-import). A `.ghostty` or `.conf`
file or a name without an extension selects the
[Ghostty reader](theme-spec.md#ghostty-import). For `.yaml` or `.yml`,
one read supplies both the format and the colors. The shared parser
uses `system` to select [Base16](theme-spec.md#base16-import) or
[Base24](theme-spec.md#base24-import). Without it, extended slots
select Base24. The result is an unsaved design. The `theme create`
action supplies the format explicitly, runs the same reader, assigns
the requested name and saves the theme. A conflicting declaration
stops the import.

An Omarchy theme can also come from the network. One [address](../../libs/crowbar-actions/src/appearance/library/imports/marketplace/address.rs)
is a page of `themes.omarchy.org`, the slug or name of a theme there or a public
GitHub repository. A name that is no slug is looked up in the site's list and
must belong to one theme. For all but a repository, the [marketplace reader](../../libs/crowbar-actions/src/appearance/library/imports/marketplace.rs)
asks for the theme's published entry and takes from it the repository, the
validated commit, the name, the tone and the license. A click on a card does the
same. The site checks each version, so an entry with a later commit than the list
is the right one to take. An entry that names another repository than the card did
is refused, and Theme Studio reads the list again.

The [GitHub reader](../../libs/crowbar-actions/src/appearance/library/imports/omarchy/github.rs)
resolves the requested ref, the validated commit or `HEAD` to a commit. It asks
the GitHub API for the root tree and, if present, the `backgrounds` tree. Each
listing must be complete and fit 256 KiB and 512 entries. It constructs raw file
URLs at that commit for the [allowlisted data](theme-spec.md#omarchy-import)
and verifies each size. Only the marker's presence and size matter.
No archive, clone, redirects or URLs supplied by a listing are needed.
If a marketplace theme has no `colors.toml` that can be read, or it is a link or
too large, the colors in its entry take its place and the report says so. A
picture that is a link or damaged is counted and left out.

Every request runs `/usr/bin/curl` with an empty environment and no user
configuration, caps the response body and checks for cancellation while
waiting. A request ends after 20 seconds of almost no data or below 64 KiB a
second over its whole length. What went wrong is told apart: nothing answered, the
site or repository moved, it has a problem, or its answer is too large, unreadable
or in a later format. Fetched pictures use temporary file handles with no
public path. They are decoded side by side within the memory that
[small pictures](../../libs/crowbar-actions/README.md#small-pictures) share.
The listing gives their total size before any of them is read. Above 25 MB
(`LIGHT_PICTURES`) the import ends with the colors and a
`RemotePictures` that can be read later. A [note in the cache](../../libs/crowbar-actions/src/appearance/library/left.rs)
keeps their names, sizes, Git blob IDs and commit, so the offer comes back
whenever the theme is opened. It exists while the theme as it is saved lacks those
wallpapers. A picture is one of them if its contents have the same blob ID, so
one added by hand counts too. Each save settles it under the library's lock, by
the theme it wrote: with one of the wallpapers in it, or as the import of a
theme that left none, the note goes. Deleting the theme removes it too. The note
is reached through no link, is checked like any other answer and counts only
while the theme's credits name the same repository and commit. A download that
ends while Theme Studio saves or works on something waits until that is done. A
theme and its copy can download at the same time, and each result goes to the
theme that asked for it.
Theme Studio saves a finished import under a free name, checks once more for
cancellation under the library's lock and then opens it.

#### The marketplace's files

The site publishes `catalog.min.json`, `themes/SLUG.json` and
`previews/SLUG/COMMIT/480.webp` under `https://cdn.themes.omarchy.org/v1/`.
CrowbarOS reads only these, at addresses it builds itself. Everything in them is
untrusted:

- A list over 4 MiB, an entry over 64 KiB or a picture over 1 MiB is refused.
  A list must have `schema_version` 1. An entry of a later version is refused
  too, and one that names none is read by its fields alone.
- A slug is up to 64 lowercase letters, digits, hyphens, underscores and dots,
  and a commit 40 hexadecimal digits, before either goes into an address. A
  repository must be a plain `https://github.com/OWNER/REPO`. The list leaves
  out a theme that fails one of these.
- Names, authors, tags and licenses, from here and from a repository, become one
  short line without the control, invisible and direction characters that
  [`unseen`](../../libs/crowbar-ipc/src/root_helper/unseen.rs) names.

The [kept list](../../libs/crowbar-actions/src/appearance/library/imports/marketplace/store.rs)
is the site's answer with its entity tag, in the account's private cache. It
goes through the same checks when it is read back. After an hour the reader asks
whether that tag is still the latest. Theme Studio asks when the tab opens, on
**Try again** and when a card is out of date. A list dated in the future has no
known age and is asked for again. Previews go through the [picture queue](../../libs/crowbar-actions/src/appearance/thumbnails/queue.rs)
with up to eight requests at once. A card that scrolls away gives up its own.
One that failed because the site was away is asked for again after 5 seconds,
then after waits that double up to 5 minutes.

All readers share file limits, public label and RGB validation and
tone inference. Only the marketplace and GitHub readers start a process or use
the network. Conversion runs offline and installs no packages. Local readers
open regular files without following links. The YAML and Ghostty readers
read only the selected file. Importing a Ghostty theme never calls the terminal,
follows configuration references or writes managed colors.
The Omarchy reader budgets the picture bytes before decoding and
keeps an open handle, a thumbnail and a digest per picture. The
first save checks those bytes against the preview. A replacement at
the same path cannot change the picture held by the editor. A write
to the opened picture invalidates the save.

The starting palette uses the same color plan as a copy. The
import report records the original source label,
credits, inferred roles, skipped fields and export restrictions.
For Omarchy, `mapping` records the supplied depth and syntax roles
and the priority of named terminal colors. For Base24, it describes the original desktop assignments,
terminal white and the bright ANSI order. For Ghostty, it describes
the cursor, selection and indexed palette. The terminal uses Line as
its selection background and derives legible text from Text. A supplied
selection foreground stays in the report. The caller gets the report with
the theme and `theme create` puts it in its answer. The theme keeps only
the credits, and a portable export carries them. The source path and
unconverted settings stay out of both.

### Agent artwork

For the person, the [artwork action](../../libs/crowbar-actions/src/appearance/library/artwork.rs)
asks Lever for `capability-status` on the person's socket. It checks
the peer UID and gives the handshake and check two seconds in total.
Lever resolves the image generation capability. If it is off, unavailable
or ambiguous, the page that asked says what to change in Lever Settings.
Checking sends no thread history, prompt or image.

A ready response names the Model and either the Provider and its
endpoint or the Harness instance. For a personal request, the action
returns an offer digest covering the resolved target and, for a Provider,
its full status, including the endpoint and credential name. The digest
identifies the destination the person saw. It grants no access. Theme
Studio checks the destination directly even when an Agent opened the app.
It shows the recipient, prompt and optional reference before the
person chooses **Generate**. The terminal takes the same offer.
A fresh check on the generation connection must match before the action
sends `generate-image`. It names the backend and the resolved Model and
requests 16:9. Only the explicit prompt and one optional
chosen image supply context. No Agent thread starts.

The action supplies a unique request ID and a new output path in a
private temporary directory. Lever checks the reference and generates
the image. The action checks the reply against the request ID, destination,
backend, Model and image limits. It verifies the regular file, size,
format, dimensions and digest and uses the ordinary picture reader.
The temporary output goes away on success or failure. Cancel, Escape,
window close and terminal interruption signal cancellation. The worker
checks for cancellation while waiting, sends `cancel-capability` for
this request and ignores late results. Studio keeps the window open until
the worker removes its temporary files. Cancellation and publication
compete for a single decision immediately before the theme is
published. A cancelled request leaves none.

[`generate_picture`](../../libs/crowbar-actions/src/appearance/library/artwork.rs)
is that request alone. It returns a checked picture and saves nothing, so
any page can offer generation and decide what the picture is for. The
command makes a new theme from it.

In an Agent thread the [shipped guide](../../base/desktop/skills/crowbaros/system.md#wallpaper-requests)
uses Lever's permission-checked `generate_image` tool or the native
generator when Lever defers to the same Harness. The action asks for
`thread-image-status` on the person's socket. Lever checks the caller
against the thread and its active writable turn. At each check it verifies
the thread's folder and applies all enclosing image generation limits.
An unverified folder, a changed turn or a lost destination withdraws
the offer. The reply gives only
the availability or the resolved destination and a revision tied to
that turn and its settings. Provider lists, key names, project folders
and other settings stay private. The Agent's offer digest covers the
thread ID, resolved target, any Provider endpoint and Lever's opaque
revision. A returned file requires an offer from the same thread and
turn. The action checks the offer before and after bounded import and
once more under the appearance writer lock before publication. The last
check has 250 ms. A lost offer or timeout discards the staged copy.

A returned picture becomes a new personal theme with a generic name and
colors taken from it. The Agent shows it to the person and asks before
applying it. A rejected one is deleted like any other theme. Like other
imported pictures it stays out of [portable export](#portable-export).

### Portable export

[Theme Studio](../../apps/theme-studio/README.md#export-a-theme) asks
Files for a new name and runs the [export action](../../libs/crowbar-actions/src/appearance/export/mod.rs)
on a worker. It takes a theme's ID and version or an explicit local
bundle. All callers supply the destination before review.

A theme of the library exports its colors as one variant, named for its
tone. A copy carries the credit of its source in the optional `credits`
field, even if the source is unavailable. Its wallpapers stay private.
Desktop preferences play no part.

For a local release, [resolution](../../libs/crowbar-theme/src/validation/resolution.rs)
reads only the supplied parent chain. The [portable copy](theme-spec.md#portable-folders)
contains the resolved choices and cleared art. Review reports the public
credits, license files, exclusions and each variant's wallpaper order and
fallback. The SHA-256 review code covers the request, the destination
directory's identity, the report, the manifest, the notices and the
output artwork digests. A theme also contributes its version.
The code is local to the review and stays outside the bundle.

Confirmation repeats preparation. A mismatch stops the operation.
The action stages a private sibling directory, opens it with an empty
catalog and compares the resolved manifest, artwork, permission notices
and exact file list. A no-replace rename publishes the directory only
after verification. A concurrent creator keeps the name. Export never
takes the appearance writer, installs a theme or starts a trial.

## Installed releases

[Installing a theme](../../libs/crowbar-actions/README.md#install-a-theme)
changes the catalog for one account. Download, installation and
activation are separate actions. None needs root.

1. **Download** accepts a public GitHub repository, full commit and
   SHA-256 of the exact archive. The command supplies
   [`ThemePackagesPort`](../../libs/crowbar-actions/src/appearance/install/mod.rs).
   Its engine reads one HTTPS response from `codeload.github.com` with a
   two-minute deadline, no redirects and no content coding. The action
   checks the size and digest, then privately publishes `source.json`
   and `theme.tar.gz` together in `theme-downloads/ID` under the
   CrowbarOS configuration directory. The download ID hashes the compact
   JSON receipt with `repository`, `revision` and `sha256` in that order.
   Cache reuse checks the receipt and archive again. Downloads stay
   outside the catalog.
2. **Review** reads a complete local folder or one archive into a
   bounded set of files. The command's archive reader passes entries
   directly to the action. Theme Studio uses Files to select a local
   manifest and checks its folder on a worker. Neither path extracts
   untrusted files to disk. The [package rules](theme-spec.md#installable-packages)
   apply to both. The theme library resolves exact installed parents
   and validates the same bytes the action will stage. The report
   identifies the digest and every catalog ID. A collision requires
   another ID. Studio suggests one and keeps Cancel focused.
3. **Install** repeats preparation. A supplied digest must match.
   Studio also compares the reviewed variants and the parent pins.
   The action builds a private sibling of `theme-releases/ID`. It
   preserves the original files and notices in `source/`. For derived
   themes it keeps independent copies of resolved wallpapers in
   `resolved/`. The bounded `release.json` index holds the family,
   version, source and content digests, any remote repository and
   commit, exact parent pins, default variant and complete catalog
   choices. An alias changes the catalog IDs and display labels while
   leaving the source intact.
4. **Publish** under `appearance.lock`. Recheck every ID against
   installed and personal designs and confirm the resolved parent pins.
   Check directory identity, private
   modes, the file list and each byte against the prepared set.
   Check cancellation and rename the entire directory without replacing
   an existing target. Catalog readers ignore hidden staging folders,
   including any left by abrupt termination. A reader sees all variants
   together. The catalog watcher follows the index and artwork.
5. **Apply** selects one installed variant through the ordinary
   appearance writer. It alone changes the saved desktop and updates
   applications. Removing the original folder or downloaded archive
   leaves the installed copy usable. Undo keeps the release available.

The installer never reads a theme as a vendor-app recipe, runs a setup
step or looks for a different download if a pin fails. A digest checks
identity against a trusted value. It cannot establish authorship or
permission to redistribute a work.

### Release updates

The [update action](../../libs/crowbar-actions/src/appearance/install/update/mod.rs)
works offline. The command and Theme Studio share it. A proposal goes
through the same bounded package reader as an install. The action
compares the selected and proposed indexes and hashes each source file,
notice and resolved wallpaper. It reports palette changes by role, new
and missing variants, changed and missing files, changes to parent pins
and the personal choices a returning variant can use. An incomplete
package fails validation. Removing a declared asset and its reference
can be a valid change, visible before acceptance.

The family ID and default variant must match. A downloaded release
must come from the same repository. Local packages must agree on the
declared author, including an empty value. These checks prevent an
accidental replacement. They cannot authenticate a local publisher.
A pin blocks updates and rollback. A different family, source or default
can be installed separately under an unused ID.

The [selection](../../libs/crowbar-theme/src/store/releases/selection.rs)
is a private `theme-releases/ID/selection.json`. Its absence selects
the original index and files in `theme-releases/ID/`. A malformed
selection leaves the family unavailable. Later editions live under
`versions/DIGEST/`, named by the SHA-256 of the canonical index,
including the resolved parent pins. The selection records a generation,
pin and the index and inventory digests of both editions. Each edition
keeps its compatible wallpaper choices by catalog ID. Rollback can
restore a choice even if the person skipped Apply and the next release
removed the picture or variant. When a later update restores a
missing picture or variant, it can also use the active installed
design’s wallpaper. The library lists a carried wallpaper first.
A later explicit choice for that theme takes precedence. The person's edit
of a variant stays in their own folder over whichever edition is selected.
If that edition has no such variant, the edit is listed as a personal theme.
A release that brings the variant back goes beneath the edit again if the
current or previous edition had it.

A review code binds the comparison, old and proposed selections and
saved appearance revision. Pinning, unpinning and rollback use the same
review step. Acceptance redoes the comparison, prepares a private
directory and takes `appearance.lock`. It rechecks the revision,
selection, installed files, conflicting IDs and any required parents.
Publication of new files never replaces an existing edition. Reuse
requires the exact index and inventory. One atomic replacement of
`selection.json` makes the decision visible. An interruption before
that point can leave files outside the selection. Readers continue
to use the prior edition. The watcher follows the selected root.

Rollback swaps the two references after checking the retained files.
It needs neither the original package nor its installed parents.
Older editions stay on disk. No update, pin or rollback writes the
desktop or application settings. The saved record owns the displayed
pixels. Studio checks the palette and picture
before marking a release active and verifies the displayed catalog
entry again when applying it. A pinned personal picture stays in place.

Each edition in the selection records a digest for each distinct
wallpaper filename paired with the SHA-256 of its accepted file.
Apply and catalog trials check that pair for the chosen picture,
including artwork resolved from parents. They recheck the file under
the writer lock before committing the saved pixels. This keeps Apply
independent of the other pictures and of the original download.

## Action contracts

`crowbar describe` lists the exact input and output of each action, and the
[README](../../libs/crowbar-actions/README.md#the-saved-desktop) explains
them.

| Action | Input | Observable result |
| --- | --- | --- |
| `appearance get` | No arguments | The saved desktop, with the caller's trial identified separately |
| `appearance set` | Any settings and an optional expected revision | The saved desktop and the result for each app. Omitted settings stay |
| `appearance undo` | Optional expected revision | The desktop before the last change, as a new revision |
| `appearance reset` | No arguments | A readable desktop and paused automatic changes |
| `appearance sync` | No arguments | Current revision and status for each app |
| `theme list`, `theme show` | Optional offset and hidden themes, or an ID | The library with origins, versions, favorites and recent ranks, or one theme with its colors and contrast |
| `theme create` | A name, one optional source, choices and role colors | A new theme with its version, contrast pairs below target and any [import report](#local-color-imports) |
| `theme edit` | ID, version and changes | The theme with its new version and contrast. The desktop stays |
| `theme reset`, `theme delete` | ID and version | The original's entry, or whether the theme was hidden and where the desktop moved |
| `theme restore`, `theme favorite` | ID | The theme's entry, or its mark |
| [`theme artwork`](#agent-artwork) | No arguments to check, an offer with a prompt and optional reference to generate, or an offer with a picture to return | Availability, or a new theme |
| `theme preview`, `theme cancel` | ID with an optional background, or a trial ID | Trial ID, sequence and base revision, or the current revision |
| `theme apply` | ID with an optional background or trial ID | The saved desktop and the result for each app |
| [`wallpaper list`](#wallpapers) | No arguments | The wallpapers on the desktop and the lock screen, and every one with its ID and themes |
| `wallpaper set`, `wallpaper next` | A background of the applied theme, an ID from the list or a solid color or gradient, or no arguments. `set` can target the lock screen | The saved desktop |
| `wallpaper adjust` | Any of fit, dim, tint and keep, for the desktop or the lock screen | The saved desktop |
| `wallpaper add`, `wallpaper remove` | A local image, or an ID of the person's own | The ID. The desktop stays |
| `wallpaper pin`, `wallpaper follow` | A local image, or nothing, for the desktop or the lock screen | The saved desktop with the picture pinned or released |
| `theme validate` | A local bundle | Validation findings |
| [`theme export`](#portable-export) | A theme and version or local release, new destination and optional review code | Credits, included and excluded files, fallbacks, review code and whether the folder was written |
| [`theme download`](#installed-releases) | Public GitHub repository, exact commit and archive SHA-256 | Private download ID and byte count |
| [`theme install`](#installed-releases) | Local package or download ID, optional review, digest and alias | Family ID, version, variant IDs, warnings, digest and whether the release was installed |
| [`theme update`](#release-updates) | Installed family ID, optional package, download ID, pin, unpin or rollback, optional acceptance code | Selected and proposed releases, changes, missing assets, conflicts and review code. Confirmation changes only the library |

A person compares two themes, keeps one, changes the style and takes just
that back:

```sh
crowbar theme preview nord
crowbar theme preview tokyo-night
crowbar theme apply tokyo-night
crowbar appearance set --style sharp
crowbar appearance undo
```

Queries are marked read-only, and changes, including temporary trials, as
mutating. No appearance action needs root or installs software. Errors are
structured as invalid input, conflict, unavailable or I/O, and replies to
the shell carry no private paths.

A new action brings its description, typed decoding, dispatch, CLI help,
parity rule and tests of the generated catalog. Each Fulcrum wire change
extends the [shell control fixtures](../../compositor/tests/fixtures/shell-control/)
and readers on both sides, with CI classification. The shell uses
`set_theme` for peers without a supported frame protocol or after a refused
`set_frame_style` request. Keep all work within the
[guardrails](../architecture.md#guardrails).
