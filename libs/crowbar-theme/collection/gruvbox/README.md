# Gruvbox

A fox sleeps among fern fronds and rose hips. **Hearth** sets the scene
under a cream moon on charcoal. **Bracken** prints it in daylight on warm
paper. Each [v2 variant](theme.json) offers both prints, starting with
Hearth in dark mode and Bracken in light mode. Each also works on its
solid canvas alone.

## Source and identity

Pavel Pertsev (morhetz) supplies both modes and all three contrast settings
in [gruvbox v3.0.1-rc.0](https://github.com/morhetz/gruvbox/releases/tag/v3.0.1-rc.0).
This release candidate includes the author's Neovim terminal assignments
and [revised light background](https://github.com/morhetz/gruvbox/commit/09c7412e8261acff9494040850b028d8cb6b8aed).
The [source reference](source/upstream.json) records the pinned file and
its SHA-256, all 39 named pairs of sRGB hex and 256-color index, and the
16 ANSI names per mode. It follows the hex literals in
[colors/gruvbox.vim](https://github.com/morhetz/gruvbox/blob/a7f043a00c3b4e667560ffa618568eb99e711bbf/colors/gruvbox.vim#L72-L132).
The decimal annotation on `light0` still describes the older color.

Upstream sets `g:gruvbox_contrast_dark` and `g:gruvbox_contrast_light`
to `medium` by default. The [mode assignments](https://github.com/morhetz/gruvbox/blob/a7f043a00c3b4e667560ffa618568eb99e711bbf/colors/gruvbox.vim#L169-L230)
vary `bg0` with contrast. CrowbarOS defaults to `dark` and omits the
medium suffix in each mode.

| Upstream mode | Contrast | Canvas | Variant | Installed ID for the catalog |
| --- | --- | --- | --- | --- |
| Dark mode | medium | `#282828` | `dark` | `gruvbox-dark` |
| Dark mode | hard | `#1d2021` | `dark-hard` | `gruvbox-dark-hard` |
| Dark mode | soft | `#32302f` | `dark-soft` | `gruvbox-dark-soft` |
| Light mode | medium | `#fbf1c7` | `light` | `gruvbox-light` |
| Light mode | hard | `#f9f5d7` | `light-hard` | `gruvbox-light-hard` |
| Light mode | soft | `#f2e5bc` | `light-soft` | `gruvbox-light-soft` |

Catalog registration belongs to [#877](https://github.com/crowbaros/crowbaros/issues/877).
Group the [v1 selection](../../../../base/desktop/themes/gruvbox-dark/theme.json)
under `gruvbox` / `dark` and keep its existing ID, label, colors and
background choice. Its ordered backgrounds remain `nightwatch.png` and
`quiet-signal.png`. Neither filename aliases a fox print. Only an explicit
choice of the new release should apply its remapped colors or new default.
The standalone family writes no preferences and installs nothing.
The unchanged v1 palette still falls short on 19 of the 76 review pairs.

## Desktop colors

Canvas and text follow Vim's [Normal](https://github.com/morhetz/gruvbox/blob/a7f043a00c3b4e667560ffa618568eb99e711bbf/colors/gruvbox.vim#L463-L464)
pair. CrowbarOS assigns every other desktop role. Percentages use
[`mix`](../../src/color.rs) on sRGB bytes, rounding to the nearest integer.
In Dark, mix the ink toward white. In Light, mix it toward black. The
surface recipes give their own endpoints.

| Role | Dark | Light |
| --- | --- | --- |
| `canvas` | `bg0` | `bg0` |
| `surface` | midpoint of `bg0` and `dark1` | `light1` |
| `surface_elevated` | `dark1` | midpoint of `bg0` and white |
| `text` | `light1` | `dark1` |
| `muted` | `light2` | `dark2` |
| `line` | `gray_245` | `dark4` |
| `accent` | `bright_yellow` | `faded_yellow` 40% |
| `on_accent` | `dark0` | `light0_hard` |
| `focus` | `bright_blue` 80% | `faded_blue` 60% |
| `danger` | `bright_red` 60% | `faded_red` |
| `warning` | `bright_orange` 50% | `faded_orange` 25% |
| `success` | `bright_green` 30% | `faded_green` 35% |

All three dark variants share one danger ink for destructive actions.
It reaches 5.356∶1 on the hovered Delete and Discard draft items and
4.627∶1 on a selected raised surface. The terminal has its own red inks.

The pale blue and deep teal focus inks distinguish the outline from
gold controls and keep the meter visible against its track. Light panels
have a darker inset and a lighter raised surface. The shared editor draws
keywords with focus, strings with success, numbers with warning and
comments and punctuation with muted. These are CrowbarOS syntax roles.

The [authored ANSI order](https://github.com/morhetz/gruvbox/blob/a7f043a00c3b4e667560ffa618568eb99e711bbf/colors/gruvbox.vim#L272-L298)
puts `bg0` in slot 00, invisible as text. For readable terminal inks,
replace 00, 07 and 08 with `light4`, `light2`, `light3` in Dark and
`dark0`, `dark2`, `dark3` in Light. The table gives the mixes for colored
inks. All remaining entries keep their source values. A single set of
inks per mode covers even the soft canvas.

| Mode | ANSI slot and mix percentage |
| --- | --- |
| Dark | 01 45%, 02 10%, 04 25%, 05 25%, 06 10%, 09 20% |
| Light | 01 5%, 02 35%, 03 40%, 04 20%, 05 20%, 06 35%, 10 35%, 11 45%, 14 30% |

## Offline distribution

The release's [package metadata](https://github.com/morhetz/gruvbox/blob/a7f043a00c3b4e667560ffa618568eb99e711bbf/package.json#L1-L6)
declares MIT and its [README](https://github.com/morhetz/gruvbox/blob/a7f043a00c3b4e667560ffa618568eb99e711bbf/README.md#L109-L113)
says MIT/X11. These cover the palette and terminal assignments from
the same repository. [NOTICES.txt](NOTICES.txt) preserves the original
file header and both declarations verbatim. The release provides no
separate copyright line or full license file. CrowbarOS contributors
license the mapping, [renderer](source/gruvbox.py) and each original
print under MIT. The renderer uses seeded curves, carved strokes and
paper grain. No third-party art, fonts, logos or upstream executable
files are included.

| Required file | Contents | Bytes |
| --- | --- | ---: |
| [theme.json](theme.json) | Family, palettes, credits and defaults | 5,313 |
| [NOTICES.txt](NOTICES.txt) | Attribution and MIT terms | 2,123 |
| [hearth.webp](wallpapers/hearth.webp) | Hearth · seed 91501 | 174,482 |
| [bracken.webp](wallpapers/bracken.webp) | Bracken · seed 91502 | 154,888 |

The two static 2560 × 1440 WebPs total **329,370 bytes**. The complete
offline payload is **336,806 bytes**. Source and this guide stay outside
that payload. The effect on a built Base image remains unmeasured.

Keep the credits and include `NOTICES.txt` with every distribution,
including a palette-only copy. The library's `flatten` returns a private
draft containing the manifest and permitted images. The caller must copy
the notices separately. If the destination cannot carry them, keep
the draft private. Removing art from a draft also removes its wallpaper
references. A missing file still referenced by a manifest fails validation.

## Reproduction and review

Run from the repository root with the Python packages cached.

```sh
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 --python 3.14 \
  python libs/crowbar-theme/collection/gruvbox/source/gruvbox.py
cargo test --locked --all-features -p crowbar-theme --test gruvbox
```

Two runs with Python 3.14.10 and libwebp 1.6.0 at quality 80 and method 6
reproduced each print byte for byte. Other versions may encode differently.

The [offline tests](../../tests/gruvbox.rs) exercise the legacy selection,
standalone copies with and without art, and all six v2 palettes. Each
resolves without warnings and passes all 76 [review pairs](../../src/review/mod.rs),
including statuses, muted text, focus and overlay fallbacks. The table
shows the lowest ratios across all three contrast settings in each mode,
rounded down to three decimal places.

| Pair | Dark | Light |
| --- | ---: | ---: |
| ANSI ink on canvas | 4.679:1 | 4.720:1 |
| Selected syntax on any surface | 4.538:1 | 4.930:1 |
| Terminal selection text | 4.509:1 | 4.500:1 |
| Status text | 6.890:1 | 6.283:1 |
| Focus outline on a selected row | 6.550:1 | 8.605:1 |
| Meter on track | 3.088:1 | 3.163:1 |

Static review used the bundled fonts and sample scene text. A centered
9:16 crop keeps the fox and trims the outer fronds. In 21:9 and 32:9
mockups a side window leaves the fox visible between bar and dock.
A centered window on a 4:3 screen hides it, leaving foliage at the sides.
Live desktop and high-DPI rendering, physical lighting checks and human
visual approval remain open.
