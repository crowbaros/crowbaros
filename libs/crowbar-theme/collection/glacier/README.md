# Glacier

Glacier 1.0.1 is a standalone [version 2 family](theme.json). Dark opens with
**Soundings**, an iceberg seen from both sides of the waterline. Daylight
opens with **First Light**, a low sun reflected in a fjord. Both variants
offer all five wallpapers. For a solid background, use the variant's
`canvas`. A palette-only copy made with `flatten(&[])` keeps both variants
and drops the wallpaper lists and defaults.

| Variant | Canvas | Surface | Elevated | Accent | Keyboard focus |
| --- | --- | --- | --- | --- | --- |
| Dark (default) | `#071424` | `#0e1e32` | `#13263a` | `#55c6f9` | `#b0e9ff` |
| Daylight (light) | `#e7f2f9` | `#f4faff` | `#ffffff` | `#005f95` | `#013774` |

Each palette uses opaque sRGB colors. In the shared notification study,
reduced effects use the elevated surface. When blur is unavailable, the
opaque midpoint is `#112236` in Dark and `#fafdff` in Daylight. Both
fallbacks give the same result over black and white content.

Daylight uses warning `#874d00` and danger `#a5313f`
for legible [selected rows and controls](../../../../docs/appearance/collection.md#readability).

## Art and rights

Copyright (c) 2026 CrowbarOS contributors. The palettes, [generator](source/glacier.py)
and five original images are covered by the repository's [MIT license](../../../../LICENSE).
Keep the copyright and permission notices with copies or substantial portions.
The manifest carries the author, license and credit for each image.

All five images are opaque 2560 × 1440 WebPs. The generator draws them from
geometry, color ramps and seeded noise without external inputs. Frostline
uses CrowbarOS Ice (`#49d7e8`) to trace sea level and Frost (`#d8e5ec`) to
catch the light on the shelves. It uses no logo or brand master.

| Wallpaper | Composition | Seed | Bytes |
| --- | --- | ---: | ---: |
| [Soundings](wallpapers/soundings.webp) | Signature · faceted ice, aurora and submerged rays | 173 | 277,100 |
| [First Light](wallpapers/first-light.webp) | Landscape · mountain ridges, dawn reflections and pack ice | 501 | 471,788 |
| [Pressure](wallpapers/pressure.webp) | Abstract · folded blue bands edged with flecks of ice | 817 | 427,426 |
| [Drift](wallpapers/drift.webp) | Minimal · a small angular floe on pale ripples | 640 | 118,442 |
| [Frostline](wallpapers/frostline.webp) | Branded · a single bright contour across slate shelves | 946 | 409,852 |

The art totals **1,704,608 bytes**. With the 3,015-byte manifest, the offline
family totals **1,707,623 bytes**. This counts file contents only. The
authoring script, documentation and tests are separate. The
[installed entries](../../README.md#installed-originals) share the art.

## Native rendering

The optional [procedural feature](../../README.md#procedural-wallpaper)
draws all five studies at the display's physical size. Use the family ID
`glacier` for both variants and the exact filename of a WebP in the table.
The installed WebPs remain available as fallbacks.

The [Rust painters](../../src/procedural/glacier/) use the seeds above and
sample a centered cover crop of the 2560 × 1440 scene. Grain is drawn at
each output pixel. Soundings samples ice beyond the crop to light the
visible faces. First Light keeps just the rows the fjord can reflect, at
16 bits per color channel. Drift samples each floe at three times the
output resolution on each axis. A 32:9 crop trims the peak in Soundings.

Slope and reflection offsets round to display pixels. Blur stops at the
frame edges. Sampling, floating-point rounding and WebP compression can
change individual color values.

Run the [painter tests](../../tests/families/procedural/glacier.rs) with
`cargo test --locked -p crowbar-theme --features procedural --test families procedural::glacier::`.

## Reproduce offline

From the repository root, use Python with NumPy and a WebP-enabled Pillow.
The reference render used CPython 3.14.10, NumPy 2.5.5, Pillow 12.3.0 and
libwebp 1.6.0 at quality 94, method 6. A second render produced identical
SHA-256 hashes for every image. Different numerical or codec versions may
change the encoded bytes. Theme resolution reads only the manifest and art.

```sh
family=libs/crowbar-theme/collection/glacier
python3 "$family/source/glacier.py" target/glacier/rebuild
(cd "$family/wallpapers" && sha256sum *.webp) > target/glacier/wallpapers.sha256
(cd target/glacier/rebuild && sha256sum --check ../wallpapers.sha256)
wc -c "$family/theme.json" "$family"/wallpapers/*.webp
cargo test --locked --all-features -p crowbar-theme --test families bundles::glacier::
```

## Static review

The [Glacier tests](../../tests/families/bundles/glacier.rs) resolve the family with an empty
catalog and reload flat copies with and without art. Both variants pass
all 70 [shared checks](../../src/review/mod.rs) with no validation warnings
or export restrictions. These are the lowest measured ratios in each group.

| Pair | Dark | Daylight |
| --- | ---: | ---: |
| Selected terminal text | 4.725:1 | 4.714:1 |
| Muted text on a selected row | 6.132:1 | 5.478:1 |
| Focus outline on a selected row | 7.941:1 | 7.996:1 |
| Control edges and indicators | 3.162:1 | 3.194:1 |
| Status text | 7.168:1 | 5.811:1 |
| All 16 ANSI colors on the terminal | 5.304:1 | 4.783:1 |

Static studies covered all 17 review scenes in both variants, all five
images at 16:9, centered 2560 × 1080 and 810 × 1440 crops, and simulated
windows, bar and dock. Portrait crops keep the peak and waterline in
Soundings and the sun and reflection in First Light, losing the outer
ridges. A centered window can cover Drift's floe, leaving pale ripples.
Pressure's bands and Frostline's contours remain visible around the edges.

Live apps, the shell and compositor, high-DPI displays and physical viewing
in daylight and darkness remain unreviewed.
