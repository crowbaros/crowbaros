# How an appearance reaches the desktop

[Appearance](README.md) · [Architecture guide](../architecture.md#patterns-to-follow) · [Theme format](theme-spec.md)

## Current save path

The [catalog](../../libs/crowbar-theme/src/store/mod.rs) merges embedded,
system and personal themes. The [store](../../libs/crowbar-theme/src/store/revisions/mod.rs)
owns the person's active revision. A fresh account starts with Nullkeel
Dark and Signal Feather. Reduced motion starts on. High contrast and
Studio Mode start off. Starting the desktop, opening a draft and asking
for the active theme leave the store empty until the person makes a choice.

The [Settings save](../../apps/studio-settings/src/pages/appearance.rs)
uses [`save_checked`](../../libs/crowbar-actions/src/appearance/preferences.rs)
to distinguish an explicit built-in selection from a change to a switch.
The [catalog editor](../../libs/crowbar-actions/src/appearance/themes/editor.rs)
keeps a named design, optional background and any switches the person
changed together. A single save checks the previewed image digest when
available and publishes the selection in one revision. An explicit preset
can keep separate pixels. Choosing a wallpaper replaces those pixels.
[Catalog apply](../../libs/crowbar-actions/src/appearance/themes.rs) and
[Viewer](../../apps/viewer/src/wallpaper.rs) use the same lock as Settings
and [Files](../../apps/files/src/controller/wallpaper.rs).
An [edit revision](../../libs/crowbar-actions/src/appearance/revision.rs)
includes the catalog ID, origin, name, tone and palette of the selected design,
the selected background and the displayed picture. A change between two
dark themes can conflict with a draft. So can replacing a personal picture
or switching between an installed theme and a personal copy with the same ID.

The [checked save tests](../../libs/crowbar-actions/src/appearance/tests.rs)
cover disjoint edits, overlapping fields and damaged artwork. The
[revision tests](../../libs/crowbar-theme/tests/revisions.rs) exercise
the first save, interruptions, concurrent readers and writers, restarts,
damaged revisions and retention.

## Pinned pictures

A [personal picture](../../libs/crowbar-actions/src/appearance/pictures.rs)
saves normalized pixels without a source path. Unverified pixels have
the same protection. The selected theme background stays underneath
the pin. A theme change or a preview without an explicit background
keeps those pixels. An automatic cycle cannot release the pin.

When a design leaves the desktop, the record [remembers](../../libs/crowbar-theme/src/store/revisions/remembered.rs)
its background by filename and design digest. It holds the 128 most
recent other designs independently of history retention. A returning
design can use that file if it still lists it. Follow theme wallpaper
checks the pinned picture and saved design before publication. Follow
requires the personal bundle's own file. Explicit choices can still use
the v1 mapping to built-in assets. A built-in wallpaper must decode
from the same asset the shell draws. Missing or damaged artwork
leaves the pin in place.

## Wallpaper on each display

The [shell](../../apps/shell/src/chrome/background.rs) opens one background
layer per connected display. The layers share the selected artwork and
Studio Mode. The launcher still sends one set of bounded pixels for a
custom wallpaper.

Each layer targets the display ID on the current Wayland connection.
Fulcrum stretches the layer to the whole output in logical units. For
artwork at native resolution the shell keeps the oriented mode size in
device pixels from [GPUI](../../third_party/gpui/patches/README.md#display-size).
For example, at 150% a 2560-pixel output spans 1707 logical units. Scaling
that rounded width back would give 2561 pixels. Moving a display leaves
the target size alone. Reconnecting it creates a new layer.

The launcher identifies an original only when the active theme resolves to
the system collection and the bundled revision, selected file, dimensions
and normalized pixels agree. It sends the theme ID, family and filename
with the bounded picture. The catalog separately reports the family
supplying the active artwork. A personal override removes that family
even when the picture revision stays the same. Theme packages contain
data only.

The shell shows those pixels immediately. Its [worker](../../apps/shell/src/wallpaper/native.rs)
draws [supported originals](../../libs/crowbar-theme/src/procedural/mod.rs)
at the oriented physical size. Equal sizes share a frame. Each full-output
layer can request an [exact backing size](../../third_party/gpui/patches/README.md#layer-pixels)
and keep its logical Wayland destination. Native pixels stay in the shell
account and never cross the launcher's photo transfer.

The shell cancels obsolete work and checks the selection and dimensions
again before showing a result. Studio Mode hides both pictures. The
[resource limits and cache](../../apps/shell/README.md#native-wallpapers)
bound the cost of extra displays and failed draws.

## Ownership

| Owner | Responsibility in the target design |
| --- | --- |
| `crowbar-theme` | Validate bundles and resolve inputs into one effective appearance with value sources. Own preference types, store names, committed revisions and config renderers. Keep GPUI and Wayland out |
| `crowbar-actions` | Implement each named change, coordinate persistence, conflict handling, recovery and app integration. Provide typed queries and notifications |
| `crowbar-ui` | Map a resolved snapshot to native controls, typography and component themes. Subscribe once per client and redraw affected surfaces |
| Studio Settings, Theme Studio, Viewer and other apps | Hold local drafts, call actions, display results and errors. No competing writers |
| Launcher service | Serve the shell on behalf of the person's account. Send bounded metadata and decoded pixels with no personal paths. Coordinate desktop trials through the same actions |
| Shell | Draw and inspect shell surfaces, including the Agent drawer. Ask the launcher service for personal state. Forward validated frame and cursor choices to Fulcrum |
| Fulcrum | Own frame rendering, system cursors, effects support and the recovery gesture. Choose a fixed system palette for each ask from the canvas tone. Keep the mark, input and confirm gesture outside theme control |
| Portal and app integrations | Project committed state into supported preferences and generated files. Report reload limits |
| Lever | Discover the action catalog through `crowbar describe` as usual. No theme library dependency or separate theme implementation |

Use existing services and the [action layer](../architecture.md#the-action-layer).
No separate appearance daemon is planned. Share typed messages within the
root workspace through `crowbar-protocol`. Keep the shell away from personal
paths, including font and icon locations. Use bounded, validated asset
transfers where those processes need artwork. Run decoding, rendering of
thumbnails, filesystem work and downloads off the event loops.

## Which value wins

Resolve each field independently, in descending order. An absent field
passes through to the next level. Return the winning source for the
inspector and the Agent. The mandatory appearance of a trusted surface
is decided before ordinary resolution.

| Priority | Source |
| --- | --- |
| 1 | System requirements for protected surfaces |
| 2 | Accessibility requirements including high contrast and reduced motion |
| 3 | The person's global locks |
| 4 | Explicit app preferences |
| 5 | Active profile overrides |
| 6 | Personal adjustments for the selected theme |
| 7 | Selected style and variant. Explicit style wins for geometry and materials |
| 8 | Author defaults including inherited values |
| 9 | CrowbarOS defaults |

Resolve the underlying choice even while Studio Mode masks colors and
wallpaper. Apply its neutral presentation before accessibility enforcement.
Leaving Studio Mode reveals the retained choice. App opt-out prevents
external writes. Capability checks replace an unsupported effect with a
readable fallback without changing the saved choice.

For example, a locked monospace font survives a profile's font and an
editor's theme preference. Unlock it and the editor preference wins there.
Other apps use the profile. The [precedence tests](../../libs/crowbar-theme/tests/personalization.rs)
exercise that order and the independent presentation requirements.

[Display colors](../../libs/crowbar-theme/src/accessibility.rs) apply the
same order to a saved design, a switcher tile and a live trial. Resolve
the requested accent before computing the selected-row tint. Check ink
on the canvas, both surfaces and their tinted rows. Repair individual
roles where possible. If the design has no readable ink or its backgrounds
cannot support a common foreground, use the embedded Nullkeel palette for
its tone. Report the accent's source against the displayed palette.
A lock keeps its label when its color is readable on that palette.
Keep the author's colors in the catalog and revision.

High contrast supplies a light or dark palette, opaque materials, a
two-pixel frame edge and no shadow. In Studio Mode it uses the dark
palette with neutral accent and focus. Either access switch prevents
transitions without changing the other switch.
The [access tests](../../libs/crowbar-theme/tests/accessibility.rs)
supply profile and app inputs directly to the resolver.

A [named profile](../../libs/crowbar-theme/README.md#named-appearance-profiles)
restores an editable combination. Resolve its catalog ID, origin and tone
against the current catalog, allowing a new display name. Apply its style
and the selected design's adjustments over those on the current desktop.
Keep global preferences, pinned pictures, per-app choices and display
assignments. A comparison resolves both choices in memory without a
trial or a write. The review code covers the profile, desktop revision,
resolved choice, catalog edition and required artwork. The appearance
writer rechecks the plan before publishing one revision. Later manual
changes leave the named combination and the author bundle intact.

[Application choices](../../libs/crowbar-theme/README.md#application-settings)
select colors for Editor, Foot and Ghostty. Follow desktop inherits
the current palette. A tone preference keeps a matching desktop design
or selects a variant of the same installed family. The six Nullkeel
choices pair with Nullkeel Dark and Light. Standalone personal designs
have no inferred siblings. A specific theme keeps its catalog ID and
origin. The appearance revision keeps each selected palette through
catalog updates, rollback or removal. Selecting the theme again takes
its current edition. A desktop switch resolves tone preferences again.
Undo resolves a tone against the desktop it leaves in place. An automatic
variant change belongs to the desktop edit in history. A missing variant
falls back to the desktop without discarding the preference. Resolve the
selected palette with its accent adjustment,
the global lock, Studio Mode and accessibility. Keep the desktop's fonts
and other settings. Editor joins theme trials in Follow desktop. Studio
Settings also supplies the effective Editor palette while trying app
choices and global adjustments together.
A terminal opt-out survives recovery and prevents writes and reloads.

The [Settings portal](../../base/portal/README.md) reads color scheme and
contrast from one saved revision and signals only the keys that changed.
A repair to an individual design leaves the global contrast preference
unchanged.

The [field resolver](../../libs/crowbar-theme/src/personalization.rs)
returns both the displayed value and its source, and the underlying choice
and its source. Accent is the first editable field to use this model.
The [inspector](../../apps/studio-settings/README.md#personal-accents)
and [action query](../../libs/crowbar-actions/README.md#personal-accents)
share its explanation. The current accent inputs are the author's color,
a personal adjustment and a cross-theme lock. Studio Mode supplies the
neutral palette. In color mode the resolver checks a personal accent
against the canvas and both surfaces, then checks the label against
the fill. The target contrast is 4.5 to 1. Only the displayed colors
change for contrast.

[Personal adjustments](../../libs/crowbar-theme/src/store/revisions/personalization.rs)
belong to the design ID and its installed or personal origin. The
author's palette stays intact for catalog matching. A lock holds the
requested sRGB color across designs. Editing the local color underneath
a lock leaves the lock in effect. A draft follows changes to untouched
designs and reports overlapping edits to the same design or lock. A
desktop trial checks its design's adjustment and the lock again on Keep,
including a wallpaper trial. An ordinary wallpaper change preserves
accent edits saved while the picture loads.

[Typography](../../libs/crowbar-theme/README.md#typography) has an
interface role and a monospace role. Each has its own lock across
designs, local adjustment and bundled default. A desktop trial carries
the target design's adjustments and the current locks. The store,
launcher and action query preserve the requested choices. The
[client](../../libs/crowbar-ui/src/typography.rs) checks local faces
and metrics before displaying a family. A missing family affects only
that role. The shell keeps font settings out of the frame protocol,
and protected prompts retain their own typography.

[Icons](../../libs/crowbar-theme/README.md#icons) resolve a treatment
and folder color per design with a single lock across themes.
[The shared catalog](../../libs/crowbar-ui/assets/icons/README.md)
supplies each native symbol in three treatments. Apps choose a symbol
by purpose and the palette supplies its drawing and ink. The exporter
renders the same sources for desktop entries and window icons. The
shell sends a treatment to Fulcrum when the connection advertises
support. A folder color change stays in clients. External apps retain
their artwork and the Agent retains its mark.

[Cursors](../../libs/crowbar-theme/README.md#cursors) resolve the family
and size separately. Each has a local choice and an independent lock.
The preview renderer and Fulcrum share the [same drawings and click
points](../../libs/crowbar-ui/assets/cursors/README.md). The shell sends
only the resolved pair to a supporting compositor. The settings bridge
shares the negotiated capabilities on request, so the panel can explain
unavailable desktop support while keeping the local preview and Save.
App-supplied cursor images stay under app control. The lock screen and
an ask that owns the pointer use a fixed system cursor.

[Desktop style and density](../../libs/crowbar-theme/README.md#desktop-style-and-density)
apply across designs. The style supplies the shape and materials. The
density supplies spacing and sizes. Each override has its own history
field, so a change to the dock icon size can coexist with a change to the
bar height. The shell and preview cards use the same opacity check on
the displayed palette. A solid fallback leaves the saved value intact.

The shell caches Fulcrum's [frame capabilities](../../compositor/tests/fixtures/shell-control/README.md#window-frames)
for the connection. After a timeout it asks again on the next frame
update. The shell resolves the saved style against those capabilities
and sends colors, measurements and any supported icon and cursor
choices in one request.
Automatic and Full both use the available effects. Without blur, frames
stay opaque. Minimal also suppresses shadows and makes the bar and dock
opaque. Neither fallback changes the saved choices. Fulcrum owns the
titlebar height, resize targets and tile bounds.

## Storage and first save

The [versioned store](../../libs/crowbar-theme/README.md#saved-revisions)
lives in the person's CrowbarOS configuration directory. An account without
a store reads the embedded defaults as revision zero. Each save records
the theme ID, installed or personal origin, name, tone, unmasked palette,
selected background, wallpaper choice, personal accents, fonts, icons,
cursor choices, locks, desktop style, density, overrides, effects, Studio
Mode, reduced motion and high contrast. An absent high contrast field
means off.
Records without style settings use Crowbar and Comfortable density.
Missing effects settings mean Automatic.
The record binds any displayed pixels to their own origin and revision.
No source image path goes in the record.

1. One writer holds `appearance.lock` across the edit. It reads the
   published choice, checks for conflicting edits and verifies the
   current picture before saving. An explicit reset can leave an unreadable
   picture in history.
2. Stage the immutable record and any new pixels under their SHA-256
   digests. Each committed record gets an increasing revision number and
   links to its predecessor. Verify the objects before publication.
3. Publish the first revision by renaming the prepared private directory
   into place without replacing an existing store. Publish later revisions
   by atomically replacing `appearance/active.json`. Readers take no lock.
   They see a complete choice across a restart or interrupted save.
4. Keep the latest 30 revisions plus pins and the pixels needed to
   restore or undo each change. An unreadable reference or active record
   blocks publication, including recovery. A display can fall back to
   embedded Nullkeel Dark while the person [repairs the store](../../libs/crowbar-theme/README.md#recovery).

As variants, placement, further locks, app choices, profiles
and further access settings arrive, extend the record of intent.
The resolved snapshot and app configs remain reproducible outputs.

## Apply, preview and recovery

**Apply.** Stage and validate the proposed change, decoded assets and
resolved values. Under one per-person lock, check the expected revision
and bundle identity again. Merge disjoint edits against the latest state.
Return overlapping fields and current revision on conflict, keeping the
draft. An explicit personal change supersedes an unattended change. Suppress
wallpaper rotation during edits. Do not retry conflicting Agent edits blindly.

Write a complete immutable revision and atomically replace the private
reference to the active revision last. Include the history link in that
commit. Failure before publication leaves the previous state intact.
Keep referenced assets until no active, retained or pinned revision needs
them. Use [`crowbar-fs`](../../libs/crowbar-fs/README.md) for private,
bounded reads and atomic writes. Never assume a series of file renames
is a transaction.

**Notify.** The [store watcher](../../libs/crowbar-theme/src/store/watch.rs)
subscribes before the first read. It follows the first save when the
configuration directory is absent, rearms after a directory moves and
requests a fresh snapshot after overflow. The [shared worker](../../libs/crowbar-fs/src/dir_watcher/snapshot.rs)
waits without an idle timer and groups changes over 60 ms. The
[native UI](../../libs/crowbar-ui/src/theme.rs) keeps the latest pending
choice for the app's views. A separate channel on the same subscription
reports saved picture changes even while a preview supplies the colors.
The portal announces changes to the effective color scheme and high
contrast independently.

Studio Settings subscribes to the saved choice and catalog before loading
the gallery. A single pending snapshot carries the latest update. A
person browsing other designs keeps their keyboard focus when a motion
preference changes. The [gallery](../../apps/studio-settings/src/pages/appearance/gallery.rs)
filters catalog indices. A query never edits the draft. The local
[desktop preview](../../apps/studio-settings/src/pages/appearance/desktop.rs)
draws sample windows using the draft palette. It uses the saved pixels
until the person chooses another picture or a design with its own art.
The [picture worker](../../apps/studio-settings/src/pages/appearance/pictures.rs)
decodes one thumbnail at a time. It keeps the desktop, up to three
wallpapers and the visible rows of designs (at most fifteen). Scrolling
reuses pictures in overlapping rows and releases textures that leave
the gallery. A change of artwork or design discards late results. Studio Mode clears the pictures and keeps the underlying names.

Reset theme clears the selected design's accent adjustment and stages
its default picture while preserving the accent lock, a personal picture
lock and global switches. The desktop recovery gesture clears all local
accents and the accent lock. Opening Theme Studio uses the ordinary app
launch action and leaves the unsaved draft in Settings.

The [shell](../../apps/shell/src/theme_catalog.rs) subscribes to
`watch_appearance` on the existing launcher socket. Each notification
fits in 128 bytes. The sequence advances on catalog edits even at the
same appearance revision. On subscription, a change, a gap or reconnect,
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
the last verified native palette, including Studio Mode. The shell can
discard a trial on a newer notification even if the saved revision in
that notification is stale.

The [wallpaper layers](../../apps/shell/src/chrome/background.rs) share a
240 ms clock for a settled picture change. The shell installs every role
of the new palette together. Each participating output holds its old
picture over the new one at decreasing opacity. A deadline releases the
old frames even without a redraw. Native painting resumes within the
existing frame budget. A newer choice retires the outgoing frames.
Rapid browsing, reduced motion, high contrast, trial cancellation, the
shell recovery shortcut, lock, compositor disconnection, Studio Mode and
outputs without an exact backing size skip the fade. The shell checks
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

Keep and Customize hold the receipt and owner connection until the
launcher answers. Success leaves the installed choice in place until
the save or handoff arrives through the watch. A warning about an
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
a sequence before decoding, and holds the [selected design and pixels](../../libs/crowbar-actions/src/appearance/themes/trial.rs)
in memory with their base revision. Two choices can be prepared at once
so a new selection can overtake a canceled decode. Only the newest pending
choice can replace the displayed one. If staging fails, the last good preview stays
until canceled or expired. A person can interrupt an unattended trial.
A different client cannot take over a personal trial.

A terminal or Agent thread gets up to 30 seconds. A connected editor
gets up to two minutes and loses its preview on disconnect. Locking,
losing the shell's subscription or restarting the launcher ends all trials.
Catalog and saved draft trials use the latest Studio Mode, high contrast
and reduced motion switches. Theme defaults in the gallery still respect
high contrast.
Cancel reveals the latest committed choice, including intervening edits.
A preview and its cancellation leave preferences, history, portal
settings and external app files untouched.

[`theme apply ID --trial TRIAL_ID`](../../libs/crowbar-actions/README.md#desktop-previews)
checks ownership and the current preview, then rechecks the catalog,
the picture and the fields that would change under the writer lock.
It commits the staged choice once. A stale ID fails even if the same
theme has been previewed again.

The [Quick Theme Switcher](../../apps/shell/README.md#quick-theme-switcher)
browses with a connected shell trial. A separate guide supplies private
favorites, recent ranks and remembered backgrounds. The launcher checks
the design fingerprint, saved revision and any reviewed thumbnail digest
before displaying a choice. The shell waits for the matching trial
sequence before enabling Keep. Enter commits that receipt. Escape or
dismissal closes the connection. A wallpaper of the verified saved
design can be previewed and kept without applying its palette again.

**Customize** asks the launcher to open the system Studio Settings entry
with a [single-use invitation](../../base/launcher/README.md#desktop-previews).
Only the invited editor can take the staged choice. The launcher retires
the shell receipt and gives the editor a new receipt under the same
deadline. Settings checks the base revision, design and artwork before
adopting a local draft. The first edit releases the invitation's trial
and starts a preview of the edited values.

**Live edits.** Studio Settings and Theme Studio send an in-memory
[edit](../../libs/crowbar-actions/src/appearance/trials/live.rs) on
the person's existing preview connection protocol. Settings resolves
the effective colors, fonts, icons, cursor, style, access switches and
Editor palette for the displayed draft. Switching designs stages their
remembered or first background unless a personal picture is pinned.
An explicit pin carries normalized pixels. Releasing a pin stages the
reviewed theme background or a built-in picture. The picture and the
rest of the draft share one checked Save.

Theme Studio previews the edited tone, including valid color input and
wallpaper studies. Desktop locks, high contrast, Studio Mode and pinned
art still apply. A saved private draft releases its preview. Compare
uses the separate controls for trying a saved side. Unreviewed Agent
artwork stays inside Theme Studio.

One worker per editor prepares the latest request. Replacing an edit
interrupts a pending transfer. The launcher accepts a bounded, path-free
palette and optional wallpaper pixels. The same connected editor can
reuse its last wallpaper by revision. The launcher, shell and native
apps check the base revision. A save retires both a visible live edit
and one still being prepared. Settings keeps the draft local until
the next edit. After recovery, a new preview needs a fresh draft.
An edit receipt cannot publish a revision. The normal Save or Apply action
rechecks the draft under the writer lock. Expiry and disconnection leave
the local draft available.

**Project.** After publication, verify the active revision and write
[managed files](../../libs/crowbar-theme/README.md#application-settings)
for Foot, Ghostty, GTK 3 and GTK 4 under the same lock. Preserve unrelated
configuration. Release the lock before asking an existing Ghostty instance
on the person's session bus to reload. Report writes, reload failures and
restart needs per app. A failed update leaves the desktop committed.
At session start and on [`appearance sync`](../../libs/crowbar-actions/README.md#retrying-application-settings),
use the latest revision under the lock. No retry publishes a revision.

**Undo.** Keep the operation, time, Agent thread hint and prior values
of changed fields in each private record. [History and Undo](../../libs/crowbar-actions/README.md#history-and-undo)
read the last 30 committed choices plus pins. For a dated request, convert
each saved instant to the current local zone and match its calendar day
and optional minute. Count every retained match before presenting a
choice, including both occurrences of a repeated minute. Use revision
order for pages. Show the resolved date and UTC offsets. Ask the person
to choose among multiple matches. An empty result never selects a
different day.

Restore the full choice or reverse a named change as a new revision.
For an Agent edit, require its recorded Agent hint and the current
desktop revision. The [review](../../libs/crowbar-actions/src/appearance/history/review.rs)
uses the same plan as Undo without taking the writer lock. It pairs
current values with their proposed replacements. If any field no longer matches,
show the overlaps before writing. Identify each accent edit by design
ID and origin, even for an inactive design. Report the cross-theme
lock separately. Bind the decision to the reviewed
revision. A later unrelated edit survives either decision. Restore and
Undo update the same managed files when the theme, Studio Mode or high
contrast changes.
`applications` reports the result for each app and `warnings` lists
failures and restart needs. History stays local and includes no
screenshots. [Studio Settings](../../apps/studio-settings/README.md#appearance-history)
renders sample windows with the saved palette for the current and selected
revisions. A worker checks both the original design and the saved picture.
A sample may show a built-in wallpaper or the verified pixels of a
bundled wallpaper with the matching installed design, filename and
picture revision. Decode the saved pixels even when a catalog file of
the same name has changed. Personal designs, pictures without that
provenance and Studio Mode use the palette alone.
A missing catalog entry leaves the stored design available. Restore
requires a readable picture for both the destination and the desktop that
Undo would bring back. Settings checks the reviewed revision under the
writer lock before a pin, unpin, removal or restore. Pinning or removing
an entry updates only the history reference. Removal skips the record in
the recent chain and preserves the data needed to undo later changes.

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

The launcher checks the saved design against the catalog, including
its origin and unmasked palette. The switcher marks a design and
offers its background controls only on a match. Choosing a picture
rechecks the design without applying a theme, even if a personal copy
appears between opening the switcher and choosing the picture. A pin
replaces these controls with Follow theme wallpaper. That request names
the saved appearance revision, active theme ID and displayed pixel
revision. A newer picture or a different design with the same ID
survives a stale request.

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
revision, keeps both access switches and pauses automatic changes. The record's
`last_reset` is zero until recovery. It survives further saves, Restore
and Undo. The launcher drops older trials and the editor refuses older
drafts, even if the visible design is unchanged. Personal themes, pins
and history remain available.

## Editable drafts

[Theme Studio](../../apps/theme-studio/README.md) holds unsaved choices
in memory. A picker result, one external drop or the local file from
Files enters the same [picture reader](../../libs/crowbar-actions/src/appearance/drafts/pictures.rs).
It checks identity, size and format, decodes with the desktop wallpaper
limits and records a SHA-256 digest. Workers keep decoding, thumbnails,
directory reads and writes off the UI thread. The editor retains only
the preview, digest and reference needed for each selected file.

[Color studies](../../libs/crowbar-theme/src/extract.rs) use up to eight
deterministic samples. The study, tone and chosen accent generate the
palette locally. A duplicate also retains the source variant's own
colors so its original settings reproduce the authored palette exactly.
A new source picture replaces that starting point. Selecting or adding
a wallpaper leaves the colors alone. The preview applies the desktop's
access preferences without changing the authored swatches.

A [wallpaper recipe](theme-spec.md#wallpaper-recipes) captures six
colors from the resolved draft before any display adjustments. These
colors travel with the layout. Further palette edits leave the recipe
alone until the person chooses to recolor it.

The [wallpaper editor](../../apps/theme-studio/src/ui/wallpapers/)
has one background task per window. It draws a 384 × 216 thumbnail,
a 960 × 540 preview and seven 144 × 81 style samples. Changing a
setting cancels obsolete work. The next task takes the latest request.
Only a finished frame matching every current choice can enter the
draft. The editor releases superseded images and reuses the accepted
thumbnail. No timer requests new frames.

A draft or catalog bundle stores the recipe bytes in place of an
image. Its digest participates in the same checks as an imported
picture. A wallpaper report reads verified recipes without rendering
them or reading imported pictures. A live study uses a 1280 × 720
desktop preview. For a recipe in a draft, a saved Compare trial or
Apply, the [appearance actions](../../libs/crowbar-actions/src/appearance/pictures.rs)
render one 2560 × 1440 picture on a worker. The shell receives static
RGBA pixels. A personal pin still takes precedence when switching designs.

The [color plan](../../libs/crowbar-theme/src/editing/plan.rs) stores
explicit choices per tone, a shared map of locked roles and an optional
source tone for one companion. Resolve the study or duplicate first,
then local choices and locks. Recompute linked roles from that result.
A lock captures the current swatch without erasing any underlying choice.
Relinking removes one local choice. These locks belong to the private
draft and have no effect on the desktop's personal accent lock.

A companion starts from the source accent in the destination tone.
Explicit source roles lend their OKLCH hue and chroma at the destination
lightness. Destination choices and locks take precedence. The source
remains independent of its companion. This makes the calculation acyclic.
The editor can switch between the pair or generate a different pair
without dropping custom colors.

[Color entry and history](../../apps/theme-studio/src/ui/colors/mod.rs)
stay in the open editor. A valid unfinished value previews on a copy.
Each step records the preceding plan, tone, study and source sample.
The history includes changes to the study, tone or sample made in the
draft view. Undo holds up to 128 steps. A new edit clears Redo.
Changing the study picture or opening another design starts a new history.
The eyedropper samples the bounded preview in memory, compositing alpha
over the window canvas. A design without artwork supplies its own palette.
It needs no screen capture, clipboard read or external picker.

[Measurements](../../libs/crowbar-theme/src/editing/contrast.rs) use
the author's colors, including selection after compositing. Check the
solid selection edge against the resulting tint on all three backgrounds.
If any edge fails, the display links selection to the readable focus ink.
The working example follows that mapping. The three simulations use the
[Machado, Oliveira and Fernandes matrices](https://www.inf.ufrgs.br/~oliveira/pubs_files/CVD_Simulation/CVD_Simulation.html)
at full severity in linear RGB and convert the result to sRGB. The preview
and numbers are illustrations. They cannot predict an individual's vision.
Correction starts with the normal display mapping, honors every draft
lock and must reduce the set of failing pairs for the current tone
without adding a failure. If applying the mapping together would break
a passing pair, try individual improvements. A partial correction shows
the remaining count. Accepting it is one undoable operation.

The [draft store](../../libs/crowbar-actions/src/appearance/drafts/storage.rs)
lives in `$XDG_CONFIG_HOME/crowbaros/theme-drafts/<id>/`. Its private
`draft.json` schema 1 records the controls, stable ID, revision, selected
index, original palette and import report when present, and a digest for
each picture or recipe.
The optional `plan` holds the editable links, choices and locks.
Omission means automatic colors with no companion. The complete plan
participates in revision checks even when the resulting RGB values match.
Numbered directories hold the copies. The first save verifies every
source against its preview. Later opens and saves use the private copies.
Opening rechecks the complete manifest after reading the pictures. This
distinguishes a concurrent save from a damaged picture in the same revision.
The editor and library compare the saved choices, original palette and
ordered picture names and digests. This catches a replacement draft
even when it has the same ID and revision. Picture names and digests
stay private to the store and editor.

The editor keeps read-only handles to the opened copies and a duplicated
theme's wallpapers. If another writer removes or replaces one, the editor
can still save the reviewed bytes. Each read enforces the size limit
and each save checks the digest.

A write stages the full design in a sibling directory, takes the
appearance lock, checks the name and expected manifest, then renames
the new directory into place. Creating a draft refuses an existing
target. Updating one exchanges directories atomically. A stale editor
can keep its work as a separately named draft.

**Save as new theme…** validates the opened manifest and copied images
before adding a separate personal bundle of the current tone. The
private draft keeps both sides of the pair. Neither store edit changes
desktop history or managed applications. **Apply** in **Themes** follows
the catalog path. When deleting a personal design, the action prepares the
replacement for review. Under the lock it verifies the design, each
personal wallpaper's digest or absence, and which theme is active before
removing anything. Canceling keeps the library and desktop intact.

### Local color imports

[Theme Studio](../../apps/theme-studio/README.md#start-a-draft)
runs the [palette reader](../../libs/crowbar-actions/src/appearance/drafts/imports/)
on a worker. The file picker sends `colors.toml` to the
[Omarchy reader](theme-spec.md#omarchy-import). A `.ghostty` or `.conf`
file or a name without an extension selects the
[Ghostty reader](theme-spec.md#ghostty-import). For `.yaml` or `.yml`,
one read supplies both the format and the colors. The shared parser
uses `system` to select [Base16](theme-spec.md#base16-import) or
[Base24](theme-spec.md#base24-import). Without it, extended slots
select Base24. The result is an unsaved design. The `theme create`
action supplies the format explicitly, runs the same reader, assigns
the requested name and saves revision 1. A conflicting declaration
stops the import.

For a public Omarchy repository, the
[GitHub reader](../../libs/crowbar-actions/src/appearance/drafts/imports/omarchy/github.rs)
resolves the requested ref or `HEAD` to a commit. It asks the GitHub API
for the root tree and, if present, the `backgrounds` tree. Each listing
must be complete and fit 256 KiB and 64 entries. It constructs raw file
URLs at that commit for the [allowlisted data](theme-spec.md#omarchy-import)
and verifies each size. Only the marker's presence and size matter.
No archive, clone, redirects or URLs supplied by a listing are needed.
The reader runs `/usr/bin/curl` with an empty environment and no user
configuration, caps the response body and checks for cancellation while
waiting. Each request has 30 seconds and the import has two minutes.
Fetched pictures use temporary file handles with no public path.
Closing the import cancels the worker and discards any late result.
The editor waits for a visual edit before starting desktop preview.

All readers share file limits, public label and RGB validation and
tone inference. Only the GitHub reader starts a process or uses the
network. Conversion runs offline and installs no packages. Local readers
open regular files without following links. The YAML and Ghostty readers
read only the selected file. Importing a Ghostty theme never calls the terminal,
follows configuration references or writes managed colors.
The Omarchy reader budgets the picture bytes before decoding and
keeps an open handle, a thumbnail and a digest per picture. The
first save checks those bytes against the preview. A replacement at
the same path cannot change the picture held by the editor. A write
to the opened picture invalidates the save.

The starting palette uses the same color plan as a duplicate. The
optional `design.import` report records the original source label,
credits, inferred roles, skipped fields and export restrictions.
For Omarchy, `mapping` records the supplied depth and syntax roles
and the priority of named terminal colors. For Base24, it describes the original desktop assignments,
terminal white and the bright ANSI order. For Ghostty, it describes
the cursor, selection and indexed palette. The terminal uses Line as
its selection background and derives legible text from Text. A supplied
selection foreground stays in the report. The report travels with the
draft across edits and participates in revision checks. The
stored `private-pictures` rule determines the sharing notice.
Individual draft queries include the report. Pages of summaries
omit it. A catalog save or portable export retains the public credits.
The source path and unconverted settings stay out of both.

### Agent artwork

For the person, the [artwork action](../../libs/crowbar-actions/src/appearance/drafts/artwork.rs)
asks Lever for `capability-status` on the person's socket. It checks
the peer UID and gives the handshake and check two seconds in total.
Lever resolves the image generation capability. If it is off, unavailable
or ambiguous, Theme Studio points to Lever Settings and offers the local
procedural generator. Checking sends no thread history, prompt or image.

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
format, dimensions and digest and uses the local draft picture decoder.
The temporary output goes away on success or failure. Cancel, Escape,
window close and terminal interruption signal cancellation. The worker
checks for cancellation while waiting, sends `cancel-capability` for
this request and ignores late results. Studio keeps the window open until
the worker removes its temporary files. Cancellation and publication
compete for a single decision immediately before the draft store's
atomic rename. A cancelled request cannot publish a draft.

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

Both paths use a generic picture name, verify the staged copy and
publish revision 1 under a random ID. The `artwork` marker keeps the
picture in private draft review. It cannot reach a desktop preview,
catalog save or Apply. Like other imported pictures it stays out of
[portable export](#portable-export) even after Keep.

Keep and Discard work without a harness. Both check the saved record,
picture digest and file list under the appearance writer lock. Keep
publishes an ordinary draft with the reviewed edits at revision 2.
Discard ends a matching preview for this caller and removes just
the temporary draft. Another client's Keep or Discard invalidates an
open decision. Studio can save the open edits as a separate copy.
Applying the kept draft uses the same review as any saved design.

### Warmer suggestions

The [shared action](../../libs/crowbar-actions/src/appearance/drafts/suggestions.rs)
reads the saved appearance and a catalog palette under the appearance
lock. Without an explicit ID it checks that the current catalog entry
still matches the saved design. It includes the source design's local
accent and keeps a personal lock separate. [Honey, Clay and Rosewood](../../libs/crowbar-theme/src/editing/warmth.rs)
tint the surfaces and foregrounds in OKLCH. When contrast correction
has to replace the surfaces, each treatment tints the readable fallback
and checks contrast again. The designs retain the tone and palette
credit. The action takes no picture or window input.

The report compares the source and each proposal after applying the
accent lock and readability corrections, before Studio Mode and high
contrast. It resolves the original palette with the lock taking precedence
over the local accent. The editable draft keeps that local accent underneath
the lock. The report names the display settings and desktop revision.
The editor's swatches and color measurements show the designs. Its
sample scenes also apply the desktop fonts, lock and display settings.

One [private file](../../libs/crowbar-actions/src/appearance/drafts/storage/requests.rs)
under `theme-drafts/` publishes the three revision 1 records together.
Each ID combines a random request key and its position. The set stays
available across restarts. Saving a suggestion writes a regular draft
directory at the same ID with the next revision. It takes precedence
over the temporary record. Dismissing the set removes only the request
file. Both operations use the same lock and check the saved state.

### Applying a saved draft

[Apply draft](../../apps/theme-studio/README.md#apply-a-draft) is an
explicit choice outside a trial. Studio checks the opened snapshot
and reviews the current appearance. The command checks the supplied
draft revision and requires a desktop revision. The action refuses
unsaved edits and an active trial owned by the caller.

The [catalog writer](../../libs/crowbar-actions/src/appearance/themes/catalog.rs)
stages the personal theme with the selected picture first. Under the
appearance lock it checks the desktop revision, complete saved draft,
staged theme and image digests. It refuses an existing name. It carries
the current fonts, icons and cursor into the new design and keeps locks
and any pinned picture. If publishing the selection fails, the writer
tries to move the theme back to staging. A successful selection records
one appearance revision. Undo restores the desktop and leaves the personal
theme available. The draft remains independent of both.

### Comparing drafts

[Compare](../../apps/theme-studio/README.md#compare-drafts) takes a snapshot
of the working design and the available draft summaries. Resolving a tone
from a summary needs no picture read. Both sides use the same
[scene inputs](../../libs/crowbar-theme/src/review/scenes.rs), renderer and
scroll position. The [comparison](../../libs/crowbar-theme/src/editing/comparison.rs)
compares all 36 resolved roles before display adjustments. It identifies a
representative use by role, including a specific token, button state or
ANSI slot. The samples use readable display colors. Changing the simulated
tone leaves the plan, selected tone in the editor and Undo stack alone.

**Try on desktop** requires a saved side. Artwork awaiting Keep stays
in the simulator. The [draft action](../../libs/crowbar-actions/src/appearance/drafts/trial.rs)
binds its ID, revision and simulated tone to a SHA-256 fingerprint of the
saved choices, color plan, original palette, ordered picture names and
digests, and that tone. The launcher verifies the fingerprint, checks
the selected picture against its digest and rechecks the manifest after
decoding. A pinned photo takes precedence and skips decoding. The trial
keeps the desktop fonts, icons, cursor and locks without taking adjustments
from a catalog entry of the same name. The owner receives the draft identity. The shell and
native watchers get a temporary identity and generic labels.

The editor owns the connection while the launcher prepares and displays
the trial. Escape, Cancel and closing the editor release it, even during
staging. A late reply belongs only to the comparison that opened it.
The [desktop trial rules](#apply-preview-and-recovery) govern expiry,
lock and restoration. A private trial cannot publish a theme or a desktop
revision. To keep the design, end the trial and [apply the saved draft](#applying-a-saved-draft).

### Portable export

[Theme Studio](../../apps/theme-studio/README.md#export-a-theme) asks
Files for a new name and runs the [export action](../../libs/crowbar-actions/src/appearance/export/mod.rs)
on a worker. The editor checks its opened snapshot against the saved
draft. The command requires a draft ID and revision or an explicit local
bundle. All callers supply the destination before review.

The draft retains the public credit for a copied collection palette and
records which recipes the author generated. A personal catalog copy
carries the palette credit in its optional `credits` field. Duplicating
that copy preserves the credit even if the original is unavailable.
Updating a copied recipe with identical settings keeps it private.
The action checks the saved recipe digests and the draft manifest and
resolves all three tones independently of desktop preferences.

For a local release, [resolution](../../libs/crowbar-theme/src/validation/resolution.rs)
reads only the supplied parent chain. The [portable copy](theme-spec.md#portable-folders)
contains the resolved choices and cleared art. Review reports the public
credits, license files, exclusions and each variant's wallpaper order and
fallback. The SHA-256 review code covers the request, the destination
directory's identity, the report, the manifest, the notices and the
output artwork digests. A draft also contributes its saved fingerprint.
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
design’s wallpaper. The catalog puts a carried wallpaper first.
A later explicit choice for that design takes precedence.
Accents, fonts, icons and cursors remain in the appearance record
under their existing IDs and origins.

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
Older editions stay on disk. No catalog decision writes the active
appearance, its history or application settings. The saved revision
owns the displayed pixels. Studio checks the palette and picture
before marking a release active and verifies the displayed catalog
entry again when applying it. A pinned personal picture stays in place.

Each edition in the selection records a digest for each distinct
wallpaper filename paired with the SHA-256 of its accepted file.
Apply and catalog trials check that pair for the chosen picture,
including artwork resolved from parents. They recheck the file under
the writer lock before committing the saved pixels. This keeps Apply
independent of the other pictures and of the original download.

## Action contracts

The [appearance commands](../../libs/crowbar-actions/README.md#themes-and-backgrounds)
read and edit built-in preferences with `appearance get` and `appearance set`.
`theme list` pages through the catalog with favorites and recent ranks.
`theme favorite ID [--remove]` changes the private list without recording
a desktop change. `theme validate` checks a local bundle and
`theme apply ID [BACKGROUND]` chooses a catalog design.
`theme preview ID [BACKGROUND]` tries a choice, `theme cancel TRIAL_ID`
drops it and `theme apply ID --trial TRIAL_ID` keeps that exact selection.
`theme preview --draft ID --expected-revision N [--variant TONE]`
tries a private draft with its selected picture. Only a catalog preview
can be kept. `appearance get` includes the caller's trial when one is active.
`theme artwork` checks for generation and handles an artwork trial.
`theme suggest [--from ID]` prepares three editable drafts.
`theme suggest --cancel REQUEST` dismisses the remaining temporary drafts.
`theme apply --draft ID --expected-revision N --expected-appearance M`
adds and selects the reviewed design.
`wallpaper set BACKGROUND` and `wallpaper next` use the active design.
`wallpaper pin PATH` pins a local picture. `wallpaper follow` releases it.
An explicit wallpaper selection also releases it. `appearance get`
reports `wallpaper_pinned` independently of history pins.
The `appearance sync` action retries app settings for the latest save.
`appearance history` lists local changes and `appearance pin` retains one.
`appearance remove` deletes a prior unpinned entry after review.
`appearance restore` brings back a saved choice and `theme undo` reverses one edit.
The saved appearance identifies the catalog entry, theme background,
wallpaper origin and pixel revision even in Studio Mode. Each change
reports the choice it committed. A pending Undo decision or a request
that leaves the desktop unchanged reports the current choice.

The table includes proposed actions and extensions to these contracts.
Update the command, generated catalog and readers together.

| Action | Input | Observable result |
| --- | --- | --- |
| `appearance get` | Optional app or field | Committed identity, revision, effective values and sources, with any trial identified separately |
| `appearance set` | Partial typed edit and expected revision | Changed fields and resulting revision. Omitted values survive |
| `appearance sync` | No arguments | Current revision and status for each app |
| `theme list`, `theme validate` | Catalog filters or local bundle | IDs, variants, favorites and coverage, or validation findings |
| `theme preview`, `theme cancel` | Catalog choice, saved draft revision and optional tone, or trial ID | Trial ID, sequence, base revision and any draft choice, or restored current revision |
| [`theme artwork`](../../libs/crowbar-actions/README.md#agent-artwork) | No arguments to check, offer plus prompt and optional reference to generate, offer plus picture to return, or draft ID to keep or discard | Availability, a private draft for review, or the result of the decision |
| [`theme suggest`](../../libs/crowbar-actions/README.md#warmer-suggestions) | Optional catalog ID, or a request ID to dismiss | Three private draft choices with changed colors, fonts, locks and desktop revision, or a dismissal count |
| `theme apply`, `theme random` | Catalog selection, trial ID, chosen draft with both revisions, or favorites filter | Actual chosen ID, revision and integration results |
| `wallpaper set`, `wallpaper next` | Named theme background or no arguments | Source, pin state and effective background |
| `wallpaper pin`, `wallpaper follow` | Local image path or no arguments | Pinned picture or restored theme background |
| `appearance history` | Optional local day, minute on that day, Agent filter and older-page cursor | Local changes, next cursor and, for a search, match count, resolved filters, status and desktop revision |
| `appearance pin` | Retained revision, optional removal and optional expected revision | Resulting pin state |
| `appearance remove` | Unpinned prior revision and optional expected revision | Removed revision and unchanged desktop revision |
| `theme undo` | Latest or named edit, optional Agent check, review or overlap decision and expected revision | Proposed or applied changes, overlapping values, saved choice and any app updates |
| `appearance restore` | Retained revision and optional expected revision | Restored fields, saved choice and any app updates |
| `appearance reset` | Recovery request | Safe appearance and paused automatic changes |
| `theme drafts`, `theme create` | Offset, detail request, or name and optional source, choices and role colors | Page of summaries, individual details, or a new draft at revision 1 with its contrast pairs below target and any [import report](#local-color-imports) |
| `theme edit`, `theme save` | Draft ID, reviewed revision and edit or catalog name | Edited draft summary with its contrast pairs below target, or an independent personal theme ID and name |
| [`theme export`](../../libs/crowbar-actions/README.md#export-a-theme) | Saved draft or local release, new destination and optional review code | Credits, included and excluded files, fallbacks, review code and whether the folder was written |
| [`theme download`](#installed-releases) | Public GitHub repository, exact commit and archive SHA-256 | Private download ID and byte count |
| [`theme install`](#installed-releases) | Local package or download ID, optional review, digest and alias | Family ID, version, variant IDs, warnings, digest and whether the release was installed |
| [`theme update`](#release-updates) | Installed family ID, optional package, download ID, pin, unpin or rollback, optional acceptance code | Selected and proposed releases, changes, missing assets, conflicts and review code. Confirmation changes only the catalog |
| [`profile list`](../../libs/crowbar-actions/README.md#appearance-profiles) | No arguments | Current revision and saved names, themes, variants and styles |
| `profile save` | New name and optional expected revision | Saved combination without a desktop change |
| `profile compare` | Optional starting name and target name | Resolved choices, differences, availability and review codes |
| `profile apply` | Name and optional review code | Resulting appearance revision and any app updates |

For example, these proposed CLI commands let a person compare two themes,
keep one, adjust it and take back just the accent edit.

```sh
crowbar theme list
crowbar theme preview nord
crowbar theme preview tokyo-night
crowbar theme apply tokyo-night
crowbar appearance set --accent '#ff8c42'
crowbar theme undo
```

A second preview from the same terminal replaces its first trial. Bind
a trial to the invoking client context and verify ownership on replacement,
Apply or Cancel. Applying a different selection resolves it afresh.
Use `appearance set` for common fields such as accent, style and typography. Give new operations
such as pinning the same typed coverage as their controls. Mark
queries read-only and changes, including temporary trials, as mutating.
Personal appearance changes require no root. Never let a package request
installation of software. Return structured invalid-input, conflict,
unavailable and I/O errors. Keep private paths out of shell replies.

For each action include description, typed decoding, dispatch, CLI help,
parity rules and tests of the generated catalog. Each Fulcrum wire change
extends the [shell control fixtures](../../compositor/tests/fixtures/shell-control/)
and readers on both sides, with CI classification. The shell uses
`set_theme` for peers without a supported frame protocol or after a refused
`set_frame_style` request. Keep all work within the
[guardrails](../architecture.md#guardrails).
