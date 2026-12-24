# Ember

Ember is a standalone [v2 family](theme.json) in the
[original collection](../../../../docs/appearance/design.md#the-collection).
Dark opens on Open Vein. Its near-black canvas steps up to two charcoal
surfaces. Daylight opens on Ash Isle, with black ink on pale ash and
near-white panels. Each variant offers the same five studies and a solid
canvas color.

Red-orange marks actions and runs more quietly along control edges. The
line color also carries terminal selection. Indigo focus outlines and
tinted rows keep keyboard focus and selection separate from the warm
controls. Errors use rose on Dark and deep raspberry on Daylight. The
error ink has more contrast against the canvas than the action color in
both variants. Keep the error wording visible. In a static simulation of
tritanopia, the two hues look closer together.

## Artwork and rights

CrowbarOS contributors authored both palettes, the [renderer](source/ember.py)
and all five images under the [MIT license](../../../../LICENSE). Include
the copyright and permission notice with copies or substantial portions.
The manifest credits each work individually. All images are original
2560 × 1440 sRGB WebPs, drawn from numerical fields and geometry without
input images, logos or external assets. Blue Vent uses CrowbarOS Ice
(`#49d7e8`) and Frost (`#d8e5ec`) in the small flame over a gas vent.

| File | Study | Seed | Bytes | License |
| --- | --- | ---: | ---: | --- |
| [theme.json](theme.json) | Palettes, defaults and credits | | 2,854 | MIT |
| [open-vein.webp](wallpapers/open-vein.webp) | Signature · molten rock beneath fractured basalt | 9101 | 704,218 | MIT |
| [caldera.webp](wallpapers/caldera.webp) | Landscape · lava descending from an erupting cone | 9102 | 177,396 | MIT |
| [lava-glass.webp](wallpapers/lava-glass.webp) | Abstract · red reflections in curved obsidian | 9103 | 199,154 | MIT |
| [ash-isle.webp](wallpapers/ash-isle.webp) | Minimal · a sea arch in morning mist | 9104 | 115,964 | MIT |
| [blue-vent.webp](wallpapers/blue-vent.webp) | Branded · sulfur flame among basalt columns | 9105 | 194,486 | MIT |

The five images total **1,391,218 bytes**. The offline bundle occupies
**1,394,072 bytes** counting the manifest and each shared image once.
This note and the Python source stay outside the payload. The
[installed entries](../../README.md#installed-originals) share the art.

## Reproduction

The optional [native renderer](../../README.md#procedural-wallpaper)
uses the same five seeds and draws the studies at the requested display
size. The bundled WebPs remain the offline fallback.

From the repository root, with the interpreter and packages cached, run
the renderer offline to regenerate the WebPs in place.

```sh
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 \
  --python 3.14 python libs/crowbar-theme/collection/ember/source/ember.py
```

Two renders with Python 3.14.10, NumPy 2.5.5, Pillow 12.3.0 and libwebp
1.6.0 produced byte-identical files. The encoder uses quality 90 and
method 6. Different library versions may change the bytes.

## Review

Run `cargo test --locked --all-features -p crowbar-theme --test families bundles::ember::`.
The [test](../../tests/families/bundles/ember.rs) resolves Ember against an empty catalog,
checks both wallpaper orders and defaults, verifies the credits and terms
and compares the flattened manifest and images with the originals.

Both variants passed all 70 [shared checks](../../src/review/mod.rs),
including focus, selection, status, syntax, all 16 ANSI inks and overlay
fallbacks. Dark's lowest text contrast was 4.830:1 on the terminal
selection. Daylight's was 4.702:1 for bright white on the terminal canvas.
The lowest control boundary contrasts were 3.214:1 on Dark's elevated
surface and 3.299:1 on Daylight's canvas.

Static mockups used the [review scenes](../../src/review/scenes.rs) for
editor, terminal, action and status samples. Review covered all five
wallpapers at 16:9 and centered 21:9, 4:3 and 9:16 crops with windows,
bar and dock. Open Vein and Lava Glass retain their diagonal edges around
a centered window. A left window leaves Caldera's summit visible. A right
window leaves the arch in Ash Isle and the flame in Blue Vent visible.
Portrait crops retain those subjects but trim the outer ridges and the
left end of the island. A large centered window can hide the summit,
arch, sun or flame.

Live desktop rendering, high-DPI scaling, physical daylight and low-light
viewing and human visual approval remain open.
