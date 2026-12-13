# Rosé Pine

[Rosé Pine 1.0.0](theme.json) is a standalone v2 family. Both dark variants
open on Alpine Nocturne. Dawn opens on First Bloom. Each offers both prints
and can stand alone on its canvas color.

| Variant key | Authored display name | Tone | Future installed ID |
| --- | --- | --- | --- |
| `main` (default) | Rosé Pine | Dark | `rose-pine-main` |
| `moon` | Rosé Pine Moon | Dark | `rose-pine-moon` |
| `dawn` | Rosé Pine Dawn | Light | `rose-pine-dawn` |

There is no shipped v1 Rosé Pine choice to migrate. Catalog integration
belongs to [#877](https://github.com/crowbaros/crowbaros/issues/877).
Use family ID `rose-pine` plus the variant key for each installed ID. The
upstream ID for `main` is `rose-pine`. Keep its display name unsuffixed.

## Authored colors

[The reference](source/upstream.json) preserves the upstream IDs, names,
15 hex swatches, three alpha highlights and 16 Foot inks for each variant.

- Rosé Pine's [palette v4.0.1](https://github.com/rose-pine/palette/tree/v4.0.1)
  points to [7d950f087d1f9be28fae7a4169d108b38256212b](https://github.com/rose-pine/palette/blob/7d950f087d1f9be28fae7a4169d108b38256212b/source/index.ts).
  The [package](https://github.com/rose-pine/palette/blob/7d950f087d1f9be28fae7a4169d108b38256212b/package.json)
  credits Rosé Pine. The [MIT license](https://github.com/rose-pine/palette/blob/7d950f087d1f9be28fae7a4169d108b38256212b/license)
  credits mvllow. Dawn Overlay follows the authored hex and
  [CSS](https://github.com/rose-pine/palette/blob/7d950f087d1f9be28fae7a4169d108b38256212b/dist/css/rose-pine.css)
  value `#f2e9e1`. The TypeScript RGB tuple gives 222 for blue where the
  hex gives 225.
- [Rosé Pine for Foot](https://github.com/rose-pine/foot/tree/4c897ddad2fef9ebc6ec2e7ebc80ea71337edd07)
  has no release tag. The pin is `4c897ddad2fef9ebc6ec2e7ebc80ea71337edd07`.
  Each upstream ID names its file. The [port](https://github.com/rose-pine/foot/blob/4c897ddad2fef9ebc6ec2e7ebc80ea71337edd07/README.md)
  credits EuCaue, cement-drinker and d2718nis. Its
  [MIT license](https://github.com/rose-pine/foot/blob/4c897ddad2fef9ebc6ec2e7ebc80ea71337edd07/LICENSE)
  credits Rosé Pine. Slots 0–7 follow Foot's order of Overlay, Love, Foam,
  Gold, Pine, Iris, Rose and Text. Foot derives the bright set separately.

## CrowbarOS mapping

CrowbarOS assigns the roles below. A single swatch keeps its authored
value. An arrow gives the fraction mixed toward the second color in
encoded sRGB, rounding each channel to the nearest byte. White and black
mean `#ffffff` and `#000000`.

| Role | Rosé Pine | Moon | Dawn |
| --- | --- | --- | --- |
| `canvas` | Base | Base | Base |
| `surface` | Surface | Surface | Surface |
| `surface_elevated` | Overlay | Overlay | Overlay |
| `text` | Text | Text | Text → black 30% |
| `muted` | Subtle → Text 40% | Subtle → Text 70% | Text |
| `line` | Muted → Subtle 15% | Muted → Subtle 70% | Muted → Subtle 65% |
| `accent` | Rose | Rose | Rose → black 40% |
| `on_accent` | Base | Base | Base |
| `focus` | Foot slot 10 | Foot slot 10 | Pine → black 45% |
| `danger` | Love → white 30% | Love → white 50% | Love → black 30% |
| `warning` | Gold | Gold | Gold → black 50% |
| `success` | Foam | Foam | Foam → black 40% |

Muted on Overlay measures only 2.940:1, 2.254:1 and 2.484:1 respectively.
The mapping keeps the three authored grounds and makes supporting text
readable on a selection too. Dawn keeps its cream panels and darker
Overlay. The editor uses text for plain code, muted for comments and
punctuation, focus for keywords, success for strings and warning for
numbers. Foot’s bright Foam and Dawn’s deep Pine separate keywords from
the violet text. The same colors mark focus and keep the meter at least
3.19∶1 against its track.

Only Foot inks below 4.5:1 on Base change. Both dark variants use Subtle
at 0 and Subtle → Text 25% at 8. Slot 4 mixes toward slot 12 by 70% in
Rosé Pine and 25% in Moon. Dawn uses Text → black 30% at 0 and 15% at 8.
The other Dawn slots mix their own Foot ink toward black as follows.

| Slot | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 9 | 10 | 11 | 12 | 13 | 14 | 15 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Black | 25% | 35% | 50% | 0% | 30% | 40% | 0% | 35% | 40% | 50% | 22% | 40% | 45% | 15% |

## Offline files and redistribution

| File | Content | Bytes |
| --- | --- | ---: |
| [theme.json](theme.json) | Three palettes, choices and credits | 3,123 |
| [NOTICES](NOTICES) | All three MIT notices | 3,435 |
| [alpine-nocturne.webp](wallpapers/alpine-nocturne.webp) | Moonlight, seed 91601 | 209,546 |
| [first-bloom.webp](wallpapers/first-bloom.webp) | Sunrise, seed 91602 | 203,756 |
| **Total** | **Manifest, notices and one copy of each print** | **419,860** |

The two static 2560 × 1440 WebPs total 413,302 bytes. CrowbarOS
contributors created the role mapping, [renderer](source/rose_pine.py)
and both prints under MIT. The renderer uses the reference colors,
geometry and seeded noise. It reads no outside artwork. The desktop
needs neither the authoring files nor a network connection.

Keep **NOTICES** with any distribution, including a palette-only copy.
It contains the two upstream notices verbatim and the CrowbarOS notice.
The validator sees complete credits and terms. `flatten` returns a private
draft with the manifest and permitted images only. A distributor must
copy NOTICES alongside the draft. If it cannot travel, keep the draft
private. A palette-only draft clears the artwork lists and defaults.
A manifest that still names missing files fails validation.

## Reproduce and review

From the repository root with dependencies cached, render into a fresh
directory and compare with the bundle.

```sh
family=libs/crowbar-theme/collection/rose-pine
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 --python 3.14 \
  python "$family/source/rose_pine.py" target/rose-pine/rebuild
diff -r "$family/wallpapers" target/rose-pine/rebuild
cargo test --locked --all-features -p crowbar-theme --test rose_pine
```

Two renders with Python 3.14.10, Pillow 12.3.0, NumPy 2.5.5 and libwebp
1.6.0 at quality 84, method 6 matched the bundled files byte for byte.
Other library versions may produce different bytes.

The [offline tests](../../tests/rose_pine.rs) resolve all three variants
in an empty catalog without warnings. Each passes all 76
[review pairs](../../src/review/mod.rs), including overlays and fallbacks.
These minima round down to three decimals.

| Contrast | Rosé Pine | Moon | Dawn |
| --- | ---: | ---: | ---: |
| Muted label on a selected row | 4.637:1 | 4.627:1 | 4.727:1 |
| Selection outline against its fill | 8.819:1 | 6.801:1 | 7.879:1 |
| Control boundary | 3.161:1 | 3.161:1 | 3.168:1 |
| ANSI ink on Base | 4.910:1 | 4.855:1 | 4.885:1 |
| Adjusted terminal ink on Line | 4.502:1 | 4.528:1 | 4.503:1 |

The native row mixes 36/255 of focus over its ground. The tests keep
that tint at least 1.25:1 from its own ground and 1.10:1 from every
unselected ground. Those are local regression checks. On theme cards a
solid outline and Selected label identify the selection. Keyboard focus
uses a dashed outline. All syntax and status inks clear 4.5:1 on all
three tints.

Static studies included the bar, dock and a Files window. At 1920 × 810
a left window leaves the flowers and summit visible. A right window
covers most of the branch. A 2560 × 720 crop keeps the disc below the bar
and trims the lake. A centered 810 × 1440 crop retains the high peak,
disc, island and one bud. A centered window there covers much of the
ridge, leaving the reflection visible. At 1024 × 768 the window can hide
the disc entirely. Live app and trusted-surface checks, high-DPI and
physical lighting review, human approval and installed size remain open.
