# Nullkeel

Choose a variant by name in the shell, Studio Settings or Theme Studio.
The default is Nullkeel Dark with Signal Feather.
Each [installed bundle](../../base/desktop/themes/)
has a standalone v1 ID. The [embedded catalog](../../libs/crowbar-theme/src/builtin.rs)
has the same IDs, colors and ordered lists of artwork. The tone column
shows the setting apps can use for light and dark controls.

| Choice | Catalog ID | Tone | First background | Focus |
| --- | --- | --- | --- | --- |
| Nullkeel Dark | `nullkeel-dark` | dark | Signal Feather | `#79eafa` |
| Nullkeel Light | `nullkeel-light` | light | Hoarfrost | `#003c48` |
| Nullkeel Black | `nullkeel-black` | dark | Solid black | `#78e7f2` |
| Nullkeel Paper | `nullkeel-paper` | warm-paper | Rag Paper | `#173b39` |
| Nullkeel Mono | `nullkeel-mono` | dark | Silverpoint | `#ffffff` |
| Warm Paper | `warm-paper` | warm-paper | Signal Feather | `#243934` |

[Studio Settings](../../apps/studio-settings/README.md#appearance) shows
all six choices. Warm Paper keeps its name, ID and background order.
Nullkeel Paper has a separate ink and ivory palette. Black pairs Ice with
a pure black canvas and a solid black default. Choose Quiet Signal for a
restrained cyan slash. Mono uses grays for every role and has its own
wallpaper. Studio Mode covers any
choice with the same gray chrome and plain canvas. Muted terminal and
status hues preserve error, warning, success and diff cues. Switching it off
restores the catalog ID, palette and background revision.

A personal design that shares a catalog ID takes precedence. Deleting it
in Theme Studio reveals the built-in design. When the personal design
is active, the switch restores the installed palette and wallpaper together.
If the replacement image cannot be read, the personal design stays available.
Studio Settings keeps explicit cards for Dark, Light and Warm Paper even
beside a personal copy. Choose a design and press Down to browse its own
wallpapers. Press Up to return to the design.

## Color roles

Dark keeps the [brand](../branding/crowbaros-brand-kit/tokens/crowbaros.tokens.json)
Void canvas, Abyss surface, Frost text and Ice fill. Steel stays decorative.
The [native mapping](../../DESIGN.md#colors) strengthens control edges and
separates focus from the fill. Teal takes the place of Ice on pale controls
so that Waiting rings and filled buttons stand out against pale chrome.
The Agent's mark retains its state words, dots, rings and pointer.
The folder button uses a dashed on-accent focus border. Button labels
stay opaque on hover. The shell checks the password caret against Void
and the unlock label against the resulting fill.

The [Editor](../../apps/editor/src/appearance.rs) uses focus for keywords,
functions and types, success for strings, warning for numbers and booleans,
and muted for comments and punctuation. Check each on canvas and active
lines. The manifests give all 16 ANSI inks in terminal order. On dark
grounds the black slots use readable grays. Foot and Ghostty use the line
color for selection and adjust the selected ink to at least 4.5:1. This
leaves normal text and the saved palette intact.

Selected rows tint all three surfaces with the focus color. To keep
status labels and strings readable there, Dark uses a lighter red and
Light, Paper and Warm Paper use deeper greens. Studio Mode uses a pale
red for errors and destructive actions. The [contrast test](../../libs/crowbar-theme/tests/collection.rs)
checks text at 4.5:1 or better on each selection, on the focused Delete
button and on hovered destructive menu items. The terminal slots keep
their own inks.

## Offline assets and terms

| PNG | Dimensions | Bytes | Source |
| --- | ---: | ---: | --- |
| Signal Feather (`wallpaper.png` in the shell) | 1672 × 941 | 2,746,140 | CrowbarOS brand kit, generated raster |
| Nightwatch | 1672 × 941 | 1,812,032 | CrowbarOS brand kit, generated raster |
| Quiet Signal | 3840 × 2160 | 226,496 | CrowbarOS brand kit, vector export |
| Solid black | 1 × 1 | 87 | CrowbarOS solid fill |
| Hoarfrost | 2560 × 1440 | 1,677,539 | CrowbarOS contour study |
| Rag Paper | 2560 × 1440 | 1,759,487 | CrowbarOS contour study |
| Silverpoint | 2560 × 1440 | 936,797 | CrowbarOS contour study |

The [kit](../branding/crowbaros-brand-kit/README.txt) credits Nullkeel for
the colors and Rookslash for the original crow concept. Its
[provenance](../branding/crowbaros-brand-kit/source/provenance.json)
records reference-guided image generation from the cyan crow study and
the vector source for Quiet Signal. The [shell assets](../../apps/shell/assets/README.md)
match the three wallpaper masters and four mark exports pixel for pixel.
The kit assigns no blanket artwork license. Confirm redistribution terms
with the owner before publishing a pack. Keep v1 export restrictions.

The solid fill and three contour studies use original geometry drawn by
[nullkeel.py](nullkeel.py) without input images. The renderer and those four
PNGs use the project's [MIT license](../../LICENSE). Keep the copyright and
permission notice with copies or substantial portions. Two runs of
`python3 docs/appearance/nullkeel.py` with Pycairo 1.29.2 and Cairo 1.18.6
produced identical bytes. No renderer or download is needed at runtime.

The six manifests occupy 5,003 bytes. The three studies and solid black
fill total 4,373,910 bytes. The six theme folders total 4,378,913 bytes.
[Base](../../base/host/image.sh) installs the three shared images once
in the shell's asset directory, adding 4,784,668 bytes. The six choices and all seven images
account for 9,163,581 bytes of the [offline installation](collection.md#offline-installation). These are logical file sizes, excluding
binaries, filesystem overhead and compression. No Base image was built
for this calculation.

The [bundled type](../../libs/crowbar-ui/fonts/) totals 428,024 bytes.
Manrope Regular, SemiBold and Bold are static instances from the Manrope
Project Authors. IBM Plex Mono Regular is from IBM. Both include SIL
OFL 1.1 notices in the source tree and in Base. The [shell](../../apps/shell/src/ui.rs)
embeds 56 original SVG controls (15,299 bytes) and uses the approved
micro, dark and Frost marks (9,231, 8,707 and 8,987 bytes). The shell's
separate 64 px mark is 1,081 bytes.

## Review coverage

- The [headless report](../../apps/theme-studio/tests/fixtures/review.txt)
  covers 76 pairs per palette across 17 scenes. All six choices and Studio
  Mode meet the targets, as do the four embedded community fallbacks.
  The v1 resolver checks each listed image and palette. Action tests apply
  the installed choices, toggle Studio Mode and read back Foot and the
  selected artwork. Shell tests cover the mark, Stop and root labels,
  hover blends and the caret on the fixed dark password field.
- Offline checks used Fontconfig for glyph coverage and ImageMagick to
  render the Agent state labels in each Manrope face and a code line in
  IBM Plex Mono. Each SVG produced a nonempty 20 px raster with librsvg.
  These checks cover local files. GPUI metrics and small-size legibility
  still need a desktop review.
- In static center crops of the wallpaper files at 16:9, 4:3 and 43:18,
  the contour studies keep the central spine visible. Nightwatch loses
  part of the beak at 4:3 and the perch at 43:18. The shell positions its
  built-in Nightwatch at the right edge. Catalog pixels use a centered
  cover fit, so review this optional background through both paths.
- The [frame request](../../apps/shell/src/compositor/fulcrum.rs) carries
  focus, line and canvas. [Fulcrum's ask](../../compositor/src/ask/look.rs)
  owns its palette and type. This separation was checked in source only.
  Follow the [requested review](../../apps/theme-studio/README.md#requested-captures)
  for live focus, Agent states, trusted asks, reduced motion and effects,
  small and high-DPI displays and narrow and ultrawide crops behind windows
  and the dock. Check that Nightwatch keeps the crow and perch visible.
