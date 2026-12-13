# Catppuccin

This [standalone v2 family](theme.json) pairs Catppuccin's four flavors
with two views from the same café. Latte opens on First Pour in morning
light. Frappé, Macchiato and Mocha open on Last Pour at dusk. Each flavor
offers both pictures and works on its own solid canvas without artwork.

## Identity and saved choices

Mocha is the default for a new selection. At catalog registration
([#877](https://github.com/crowbaros/crowbaros/issues/877)), join the
family ID and variant with one hyphen.

| Flavor | Variant | Appearance | Installed ID |
| --- | --- | --- | --- |
| Latte | `latte` | Light | `catppuccin-latte` |
| Frappé | `frappe` | Dark | `catppuccin-frappe` |
| Macchiato | `macchiato` | Dark | `catppuccin-macchiato` |
| Mocha | `mocha` | Dark | `catppuccin-mocha` |

The [installed v1 Mocha](../../../../base/desktop/themes/catppuccin-mocha/theme.json)
keeps its ID. Group its imported `dark` variant under `catppuccin` / `mocha`.
Keep that release, label, palette and background order intact, including
`signal-feather.png` as the default and `nightwatch.png` as the second
choice. Preserve the saved selection, wallpaper pixels and revision even
when Studio Mode masks the colors. Applying the v2 palette or café art
requires an explicit choice. This folder does not register or replace an
installed theme.

## Source and color mapping

[Catppuccin Org](https://github.com/catppuccin/palette/blob/07d02aa110ef9eb7e7427afca5c73ba9cf7f8ebd/scripts/build_npm.ts)
publishes [@catppuccin/palette v1.8.0](https://github.com/catppuccin/palette/releases/tag/v1.8.0)
under the [MIT license](https://github.com/catppuccin/palette/blob/07d02aa110ef9eb7e7427afca5c73ba9cf7f8ebd/LICENSE).
The tag points to `07d02aa110ef9eb7e7427afca5c73ba9cf7f8ebd`.
The pinned [palette.json](https://github.com/catppuccin/palette/blob/07d02aa110ef9eb7e7427afca5c73ba9cf7f8ebd/palette.json)
has SHA-256 `4bc114bb6b3c9a9c9e156564aa84625aef32c5da514d9dd431cf1fcad433a05f`.

The [source reference](source/palette.json) preserves each flavor's name,
`dark` flag and all 26 `colors.<key>.hex` swatches. Its 16 ANSI values are
the `normal.hex` and `bright.hex` entries from `ansiColors`, sorted by
numeric `code`. The family version tracks the CrowbarOS adaptation.

CrowbarOS assigns the following roles. Percentages use [mix](../../src/color.rs)
to move each sRGB byte toward the named target and round to the nearest
integer. Black and white mean `#000000` and `#ffffff`.

| Role | Latte | Frappé, Macchiato and Mocha |
| --- | --- | --- |
| `canvas` | base | base |
| `surface` | base 50% toward white | crust |
| `surface_elevated` | white | mantle |
| `text` | text | text |
| `muted` | subtext1 35% toward text | subtext1 |
| `line` | overlay2 | overlay0 |
| `accent` | blue 5% toward black | blue |
| `on_accent` | white | crust |
| `focus` | mauve 50% toward black | rosewater |
| `danger` | red 14% toward black | red, with the tints below |
| `warning` | yellow 44% toward black | yellow |
| `success` | green 36% toward black | green |

Latte needs deeper inks for muted text on selected rows, accents and
status labels and code on pale selections, and focus on the meter track.
To keep errors readable on selected rows, mix red toward white by 38% in
Frappé and 14% in Macchiato. Mocha keeps red unchanged. On Frappé alone, move `line` 25% toward overlay1 and `focus` 16% toward
white to separate the track from both the canvas and the meter fill.
Terminal selection uses `line` and the shared
[selection ink](../../src/lib.rs) derived from `text`.

Start each terminal palette with its authored ANSI sequence. In the dark
flavors use overlay2 for 00 and its midpoint with subtext0 for 08.
Frappé also moves 09 toward white by 20%. Latte darkens entries 00–07
toward black by `0, 0, 29, 36, 10, 36, 22, 58` percent and 08–15 by
`7, 22, 43, 50, 31, 51, 37, 72` percent. Even white and bright white
serve as foreground inks on Latte's pale canvas.

## Offline files and rights

| File | Contents | Bytes |
| --- | --- | ---: |
| [theme.json](theme.json) | Four palettes, defaults and credits | 3,842 |
| [first-pour.webp](wallpapers/first-pour.webp) | Morning sun, seed 56307 | 195,124 |
| [last-pour.webp](wallpapers/last-pour.webp) | Crescent moon, seed 83062 | 169,100 |
| [Catppuccin.txt](notices/Catppuccin.txt) | Upstream MIT notice, copyright 2021 Catppuccin | 1,067 |
| [CrowbarOS.txt](notices/CrowbarOS.txt) | MIT notice, copyright 2026 CrowbarOS contributors | 1,079 |

The five files total **370,212 bytes** with each shared image counted
once. This README and `source/` stay outside the payload. Packaging
overhead and installed Base image size remain unmeasured.

Keep the upstream notice with the source colors. CrowbarOS contributors
license the role mapping, [renderer](source/cafe.py) and both original
illustrations under MIT. Keep the CrowbarOS notice with those works.
Each picture has its own credit and uses geometry, palette colors, custom
lighting and seeded grain without external art, fonts or logos.

Redistributing the adapted family, even a single palette without art,
requires both copyright and permission notices. Keep the manifest credits
and copy both files under `notices/`. [Flattening](../../src/validation/flatten.rs)
creates a private draft with the selected images and omits notice files.
Keep the draft private if the export cannot carry those notices.

## Reproduction and review

With Python and the packages cached, run from the repository root.

```sh
family=libs/crowbar-theme/collection/catppuccin
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 \
  --python 3.14 python "$family/source/cafe.py" target/catppuccin/reproduction
diff -qr "$family/wallpapers" target/catppuccin/reproduction
cargo test --locked --all-features -p crowbar-theme --test catppuccin
```

Two offline renders produced byte-identical 2560 × 1440 RGB WebPs with
Python 3.14.10, NumPy 2.5.5, Pillow 12.3.0 and libwebp 1.6.0 at quality 90,
method 6. Other encoder versions may produce different bytes.

The [family tests](../../tests/catppuccin.rs) resolve against an empty
catalog, rebuild every role from the reference, exercise the saved Mocha
choices and reopen full and single-flavor drafts with notices. Each flavor
passed all 76 [review pairs](../../src/review/mod.rs) without validation
warnings. Separate tests check syntax and status text on all three
selected surfaces and opaque fallbacks when effects or blur are unavailable.
The lowest text ratio in each flavor was on the terminal
selection. Minimum ratios below are rounded down to three decimals.

| Flavor | Text | Edges | Muted | ANSI | Status | Focus outline | Overlays |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Latte | 4.508 | 3.139 | 4.666 | 4.801 | 6.055 | 8.457 | 6.214 |
| Frappé | 4.502 | 3.066 | 4.626 | 4.534 | 6.875 | 6.455 | 6.616 |
| Macchiato | 4.510 | 3.154 | 5.619 | 5.194 | 6.828 | 7.690 | 8.015 |
| Mocha | 4.511 | 3.358 | 6.347 | 5.810 | 7.083 | 8.873 | 9.128 |

Static [scene](../../src/review/scenes.rs) samples show the focus outline
separately from the tinted selection. In centered 9:16 crops the cup,
saucer, tower and sun or moon remain visible while the lamp, beans and
most leaves fall outside the frame. A 2560 × 1080 crop trims the top
of the arch and leaves the saucer above the simulated dock. A window
can cover the skyline, steam or cup rim. Live desktop and application
rendering, accessibility effects in use, high-DPI scaling, physical
daylight and low-light viewing and human approval remain open.
