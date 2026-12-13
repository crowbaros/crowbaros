# How an appearance reaches the desktop

[Appearance](README.md) · [Architecture guide](../architecture.md#patterns-to-follow) · [Theme format](theme-spec.md)

## Current save path

The [catalog](../../libs/crowbar-theme/src/store/mod.rs) merges embedded,
system and personal themes. The active snapshot in `current-theme.json`
includes a theme ID. A newer `appearance.json` takes precedence, although
its [preferences](../../libs/crowbar-theme/src/preferences.rs) distinguish
only three built-in choices.

The [Settings save](../../apps/studio-settings/src/pages/appearance.rs)
uses [`save_checked`](../../libs/crowbar-actions/src/appearance/store.rs)
to distinguish an explicit built-in selection from a motion or Studio Mode
edit. [Catalog apply](../../libs/crowbar-actions/src/appearance/themes.rs)
and [Viewer](../../apps/viewer/src/wallpaper.rs) use the same lock as
Settings. An [edit revision](../../libs/crowbar-actions/src/appearance/revision.rs)
includes the catalog ID, selected background and wallpaper identity.
Changing one dark theme for another or replacing a personal picture
can conflict with a draft even when the legacy preferences look unchanged.

The [checked save tests](../../libs/crowbar-actions/src/appearance/tests.rs)
cover disjoint edits, overlapping fields, damaged artwork and recovery
after a failed publication. An ordinary write failure can be rolled back.
Surviving a crash between legacy writes requires the migration below.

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
| `crowbar-theme` | Validate bundles and resolve inputs into one effective appearance with value sources. Own preference types, store names, migration and config renderers. Keep GPUI and Wayland out |
| `crowbar-actions` | Implement each named change, coordinate persistence, conflict handling, recovery and app integration. Provide typed queries and notifications |
| `crowbar-ui` | Map a resolved snapshot to native controls, typography and component themes. Subscribe once per client and redraw affected surfaces |
| Studio Settings, Theme Studio, Viewer and other apps | Hold local drafts, call actions, display results and errors. No competing writers |
| Launcher service | Serve the shell on behalf of the person's account. Send bounded metadata and decoded pixels with no personal paths. Coordinate desktop trials through the same actions |
| Shell | Draw and inspect shell surfaces, including the Agent drawer. Ask the launcher service for personal state. Forward validated frame settings to Fulcrum |
| Fulcrum | Own frame rendering, effects support and recovery gesture. Keep asks, the confirm gesture and protected indicators outside theme control |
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
Other apps use the profile. Keep these examples as table-driven tests.

## Storage and migration

Use a versioned record of intent for the person's account. It names the
theme release and variant, style, wallpaper source and placement, personal
adjustments, locks, app choices, profile, rules and accessibility settings.
Give every commit a monotonically increasing revision. Reference immutable
assets and history records by ID. Keep large pixels outside the record.
The resolved snapshot and app configs are reproducible outputs.

1. Read the [legacy fixtures](../../libs/crowbar-theme/tests/fixtures/saved-appearance/README.md)
   through the existing readers. Preserve a valid active ID, matching
   background and actual appearance, including any custom palette. Where a
   newer legacy choice and custom ID disagree, preserve both inputs and
   show the conflict. Never silently replace a custom design with Dark.
2. Retain Studio Mode, reduced motion and original wallpaper pixels. Match
   normalized pixels against the active bundle when possible. If the
   source is ambiguous, retain the image locally and let the person choose
   **Keep across themes** or **Follow theme**. Never export it by inference.
3. Validate the migration, stage a private backup and publish the new
   record once under the shared lock. Repeated startup must give the same
   result. Refuse to overwrite corrupt or newer data. Offer recovery from
   a known-good revision or the embedded fallback with a diagnostic.
4. Move readers and writers together. Keep legacy commands and v1 bundles
   working through adapters. If legacy files remain for compatibility,
   regenerate them from the committed record. Once migrated, ignore their
   modification times as a source of authority. Exercise rollback from
   the backup before dropping a compatibility writer.

## Apply, preview and recovery

**Apply.** Stage and validate the proposed change, decoded assets and
resolved values. Under one per-person lock, check the expected revision
and bundle identity again. Merge disjoint edits against the latest state.
Return overlapping fields and current revision on conflict, keeping the
draft. An explicit personal change supersedes an unattended change. Suppress
scheduled switches during edits. Do not retry conflicting Agent edits blindly.

Write a complete immutable revision and atomically replace the private
reference to the active revision last. Include the history link in that
commit. Failure before publication leaves the previous state intact.
Keep referenced assets until no active, retained or pinned revision needs
them. Use [`crowbar-fs`](../../libs/crowbar-fs/README.md) for private,
bounded reads and atomic writes. Never assume a series of file renames
is a transaction.

**Notify.** Publish a revision event after commit. Replace the
[UI polling interval](../../libs/crowbar-ui/src/theme.rs) and
[shell polling loop](../../apps/shell/src/theme_catalog.rs) with change
notifications. Use the existing watcher pattern for committed state and
launcher notifications for the shell. Subscribe before reading the initial
snapshot. Coalesce duplicate events, discard older generations and reread
after a gap, overflow or reconnect. A client starting mid-trial needs both
the saved revision and the active trial. Keep a static desktop idle.

**Preview.** The launcher service maintains a temporary desktop trial with
an owner, base revision and increasing sequence. Share it with participating
clients, including apps running as the person. Provide a bounded lifetime
for a one-shot CLI or Agent trial with explicit keep and cancel controls.
Drop a connected owner's trial on disconnect, expiry, lock or service
restart. A personal preview takes precedence over an Agent request. A
second owner cannot silently replace an active personal trial.

A preview changes no durable preferences, history, portal settings or
external app files. Sequence numbers prevent slow work arriving late.
Enter commits the exact validated choice through Apply. Escape discards
the overlay and reveals the latest commit, including unrelated changes.
Cancellation must never reapply an old snapshot as a new write.

**Project.** After commit, update managed files and request supported
reloads. Check the revision before replacing outputs and retry only the
latest state after interruption. Return per-app warnings for unavailable,
restart-required or failed integrations. Preserve unrelated configuration
and offer a retry without another history entry. A failed projection never
reports the whole operation as an uncommitted change.

**Undo.** Store the affected fields, before and after values, source, time
and release references locally. Restore by creating a revision. For selective
Undo, reverse only fields still matching that edit and present overlaps.
Keep 30 committed appearances plus pins. Render history from fixtures.
Exclude history from sync. Recovery uses built-in defaults independently
of the installed catalog, pauses rules and retains personal work. Fulcrum
can draw safe frames immediately and request the account-side reset through
the shell and launcher. The terminal action must work without a healthy GUI.

## Action contracts

These are proposed two-word catalog names and arguments. Only
`appearance get` and `appearance set` in this table are established
appearance commands. Retain their legacy inputs and document the transition
for strict output readers. Add a versioned result for full identity and
revision before changing any existing response shape.

| Action | Input | Observable result |
| --- | --- | --- |
| `appearance get` | Optional app or field | Committed identity, revision, effective values and sources, with any trial identified separately |
| `appearance set` | Partial typed edit and expected revision | Changed fields and resulting revision. Omitted values survive |
| `theme list`, `theme validate` | Catalog filters or local bundle | IDs, variants, favorites and coverage, or validation findings |
| `theme preview`, `theme cancel` | Selection or trial ID | Trial ID, sequence and base revision, or restored current revision |
| `theme apply`, `theme random` | ID and variant, trial ID, or favorites filter | Actual chosen ID, revision and integration results |
| `wallpaper set`, `wallpaper next` | Local image or theme background, optional display | Source, pin state and effective background |
| `theme undo`, `appearance restore` | Last change or retained entry | Restored fields, conflicts and new revision |
| `appearance reset` | Recovery request | Safe appearance and paused rules |
| `theme create`, `theme edit`, `theme export` | Draft inputs, patch or destination | Draft ID, validation, excluded assets or package result |
| `theme install`, `theme update` | Validated local bundle or pinned source | Installed identity or update comparison, with activation separate |
| `profile apply`, `profile save` | Profile ID or named combination | Applied revision or saved definition |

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
Use `appearance set` for common fields such as accent and style. Give new operations
such as rule editing and pinning the same typed coverage as their controls. Mark
queries read-only and changes, including temporary trials, as mutating.
Personal appearance changes require no root. Never let a package request
installation of software. Return structured invalid-input, conflict,
unavailable and I/O errors. Keep private paths out of shell replies.

For each action include description, typed decoding, dispatch, CLI help,
parity rules and tests of the generated catalog. Each Fulcrum wire change
extends the [shell control fixtures](../../compositor/tests/fixtures/shell-control/)
and readers on both sides, with CI classification. Today `set_theme`
carries only three colors. Add capability negotiation and bounded geometry
and material fields before offering new effects. A missing capability
must still yield usable frames. Keep all work within the
[guardrails](../architecture.md#guardrails).
