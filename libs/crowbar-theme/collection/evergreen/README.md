# Evergreen

Evergreen 1.0.1 is a standalone [v2 family](theme.json) for the offline
collection. Dark opens on Cloudbreak, looking down a wooded valley into
mist. Daylight opens on Stillwater, with an island reflected in a lake.
Both variants offer all five wallpapers. The family has no parent or
runtime dependencies on the renderer. The [installed entries](../../README.md#installed-originals)
share the art.

Dark lifts near-black pine surfaces toward sage. Daylight starts with a
mist-green canvas and raises panels toward warm white. Green marks actions,
teal marks success and blue marks keyboard focus. The [review
scenes](../../src/review/) pair status colors with words and distinguish
dashed focus from a tinted, outlined selection.

Daylight uses warning `#7f4d07` and danger `#9e302c`
for legible [selected rows and controls](../../../../docs/appearance/collection.md#readability).

| Variant | Accent | Success | Focus | Default wallpaper |
| --- | --- | --- | --- | --- |
| Dark (default) | `#c0daa3` | `#49beaf` | `#bddcff` | Cloudbreak |
| Daylight (light) | `#47692e` | `#005355` | `#153256` | Stillwater |

## Provenance and offline size

Copyright © 2026 CrowbarOS contributors. The two palettes, renderer and
each of the five images are original work under the repository's
[MIT license](../../../../LICENSE). Include the copyright and permission
notice when redistributing them. The manifest credits the family and every
image individually. There are no third-party assets or outstanding rights
questions.

[The renderer](source/evergreen.py) draws each 2560 × 1440 WebP from
geometry and seeded noise without external inputs. Tributary uses Ice
(`#49d7e8`) and Frost (`#d8e5ec`) where two streams meet. It uses no logo
or brand artwork.

| File | Design | Seed | Bytes |
| --- | --- | ---: | ---: |
| [theme.json](theme.json) | Both palettes, order and credits | — | 2,899 |
| [cloudbreak.webp](wallpapers/cloudbreak.webp) | Signature · fir silhouettes in layers of fog | 1703 | 346,052 |
| [stillwater.webp](wallpapers/stillwater.webp) | Landscape · mountain, island and ripples | 3719 | 386,060 |
| [heartwood.webp](wallpapers/heartwood.webp) | Abstract · growth rings in relief | 9127 | 275,160 |
| [hemlock.webp](wallpapers/hemlock.webp) | Minimal · a single bough in diffuse light | 8021 | 249,268 |
| [tributary.webp](wallpapers/tributary.webp) | Branded · an Ice and Frost current under mist | 2401 | 676,888 |
| **Offline payload** | **Manifest and five encoded files** | | **1,936,327** |

The images account for 1,933,428 bytes. The inventory counts each file once
and excludes this document, the authoring source and filesystem overhead.
The desktop needs only the manifest and `wallpapers/`.

## Draw at display size

With the optional [procedural feature](../../README.md#procedural-wallpaper),
both variants use the family ID `evergreen` and the exact filenames above.
The [Rust painters](../../src/procedural/evergreen/) draw a centered 16:9
cover crop at the requested physical dimensions. The WebPs remain available
as fallbacks. Drawing needs no file access or Python interpreter.

The seeds reproduce the authored noise fields, tree positions, branches
and needles. Cloudbreak, Stillwater and Hemlock draw their silhouettes at
twice the output resolution on each axis and filter them with Lanczos.
Stillwater reflects the shore before adding the birds. Heartwood blends
each ring with its four neighboring pixels. Tributary draws the crowns
at display scale and samples their heights beyond the crop for shadows.

Grain is sampled per output pixel. Edge filtering, rounding of paths and
colors, and the lake's eight-bit reflection buffer can produce small
differences from the uncompressed Python render. The reflection and
Hemlock's soft shadow clamp at the visible edges.

Run `cargo test --locked -p crowbar-theme --features procedural --test families procedural::evergreen::`
for the [native rendering checks](../../tests/families/procedural/evergreen.rs).

## Reproduce offline

The reference render used CPython 3.14.10, NumPy 2.5.5, Pillow 12.3.0 and
libwebp 1.6.0 at quality 92, method 6. A second render with those versions
matched all five SHA-256 hashes. Other encoder versions can change the
bytes. From the repository root, with those libraries available locally,
render to a separate directory and compare it with the bundle.

```sh
family=libs/crowbar-theme/collection/evergreen
python3 "$family/source/evergreen.py" target/evergreen/rebuild
(cd "$family/wallpapers" && sha256sum *.webp) > target/evergreen/checksums
(cd target/evergreen/rebuild && sha256sum --check ../checksums)
wc -c "$family"/theme.json "$family"/wallpapers/*.webp
```

## Review

Run `cargo test --locked --all-features -p crowbar-theme --test families bundles::evergreen::`.
The [test](../../tests/families/bundles/evergreen.rs) resolves the bundle against an empty
catalog, checks both orders and defaults, and verifies attribution, terms,
dimensions and the flattened manifest and bytes. A palette-only export
also resolves offline with no wallpaper references.

Both variants pass all 76 pairs in `review::checks`, including all 16 ANSI
inks, syntax, status, focus, selection and overlay fallbacks. The lowest
ratios for text and edges occur on terminal selections and control
boundaries respectively. Measurements below round down to three decimals.

| Lowest ratio | Dark | Daylight |
| --- | ---: | ---: |
| Selected terminal text | 4.745:1 | 4.782:1 |
| Control boundary | 3.171:1 | 3.151:1 |
| ANSI ink | 5.270:1 | 4.990:1 |
| Success text | 6.774:1 | 7.493:1 |

Static review covered the artwork, centered 2560 × 1080 and 810 × 1440
crops, and both palettes with a simulated window, bar and dock on those
crops and at 1440 × 900. Portrait retains the sun, island and reflection,
inner growth ring, branch tip and river junction. The mountain clears
the bar on the wide crop. A centered window can hide the island or
confluence, leaving quieter water or forest around the frame.

**Open review.** Check both variants on a live desktop, in physical
daylight and low light, and at high DPI. Verify the live bar, dock, apps,
effects and trusted surfaces there. Static samples cover color and
composition only.
