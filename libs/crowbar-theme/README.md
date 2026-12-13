# crowbar-theme

Pure Rust theming library for CrowbarOS with zero GPUI or Wayland dependencies.

## What it provides

- **Built-in palettes** (`src/builtin.rs`): [Nullkeel](../../docs/appearance/nullkeel.md) Dark, Light, Black, Paper and Mono, Warm Paper, neutral Studio Mode and community palettes.
- **WCAG 2.1 contrast helpers** (`src/color.rs`): RGB/HSL conversion, hex formatting/parsing, `relative_luminance`, `contrast_ratio`, and hue-preserving `ensure_contrast`.
- **[Review scenes](../../apps/theme-studio/README.md#review-scenes)** (`src/review/`): Synthetic app and shell content, palette measurements and static accessibility and effect fallbacks shared by Theme Studio and its automated checks.
- **Theme store** (`src/store/`): Built-in, system (`/usr/share/crowbaros/themes`), and user (`$XDG_CONFIG_HOME/crowbaros/themes`) discovery; atomic activation (`current-theme.json` + schema-1 `appearance.json` compatibility); and fast `(mtime, size)` change fingerprinting.
- **Offline validation** ([`src/validation/`](src/validation/)): Check a local v1 or v2 theme, its palette and referenced files through [`crowbar theme validate`](../crowbar-actions/README.md#theme-validation).
- **Saved appearance** (`src/preferences.rs`): The one definition of what `appearance.json` holds: the person's theme, wallpaper, Studio Mode, and reduced motion, with the built-in theme and background each choice stands for. A save decodes the file strictly. The programs that only show it read it leniently, and each names how its reading differs. [`tests/fixtures/saved-appearance/`](tests/fixtures/saved-appearance/README.md) records what every reader makes of a file.
- **Appearance identity** (`ThemeStore::load_identity`) pairs the active catalog ID and theme background with the built-in wallpaper choice or the revision and origin of the displayed pixels. Studio Mode neutralizes colors and keeps the catalog selection. The [shared cases](tests/fixtures/saved-appearance/README.md) cover two dark IDs, personal and bundled images, a retained image from a different theme and unmarked pixels.
- **Wallpaper** (`src/wallpaper.rs`) stores bounded RGBA pixels in `wallpaper.rgba`. The 32-byte header holds an eight-byte signature, two little-endian 32-bit dimensions and a fresh 16-byte revision. Catalog apply uses `CBWPBG02` and Viewer uses `CBWPPH02`. The reader accepts the original `CBWPRG01` as ambiguous. Removing the file restores the built-in selection.
- **[Procedural wallpaper](#procedural-wallpaper)** draws bundled artwork at the physical display size with the optional `procedural` feature.
- **Per-app config renderers** (`src/generators.rs`): `render_ghostty` (`crowbaros/ghostty.conf`), `render_foot_ini` (`foot/theme.ini`), `render_gtk_css` (`gtk-3.0/colors.css`, `gtk-4.0/colors.css`), and `render_gtk_settings`, which sets GTK 3's dark preference, `gtk-application-prefer-dark-theme`, in `gtk-3.0/settings.ini` and keeps the person's other GTK settings.

## Installed originals

The shell's top-bar palette button opens the Quick Theme Switcher.
Pick a name to apply its palette and first wallpaper together. Picking
the active entry again keeps the current picture. Each entry offers five
backgrounds. Studio Mode keeps the choice behind its neutral canvas.

| Default entry | First wallpaper | Other entry | First wallpaper |
| --- | --- | --- | --- |
| [Afterglow](collection/afterglow/README.md) | Last Light | Afterglow Daylight | Salt |
| [Dusk](collection/dusk/README.md) | Lilac Exchange | Dusk Daylight | Rooftop Choir |
| [Ember](collection/ember/README.md) | Open Vein | Ember Daylight | Ash Isle |
| [Evergreen](collection/evergreen/README.md) | Cloudbreak | Evergreen Daylight | Stillwater |
| [Glacier](collection/glacier/README.md) | Soundings | Glacier Daylight | First Light |
| [Graphite](collection/graphite/README.md) | Lightwell | Graphite Daylight | Quarry |
| [Porcelain](collection/porcelain/README.md) | Sunlit Clay | Porcelain Dark | Inlay |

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

Discovery reads inline palettes and local wallpaper names for those
system families only. It starts each cycle at the variant's default,
skips missing files and leaves an empty list if all the pictures are
unavailable. It does no decoding. The [catalog test](tests/installed.rs)
compares every palette, order and picture with the offline resolver.
The launcher checks and decodes a selected image before publication.
Personal folders still use v1. This path does not install arbitrary v2 bundles.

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
  [image limits](../../apps/theme-studio/README.md) apply to each file.
  The validator refuses links, special files, missing or corrupt images
  and repeated file destinations within a group. V1 retains `backgrounds/`
  and the built-in wallpaper mapping.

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
