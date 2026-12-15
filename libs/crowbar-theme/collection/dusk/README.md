# Dusk

A crescent hangs over the last bright windows along the river. Dusk is a
[standalone v2 family](theme.json) with five views of one imagined city.

**Dark** opens on Lilac Exchange. Lavender controls sit on muted indigo
panels. **Daylight** opens on Rooftop Choir. Its pale lilac canvas rises
to nearly white panels, with violet controls and a deep blue focus ring.
Both variants offer all five wallpapers and a solid canvas color.

Blue marks keyboard focus and tints selected rows. Rose, amber and green
signal danger, warning and success. In the editor, keywords take the focus
color, numbers take amber and strings take green. Comments and punctuation
use the same ink as muted labels. Dark lifts ANSI black and Daylight deepens
ANSI bright white so both work as text.

## Art and redistribution

CrowbarOS contributors authored both palettes, the [renderer](source/dusk.py)
and every wallpaper under the [MIT license](../../../../LICENSE). Include
the copyright and permission notice with copies or substantial portions.
The renderer draws the city, clouds, ripples and drops from geometry and
seeded noise. It reads no input artwork. Clear Channel uses CrowbarOS Ice
(`#49d7e8`) and Frost (`#d8e5ec`) for the navigation light and its reflection.

| File | Study | Seed | Bytes | Terms |
| --- | --- | ---: | ---: | --- |
| [theme.json](theme.json) | Palettes, order and credits | | 2,983 | MIT |
| [lilac-exchange.webp](wallpapers/lilac-exchange.webp) | Signature · the stepped tower across the river | 91101 | 433,452 | MIT |
| [hillside-local.webp](wallpapers/hillside-local.webp) | Landscape · cable cars above the valley | 91102 | 206,236 | MIT |
| [rain-delay.webp](wallpapers/rain-delay.webp) | Abstract · streetlights refracted through wet glass | 91103 | 225,030 | MIT |
| [rooftop-choir.webp](wallpapers/rooftop-choir.webp) | Minimal · seven swifts over a water tower | 91104 | 69,424 | MIT |
| [clear-channel.webp](wallpapers/clear-channel.webp) | Branded · a buoy beneath the viaduct | 91105 | 189,744 | MIT |

The five static 2560 × 1440 WebP images total **1,123,886 bytes**.
The local bundle takes **1,126,869 bytes** for the manifest and one copy
of each image. The renderer and this note stay outside that payload.
The [installed entries](../../README.md#installed-originals) share the art.

## Reproduction

From the repository root, with the Python packages cached, regenerate the
five files in place and run the [offline review](../../tests/families/bundles/dusk.rs).

```sh
uv run --offline --no-project --python 3.14 --with numpy==2.5.5 --with pillow==12.3.0 \
  python libs/crowbar-theme/collection/dusk/source/dusk.py
cargo test --locked --all-features -p crowbar-theme --test families bundles::dusk::
```

Two renders with Python 3.14.10, NumPy 2.5.5, Pillow 12.3.0 and libwebp 1.6.0
at quality 89 and method 6 matched byte for byte. Other versions may
produce different bytes.

## Native rendering

The optional [procedural feature](../../README.md#procedural-wallpaper)
draws all five studies at the display's physical size. Dark and Daylight
both use the family ID `dusk` and an exact filename from the table.
The installed WebPs remain available as fallbacks.

The [Rust painters](../../src/procedural/dusk/) use the seeds above to
place buildings, lamps, trees and raindrops across the full 16:9 scene.
They draw a centered cover crop and sample grain at each output pixel.
The cable cars, rooftop, swifts and viaduct are drawn at twice the output
resolution in narrow bands and filtered with Lanczos. Rain Delay samples
lights beyond the crop when a drop bends a ray that far. Above the
authoring resolution, its trails curve along each physical row.

Blur and river reflections sample up to the visible edges. Cloud density
keeps 12 fractional bits and Rain Delay's colors keep seven until the
focus blend. Rounding, edge sampling and WebP compression can change
individual pixels.

Run `cargo test --locked -p crowbar-theme --features procedural --test families procedural::dusk::`
to check the filenames, landmarks, crops, size limits and cancellation.

## Review

Both variants resolved in an empty catalog without warnings or export
restrictions. Each passed all 76 [shared checks](../../src/review/mod.rs),
including the 16 ANSI inks, status, focus and overlay fallbacks. The Dusk
test also checks selected syntax on all three surfaces and keeps the
accent, focus and three status hues at least 30° apart in HSL.

| Contrast | Dark | Daylight |
| --- | ---: | ---: |
| Muted label or comment on the canvas | 10.503:1 | 6.317:1 |
| Lowest syntax contrast on the canvas | 10.503:1 | 5.914:1 |
| Lowest syntax contrast on a selected row | 6.123:1 | 4.605:1 |
| Selected terminal text | 4.637:1 | 4.773:1 |
| Lowest ANSI contrast | 5.365:1 | 4.878:1 |

Static mockups used the [review scenes](../../src/review/scenes.rs) in both
palettes with a window, bar and dock. At 21:9, a left window leaves the
crescent and buoy visible in their respective studies. A right window
leaves the nearer cable car and the water tower visible. At 4:3, a large
centered window can hide the main subject. Rain Delay keeps lights on
both sides. A centered 9:16 crop keeps the crescent, spire, both cars,
tower, flock and buoy, but loses the hillside sun and most of the warm
streetlights in Rain Delay. The 32:9 crop keeps the spire and cable cars
in frame and trims the reflections at the bottom of the river.

Simulated dimming and glare softened the distinction between the dark
panels. Live desktop rendering, physical daylight and low-light viewing,
high-DPI scaling and human visual approval remain open.
