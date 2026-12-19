# CrowbarOS theme specification

[Appearance](README.md) · [Resolution and persistence](architecture.md) · [Review criteria](design.md)

The [version 2 schema](../../libs/crowbar-theme/schema/theme-v2.schema.json)
and [validation examples](../../libs/crowbar-theme/tests/fixtures/theme-v2/README.md)
cover local palettes, artwork and family defaults.
Use `crowbar theme validate` to check a bundle offline with at most one
explicitly supplied standalone parent. The
[theme library](../../libs/crowbar-theme/README.md#resolve-a-local-family)
also resolves chains of local releases and flattens private v2 drafts.
Use [`crowbar theme export`](../../libs/crowbar-actions/README.md#export-a-theme)
to review and write a [portable folder](#portable-folders).
Use [`crowbar theme install`](../../libs/crowbar-actions/README.md#install-a-theme)
to add a [complete package](#installable-packages) to your library.
Base installs [seven original and eight community families](collection.md#offline-installation)
as v2 bundles. The catalog presents their variants through the same
[theme type](../../libs/crowbar-theme/src/lib.rs) as v1 bundles such as
[Nullkeel Dark](../../base/desktop/themes/nullkeel-dark/theme.json).
Saved personal preferences have a separate version history. The sections
below also describe planned capabilities. The schema lists the fields
the validator accepts today.

## A complete theme

The [private working draft](architecture.md#editable-drafts) has its
own format. **Save as new theme…** writes a single-variant v1 catalog
bundle with a complete palette and any selected artwork. The optional
`credits` field carries the source palette's credit, a nonblank string
of up to 128 characters without controls. A duplicate copies the chosen
variant and its credits. The v2 family manifest and its other variants
stay untouched. Keep private draft folders and their original picture
copies out of shared packages. [Comparing draft tones](../../apps/theme-studio/README.md#compare-drafts)
and trying one on the desktop create no bundle. The temporary preview
ID has no place in a family manifest or a saved desktop choice.

A folder with a UTF-8 `theme.json` and a complete palette suffices. This
example defines one variant without images, downloads or dependencies.

```json
{
  "schema_version": 2,
  "id": "harbor",
  "name": "Harbor",
  "version": "1.0.0",
  "default_variant": "dark",
  "variants": {
    "dark": {
      "appearance": "dark",
      "colors": {
        "canvas": "#101820",
        "surface": "#19242e",
        "surface_elevated": "#213040",
        "text": "#f3f8fc",
        "muted": "#b3c5d3",
        "line": "#8096a8",
        "accent": "#8edced",
        "on_accent": "#101820",
        "focus": "#8edced",
        "danger": "#ff9988",
        "warning": "#ffd280",
        "success": "#90e4ac",
        "ansi": [
          "#101820", "#dd7566", "#74bf8f", "#e6ae59",
          "#78a9dc", "#ba97d6", "#69bbc9", "#c4d3df",
          "#8096a8", "#ff9988", "#90e4ac", "#ffd280",
          "#a6ceff", "#d9baff", "#8edced", "#f3f8fc"
        ]
      }
    }
  }
}
```

| Field | Contract |
| --- | --- |
| `schema_version` | Required integer. Reject unsupported versions before writing anything |
| `id` | Stable 1–64 character slug of lowercase ASCII letters, digits and internal hyphens. Renaming the display label preserves identity |
| `name`, `version` | Human-readable name and semantic release version. Pin an installed release by ID, version and content digest |
| `author`, `license`, `credits` | Optional for private work. Publication requires attribution and redistribution terms for the design and each asset |
| `default_variant` | Key present after inheritance. Used on first selection |
| `variants` | Map from stable variant slug to inline object or a file named by `file` under `variants/`. Each resolves to one tonal family and complete colors |
| `extends` | Optional single installed parent, identified by ID, exact release and variant |
| `defaults` | Optional inline object with shared `appearance`, partial `colors`, `wallpapers` and `default_wallpaper`. Each field is optional |
| `style`, `typography`, `icons`, `cursor`, `applications` | Optional typed defaults. Variants can override them. Missing groups use desktop defaults |
| `wallpapers`, `previews` | Optional named assets. A variant can select an ordered list of wallpaper IDs and a default in that list |

A variant's `appearance` is `dark`, `light` or `warm-paper`. Black and Mono
can both use dark while remaining distinct variants. Studio Mode neutralizes
the desktop independently of the variant. A theme cannot turn Studio Mode
or accessibility settings on or off.

The color object above gives the required roles after resolution. Store
opaque colors as `#rrggbb` in sRGB. Keep opacity as a separate bounded style
value. ANSI entries run from black through white, then bright black through
bright white.

### Optional color details

In v1 or v2 a `colors.details` object can specify any of the roles
below as opaque sRGB colors. Only the named keys are valid. After
inheritance, an absent key follows the palette. A value keeps that
author's choice. For example, `"details": {"keyword": "#ffc986"}`
gives keywords a separate ink while selection still follows focus.

| Detail | Default when omitted |
| --- | --- |
| `hover`, `pressed` | Mix the accent 12% or 26% toward the end of the grayscale with better contrast against `on_accent`. Keep the accent when the mix would fail a label or edge check. |
| `selection` | Use `focus` for the solid edge under selected text and the selection tint at alpha 36/255. |
| `keyword` | Use `focus`. |
| `comment`, `punctuation` | Use `muted`. |
| `string` | Use `success`. |
| `number` | Use `warning`. |

Check explicit control fills against their labels and three backgrounds,
and syntax inks against canvas and surface. Check the selection edge at
3:1 against the composited selection on each background. An edge below
target follows the display's focus color. Keep the original colors
when applying the readable display mapping. The [private draft](architecture.md#editable-drafts)
keeps locks, tone links and the study. Saving a personal theme writes
the selected palette with its explicit details. A duplicate can relink
those details. It starts without private locks or history.

## A derived theme

This example depends on Harbor. Both examples omit attribution so they
can be used for private study. To export a flattened copy, supply public
attribution and matching design terms in both manifests. Check the
parent's redistribution rights first.

```json
{
  "schema_version": 2,
  "id": "harbor-amber",
  "name": "Harbor Amber",
  "version": "1.0.0",
  "extends": { "id": "harbor", "version": "1.0.0", "variant": "dark" },
  "default_variant": "dark",
  "variants": {
    "dark": {
      "colors": { "accent": "#ffb454", "focus": "#ffb454" }
    }
  }
}
```

Resolve ancestors first. Start each child variant with the selected parent
variant, overlay family `defaults`, then that child's fields. Merge objects
by key. Replace arrays whole. Omission inherits. For example, replacing a
wallpaper list inherits the default wallpaper, which must still occur in
the replacement list unless the child supplies another default. An empty
list cannot clear an inherited default. A local
wallpaper declaration replaces the entire asset of the same ID, including
its attribution.

Reject nulls, duplicate keys, unknown fields, missing required roles and
cycles. Count the child toward the limit of eight releases. Across the
chain allow up to 96 variant and asset declarations combined and 128 MiB
of encoded artwork, including recipes and previews. Report a missing
parent with its exact identity. Resolution never fetches or installs
anything. Keep the dependency versions used at install so preview and
Apply agree.

## Wallpaper recipes

A wallpaper may refer to a local `.cbart` file in `backgrounds/` for
v1 or `wallpapers/` for v2. For example, a v2 wallpaper declaration can
use `{"file":"headland.cbart"}` with the usual attribution and license.
Previews require image files. The [recipe](../../libs/crowbar-theme/src/artwork.rs)
is a UTF-8 JSON object of at most 1,024 bytes. Every field below is
required. Reject duplicate or unknown keys and unsupported versions.

```json
{
  "version": 1,
  "settings": {
    "generator": "waves",
    "seed": 104729,
    "composition": "left",
    "contrast": "low",
    "complexity": "high"
  },
  "colors": {
    "canvas": "#090d0e",
    "text": "#ffffff",
    "accent": "#8ee6f1",
    "blue": "#96b4e9",
    "magenta": "#d99ce3",
    "gold": "#eac894"
  }
}
```

- Choose `gradient`, `geometry`, `contours`, `landscape`, `grain`, `waves`
  or `patterns`. The seed is an integer from 0 through 4294967295.
- Composition is `left`, `center` or `right`. Contrast and complexity
  each take `low`, `medium` or `high`.
- All six colors are sRGB `#rrggbb` values. Theme Studio captures Canvas,
  Text, Accent, ANSI 4, ANSI 5 and Warning in that order. The recipe
  supplies its own colors even when the theme changes.
- The version specifies the drawing rules as well as the fields.
  At a given size identical recipes reproduce the same static picture.
  Keep attribution and redistribution checks when copying these files.

## Assets and interchange

- A reference is a plain filename inside a known folder. For example
  `{"file":"light.json"}` in a variant reads `variants/light.json`.
  The installer accepts wallpaper and preview data. Icon and cursor
  packs and application color roles are planned separately.
  CrowbarOS renders the app's own format. Packages cannot supply raw config,
  shell commands, hooks, executable code, shader programs or network loads.
- [Wallpaper recipes](#wallpaper-recipes) select only built-in generators.
  Look up fonts by family with a fallback. Fetching optional
  assets is a separate explicit action. Missing optional art or an unavailable
  effect must leave a readable desktop.
- Validate before extraction or activation. Reject traversal, absolute paths,
  links, devices, duplicate destinations, invalid types and active content.
  Enforce file count, compressed and expanded size, dimensions, decoded
  memory and nesting limits. Keep the current 256 KiB manifest limit and
  [image bounds](../../apps/theme-studio/README.md) unless a change supplies
  a new budget and boundary tests. Enforce the [package limits](#installable-packages).
  Validate the bytes installed, including after a
  remote download, and stage privately before making a bundle discoverable.
- `crowbar theme validate` should report field paths, asset errors, dependencies,
  compatibility, contrast warnings and export restrictions offline. A warning
  can leave a private design editable. Invalid structure prevents installation.
  Shipped designs must pass the [review](design.md#review-a-release).
- Import v1 as one variant, preserving its ID, label, colors, original tone
  and background order. Keep reading `backgrounds/` for v1 and the built-in
  asset mapping. Leave the original bundle alone. Export v2 to a new target.
- Translate [Omarchy](#omarchy-import), [Base16](#base16-import),
  [Base24](#base24-import) and [Ghostty](#ghostty-import) colors through
  allowlisted readers. Never run upstream installation steps. Preview
  inferred roles and skipped fields. Keep credits and show which assets
  must be omitted. A repository URL selects a reviewed revision for
  download. Verify contents against the pinned digest before installing.
  Local packages use the same validation.
- An ID collision at installation requires a new ID. A
  [reviewed update](architecture.md#release-updates) keeps the installed
  ID, original family and default variant. Use the same repository for
  a download or the same declared author for a local package. Compare
  versions, sources, digests, differences, incompatible choices and
  missing assets before accepting. Author releases stay immutable.
  Personal choices stay separate. A pin holds the selected release
  until unpinned. Rollback restores the previous catalog selection.
  Apply and desktop Undo remain separate.
  Flattening must resolve references and copy permitted assets without local
  paths, personal photos, private settings or history. Show excluded items
  before export and verify the result in an empty catalog.

### Omarchy import

Choose a local theme folder, its `colors.toml` or a public GitHub
repository for [an editable draft](architecture.md#local-color-imports).
Use `https://github.com/OWNER/REPO` for the default branch or append
`/tree/REF` for a branch, tag or commit. Read one resolved commit and
show it in the report. Import only the root palette, optional marker
and license notice, and pictures directly inside `backgrounds/`. Ignore
installers, hooks and app settings. Import never installs a package.
The GitHub reader needs a direct HTTPS connection. It ignores proxy
settings and personal credentials and never follows redirects. The root
and `backgrounds/` listings must each fit 256 KiB and 64 entries.

The palette is flat UTF-8 TOML up to 256 KiB with at most 128 fields. Use one
assignment per line, simple keys of up to 32 ASCII letters, digits,
hyphens or underscores, and quoted six-digit RGB colors with an
optional `#`. Blank lines and comments are fine. Duplicate keys, nested
data, arrays, a script header or an invalid mapped color stop the import.
Other scalar settings contribute only their field names to the report.

- `background`, `foreground` and `accent` supply Canvas, Text and Accent.
  Accept `bg` and `fg` as short names. If Accent is missing, use ANSI 4.
  Require all three colors after fallback. `mode` can be `light` or
  `dark`. Without it, the presence of `light.mode` (up to 4 KiB)
  selects Light. Otherwise infer the tone from background and foreground
  luminance.
- ANSI 0 through 7 use background, red, green, yellow, blue, magenta,
  cyan and foreground. ANSI 8 uses `muted`. ANSI 9 through 15 use the
  corresponding `bright_` names. Accept `purple`, `bright_purple` and
  `bright_fg`. Named colors take priority over `color0` through
  `color15`. Report the unused names.
- `lighter_background` (`lighter_bg`) supplies Surface. On a light
  palette, fall back to `dark_background` when available. For Elevated,
  continue in the direction from Canvas to Surface. When Surface is as
  dark as Canvas or darker on a light palette, prefer a still darker
  `dark_background` or `darker_background` in that order. Otherwise
  derive Elevated without reversing the change in luminance.
- `dark_foreground` (`dark_fg`) supplies Muted. Comment stays linked to
  Muted. Report the stronger `light_foreground` as skipped. Map `orange`
  to Number. Use `brown` for Punctuation when
  it has at least 4.5:1 contrast against both Canvas and Surface.
  `selection` (`selection_background`) supplies Selection. Derive
  missing roles from the palette and list them for review. For
  example, use ANSI 8 for Line when available and infer Danger,
  Success and Warning from the red, green and yellow slots.
- Read optional `name`, `author`, `credits` and `license` as plain
  labels. The combined public credit, including the format name, must
  fit 128 characters. Refuse paths, addresses and control characters
  before trimming spaces from labels.
  Without a name, use the repository or folder name, turning
  `omarchy-bebop-theme` into “Bebop”. Prefer a generic label to an
  unsafe name. Fill missing attribution from the GitHub owner and a
  plain UTF-8 `LICENSE` (up to 64 KiB). Validate the notice even when
  the palette names a license. The explicit license takes precedence
  over the notice title. Keep a suitable copyright line when it fits
  the remaining public credit.
  A credit or license label cannot establish permission to redistribute.

Only the direct entries of `backgrounds/` are considered for pictures.
Read at most 64 entries, including skipped items. Take the first 16
compatible PNG, JPEG, WebP, GIF, BMP or TIFF pictures in filename order.
Count remaining candidates without reading them. Report the counts
of skipped videos (MP4, WebM, MOV and MKV), other entries and
mismatched image extensions.
Apply the [image limits](../../apps/theme-studio/README.md) and a
combined 128 MiB limit to the pictures read, including mismatches.
An absent folder or no matching pictures leaves an editable palette.
A corrupt picture or a byte or decode limit violation stops the import.

Read regular files only. Ignore and report ordinary executable bits on
the palette, marker, license notice and pictures. Reject symbolic
links, extra hard links and special permission bits. Never run
anything from the theme. Omit imported pictures from portable exports.

### Base16 import

Open one local `.yaml` or `.yml` file in
[Theme Studio](../../apps/theme-studio/README.md#import-a-base16-scheme).
The reader accepts two layouts. Use `scheme` with the sixteen colors at
the top level, or `name` with the colors under `palette`. Either label
works in either layout. Supply exactly one. An optional `system` must be
`base16`. Set `variant` to `dark` or `light`. When omitted, the reader
chooses Dark if Text has higher relative luminance than Canvas and
Light otherwise.

Use all sixteen keys from `base00` through `base0F` once each. The hex
letters in the keys can be lowercase. Keys starting with `base` followed
by exactly two characters are reserved for colors. Extra slots such as
`base16` stop the import so an extended palette cannot lose colors.

Write six RGB hex digits per color. The reader treats unquoted digits
as text, so `base00: 001122` keeps both leading zeros. Quote a leading
`#`, as in `base0D: "#88baf3"`. An unquoted `#` after a space starts a
comment.

| Base16 | Draft roles |
| --- | --- |
| `00`, `01`, `02` | Canvas, Surface, Elevated. Selection also uses `02` |
| `03`, `04`, `05` | Line and Comment, Muted, Text |
| `06`, `07` | Terminal white and bright white |
| `08`, `09`, `0A`, `0B` | Danger, Number, Warning, Success. String also uses `0B` |
| `0C`, `0D`, `0E`, `0F` | Focus, Accent, Keyword, Punctuation |

ANSI 0 through 7 use `00 08 0B 0A 0D 0E 0C 06`. Slots 8 through 15
use `03 08 0B 0A 0D 0E 0C 07`. Slot 7 uses `base06` so the scheme
keeps separate colors for Text (`base05`), terminal white (`base06`)
and bright white (`base07`). The six chromatic slots repeat because
Base16 supplies one set of hues. For On accent, use whichever of black
and white gives better contrast. Hover and Pressed follow the
[linked fills](#optional-color-details).
The draft keeps the source values even when the display corrects contrast.

The reader accepts a limited subset of UTF-8 YAML up to 256 KiB.
Use a single document with one field per line, up to 128 fields counting
`palette` and its entries. Keys use up to 32 ASCII letters, digits,
hyphens or underscores. Indent all entries under `palette` equally with
spaces. Write plain text, single quotes with doubled apostrophes or
double quotes with JSON escapes. Blank lines, comments and optional
`---` and `...` markers are fine. Duplicate keys, mixed layouts, tags,
anchors, aliases, lists, multiline values and other nested data stop
the import.

The scheme name and optional `author`, `credits` and `license` form a
public credit of up to 128 characters. When only the scheme name is
present, **Source** says “No credit supplied” and the credit keeps just
the name. Use plain labels without paths, addresses or controls.
Renaming a draft preserves that credit. Check permission before sharing.

The report names skipped metadata without copying its values. Only the
selected regular file is read. Links, extra hard links and executable
files are refused. No pictures, scripts or neighboring settings are
imported.

### Base24 import

Open one local YAML scheme in
[Theme Studio](../../apps/theme-studio/README.md#import-a-base24-scheme)
or select `--import base24` with [theme create](../../libs/crowbar-actions/README.md#import-local-colors).
Use all 24 colors from `base00` through `base17` exactly once. The
[Base16 YAML rules](#base16-import) for layout, size, labels, skipped
fields, credits and file access apply here too. A supplied `system`
must be `base24`. In the picker, any entry from `base10` through
`base17` selects Base24 when `system` is absent. A missing or malformed
color stops the import. The reader never fills a missing bright color
from the normal row.

Canvas and Text use the scheme’s default background and foreground.
Menus use the scheme’s extra background shade `base10` for Elevated.
In dark schemes this is usually darker than Canvas. In light schemes
it is usually lighter. Labels on filled controls use `base11`.
Focus uses the extra foreground shade `base06`. The report lists
these assignments under **Desktop**. **Inferred** covers other roles
Studio chooses, such as Line and Accent, and Tone when `variant` is
absent. Each source color stays editable even if the display adjusts
contrast.

| Base24 | Desktop or syntax role |
| --- | --- |
| `00`, `01`, `02` | Canvas, Surface, Selection |
| `03`, `04`, `05`, `06` | Line and Comment, Muted, Text, Focus |
| `08`, `09`, `0A`, `0B` | Danger, Number, Warning, Success. String also uses `0B` |
| `0D`, `0E`, `0F` | Accent, Keyword, Punctuation |
| `10`, `11` | Elevated, On accent |

The terminal follows the [Base24 ANSI order](https://github.com/tinted-theming/base24/blob/main/styling.md).
The table uses the two digits after `base`.

| ANSI | Black | Red | Green | Yellow | Blue | Magenta | Cyan | White |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0–7 | `00` | `08` | `0B` | `0A` | `0D` | `0E` | `0C` | `05` |
| 8–15 | `03` | `12` | `14` | `13` | `16` | `17` | `15` | `07` |

Terminal white uses `base05` in ANSI slot 7. Bright green uses
`base14` in slot 10 and bright yellow uses `base13` in slot 11.
All sixteen terminal slots, Focus and On accent start as **Custom**
in the imported tone. Editing Accent or a status color leaves those
values alone. Check the contrast of On accent after changing the fill.
Hover and Pressed use the [linked fills](#optional-color-details).

### Ghostty import

Open one local `.ghostty` or `.conf` file or a theme without a filename
extension in [Theme Studio](../../apps/theme-studio/README.md#import-a-ghostty-theme).
The [command](../../libs/crowbar-actions/README.md#import-local-colors)
takes `--import ghostty` and a file with any name. Only the selected file
is read. It must be regular, with no executable bits, symbolic links or
extra hard links. The desktop and terminal configuration stay untouched.

Use UTF-8 up to 256 KiB, with one `key = value` per line. A leading byte
order mark, CRLF, blank lines, full-line `#` comments and double quotes
around a value are fine. Keys take up to 32 ASCII letters, digits,
hyphens or underscores. Allow up to 128 settings besides palette entries.
Use six hex digits with an optional `#` for RGB. Named X11 colors,
inline comments on colors and script headers are unsupported.

| Ghostty setting | Draft roles |
| --- | --- |
| `background`, `foreground` | Canvas and Text. Both are required. Higher luminance for Text gives Dark, otherwise Light |
| `cursor-color` | Accent and initial Focus. Fall back to ANSI 4, then Text |
| `cursor-text` | On accent. If absent, use black or white for better contrast |
| `selection-background` | Line for terminal selection and Selection in the desktop editor. Without it, mix Canvas toward Text by 40% for Line and let Selection follow Focus |
| `selection-foreground` | Show the source color under **Terminal** and list the setting under **Skipped**. CrowbarOS derives terminal selection text from Text for 4.5:1 contrast against Line |
| `palette` | Map indices 0 through 15 directly to ANSI slots, in any order |

For cursor and selection settings, `cell-foreground` and `cell-background`
use Text and Canvas as approximations. The report lists applied cell
references under **Inferred**. For `selection-foreground`, **Terminal**
shows the reference and an approximate color. **Skipped** names the
setting. Explicit cursor text, desktop Selection and supplied ANSI slots
start as **Custom**. Editing Accent leaves those values alone.

Use [Ghostty palette indices](https://github.com/ghostty-org/ghostty/blob/v1.4.0/src/config/Config.zig#L786-L802)
from 0 through 255. For example, `palette = 12=#97c5ff` sets bright blue.
Use unsigned decimal digits or the lowercase prefixes `0x`, `0o` and
`0b` for hex, octal and binary. Omit digit separators.
Repeating an index, even as `12` and `0x0c`, stops the import. So does
an invalid index, a malformed color or a repeated color setting. Check
colors at indices 16 through 255 and report those slots as skipped,
grouping consecutive indices or giving a count for long lists.

List imported indices under **Terminal**. Fill missing ANSI slots from
the Natural study for the accent and tone and list those indices under
**Inferred**. If no slots from 0 through 15 were supplied, **Terminal**
identifies Natural as the source. Danger, Success and Warning start
with slots 1, 2 and 3. Muted uses slot 8 when supplied, otherwise a mix
of Canvas and Text. Focus starts with Accent. The reader infers the
other surfaces, linked fills and syntax colors.

For attribution use `# Name:` or `# Theme:`, `# Author:`, `# Credits:`
and `# License:` headers, or the settings `name`, `author`, `credits`
and `license`. Give each label at most once. Keep the combined public
credit within 128 characters and omit paths, addresses and controls.
Without a name, the draft can suggest a suitable filename stem. The
credit uses “Ghostty” in that case. Check the draft name and sharing
rights before export. Other settings contribute only their names to
**Skipped**. The reader never follows `theme` or `config-file`, runs
commands or imports neighboring files.

### Installable packages

The [installer](../../libs/crowbar-actions/README.md#install-a-theme)
accepts a complete local folder, its `theme.json`, or that package
in a tar or tar.gz. A [portable export](#portable-folders) works as
a local package. Include the files a release needs, leaving out source
art, repository metadata, links, programs and installation steps.

| Part | Accepted contents and limits |
| --- | --- |
| Root | One UTF-8 `theme.json`, up to 256 KiB. V1 includes its own `backgrounds/` files. V2 can reference `variants/`, `wallpapers/` and `previews/`. |
| Files | Up to 64 regular files totaling at most 134 MiB, including notices. Use plain UTF-8 filenames of 1–255 bytes. No leading dot, `..`, slash, backslash, colon, control characters or nested directories inside those folders. Each data file needs a declaration. |
| Variants | Up to 16 variants. Each file in `variants/` ends in `.json` and fits 256 KiB. A catalog ID must fit 64 ASCII characters and its display name must fit 128 UTF-8 bytes. |
| Art | At most 16 declarations per artwork group. Use [built-in recipes](#wallpaper-recipes) of at most 1 KiB for wallpapers, or PNG, JPEG, WebP, GIF, BMP or TIFF with matching file type. Previews require raster images. Each image fits 64 MiB, 16,384 pixels on either edge, 40 million pixels and 192 MiB of decoded data. |
| Inheritance | At most eight releases including this one, 96 variant and asset declarations, and 128 MiB of encoded art across the chain. Install each exact parent under its original ID first. An alias never stands in for another author's parent. |
| Notices | Plain UTF-8 text up to 64 KiB each. Root names are `LICENSE`, `LICENSE.txt`, `LICENSE-*.txt`, `LICENSES.txt`, `MIT.txt`, `NOTICES`, `NOTICES.txt` and `README.md`. Additional `.txt` files go in `notices/`. |
| Archive | One plain tar or one gzip member, at most 136 MiB each on disk and expanded. Use USTAR or GNU headers for regular files and directories, zero padding, two end blocks and at most 1 MiB of zero blocks after the first end block. |

An archive may have one enclosing directory, declared first. A Git
archive can start with a global `comment` record containing its full
commit ID. Other extended records, including long-name overrides, are
unsupported. Remote archives require the repository name followed by
a hyphen and the pinned commit as their enclosing directory. If present,
the Git comment must match that commit. Use the public codeload archive
and [pin its exact bytes](../../libs/crowbar-actions/README.md#download-a-theme).
Archive paths never become extraction instructions.

For a folder, sort relative paths by UTF-8 bytes with `/` as separator.
For each file, hash its path length, path, content length and contents in
that order into a single SHA-256. Both lengths are unsigned 64-bit
big-endian byte counts. Include any notices. Empty folders, file modes
and times contribute no bytes. For an archive the reported SHA-256
covers the original file. The [installed record](architecture.md#installed-releases)
keeps the content digest too.

Install rejects undeclared data, executable files, duplicate paths,
hard or symbolic links, special files, malformed archives and invalid
references. It never runs instructions from a package. Readability
warnings leave the author's palette intact. Use `crowbar theme validate`
for the individual contrast measurements on a local standalone bundle.

### Portable folders

Export writes a new, self-contained v2 folder. Its UTF-8 `theme.json`
inlines each variant's appearance, palette, color details and permitted
wallpaper choices. It has no `extends`, family defaults, variant file
references or previews. An editor can read it with an empty catalog.
Keep any `wallpapers/` directory and license files beside the manifest.

| Source | Palettes and identity | Artwork |
| --- | --- | --- |
| Saved draft | Dark, Light and Warm Paper with the saved tone as the default. The ID comes from the public draft name. Version `1.0.0`. | Opt in to share recipes generated in the draft. Imported pictures and copied recipes stay private. |
| Local v2 family | All resolved variants and the original default, ID and release. Supply up to seven exact local parents, nearest first. | Choose up to 16 distinct wallpaper IDs. Only selected, referenced works with public attribution and supported terms can travel. |
| Local v1 theme | The original tone, colors, name and ID. Version `1.0.0`. Preserve the existing author and palette credits. | The format has no per-picture terms. Omit all backgrounds. |

For drafts and v1, supply a public author and either `CC-BY-4.0` or
`CC0-1.0` for work you can license. In v2, each design and each included
wallpaper needs an author or credit and one of `CC0`, `CC0-1.0`,
`CC-BY-4.0`, `CC-BY-SA-4.0` or `MIT`. A derived design requires the
same license string throughout its chain. Wallpaper terms stay with each
work. Keep names and credits public and free of local paths and contact
details. The combined credit, including parent pins and attribution,
must fit 128 characters. Each inherited parent reference stays separate
so a portable release can itself serve as a parent. Export refuses an
incomplete design credit or incompatible design terms. Review lists
each omitted picture and why.

The [shipped collection](collection.md) has known public credits and
permission notices. Other MIT works carry the supplied attribution
with the MIT permission text. The exporter never copies arbitrary side
files from a source directory. Review the actual rights, credits and
required notices before distributing a copy.

Keep the order of eligible pictures in each variant. Preserve its
selected default when possible, otherwise use its first remaining
picture. With none, use the canvas color. Rebuild raster images as
oriented PNGs without source metadata and encode recipes from their
validated settings and colors. Use the wallpaper ID for each filename.
The [file limits](../../libs/crowbar-theme/README.md#theme-bundles)
and 128 MiB combined artwork budget also apply to the new copy.

The [review and confirmation](architecture.md#portable-export) stay
local. Personal wallpaper pins, desktop preferences, history, draft
paths and revisions, device data and the review code stay outside the
folder. Changing the design or its assets for distribution requires
checking the rights and assigning the appropriate release version.
