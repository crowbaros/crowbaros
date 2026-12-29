# crowbar-theme

Pure Rust theming library for CrowbarOS with zero GPUI or Wayland dependencies.

## What it provides

- **Built-in palettes** (`src/builtin.rs`): [Nullkeel](../../docs/appearance/nullkeel.md) Dark, Light, Black, Paper and Mono, Warm Paper, [High Contrast](../../docs/appearance/nullkeel.md#high-contrast) Dark and Light, and community palettes. Every theme has one tone, Dark or Light.
- **WCAG 2.1 contrast helpers** (`src/color.rs`): RGB/HSL conversion, hex formatting/parsing, `relative_luminance`, `contrast_ratio`, and hue-preserving `ensure_contrast`.
- **[The Agent's color](src/agent.rs)**: `ThemeColors::agent` derives the [color of a thread's window](../../DESIGN.md#the-agents-color) for each palette, apart from its accent, focus and line.
- **[Offline color studies](src/extract.rs)** turn an image sample into Natural, Muted, Vivid or Monochrome colors, dark or light. [Theme Studio](../../apps/theme-studio/README.md) and the [theme actions](../crowbar-actions/README.md) use the same generator.
- **[Semantic colors](src/editing/)** resolve the colors chosen by hand in a `ColorPlan` against a base palette. The editor measures 80 foreground and background pairs, simulates three color vision deficiencies and previews a correction. `counterpart` gives the same design in the opposite tone. The [optional details](../../docs/appearance/theme-spec.md#optional-color-details) supply control fills, selection and Editor inks.
- The [OKLCH color plane](src/editing/plane.rs) samples lightness from white to black and chroma from 0 to 0.4 at a fixed hue. `max_srgb_chroma` finds the first sRGB edge from neutral. Near blue, red can cross zero twice. `SrgbGamut` includes both intervals, clamps to the nearest edge and lets arrow keys cross the gap. `ColorPlane` returns RGBA pixels, the selectable gamut and WCAG pass and boundary masks. `ContrastTargets` uses a role’s measured pairs under the chosen Vision simulation or an accent sample’s 4.5:1 requirement on all three surfaces. `ColorPlan::contrast_targets` also follows linked button text, hover and pressed fills, focus, selected rows and terminal colors as the candidate changes. Explicit choices stay in effect.
- **[Review scenes](../../apps/theme-studio/README.md#review-scenes)** supply synthetic app and shell content and palette measurements for Theme Studio and its automated checks. The [comparison](src/editing/comparison.rs) of two palettes identifies a representative control for each changed role, including linked values, before display adjustments.
- **Theme store** ([`src/store/`](src/store/)) lists embedded, system (`/usr/share/crowbaros/themes`), [installed](#installed-releases) and personal themes as [one library](#the-theme-library). It publishes one [saved desktop](#saved-revisions) with one Undo and tells programs when either changes.
- **Readable colors** ([`src/accessibility.rs`](src/accessibility.rs)): `display_colors` repairs what cannot be read and says when a palette is a [high contrast](../../DESIGN.md#high-contrast) one. The theme's own palette stays as its author wrote it.
- **Offline validation** ([`src/validation/`](src/validation/)): Check a local v1 or v2 theme, its palette and referenced files through [`crowbar theme validate`](../crowbar-actions/README.md#theme-validation).
- **Preferences** ([`src/preferences.rs`](src/preferences.rs)): `AppearancePreferences` holds the style, fonts, text size, icons, cursor and motion that hold whichever theme is applied. `PreferenceEdits` names only the ones a change touches.
- **Appearance identity** (`ThemeStore::load_identity`) pairs the applied theme's ID and background with the built-in wallpaper or the revision and origin of the displayed pixels. The [shared cases](tests/fixtures/saved-appearance/README.md) cover two dark IDs, personal and bundled images, a retained image from a different theme and unmarked pixels.
- **Wallpaper** ([`src/wallpaper.rs`](src/wallpaper.rs)) defines bounded RGBA files. The 32-byte header holds an eight-byte signature, two little-endian 32-bit dimensions and a fresh 16-byte revision. A picture over 4096 pixels on an edge or 4,194,304 in all is saved smaller, and the upper half of each dimension then holds its own size (`Info::own_size`), which **Center** uses. Catalog apply uses `CBWPBG02` and Viewer uses `CBWPPH02`. An unmarked `CBWPRG01` image has unknown origin. Viewer can restore the built-in selection through the appearance actions.
- **[How a wallpaper is shown](#wallpapers)** ([`src/wallpaper/setup.rs`](src/wallpaper/setup.rs)): the fit, dim and tint of every wallpaper, solid colors and gradients of the theme, and the ID of any picture a person can choose.
- **[Procedural wallpaper](#procedural-wallpaper)** draws bundled artwork at the physical display size with the optional `procedural` feature.
- **Per-app config renderers** (`src/generators.rs`): `render_ghostty` (`crowbaros/ghostty.conf`), `render_foot_ini` (`foot/theme.ini`), `render_gtk3_css` (`gtk-3.0/colors.css`), `render_gtk4_css` (`gtk-4.0/colors.css`), `fontconfig::render` (`fontconfig/conf.d/60-crowbaros-fonts.conf`), and `render_gtk_settings`, which sets GTK 3's dark preference, `gtk-application-prefer-dark-theme`, in `gtk-3.0/settings.ini` and keeps the person's other GTK settings.

## Installed originals

The shell's [Quick Theme Switcher](../../apps/shell/README.md#quick-theme-switcher)
previews each design with its remembered wallpaper, initially the first
of five. A pinned wallpaper stays across designs. Enter saves the displayed
choice.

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
Moon. An edited theme keeps its variant's name. A standalone theme
reports its tone.

The default variant uses the family ID. The other uses its suffix,
such as `ember-daylight` or `porcelain-dark`. A v1 system entry with
the same ID takes precedence. The person's edit of a theme wins over both.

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
there are 46 choices.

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
variant would shadow a system choice. An edit of an installed theme lives in
the person's own folder and leaves the author files intact, so an update or a
rollback of the release goes on underneath it. An index is identified by the
SHA-256 of its bytes. The catalog watcher follows publication, selection, index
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
`images::cover` shrinks a source straight to the size of a card for the
[thumbnail cache](../crowbar-actions/README.md#small-pictures).

## The theme library

`ThemeStore::library` lists every theme once by its ID, whoever made it. An
entry has the theme, its origin (`Shipped`, `Installed` or `Personal`), whether
the person changed it and whether it is hidden. `list_themes` gives the ones to
offer. `get_theme` finds a hidden one too, and `original_theme` finds what is
beneath an edit.

| File in `$XDG_CONFIG_HOME/crowbaros/themes/` | Purpose |
| --- | --- |
| `<id>/theme.json` | A personal theme, or the person's edit of a shipped or installed one with that ID |
| `<id>/backgrounds/` | The pictures added to it. The rest resolve in the original's folder |
| `library.json` | Favorite and hidden theme IDs |

[Saving a theme](src/store/bundles.rs) writes its new pictures beside the
library first. `AppearanceLock::save_theme` then takes the version it was edited
from, sixteen hexadecimal digits of the SHA-256 over the serialized theme, and
refuses a theme that changed since. A new theme arrives as one folder with one
rename. An edit replaces only `theme.json`, after its new pictures and before it
removes the ones it no longer lists, and leaves other files in the folder alone.
A name or an ID that any theme uses, even a hidden one, is refused for a new
theme. An edit may keep a name, author or background filename that a new theme
could not have. `ThemeStore::background_name` names an added picture so that it
never meets a file in that folder, even one the same edit drops.

`reset_theme` removes an edit. `delete_theme` removes a personal theme, and
hides a shipped or installed one after removing its edit. `restore_theme` shows
it again. None of these changes the desktop except deleting the theme it shows:
the desktop then moves to embedded Nullkeel in the same tone, which one Undo
reverses. If the original of an edited theme disappears, the edit is an ordinary
personal theme.

A theme in the person's folder lists only the backgrounds that resolve, because an
original can rename or lose its pictures beneath an edit. An edit left with none of
them lists those of its original.

If `library.json` cannot be read, nothing is hidden, favorites are unavailable
and nothing replaces the file.

## Saved revisions

A new account uses Nullkeel Dark and Signal Feather with reduced motion on.
`ThemeStore::display_appearance` returns this as revision zero until the first
save. `saved_appearance` returns `None` for an empty account. Neither call writes
files or takes the writer lock.

The [store](src/store/revisions/mod.rs) keeps the desktop in
`$XDG_CONFIG_HOME/crowbaros/appearance/` (default
`~/.config/crowbaros/appearance/`). It creates private directories with mode 0700
and files with mode 0600. Reads are bounded and require regular files owned by the
person with a single link. Paths cannot traverse symbolic links.

| File in `appearance/` | Purpose |
| --- | --- |
| `active.json` | The whole record: schema version 5, the revision, the desktop, the desktop before it, and the last background and most recent themes |
| `wallpaper-<sha256>.rgba` | Header and pixels of a picture the record names |
| `foot.sha256`, `ghostty.sha256` | [Receipts](#application-settings) of the terminal palettes |
| `active.unreadable.json` | The last record that a [recovery](#recovery) replaced because it could not be read |

A desktop is a copy of the theme's ID, name, tone and colors, its wallpaper, the
person's preferences and the [lock screen's own wallpaper](#lock-screen), if it has
one. Changing or removing a theme's folder leaves it as it is.
`SavedAppearance::is_theme` says whether a theme is the applied one, and
`shows_edition` whether the desktop has its present name, tone and colors with
any of its wallpapers.

`AppearanceLock::publish` saves a `DesktopChange`: a theme, a wallpaper,
preferences, the lock screen's wallpaper or any of them together. The desktop it replaces is kept for
`undo`, and a second Undo returns. A change that would leave the desktop as it is
saves nothing, so it does not use up the Undo. A new picture is written before the
record that names it, and one rename publishes the record. The pictures of the
record before it stay until the next save, so a reader never has to hurry. A save
reads only the header of a picture it keeps.

A record with an older schema version counts as nothing saved, and the next save
replaces it. One with a newer version is left alone. The desktop shows Nullkeel Dark,
and only a reset replaces it.

### Desktop style and density

[`StyleSettings`](src/style.rs) keeps the style, density and individual
overrides. The default is Crowbar at Comfortable density. The style supplies
borders, corners and shadows. Density supplies gaps, and the bar height and
dock icon size unless **Bar and dock size** sets those two. The dock's slots
and the strip it reserves follow its icon size. Fulcrum owns the titlebar
height. An override stays in effect until the person chooses **By style** or
**By density**. A high contrast palette gives windows a 2px border and no
shadow without changing the choice.

### Typography

[Typography](src/typography.rs) keeps the name of the interface font and of
the monospace font. Any installed family can be chosen. `FontName` holds one
as text no settings file can misread: letters and digits of any script,
single spaces and `-_.+()`, up to 63 bytes. A saved name it refuses reads as
the bundled font, Manrope or IBM Plex Mono. Whether a font is installed is
for the reader to find out. The saved choice stays when it is not.

[`fontconfig`](src/fontconfig.rs) holds the questions put to `fc-list` and
`fc-scan`, reads their answers and writes the rules that make the two fonts
the desktop's sans-serif and monospace. `FontFolders` watches the folders fonts
are installed in, and `files_to_draw` picks the files a program draws a
family from.

### Text size

`TextSize` is the person's body text size in pixels: 11, 12, 13, 14, 15,
16, 18 or 20, with 13 the default. `scale` gives any size designed
beside 13 px body text its size at the person's choice, in proportion and
rounded to a whole pixel, never below 9 px for a size designed at 9 or
more. `grow` is the same measure for something that holds text, and
never returns less than the design.

It is one of the desktop-wide preferences, so selecting a theme keeps it.
`ActiveTheme` and `AppearancePreferences` both carry it to readers. Recovery
returns it to 13 px.

`gtk_text_scaling_factor` is GTK's factor for a text size, and
`GTK_INTERFACE_SETTINGS` and `GTK_TEXT_SCALING_KEY` name where GTK reads
it. The portal serves it and the launcher sets it in GSettings.

The generated foot settings add a `font` line at any size and font but the
default, scaling Base's own 10.5 point to the half point, so a new
terminal follows it while Base's setting applies unchanged at 13 px.
The line also names the monospace font once the person chooses one. It is
left out while a personal `foot.ini` sets a `font` of its own.

A linked Ghostty gets a `font-size` line in `crowbaros/ghostty.conf` at
any size but the default. Ghostty reads an included file after the file
that includes it, so that line would replace the person's own size. It
is therefore their own size scaled, to the half point: the last
`font-size` their `config`, their `config.ghostty` or a file these include
sets, or Ghostty's 12 points where none sets one. At 13 px, and while one
of these files cannot be read, the line is left out and their
setting applies as written. The line is written when the terminal
settings are, so a size the person changes in their own file takes
effect at the next change of theme, colors or text size, at
`crowbar appearance sync`, or at once at 13 px.

### Icons

[Icon settings](src/icons.rs) keep a treatment and a folder color for the
icons CrowbarOS draws, and `AppIcons` for the apps it does not make: their
own, or a `PackName`, the folder name of an installed icon theme. The
default is Outline with Accent folders and each app's own icon.

### Cursors

[Cursor](src/cursor.rs) keeps family and size. The default is Outline at 24
logical pixels.

### Wallpapers

The record's `wallpaper` holds a `Setup` beside the pixels. Its fields default,
so a record without them reads as an ordinary wallpaper.

| Field | Meaning |
| --- | --- |
| `adjustments` | `fit`, `dim` and `tint`, which hold for every wallpaper |
| `keep` | The wallpaper is pinned: it stays when the theme changes |
| `plain` | A solid color or a gradient in place of a picture |
| `source` | Where a picture of another theme or of the person came from |

`Fit::place` gives the rectangle of a picture on a display. `Setup::veil`
gives the tint and the dimming as one translucent layer, so a display draws both
in one pass whatever the picture. The veil is computed from the applied theme's
colors. A plain wallpaper has them already, so it is dimmed but never tinted.

A `PlainWallpaper` is drawn at the size of the display and stores no pixels. It
takes the colors of whichever theme is applied. While `keep` is on, it holds the
two colors it had.

A [`Source`](src/wallpaper/setup.rs) reads and writes the IDs of
[`wallpaper list`](../crowbar-actions/README.md#wallpapers). A picture of another
theme stays until another theme is applied, unless `keep` is on. A kept picture
has no `source` again once the theme that lists it is applied: it is that theme's
own background, so it no longer stays when `keep` goes off.

### Lock screen

[`LockScreenLayout`](src/lock_layout.rs) is `centered`, `left`, `split` or
`minimal`. It is one of the desktop-wide preferences, `lock_layout`.
With a `lock_card_timeout` the card starts hidden. After it appears,
the timeout sets how long it stays visible without input. A missing
timeout defaults to 30 seconds. A saved `never` keeps the card visible.
`lock_card_reveal` chooses what brings it back. The clock and date stay
visible unless `lock_hide_clock` hides them with the card. `lock_clock_dim`
sets their brightness. These choices hold across wallpaper changes.

The lock screen follows the desktop while the record has no `lock_wallpaper`: it
shows the same wallpaper with the same adjustments, now and after each change.
Its own wallpaper has the same `Setup` and pixels as the desktop's, always with
`keep`, so it stays when the theme changes and a plain one keeps its colors. Its
`source` is recorded even for a background of the applied theme, because another
theme can be applied later. `ActiveTheme::lock_screen` and
`SavedAppearance::lock_wallpaper` give it to readers.

A `DesktopChange` makes its lock screen part last. `LockEdit::Own` therefore
copies the desktop as the same change leaves it, and the copy names the
desktop's pixel file. A picture, a plain color or an adjustment for a lock screen
that follows the desktop starts from the same copy, so what the change does not
name looks as before. The desktop is never edited through it.

A picture of the lock screen that is missing or damaged is an error only to
`lock_wallpaper_bytes`. The desktop still loads, changes and goes back with Undo,
and the shell shows the desktop's wallpaper in its place. A `lock_wallpaper` that
cannot be read at all counts as following the desktop.

### Pictures across themes

A personal picture from another program or an image with an unverified origin
starts pinned over the theme's own background. The record keeps the background's
filename beneath the pinned pixels, so following the theme again can restore it.
Saving a pin requires no reference to the original photo's path.

The record also holds the last background chosen for each of up to 128 themes by
ID. A returning theme must still list that name. A remembered filename keeps no
extra pixels and grants no access to the original image.

## Change notifications

[`ThemeSubscription`](src/store/watch.rs) watches the first publication
and the record before reading the initial choice. A worker waits
on `inotify` while idle. After a burst of changes or a queue overflow it
rereads the published choice. It skips duplicates and older revisions.
The final placement of both required watches determines whether the
subscription is usable. A worker that loses a watch reconnects with
increasing delays up to two seconds, then reads the latest choice.
A healthy subscription has no retry timer.
A missing store returns to revision zero. A damaged record gives the
subscription its fallback with no revision. Native apps keep their last
verified palette through a failed read.

Use `spawn_with_choice` when combining a saved palette with a temporary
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
to the first 128 choices in the sorted catalog. An edit, a reset, a hidden or
restored theme and a favorite all refresh the shell's catalog while the saved
revision stays the same.

## Recovery

A record that is missing from an existing folder, damaged or from a newer
version, whose revision is 2^53 or more, or whose desktop picture is missing,
blocks ordinary edits. A missing lock screen picture does not. A display that
cannot read the record shows embedded Nullkeel Dark. A strict query such as
`crowbar appearance get` reports an error.

[`crowbar appearance reset`](../crowbar-actions/README.md#recover-a-readable-desktop)
works whatever state the files are in. It publishes embedded Nullkeel Dark with
built-in Signal Feather and the default preferences, with a centered lock screen that
follows the desktop, keeps the person's reduced motion choice, and needs no catalog lookup. A record that could be read becomes the
desktop to Undo to. One that could not is renamed `active.unreadable.json`, in
place of an older one. A reset of a desktop that a reset left
keeps the Undo of the first one. If no revision
is left to continue from, the next one is the time in seconds, because running
programs ignore a revision older than the one they show.

`last_reset` holds the latest reset revision, or zero. A later save or Undo keeps
that number and the pause on automation.

The [recovery tests](tests/recovery.rs) reset over arbitrary bytes, future records,
links and folders. The [revision](tests/revisions.rs) and [Undo](tests/undo.rs)
tests cover fresh starts, interrupted saves, writer
races, missing and damaged files and retention.

## Application settings

After publication, `AppearanceLock::project_app_files` verifies the current
record and renders its displayed palette. The lock orders file updates with later
saves. Each app can succeed independently. Matching files keep their existing
contents and inode. An interrupted write can be
[retried](../crowbar-actions/README.md#retrying-application-settings)
without publishing another choice.

Foot reads `foot/theme.ini`. GTK 3 and GTK 4 import `colors.css` in their
respective settings directories. GTK 4's palette sits in a
`prefers-color-scheme` rule for the theme's own tone. A libadwaita app that
draws in the other tone, because it always does or cannot ask the portal, keeps
its own colors for that tone in place of a mix of both. The store creates a
missing entry file without replacing one that appeared during the save. Existing
entry files stay in the person's control. In GTK 3's `settings.ini`, CrowbarOS manages
only `gtk-application-prefer-dark-theme` under `[Settings]`. The writer
syncs a temporary file, then rechecks the original contents and
permissions immediately before replacement. An intervening edit stops
the write. A retry merges the preference with the latest settings. A
linked, oversized or unreadable personal file is left alone.

`fontconfig/conf.d/60-crowbaros-fonts.conf` puts the chosen fonts first for
`sans-serif`, `system-ui` and `monospace`. It leaves out a generic family
that the person's own Fontconfig files speak of, and all of them once a rule of
theirs can set any family, such as one that tests for part of a name. It is
never written over a file of that name it did not write. A Fontconfig folder that is itself a link is left alone.

The person's settings win wherever they wrote them. For Fontconfig, Foot and
Ghostty alike, [one reader](src/store/applications/personal.rs) follows links
and every file or folder their files include, each once and at most 64 in all.
A file that is not there says nothing. If one cannot be read, there are more,
or an include cannot be understood, everything in question counts as the
person's. A linked Ghostty gets the monospace
font as its `font-family` unless the person's configuration names one other
than the font Base ships it with. Foot gets it unless `foot.ini` names one.
In both, the files the configuration includes count too, and one that cannot be
read counts as naming a font.

Ghostty can include
`../crowbaros/ghostty.conf` from `config` or `config.ghostty`. A personal
configuration without the include receives no palette update or reload
request. The same rule protects a personal `foot.ini` without its palette
include. A private SHA-256 receipt identifies the last generated file.
Without a receipt the store recognizes a palette by comparing its bytes
with what it writes for the desktop and the one before it. An edit to a managed palette blocks
replacement. To resume updates, move the edited palette to a safe
place, check the include in the entry file and run `crowbar appearance sync`.
Retry checks the latest files again.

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
  letters, digits and internal hyphens. Names and optional `author` and
  `license` strings are nonblank, with at most 128 characters
  and no control characters. `credits` may have 256. A release string has at most 128 bytes.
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
  to them.
  The validator refuses links, special files, missing or corrupt images
  and repeated file destinations within a group. V1 retains `backgrounds/`
  and the built-in wallpaper mapping. Its optional `credits` string
  follows the v2 limits. A personal copy retains the source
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

`ResolvedBundle::flatten(&["bay"])` returns a private v2 bundle in memory.
Write its `manifest` as JSON and its `wallpapers` by filename under
`wallpapers/` in a fresh folder. Only selected IDs on the supplied list
with attribution and terms survive. Pass `&[]` for palettes alone.
The bundle omits previews and drops any excluded wallpaper default. It
keeps ancestor credits and leaves the license unset when design terms
differ or attribution or terms are incomplete. It refuses more than 16
selected wallpapers or combined credits longer than 256 characters.
The private bundle keeps the child's ID and version. Give a changed design a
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
confirmation and publication. It can also prepare a release from a theme in
the library or a v1 source with explicit author and license details.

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
