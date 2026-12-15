# Afterglow

Afterglow 1.0.1 is a standalone v2 study for [the original collection](../../../../docs/appearance/design.md#the-collection).
Dark opens on Last Light, with an apricot action against warm charcoal.
Daylight opens on Salt. Its sand canvas steps up to ivory and then near-white,
with darker copper controls. Blue focus and selection keep the rose danger
and gold warning cues separate. The terminal uses a lighter black in Dark
and a darker white in Daylight so all 16 inks can serve as text.

Daylight uses warning `#745500`
for legible [selected rows and controls](../../../../docs/appearance/collection.md#readability).

## Source and terms

CrowbarOS contributors authored both palettes and the procedural studies
for this family. The palettes, renderer and five wallpapers use the
[repository MIT license](../../../../LICENSE). Include its copyright and
permission notice with copies or substantial portions.

[The generator](source/afterglow.py) draws the terrain, sky, texture and
lighting from numerical fields. Vesper picks up the CrowbarOS Ice and
Frost colors in a meteor above the valley. No source images are needed.

## File inventory

Each wallpaper is a 2560 × 1440 WebP. These are file bytes for the local
bundle, counted once across variants. They exclude this note and the
authoring source. The [installed entries](../../README.md#installed-originals) share the art.

| File | Study | Seed | Bytes |
| --- | --- | ---: | ---: |
| `theme.json` | Both palettes and asset references | | 2,782 |
| `wallpapers/last-light.webp` | Signature · sun dropping behind seven ridges | 702 | 74,494 |
| `wallpapers/dry-river.webp` | Landscape · a winding wash between mesas | 181 | 85,254 |
| `wallpapers/fold.webp` | Abstract · bands of light in sandstone | 392 | 141,900 |
| `wallpapers/salt.webp` | Minimal · three dunes under a pale sun | 824 | 46,104 |
| `wallpapers/vesper.webp` | Branded · Ice meteor above the last glow | 409 | 55,702 |
| **Total** | | | **406,236** |

From this directory, `python3 source/afterglow.py` regenerates all five
files in place. The renders used Python 3.13.16, NumPy 2.5.5, Pillow 13.0.0
and libwebp 1.6.0. Encoder versions can affect the bytes. Only the manifest
and referenced images belong in a local theme folder for review.

## Native rendering

The optional [procedural feature](../../README.md#procedural-wallpaper)
draws all five studies at the display's physical size. Both variants use
the family ID `afterglow` and an exact filename from the table. This keeps
Afterglow's sandstone Fold distinct from Graphite's `fold.webp`. The
installed WebPs remain available as fallbacks.

The [Rust painters](../../src/procedural/afterglow/) use the same seeds,
terrain profiles and light sources as the authoring code. They sample a
centered 16:9 cover crop one row at a time. Ridge lighting can reach beyond
the crop, and the mesas keep the erosion pattern from the full scene.
Ridge filters round to whole pixels. Vesper's stars and meteor scale with
the scene. Grain is drawn afresh at each output pixel. Floating-point
rounding and WebP compression can change individual color values.

Run `cargo test --locked -p crowbar-theme --features procedural --test families procedural::afterglow::`
to check the filenames, seeded landmarks, crops, size limits and cancellation.

## Review scope

The [integration test](../../tests/families/bundles/afterglow.rs) resolves the local files
and runs the shared desktop contrast checks on both variants. Static
mockups used the editor, terminal, selection and status examples from the
[review scenes](../../src/review/scenes.rs).

In centered 21:9 and 4:3 crops with an editor window, bar and dock, the
sun in Last Light and the meteor in Vesper sit to the right of a left-hand
window. A right-hand window leaves the wash and Salt's pale sun visible.
The 9:16 center crop keeps the signature sun and meteor near the right edge,
but loses the outer mesas in Dry River. A large centered window can hide
the focal points. Fold retains its contours around either side.

Live desktop review, actual daylight and low-light viewing, high-DPI
displays and visual approval remain outstanding.
