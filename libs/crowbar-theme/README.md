# crowbar-theme

Pure Rust theming library for CrowbarOS with zero GPUI or Wayland dependencies.

## What it provides

- **Built-in palettes** (`src/builtin.rs`): [Nullkeel](../../docs/appearance/nullkeel.md) Dark, Light, Black, Paper and Mono, Warm Paper, neutral Studio Mode and community palettes.
- **WCAG 2.1 contrast helpers** (`src/color.rs`): RGB/HSL conversion, hex formatting/parsing, `relative_luminance`, `contrast_ratio`, and hue-preserving `ensure_contrast`.
- **[The Agent's color](src/agent.rs)**: `ThemeColors::agent` derives the [color of a thread's window](../../DESIGN.md#the-agents-color) for each palette, apart from its accent, focus and line.
- **[Offline color studies](src/extract.rs)** turn an image sample into Natural, Muted, Vivid or Monochrome colors for dark, light or warm paper. [Theme Studio](../../apps/theme-studio/README.md) and the [draft actions](../crowbar-actions/README.md#editable-theme-drafts) use the same generator.
- **[Warmer palettes](src/editing/warmth.rs)** use OKLCH to tint surfaces and neutral inks toward Honey, Clay or Rosewood. A personal accent lock leaves the underlying accent out of the tint. The [suggestion action](../crowbar-actions/README.md#warmer-suggestions) compares readable colors in the original tone.
- **[Semantic colors](src/editing/)** resolve the study, per-tone choices, shared locks and companion. The editor measures 80 foreground and background pairs, simulates three color vision deficiencies and previews a lock-aware correction. The [optional details](../../docs/appearance/theme-spec.md#optional-color-details) supply control fills, selection and Editor inks.
- The [OKLCH color plane](src/editing/plane.rs) samples lightness from white to black and chroma from 0 to 0.4 at a fixed hue. `max_srgb_chroma` finds the first sRGB edge from neutral. Near blue, red can cross zero twice. `SrgbGamut` includes both intervals, clamps to the nearest edge and lets arrow keys cross the gap. `ColorPlane` returns RGBA pixels, the selectable gamut and WCAG pass and boundary masks. `ContrastTargets` uses a role’s measured pairs under the chosen Vision simulation or an accent sample’s 4.5:1 requirement on all three surfaces. `ColorPlan::contrast_targets` also follows linked button text, hover and pressed fills, focus, selected rows and terminal colors as the candidate changes. Explicit choices and locks stay in effect.
- **[Review scenes](../../apps/theme-studio/README.md#review-scenes)** supply synthetic app and shell content, palette measurements and static accessibility and effect fallbacks for Theme Studio and its automated checks. [Draft comparison](src/editing/comparison.rs) pairs the same scenes and identifies a representative control for each changed role, including linked values, before display adjustments.
- **Theme store** ([`src/store/`](src/store/)) discovers embedded, system (`/usr/share/crowbaros/themes`) and [installed releases](#installed-releases) alongside personal (`$XDG_CONFIG_HOME/crowbaros/themes`) bundles. It publishes one [saved revision](#saved-revisions) and tracks changes to its active reference.
- **Offline validation** ([`src/validation/`](src/validation/)): Check a local v1 or v2 theme, its palette and referenced files through [`crowbar theme validate`](../crowbar-actions/README.md#theme-validation).
- **Built-in choices** ([`src/preferences.rs`](src/preferences.rs)) give Studio Settings and the command their theme, wallpaper, motion and Studio Mode values. The saved record also keeps the selected design and its unmasked palette.
- **Appearance identity** (`ThemeStore::load_identity`) pairs the active catalog ID and theme background with the built-in wallpaper choice or the revision and origin of the displayed pixels. Studio Mode neutralizes colors and keeps the catalog selection. The [shared cases](tests/fixtures/saved-appearance/README.md) cover two dark IDs, personal and bundled images, a retained image from a different theme and unmarked pixels.
- **Wallpaper** ([`src/wallpaper.rs`](src/wallpaper.rs)) defines bounded RGBA files. The 32-byte header holds an eight-byte signature, two little-endian 32-bit dimensions and a fresh 16-byte revision. Catalog apply uses `CBWPBG02` and Viewer uses `CBWPPH02`. An unmarked `CBWPRG01` image has unknown origin. Viewer can restore the built-in selection through the appearance actions.
- **[Wallpaper recipes](#wallpaper-recipes)** keep generated designs editable with a seed, bounded controls and six sRGB colors.
- **[Procedural wallpaper](#procedural-wallpaper)** draws bundled artwork at the physical display size with the optional `procedural` feature.
- **Per-app config renderers** (`src/generators.rs`): `render_ghostty` (`crowbaros/ghostty.conf`), `render_foot_ini` (`foot/theme.ini`), `render_gtk_css` (`gtk-3.0/colors.css`, `gtk-4.0/colors.css`), and `render_gtk_settings`, which sets GTK 3's dark preference, `gtk-application-prefer-dark-theme`, in `gtk-3.0/settings.ini` and keeps the person's other GTK settings.

## Installed originals

The shell's [Quick Theme Switcher](../../apps/shell/README.md#quick-theme-switcher)
previews each design with its remembered wallpaper, initially the first
of five. A pinned picture stays across designs. Enter saves the displayed
choice. Studio Mode keeps the choice behind its neutral canvas.

[Theme favorites](src/store/revisions/favorites.rs) live in the private
`theme-favorites.json` file beside the appearance directory. The store
keeps up to 128 unique pairs of catalog ID and personal or installed
origin, newest first. It checks the catalog entry under the appearance
lock and replaces the file atomically. A favorite creates no appearance
revision or history entry. A personal copy and a built-in design with
the same ID have independent stars.

| Default entry | First wallpaper | Other entry | First wallpaper |
| --- | --- | --- | --- |
| [Afterglow](collection/afterglow/README.md) | Last Light | Afterglow Daylight | Salt |
| [Dusk](collection/dusk/README.md) | Lilac Exchange | Dusk Daylight | Rooftop Choir |
| [Ember](collection/ember/README.md) | Open Vein | Ember Daylight | Ash Isle |
| [Evergreen](collection/evergreen/README.md) | Cloudbreak | Evergreen Daylight | Stillwater |
| [Glacier](collection/glacier/README.md) | Soundings | Glacier Daylight | First Light |
| [Graphite](collection/graphite/README.md) | Lightwell | Graphite Daylight | Quarry |
| [Porcelain](collection/porcelain/README.md) | Sunlit Clay | Porcelain Dark | Inlay |

Both `Theme::variant_label` and `SavedAppearance::variant_label` report
the installed variant, including community names such as Frappé and
Moon. A personal v1 theme reports its tone even if it shares an ID with
an installed variant.

The default variant uses the family ID. The other uses its suffix,
such as `ember-daylight` or `porcelain-dark`. A v1 system entry with
the same ID takes precedence. A personal entry wins over both.

[Base](../../base/host/install-originals.sh) and the
[store](src/store/collection.rs) share the [list of originals](collection/originals.txt).
Each folder in `/usr/share/crowbaros/themes/collection` contains its
credited manifest and one copy of the art. The seven manifests and 35
WebPs total 9,103,430 bytes. With the MIT notice in
`/usr/share/licenses/crowbaros/themes.LICENSE` the installed files total
9,104,509 bytes, before filesystem overhead or compression.

## Installed community themes

The same installer and store use [eight community families](collection/community.txt)
with 24 choices and two WebPs per family. The list pairs each folder with
its MIT notices. Each family guide in the [inventory](../../docs/appearance/collection.md#community-families)
gives the installed IDs and default pictures. For example, `nord` opens
on Long Night and `nord-light` opens on Short Day. One Dark and One Light
use `one-dark` and `one-light`. Combined with Nullkeel and the originals
there are 44 choices.

Installed variants take the place of their embedded fallbacks by ID.
If the family is absent, the embedded Catppuccin Mocha, Tokyo Night,
Nord and Gruvbox Dark choices use the same reviewed palettes with
shell PNGs. Community WebPs use the static wallpaper path.

Discovery reads inline palettes and local wallpaper names for the listed
system families only. It starts each cycle at the variant's default,
skips missing files and leaves an empty list if all the pictures are
unavailable. It does no decoding. The [catalog test](tests/families/installed.rs)
compares every palette, order and picture with the offline resolver.
The launcher checks and decodes a selected image before publication.
Personal folders still use v1. Author releases have separate indexes.

## Installed releases

The [install action](../crowbar-actions/README.md#install-a-theme)
passes bounded files to `validation::resolve_package`. Supply any exact
parents nearest first, each as a separate `PackageFiles` map. The reader
shares the v1 and v2 resolver with [local validation](#theme-bundles)
and requires all referenced files in the package. A v1 background
cannot be filled in from the shell's assets during installation.

`ThemeStore::installation` reads the selected index for an installed
family. Without a [selection](src/store/releases/selection.rs) this is
`theme-releases/ID/release.json` in the account's CrowbarOS configuration
directory. `ThemeStore::installed_releases` keys the selected indexes by
their immutable roots, including `versions/DIGEST`. Each index carries
all the variants. Discovery reads no pictures and skips a family if a
variant would shadow a system choice. Personal overrides keep their
existing priority. Installed choices use the installed origin in the
appearance store, so saving a personal copy leaves the author files
intact. The catalog watcher follows publication, selection, index
replacement and changes in the chosen release's artwork folders.

[Review and rollback](../crowbar-actions/README.md#review-theme-updates)
keep the previous release available. A catalog entry already held by
a reader continues to resolve its own artwork. A saved appearance
keeps the exact displayed pixels and omits the installed release's
source path. The selected edition may have different bytes under the
same filename.

`ThemeStore::release_source` looks up a parent by its original family
ID in the shipped collection or a canonical installation. The resolver
checks the requested version and variant. An installation retains the
[exact parent pins and its own resolved art](../../docs/appearance/architecture.md#installed-releases).

The [image helpers](src/images.rs) reduce catalog pictures to the
desktop's dimensions and RGBA pixels before making thumbnails. Stored
wallpapers use the same final reduction to at most 384 × 216 pixels.

## Saved revisions

A new account uses Nullkeel Dark and Signal Feather with reduced motion
on. Studio Mode and high contrast start off. `ThemeStore::display_appearance`
returns this choice as revision zero until the first save. `saved_appearance` returns
`None` for an empty account. Neither call writes files or takes the
writer lock.

The [store](src/store/revisions/mod.rs) publishes choices in
`$XDG_CONFIG_HOME/crowbaros/appearance/` (default
`~/.config/crowbaros/appearance/`). It creates private directories with
mode 0700 and files with mode 0600. Reads are bounded and require regular
files owned by the person with a single link. Paths cannot traverse
symbolic links.

| File in `appearance/` | Purpose |
| --- | --- |
| `active.json` | Store schema version 2, revision number, SHA-256 of the committed record, pins and predecessor links for removed entries |
| `revision-<sha256>.json` | Immutable selection, previous record ID, time, operation, prior values for changed fields, theme ID, name, tone, personal or installed origin, unmasked palette, personal accents and lock, selected background, wallpaper choice and pixel metadata, Studio Mode, reduced motion, high contrast and text size |
| `wallpaper-<sha256>.rgba` | Immutable header and pixels for a personal or bundled image |

The [actions](../crowbar-actions/README.md#concurrent-edits) take
`appearance.lock` beside the directory and check the draft against the
current choice. The writer stages and verifies immutable objects. On
the first save it renames the prepared directory into place without
replacing any existing store. Later commits publish the new `active.json`
with one atomic rename. A reader that already opened the old `active.json`
can finish reading it after the rename removes its last link. The reader
still checks ownership, the record digest and the wallpaper header. Saving or
transferring pixels also checks the full digest.

Studio Mode shows neutral colors and hides the wallpaper. Turning it off
reveals the saved palette and picture. A missing catalog entry leaves the
saved ID, colors and pixels intact. The store matches the recorded design
and its `personal_theme` flag before using an installed path. A personal
copy can share an ID with an installed theme. Applying the built-in
explicitly still selects its embedded palette.

### Personal accents

The [field resolver](src/personalization.rs) gives the displayed
`value` and its `source` alongside the underlying `choice` and
`choice_source`. The [precedence tests](tests/personalization.rs)
exercise a locked font, an app preference, a profile and the remaining
[levels](../../docs/appearance/architecture.md#which-value-wins).
Protected surfaces, accessibility, Studio Mode and display fallbacks
can override presentation without erasing the choice.

Accent is the first field you can edit in the
[inspector](../../apps/studio-settings/README.md#personal-accents).
A lock wins across themes. Unlocking reveals the selected theme's
adjustment or the author's color. `SavedAppearance::colors` keeps the
author's palette for catalog matching. `accent` explains which color
wins. `effective_colors` produces the palette for display and app files.
For a personal accent, the contrast target is 4.5 to 1 against the
canvas and both surfaces and for the label against its fill. If adjusting
the requested color for individual surfaces falls short, the resolver
tries the author's accent and shades of gray. If none reach the target,
it uses the candidate with the strongest contrast on its weakest surface.
The requested color stays saved.

[Display colors](src/accessibility.rs) check the result across the
canvas and both surfaces. Text, muted and status ink must also work
on the selection tint composited over each surface. The focus color
defines that tint. Adjust it before checking the other roles. A design
without usable ink or with incompatible backgrounds falls back to
Nullkeel Dark or Light for display. The original palette, personal
adjustments and locks remain available. `ContrastMode::Adjusted`
identifies a readability repair.

[Extraction](src/extract.rs) chooses the control edge against the
raised surface, then the focus color against that edge. It uses the
resulting selection tint for text and status colors. All 16 terminal
colors must be readable against the canvas.

`AppearancePreferences::display_colors` applies Studio Mode and the
person's high contrast choice to each preview or saved design. High
contrast uses a dedicated palette for the tone. Its surface style
has full opacity, a two-pixel frame border and no shadow.
`skip_transitions` takes effect when either reduced motion or high
contrast is on. [Recovery](#recovery) preserves both switches.
Restore and Undo can change them as part of an explicit history edit.

The [store](src/store/revisions/personalization.rs) keeps adjustments for
up to 128 designs, keyed by ID and installed or personal origin. Entries
survive switching themes and temporarily losing a catalog entry. A full
list requires clearing an adjustment before adding one for another
design. `AppearanceLock::stage_personalization` merges edits to different
designs under the writer lock. Two edits to the same design's accent
or to the lock require review. A conflicting field stays in the draft
even if the person picks its original value. All the draft's changes
publish together. A failed commit consumes its staged adjustments, so
the next attempt needs its own draft.

Restore takes the selected design's adjustment and the saved lock,
preserving other designs' choices. Undo checks each edited design and
the lock separately for later changes. **Reset theme** in Settings
clears the selected design's adjustment. Desktop [recovery](#recovery)
clears all adjustments and the lock.

### Desktop style and density

[`StyleSettings`](src/style.rs) keeps the style, density and individual
overrides across palette changes. The default is Crowbar at Comfortable
density with Automatic effects. The style supplies borders, corners,
shadows and surface opacity. Density supplies gaps, bar height, dock
icon size and the sample's title height. Fulcrum owns the actual
titlebar height. An override stays in effect until the person selects
**Inherit** or **Reset style**. A solid background protects contrast
without changing the requested opacity. Automatic and Full resolve to
supported effects.
Minimal suppresses shadows and forces opaque surfaces without changing
either underlying choice.

Records without style settings load with the defaults. An older style
record with no `effects` field uses Automatic. Upgrade readers and writers
together. Older readers reject the new field in saved settings and
history, even when its value is Automatic. To roll back, restore a
copy of the store made before the upgrade.

The [edit](src/style/edits.rs) names only the settings to write. A draft
follows saved changes to the other controls. A later edit to the same
control needs review before saving or undoing a change. Restore brings
back the style, density, effects and overrides at the selected revision.

### Typography

[Typography](src/typography.rs) keeps a family and weight for each
of two roles. A [pair](../../apps/studio-settings/README.md#typography)
chooses both families. Per-role edits keep the other role intact.
Manrope and IBM Plex Mono at Regular are the defaults.

The [store](src/store/revisions/personalization/fonts.rs) tracks up to
128 designs by ID and installed or personal origin, plus a separate
lock for each role. A lock holds the requested font even if this app
has to use a bundled family. `Typography::requested` returns the saved
choices. `Typography::resolve` takes a local availability check and can
replace a family for display while retaining the weight.

Changes to different roles, locks or designs can be saved and undone
independently. A concurrent change to the same role in the same place
requires review. Restore takes the selected revision's locks and its
design's own settings. Other designs retain their choices. Recovery
clears all font adjustments and locks.

Empty font maps are omitted. Records without font settings use the
defaults. Earlier readers reject font fields in saved settings and
history. Upgrade readers and writers together and keep a copy of the
store from before the first font edit if you need to roll back.

### Text size

`TextSize` is the person's body text size in pixels: 11, 12, 13, 14, 15,
16, 18 or 20, with 13 the default. `scale` gives any size designed
beside 13 px body text its size at the person's choice, in proportion and
rounded to a whole pixel, never below 9 px for a size designed at 9 or
more. `grow` is the same measure for something that holds text, and
never returns less than the design.

It is one field of the saved appearance beside reduced motion, not part
of a theme or of the per-design font choices, so selecting a theme keeps
it. `ActiveTheme` and `AppearancePreferences` both carry it to readers.
History names a change `text-size` and undoes it like the switches.
Recovery returns it to 13 px, as it does every other size. A
record at the default omits the field, and a record without it reads as
13. Font records written with a size of their own still load, and that
size is dropped. Earlier readers reject the text size in saved settings
and history, and need the size each font record used to carry. Upgrade
readers and writers together and keep a copy of the store from before
the upgrade if you need to roll back.

`gtk_text_scaling_factor` is GTK's factor for a text size, and
`GTK_INTERFACE_SETTINGS` and `GTK_TEXT_SCALING_KEY` name where GTK reads
it. The portal serves it and the launcher sets it in GSettings.

The generated foot settings add a `font` line at any size but the
default, scaling Base's own 10.5 point to the half point, so a new
terminal follows it while Base's setting applies unchanged at 13 px.
That line names Base's font and replaces a `font` a personal `foot.ini`
sets before its include line. A `font` set after the include wins.

A linked Ghostty gets a `font-size` line in `crowbaros/ghostty.conf` at
any size but the default. Ghostty reads an included file after the file
that includes it, so that line would replace the person's own size. It
is therefore their own size scaled, to the half point: the last
`font-size` their `config` or `config.ghostty` sets, or Ghostty's 12
points where neither sets one. At 13 px the line is left out and their
setting applies as written. The line is written when the terminal
settings are, so a size the person changes in their own file takes
effect at the next change of theme, colors or text size, at
`crowbar appearance sync`, or at once at 13 px.

### Icons

[Icon settings](src/icons.rs) keep an optional treatment and folder
color for each design and one lock for the pair. The [store](src/store/revisions/personalization/icons.rs)
distinguishes personal and installed designs with the same ID. An
empty map with no lock needs no entry in the saved settings. Without
an adjustment, the bundled choice is Outline with Accent folders.
Studio Mode resolves the folder color to Neutral without changing
the requested pair.

Editing one local field follows unrelated changes to the other.
A competing edit to the same field or to a lock in the draft needs
review. Undo tracks those changes separately. Restore brings back
the selected design's settings and the lock. Other designs keep
their own choices. A desktop trial takes the target design's values
and follows the saved lock.

Records without icon settings read as defaults. Earlier readers can
reject icon fields in saved settings and history. Upgrade readers
and writers together and keep a copy of the store from before the
first icon edit for rollback.

### Cursors

[Cursor](src/cursor.rs) keeps family and size independent of icon
settings and of each other. The default is Outline at 24 logical pixels.
`Cursor::resolve` reports each field's value and source. The lock takes
precedence over the theme's local choice and then the default.
`Cursor::selection` gives the effective pair for the compositor.

The [store](src/store/revisions/personalization/pairs.rs) keeps up to
128 installed or personal designs and one lock per field. A trial
uses the target design's choices and follows both saved locks. A
[history change](src/store/revisions/personalization/cursor.rs) tracks
only edited fields. Another design, the other field or a different
lock can change independently. Restore takes the selected design's
settings and both locks. Recovery clears every cursor setting.

The store omits an empty cursor map. Older records use the defaults.
An earlier reader can reject a saved cursor choice or its Undo data.
Keep a copy of the store before the first cursor edit for rollback.

### Pictures across themes

A personal picture or an image with an unverified origin stays pinned
over the theme's own background. The active record keeps its selected
filename alongside the pinned pixels. [Follow theme wallpaper](../crowbar-actions/README.md#personal-pictures)
uses that name to restore the theme's picture. For Follow, a personal
bundle must supply its own picture, even when a shipped picture has the
same filename. An explicit selection can use the v1 mapping to shipped
artwork. For a built-in wallpaper, Follow checks the asset the shell draws. A missing or damaged picture leaves the pin intact. Saving a pin
requires no reference to the original photo's path.

The [remembered backgrounds](src/store/revisions/remembered.rs) in each
record hold up to 128 other designs, most recently used first. Each
entry pairs a digest of the design's ID, origin, name, tone and palette
with a filename. A returning design must still list that name. This
list survives the local history limit. A remembered filename keeps
no extra pixels and grants no access to the original image.

Version 2 records saved before background recall have no `remembered`
field. The reader treats that omission as an empty list and keeps the
selected picture. Reading leaves the record and its history links intact.

### Named appearance profiles

The [profile store](src/store/revisions/profiles.rs) saves a private,
versioned `appearance-profiles.json` next to the appearance directory.
The writer checks each name and replaces the library atomically under
`appearance.lock`. Profiles survive history pruning and recovery.
The library holds catalog identities, style settings, a theme picture
selection and adjustments for accent, typography, icons and cursor.
It contains no picture bytes, private image paths, author palettes,
app preferences, locks, text size, access switches or display assignments.

A plan resolves the saved ID, personal or installed origin and tone.
It copies the selected adjustments onto the current appearance and
resolves app choices against that design. The [actions](../crowbar-actions/README.md#appearance-profiles)
check the artwork. A pin stays in front of the chosen background.
A picture kept from a different design has no selection in the new
theme, so a profile saved there leaves the current picture alone.
The writer checks the plan again and publishes one undoable revision.
The theme bundle and the named combination stay unchanged.

### Local history

[`ThemeStore::appearance_history`](src/store/revisions/history.rs) follows
the active record back through the latest 30 committed appearances and
includes older pins, newest first. For a single page, `appearance_history_page`
selects the revision numbers before reading their records. Recent entries
follow the digest chain from the active record. Older pins use the digests
in the verified reference. Each entry reports the revision, time in Unix
seconds, local time with its UTC offset when available, operation, pin
state, affected fields and choices before and after.
The operation identifies an appearance edit, theme selection, wallpaper
edit, restore or Undo. The `from_agent` flag records whether the action
ran in an Agent thread. This is a display hint and grants no authority.
History stays in the person's account. It contains no thread identifiers,
source image paths, window contents or screenshots. Unpublished objects,
drafts and previews never appear in this list. See the
[history commands](../crowbar-actions/README.md#history-and-undo).

`ThemeStore::search_appearance_history` visits the retained records under
one committed reference. It counts all matches and holds only the requested
page, in revision order even if the clock moved back. An unreadable record
fails the search so that a partial result cannot look like a single match.
Time conversion happens on read. The stored timestamp stays in Unix seconds.

`AppearanceLock::set_pinned` updates the active reference atomically
without committing a new choice. Up to 2,048 pins fit within the 256 KiB
reference limit even with the longest revision numbers. Removing an older
pin releases the record and any pictures used only by that change.

`AppearanceLock::remove_history` removes a prior unpinned choice without
renumbering any revisions. The active reference keeps the predecessor
digest for each removed entry still inside the recent window. Readers
skip that entry and follow the link to the next retained change. The
link expires as the window moves on. Publishing the reference comes
before cleanup. `ThemeStore::history_choice` reads a retained choice by
number for [comparison](../../apps/studio-settings/README.md#appearance-history).
Both comparisons and page reads retry if the reference changes while a
reader follows a link to a record that cleanup has removed.

Each record keeps prior values for its changed fields so even the oldest
entry can be undone. Pictures before and after the edit share the same
digest store. Each distinct picture can hold up to 16 MiB of pixels.
[Cleanup](src/store/revisions/retention.rs) skips unknown files, links and
objects with a mismatched digest. If it cannot verify the retained chain,
it leaves the files in place. A later save retries cleanup.

`ThemeStore::review_undo` reads the current choice and prepares an Undo
plan without acquiring the writer lock. The plan identifies the source
of the edit, the changes that can be reversed independently and the
values that replacing later edits would restore. The action checks the
source and reviewed revision again when applying the decision.

`prepare_restore` selects the recorded design and pixels even if the
catalog has changed. `prepare_undo` reverses only fields that still match
the named change and reports overlaps separately. To include those fields,
`prepare_undo_including_conflicts` requires the active revision the person
reviewed. A later picture keeps its own origin when the design changes.
`apply_history` verifies the plan and commits one new revision under the
writer lock. An empty plan leaves the revision unchanged. The
[history tests](tests/history.rs) cover both paths across restart and
eviction.

## Change notifications

[`ThemeSubscription`](src/store/watch.rs) watches the first publication
and the active reference before reading the initial choice. A worker waits
on `inotify` while idle. After a burst of changes or a queue overflow it
rereads the published choice. It skips duplicates and older revisions.
The final placement of both required watches determines whether the
subscription is usable. A worker that loses a watch reconnects with
increasing delays up to two seconds, then reads the latest choice.
A healthy subscription has no retry timer.
A missing store returns to revision zero. A damaged reference gives the
subscription its fallback with no revision. Native apps keep their last
verified palette and Studio Mode setting through a failed read.

Use `spawn_with_revision` when combining a saved palette with a temporary
one. The revision number and colors come from the same snapshot.
The [native UI](../crowbar-ui/README.md#following-appearance) follows
trial palettes separately. The portal subscribes to the store alone, so
it reports the saved color scheme and contrast throughout a trial.

`ThemeStore::uses_account_config` checks the effective user's home in
the system account database through `nix` before an app or command uses
the launcher's default socket. A temporary home or configuration folder
can therefore have its own saved choices on the same desktop.

The launcher uses `ThemeWatcher::with_catalog` to include installed and
personal themes. It watches the catalog roots before listing their
entries. In each root it follows up to 128 bundle directories, including
their manifests and artwork folders. In a larger root it gives priority
to the first 128 choices in the sorted catalog. A personal override can
refresh the shell's catalog even when the saved revision stays
the same.

## Recovery

A missing reference in an existing store, an unsupported schema, a
damaged active record or a missing active picture blocks ordinary edits. A display
that cannot read the active revision can fall back to embedded Nullkeel
Dark. A strict query such as `crowbar appearance get` reports an error.
A failed pixel digest check prevents transfer or ordinary replacement. A missing
or damaged historical picture blocks restoring that picture. The person
can still list changes, remove a pin and make unrelated edits.

[`crowbar appearance reset`](../crowbar-actions/README.md#recover-a-readable-desktop)
can replace the displayed picture with built-in Signal Feather even when
the previous pixels are unreadable. It checks the reference and active
record before publishing embedded Nullkeel Dark. It leaves damaged objects
in place. `last_reset` holds the latest reset revision, or zero. A later
save, Restore or Undo keeps that number and the pause on automation.

Recovery keeps high contrast and reduced motion. It clears personal
adjustments and locks. Fonts return to Manrope and IBM Plex Mono, icons
to Outline with Accent folders and the cursor to Outline at 24 px.
Displaying the reset revision needs no catalog lookup. The person can
choose another wallpaper immediately. That edit checks that the catalog
still lists the saved design and wallpaper. If a personal theme shadows
Nullkeel Dark, choose a design explicitly before changing its wallpaper.

If an older pinned record is missing or damaged, the page containing it
reports its revision and stops. Other pages, Undo and Restore of healthy
changes remain available. Restore the record from a trusted backup to
keep it. To release it, use `crowbar appearance pin REV --remove`. This
checks the active reference and removes only the named pin. Cleanup waits
until all retained records are readable. A recent record remains part of
the chain even after unpinning.

For a damaged store, stop desktop clients and writers. Keep a private
copy of the entire configuration directory. Restore a complete known-good
`appearance/` directory with its referenced objects from a trusted backup
as the person, then restart the session. Generated app files cannot
repair an active revision. Open a future schema with a version that
understands it.

The [revision tests](tests/revisions.rs) cover fresh starts, restarts,
interrupted saves, writer races, missing and damaged files and retention.

## Application settings

[App choices](src/applications.rs) live in the same private revision
as the desktop. An absent choice means Follow desktop. Each program
has its own history field. A specific choice includes the catalog ID
and the installed or personal origin. The revision retains the selected
palette so changing catalog files cannot change app colors. A desktop
switch resolves dark and light variants for the new design.
Older records need no conversion.
Upgrade readers together because older readers can reject app fields.

After publication, `AppearanceLock::project_app_files` verifies the current
revision and renders its effective palette, including personal accents
and Studio Mode. The lock orders file updates with later saves. Each
app can succeed independently.
Matching files keep their existing contents and inode. An interrupted write
can be [retried](../crowbar-actions/README.md#retrying-application-settings)
without publishing another choice.

Foot reads `foot/theme.ini`. GTK 3 and GTK 4 import `colors.css` in their
respective settings directories. The store creates a missing entry file
without replacing one that appeared during the save. Existing entry files
stay in the person's control. In GTK 3's `settings.ini`, CrowbarOS manages
only `gtk-application-prefer-dark-theme` under `[Settings]`. The writer
syncs a temporary file, then rechecks the original contents and
permissions immediately before replacement. An intervening edit stops
the write. A retry merges the preference with the latest settings. A
linked, oversized or unreadable personal file is left alone.
Ghostty can include
`../crowbaros/ghostty.conf` from `config` or `config.ghostty`. A personal
configuration without the include receives no palette update or reload
request. The same rule protects a personal `foot.ini` without its palette
include. A private SHA-256 receipt identifies the last generated file.
The store recognizes palettes from earlier releases by comparing their
bytes with known generated output. An edit to a managed palette blocks
replacement. To resume updates, move the edited palette to a safe
place, check the include in the entry file and run `crowbar appearance sync`.
Retry checks the latest files again.

**Leave unchanged** skips writes and reloads even during recovery or
sync. Choosing another mode resumes updates for that terminal when
the files are still managed. App-only edits skip unrelated projections.
GTK and the Settings portal continue to follow the desktop.

## Theme bundles

The [v2 JSON Schema](schema/theme-v2.schema.json) and
[valid and invalid bundles](tests/fixtures/theme-v2/README.md) cover the
authoring format. The `validation` feature enables
`validation::validate_bundle(path, parent)` and the bounded image decoder.
The validator reads a folder containing `theme.json` or an individual JSON
file. The version in the
bundle is independent of the person's saved appearance.

- Give every v2 theme a slug, a name, an exact semantic version and a
  `default_variant` in its `variants` map. Slugs use 1–64 lowercase ASCII
  letters, digits and internal hyphens. Names and optional `author`,
  `license` and `credits` strings are nonblank, with at most 128 characters
  and no control characters. A release string has at most 128 bytes.
  Its major, minor and patch numbers fit unsigned 64-bit integers.
- Use inline variants or a single `{"file":"light.json"}` reference to
  `variants/light.json`. Each variant must resolve to an `appearance` and
  every [palette role](tests/fixtures/theme-v2/valid/harbor/theme.json).
  `defaults` supplies shared variant fields. For example,
  `"defaults":{"colors":{"focus":"#ffb454"}}` sets focus for every
  variant that omits it. For `validate_bundle` and the CLI, supply the
  exact standalone parent named by `extends` for a derived theme.
- Name local art by slug, for example
  `"wallpapers":{"bay":{"file":"bay.png"}}`. Files live under
  `wallpapers/` or `previews/` according to their group. Each asset may
  have its own `author`, `license` and `credits`. A variant can specify
  `"wallpapers":["bay"]` and `"default_wallpaper":"bay"` from that list.
  Omit the list for no local selections in a standalone variant. Other
  optional groups in the design plan remain reserved until their types
  and fallback rules are defined.
- The manifest and each variant file are limited to 256 KiB each. A bundle
  can name up to 16 variants, 16 wallpapers and 16 previews. References use
  plain filenames of at most 255 bytes. The
  [image limits](../../apps/theme-studio/README.md#pictures-and-contrast) apply
  to raster images. A [wallpaper recipe](#wallpaper-recipes) has its own
  1 KiB limit. Previews must be raster images.
  The validator refuses links, special files, missing or corrupt images
  and repeated file destinations within a group. V1 retains `backgrounds/`
  and the built-in wallpaper mapping. Its optional `credits` string
  follows the v2 label limits. A personal copy retains the source
  palette's credit through subsequent duplication and export.

### Resolve a local family

With the `validation` feature, pass `validation::resolve_bundle(path, &catalog)`
a folder or manifest and a `validation::LocalCatalog`. Its keys are pairs
of ID and exact release string, including SemVer build metadata. Values
are local paths. Only a named ancestor is opened. Its manifest must match
the pin, including the requested variant. Nothing is fetched or installed.

Each child starts with that one parent variant, then takes its family's
`defaults`, then its own fields. Objects merge by key. Arrays replace the
whole list. The result holds all declared variants, a validation report,
ancestor credits and the checked wallpaper bytes keyed by ID. A v1 import
uses the original tone as its only variant key and the ordered background
filenames as wallpaper IDs. The first is its default.

A resolution can visit eight releases including the child and check a
total of 96 variants, wallpapers and previews. Images across all releases
can occupy up to 128 MiB encoded, including previews. The per-file limits
above also apply. The CLI applies the same combined limits to the bundle
and its optional standalone parent, discarding each image after validation.

`ResolvedBundle::flatten(&["bay"])` returns a private v2 draft in memory.
Write its `manifest` as JSON and its `wallpapers` by filename under
`wallpapers/` in a fresh folder. Only selected IDs on the supplied list
with attribution and terms survive. Pass `&[]` for palettes alone.
The draft omits previews and drops any excluded wallpaper default. It
keeps ancestor credits and leaves the license unset when design terms
differ or attribution or terms are incomplete. It refuses more than 16
selected wallpapers or combined credits longer than 128 characters.
The private draft keeps the child's ID and version. Give a changed design a
new release and review rights before publication. V1 imports have no release
version and cannot be flattened directly.

### Prepare a portable folder

`validation::resolve_chain(path, parents)` checks a list of local parents
in order from the immediate parent to the root. A missing, mismatched
or extra parent fails resolution. Use
[`ResolvedBundle::portable`](src/validation/portable.rs) with the IDs of
the wallpapers cleared for distribution. The result contains a complete
v2 manifest, encoded wallpaper bytes, permission notices, exclusions and
each variant's wallpaper choices. It requires public credits and matching
design terms across the chain. See the [interchange rules](../../docs/appearance/theme-spec.md#portable-folders).

`PortableBundle::verify` resolves the staged folder with an empty
`LocalCatalog` and checks the flattened manifest, artwork bytes, notices
and directory contents against the review. The
[export action](../crowbar-actions/README.md#export-a-theme) owns
confirmation and publication. It can also prepare a release from a saved
draft or a v1 source with explicit author and license details.

## Wallpaper recipes

Use [`artwork::Recipe`](src/artwork.rs) with a resolved palette and
[settings](../../docs/appearance/theme-spec.md#wallpaper-recipes) to capture
a design. `encode` and `decode` work without a renderer. Both bundle
versions allow the same recipe as a wallpaper. The v2 mapping and
attribution rules also apply to recipes.

Enable `procedural` to call `recipe.render(width, height, &cancelled)`
on a worker. The [painters](src/procedural/artwork.rs) sample a centered
16:9 cover crop and return opaque sRGB RGBA8. Choose 1 to 4,096 pixels
per edge and at most 4,194,304 pixels altogether. One frame takes up to
16 MiB for pixels plus a table of up to 4,096 columns. The renderer
checks cancellation before allocating, while preparing columns and on
each row. Invalid sizes, failed allocation and cancellation return `None`.
The caller owns the finished image.

The [fixtures](tests/artwork.rs) pin all seven version 1 results at
160 × 90 with Nord and seed 104729. Preserve the drawing rules for
existing recipes. Give incompatible drawing rules a new recipe version.

## Procedural wallpaper

Enable `procedural` for `crowbar_theme::procedural`. The feature is off by
default and adds no dependencies. The [family lookup](src/procedural/mod.rs)
lists the supported originals. Each family draws its five studies without
reading an image, opening a file or running code from a theme.

1. The launcher calls `ThemeStore::original_family` with the `images`
   feature to verify the selected revision and pixels against the installed
   original. The [shell](../../apps/shell/README.md#native-wallpapers)
   checks that the selection still matches before requesting a frame.
   `supports("ember", "open-vein.webp")` checks only whether the exact family
   ID and filename have a built-in painter. A personal image or another
   package can have the same name. Both variants share one family ID,
   for example `ember` for Ember and Ember Daylight.
2. Keep the installed WebP available for immediate display. On a worker,
   call `render(family, file, width, height, &cancelled)` with **physical**
   dimensions and a cheap `Fn() -> bool`. It returns opaque, row-major sRGB
   RGBA8. The caller owns the result and any cache.
3. Keep the fallback if the painter is unavailable, the dimensions are
   invalid or the frame allocation fails. Cancellation also returns `None`.
   The renderer checks before allocation, while generating noise and
   geometry, during shading and blur passes, and before returning. It
   never returns a partial frame.

Each edge must be in `1..=16_384` and the product at most 33,554,432
pixels. The limits are `procedural::MAX_EDGE` and `procedural::MAX_PIXELS`.
They admit 3840 × 2160, 5120 × 2880, 5120 × 1440 and 7680 × 4320.
The limits on saved wallpaper and decoded personal images stay separate.

Increment [`procedural::RENDER_VERSION`](src/procedural/mod.rs) when the
pixels of any existing study change. The shell includes this version in
its cache key. A new family gets distinct keys through its own ID.

Budget **384 MiB per active render** at the maximum size, including up
to 128 MiB of returned bytes. This allows ten bytes per visible pixel
for the output and working images together, plus 64 MiB for noise
lattices, interpolation weights and scanlines. Allocator overhead and
frames held by the caller are separate. Blue Vent keeps 16-bit face
indices, looks up neighboring heights on demand and blurs one color
channel at a time. Relief needs three rows. Sparks and the blue flame
use local masks clipped to the display.

The [Ember painters](src/procedural/ember/) use the equations and seeds
9101–9105 from the [artwork source](collection/ember/source/ember.py).
PCG64 and ziggurat sampling reproduce the authored noise, plate positions,
sparks and basalt geometry. Each physical pixel samples the centered
16:9 cover crop. The full scene dimensions set the scale of the fields,
gradients and glow. Only the visible frame is drawn. Grain is sampled
per output pixel, and filters clamp at the visible edges. The compact
working colors and masks can round differently from the authoring tools.

To add a family, register its module in [the family lookup](src/procedural/mod.rs)
and map its exact filenames to painters inside that module. Both public
functions use the same lookup. Exercise the standalone feature with
`cargo test --locked -p crowbar-theme --features procedural`.

## Test

```sh
cargo test --locked
cargo test --locked --all-features
```

The optional `images` feature adds bounded raster decoding on the person side.
`extract` itself accepts RGBA pixels with no image dependency and derives
deterministic, contrast-tested palettes. Run
`cargo test --locked --features images` for both paths.
