# Graphite

Graphite is a standalone [v2 family](theme.json). Dark opens on the stairs
in Lightwell. Daylight opens on the pale sky over Quarry. Both variants
offer all five studies and supply a solid canvas color.

The palettes are original to CrowbarOS. Dark lifts the surface from black
iron to charcoal. Daylight starts at concrete gray and lifts panels toward
white. A fine middle gray line separates controls and doubles as the terminal
selection. The steel blue focus outline stays distinct from the neutral
filled button and the tinted selection. Status and terminal colors carry
most of the hue. Even ANSI black in Dark and bright white in Daylight
serve as readable inks. The shared editor uses focus for keywords, success
for strings and warning for numbers.

## Files and terms

CrowbarOS contributors authored the palettes, the [renderer](source/graphite.py)
and the procedural artwork here under the [MIT license](../../../../LICENSE).
Keep the copyright and permission notice with copies or substantial portions.
All five images are static 3200 × 1800 sRGB WebP files. All five images are drawn from numerical fields without input art.

| File | Study | Seed | Bytes | Terms |
| --- | --- | ---: | ---: | --- |
| [theme.json](theme.json) | Family, palettes and credits | | 2,733 | MIT |
| [lightwell.webp](wallpapers/lightwell.webp) | Signature · formwork seams, round opening and stair | 90500 | 421,638 | MIT |
| [quarry.webp](wallpapers/quarry.webp) | Landscape · six ridges in mist and rippled reflections | 90501 | 191,492 | MIT |
| [lathe.webp](wallpapers/lathe.webp) | Abstract · concentric tool marks and grazing reflections | 90502 | 340,652 | MIT |
| [fold.webp](wallpapers/fold.webp) | Minimal · daylight along a brushed metal seam | 90503 | 174,474 | MIT |
| [index.webp](wallpapers/index.webp) | Branded · Ice inlay on a machined dial | 90504 | 65,518 | MIT |

The five images total **1,193,774 bytes**. The complete local bundle is
**1,196,507 bytes** counting the manifest and referenced files. The README
and renderer stay outside the installable payload. Catalog registration and
the size impact on a built Base image remain unmeasured here.

## Reproduction and review

From the repository root, regenerate the five files offline with
`python3 libs/crowbar-theme/collection/graphite/source/graphite.py`.
The renderer takes its geometry, lighting, grain and seeds from source.
Two runs with Python 3.14.10,
NumPy 2.5.5, ImageMagick 7.1.2-36 and libwebp 1.6.0 at quality 87 produced
identical SHA-256 digests. Other encoder versions may change file sizes.

Run `cargo test --locked --all-features -p crowbar-theme --test graphite`.
Both variants resolved with an empty catalog and no contrast warnings.
All 76 shared review pairs per variant passed, including all 16 ANSI inks,
syntax, statuses, focus, selection and overlay fallbacks. The lowest text
ratios were 4.590:1 in Dark and 4.622:1 in Daylight, both on the terminal
selection. The lowest control boundary ratios were 3.217:1 on Dark's
elevated surface and 3.106:1 on Daylight's canvas.

Static review covered both palettes with sample scene text, all five images
at 16:9, centered ultrawide and portrait crops, detail crops and simulated
window, bar and dock coverage. Portrait crops cut the right edge of the
Lightwell opening but retain the stair and rail. Quarry keeps the sun above
the waterline and Lathe keeps the axis in frame. A centered window hides
the Index dial. Live desktop rendering, scaling, physical lighting conditions
and human visual approval remain open.
