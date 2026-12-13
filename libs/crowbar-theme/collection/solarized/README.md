# Solarized

[This standalone v2 family](theme.json) pairs **Solarized Dark** with a
total eclipse and **Solarized Light** with the sun on ivory paper. Each
variant offers both studies and works with its solid canvas alone.

| Family | Variant | Installed ID for the offline catalog | First wallpaper |
| --- | --- | --- | --- |
| `solarized` | `dark` (default) | `solarized-dark` | Totality |
| `solarized` | `light` | `solarized-light` | Photosphere |

Registration belongs to [#877](https://github.com/crowbaros/crowbaros/issues/877).
CrowbarOS ships no v1 Solarized ID to migrate. The store test uses
`solarized-dark` for a local example. Keep existing local choices, colors
and background order intact if either projected ID is already in use.

## Upstream reference

Ethan Schoonover's [Solarized](https://ethanschoonover.com/solarized/)
release is **v1.0.0beta2**. The [release notes][changes] specify the
revised red `#dc322f`. The earlier Git tag `v1.0.0beta1` uses `#d30102`.
The [palette][values] and [variant names][names] are pinned to
`altercation/solarized` at `62f656a02f93c5190a8753159e34b385588d5ff3`.
The CrowbarOS adaptation has its own version, 1.0.0.

The [reference](source/solarized.json) records all 16 canonical CIELAB
triples (white D65, reference D50), their published sRGB matches, and the
background, highlight, secondary, body and emphasis roles of each tone.
Array index is the ANSI slot. The separate [Dark][dark] and [Light][light]
files at `solarized/xresources` commit `025ceddbddf55f2eb4ab40b05889148aab9699fc`
agree on every slot. Dark uses `base03` behind `base0` and Light uses
`base3` behind `base00`. Both keep the eight base swatches in their
original slots. This follows the separate terminal files. The older
[combined Xresources file][combined] offers a different option that
inverts the base table for Light.

[changes]: https://github.com/altercation/solarized/blob/62f656a02f93c5190a8753159e34b385588d5ff3/CHANGELOG.mkd
[values]: https://github.com/altercation/solarized/blob/62f656a02f93c5190a8753159e34b385588d5ff3/README.md#the-values
[names]: https://github.com/altercation/solarized/tree/62f656a02f93c5190a8753159e34b385588d5ff3/iterm2-colors-solarized
[dark]: https://github.com/solarized/xresources/blob/025ceddbddf55f2eb4ab40b05889148aab9699fc/Xresources.dark
[light]: https://github.com/solarized/xresources/blob/025ceddbddf55f2eb4ab40b05889148aab9699fc/Xresources.light
[combined]: https://github.com/altercation/solarized/blob/62f656a02f93c5190a8753159e34b385588d5ff3/xresources/solarized

## CrowbarOS roles

Canvas and surface keep the authored background and highlight. Dark body
ink (`base0`) gives 4.111:1 on the surface. Light body ink (`base00`) gives
4.129:1 on the canvas. Secondary ink gives 2.789:1 and 2.478:1 on the two
canvases. CrowbarOS uses stronger text and comment inks and infers the
remaining interface roles. A percentage mixes that much of the second
color into the first in sRGB, rounding each channel to the nearest byte.

| Role | Dark | Light |
| --- | --- | --- |
| `canvas`, `on_accent` | base03 | base3 |
| `surface` | base02 | base2 |
| `surface_elevated` | base02 + 10% base01 | base2 + 10% base1 |
| `text` | base2 | base02 |
| `muted` | base1 + 55% base2 | base01 + 50% base02 |
| `line` | base00 + 40% base0 | base00 |
| `accent` | blue + 30% white | blue + 30% black |
| `focus` | cyan + 80% white | cyan + 70% black |
| `danger` | rose + 65% white | rose + 30% black |
| `warning` | yellow + 50% white | yellow + 45% black |
| `success` | leaf + 50% white | leaf + 55% black |

Rose mixes red with 25% magenta. Leaf mixes green with 40% cyan.
The three status hues are at least 40° apart in HSL. In simulations of
protanopia, deuteranopia and tritanopia, some of these colors still
look similar. Keep a label or shape alongside each signal.

Keywords use focus, numbers use warning, strings use success and comments
and punctuation use muted ink. Focus also tints selected rows. Foot uses
the accent for the cursor and the line for the selection, with
[adjusted selection text](../../src/lib.rs).

### Terminal inks

Every slot must work as text on the canvas. CrowbarOS keeps the eight
accent hues within half a degree in HSL, lightening or darkening only
those that miss 4.5:1. The eight neutrals move together to keep their
lightness order and give each a distinct readable step. In particular,
slot 9 stays orange, 13 stays violet and 10–12 and 14 remain neutral.

| ANSI | Source | Dark ink | Light ink |
| ---: | --- | --- | --- |
| 0 | base02 | base1 | base02 |
| 1 | red | +30% white | +5% black |
| 2 | green | green | +25% black |
| 3 | yellow | yellow | +25% black |
| 4 | blue | +10% white | +20% black |
| 5 | magenta | +25% white | +5% black |
| 6 | cyan | cyan | +25% black |
| 7 | base2 | base2 | base01 |
| 8 | base03 | base0 | base03 |
| 9 | orange | +25% white | +5% black |
| 10 | base01 | base1 + 20% base2 | base02 + 20% base01 |
| 11 | base00 | base1 + 40% base2 | base02 + 40% base01 |
| 12 | base0 | base1 + 60% base2 | base02 + 60% base01 |
| 13 | violet | +20% white | +10% black |
| 14 | base1 | base1 + 80% base2 | base02 + 80% base01 |
| 15 | base3 | base3 | base01 + 25% base00 |

## Offline files and rights

Ethan Schoonover holds the 2011 copyright on Solarized. The [palette
license][license] and [terminal license][xlicense] have identical MIT text.
CrowbarOS contributors hold the 2026 copyright on the role mappings,
[renderer](source/solarized.py) and two original studies under the
[project MIT license](../../../../LICENSE). The renderer draws the orbits,
planets, corona and grain from geometry, the reference swatches and seeded
noise. It uses no outside artwork, logos or fonts.

| Offline file | Contents | Bytes |
| --- | --- | ---: |
| [theme.json](theme.json) | Both palettes, wallpaper order and credits | 2,345 |
| [NOTICES](NOTICES) | Both copyright and permission notices | 2,245 |
| [totality.webp](wallpapers/totality.webp) | 2560 × 1440 eclipse, seed 91901 | 164,604 |
| [photosphere.webp](wallpapers/photosphere.webp) | 2560 × 1440 sun, seed 91902 | 185,374 |

The static art takes **349,978 bytes**. One copy of each file above takes
**354,568 bytes** before packaging. A folder with only these four files
resolved to the same palettes and review results as the source tree.
Base image impact remains unmeasured.

Keep the copyright and permission notices with copies or substantial
portions. Include `NOTICES` alongside the manifest even for palette-only
distribution. [Flattening](../../src/validation/flatten.rs) preserves credits
and permitted images in a private draft. It cannot carry a separate
notice file. A distributor must attach `NOTICES` before sharing or leave
the draft private.

[license]: https://github.com/altercation/solarized/blob/62f656a02f93c5190a8753159e34b385588d5ff3/LICENSE
[xlicense]: https://github.com/solarized/xresources/blob/025ceddbddf55f2eb4ab40b05889148aab9699fc/LICENSE

## Reproduction and review

From the repository root with the packages cached, render a second copy
and compare it to the family.

```sh
family=libs/crowbar-theme/collection/solarized
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 --python 3.14 \
  python "$family/source/solarized.py" target/solarized/rebuild
diff -qr "$family/wallpapers" target/solarized/rebuild
wc -c "$family/theme.json" "$family/NOTICES" "$family"/wallpapers/*.webp
cargo test --locked --all-features -p crowbar-theme --test solarized
```

Two renders matched byte for byte with Python 3.14.10, Pillow 12.3.0,
NumPy 2.5.5 and libwebp 1.6.0 at quality 89, method 6. Other versions
may produce different bytes.

The [offline tests](../../tests/solarized.rs) resolve both tones with an
empty catalog and reopen each separately with its matching wallpaper and
with no art. Both pass all 76 [review checks](../../src/review/mod.rs)
without warnings. Minimum ratios below round down to three decimals.

| Pair | Dark | Light |
| --- | ---: | ---: |
| Muted text on a selected row | 4.828:1 | 4.981:1 |
| Selected syntax | 4.746:1 | 4.862:1 |
| Status text | 6.923:1 | 6.043:1 |
| Focus on a selected row | 6.625:1 | 8.375:1 |
| Control boundary | 3.089:1 | 3.396:1 |
| Terminal selection text | 4.526:1 | 4.508:1 |
| ANSI text | 4.677:1 | 4.612:1 |

Static layouts used the 17 shared scenes and the bundled fonts. The
focus outline stays distinct from a selected row in each tone. Both
disks survive centered 16:9, 21:9, 32:9 and 9:16 crops. Portrait trims
the outer planets. At 21:9 a side window leaves the disk clear between
the bar and dock. A centered window at 4:3 can hide it entirely, leaving
the outer arcs visible. Live apps, the shell, compositor effects, trusted
surfaces, high-DPI output, physical lighting and human approval remain
unreviewed.
