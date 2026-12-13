# Nord

[Nord 1.0.0](theme.json) is a standalone CrowbarOS v2 family. Dark opens
on **Long Night**, with a lit cabin under the aurora. Light opens on
**Short Day**, the same clearing in low winter sun. Either variant can
use either image or its solid canvas. Both resolve with an empty catalog.

## Saved choices

The family is unregistered. The [shipped v1 bundle](../../../../base/desktop/themes/nord/theme.json)
and [embedded Nord](../../src/builtin.rs) keep their colors, the Arctic Ice
Studio credit and both shell backgrounds.

| Family | Variant | Installed ID for #877 | Standalone default |
| --- | --- | --- | --- |
| `nord` | `dark` | `nord` | `long-night` |
| `nord` | `light` | `nord-light` | `short-day` |

Keep a saved `nord` selection on Dark with its saved palette and background.
In the installed list retain `signal-feather.png` first and `quiet-signal.png`
second, then append `long-night.webp` and `short-day.webp`. The shell supplies
the first two under [its own names](../../../../apps/shell/assets/README.md).
The standalone family carries only its two original studies. Choosing the v2
palette explicitly applies the contrast adjustments below.

## Sources and light treatment

Sven Greb's [Nord palette][palette] defines `nord0` through `nord15` in Polar
Night, Snow Storm, Frost and Aurora. [Nord Alacritty][terminal] assigns the
normal and bright terminal inks. The [source reference](source/nord.json)
records both immutable revisions, all sixteen swatches and the ANSI slots in
order. Both [Nord][license-nord] and [Nord Alacritty][license-terminal] carry
the same MIT notice at those revisions.

| Input | MIT source commit | Historical release checked for color equality |
| --- | --- | --- |
| Nord | [`1cef71605416a222e57225b544540ce0fcec18d4`][palette] | [v0.2.0](https://github.com/nordtheme/nord/releases/tag/v0.2.0) · [`7eae58e`][tag-palette] |
| Nord Alacritty | [`9949642f3903e8fcb62bfc03f09410e3d78440c2`][terminal] | [v0.1.0](https://github.com/nordtheme/alacritty/releases/tag/v0.1.0) · [`d4b6d20`][tag-terminal] |

The [old Nord tag][old-nord] and [old terminal tag][old-terminal] contain
Apache 2.0 and CC BY-SA 4.0 terms. They serve only as cross-checks. The
redistributed values come from the MIT commits above. The family version
belongs to CrowbarOS.

Nord supplies one set of swatches. Its [bright ambiance guidance][guide]
recommends Snow Storm surfaces in the order `nord6`, `nord5`, `nord4` and
Polar Night text. Light is a **CrowbarOS interpretation** of that guidance.
The pinned terminal port has a single dark scheme. A separate upstream
light port is [a proposal][proposal].

## Role mapping

All desktop assignments and contrast adjustments are CrowbarOS choices.
Numbers below are Nord swatch indices. “Toward” mixes sRGB channels by
the stated amount. White is `#ffffff`.
Lightness percentages are fractions of each swatch’s original HSL
lightness with hue and saturation held fixed. Round channels to the nearest
byte. The [tests](../../tests/nord.rs) reconstruct each role from the reference.

| Role | Dark | Light |
| --- | --- | --- |
| Canvas, surface, elevated | 0, midpoint of 0 and 1, 1 | 6, 5, 4 |
| Text, muted | 6, 4 | 0, 2 |
| Line and terminal selection | 3 toward 4 by 42% | 3 toward 4 by 28% |
| Accent, label on accent | 8 toward white by 49%, 0 | 8 at 40% lightness, 6 |
| Keyboard focus | 9 toward white by 95% | 9 at 28% lightness |
| Danger | 11 toward white by 74% | 11 at 65% lightness |
| Warning | 13 toward white by 26% | 13 at 32% lightness |
| Success | 14 toward white by 47% | 14 at 40% lightness |

Dark keeps Polar Night `nord0` on the canvas. The raised surface uses
`nord1` because the same line separates controls and carries a focus-colored
meter. Even white reaches only 8.63:1 against `nord2`. Both adjacent
pairs need 3:1, which requires 9:1 between the endpoints. The lighter
status and action inks stay readable over all three selection tints.

| ANSI slots | Source | Dark | Light |
| --- | --- | --- | --- |
| 0, 8 · black | 1, 3 | Toward 4 by 60%, 67% respectively | 1, 3 |
| 1, 9 · red | 11 | Toward 4 by 38% | Danger |
| 2, 10 · green | 14 | 14 | Success |
| 3, 11 · yellow | 13 | 13 | Warning |
| 4, 12 · blue | 9 | 9 | 9 at 55% lightness |
| 5, 13 · magenta | 15 | Toward 4 by 8% | 15 at 60% lightness |
| 6, 14 · cyan | 8, 7 | 8, 7 | 8 at 40% lightness, 7 at 45% lightness |
| 7, 15 · white | 5, 6 | 5, 6 | 2, 0 |

The shipped v1 ANSI array and generated Foot slots match Nord Alacritty
exactly. Dark keeps ten slots unchanged and lifts the two black inks and
both pairs of reds and magentas for contrast against Polar Night. Light
uses darker inks on Snow Storm and keeps the repeated red through magenta
pairs and distinct cyans.

## Offline distribution

| File | Bytes |
| --- | ---: |
| [theme.json](theme.json) | 2,335 |
| [NOTICES](NOTICES) | 2,212 |
| [Long Night](wallpapers/long-night.webp) | 184,562 |
| [Short Day](wallpapers/short-day.webp) | 181,890 |
| **Total** | **370,999** |

Sven Greb’s palette and terminal colors are MIT licensed. The mappings,
[generator](source/nord.py) and both individually credited original WebPs
are also MIT licensed, copyright (c) 2026 CrowbarOS contributors.
The art uses no external images, logos or fonts. Include **NOTICES** with
every distribution, including palettes alone. It preserves both complete
copyright and permission notices. The design and image metadata survive
`flatten`, which returns a private draft and selected artwork. Copy the
notices separately. If they cannot accompany the copy, keep it private.

The byte count covers file contents before packaging. The source reference,
generator, documentation and tests stay in the repository. The existing
shell art adds no duplicate files here. Base image cost remains unmeasured.

## Reproduce offline

The sky uses seed 271 and the landscape uses seed 94. Two independent
renders matched the committed 2560 × 1440 RGB WebPs byte for byte with
CPython 3.14.10, Pillow 12.3.0, NumPy 2.5.5 and libwebp 1.6.0 at quality 90,
method 6. Other numerical libraries or codecs may change the bytes.
With those packages cached, run from the repository root.

```sh
family=libs/crowbar-theme/collection/nord
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 \
  --python 3.14 python "$family/source/nord.py" target/nord/rebuild
diff -qr "$family/wallpapers" target/nord/rebuild
wc -c "$family/theme.json" "$family/NOTICES" "$family"/wallpapers/*.webp
cargo test --locked --all-features -p crowbar-theme --test nord
```

## Static review

Both variants pass all 76 [shared checks](../../src/review/mod.rs) without
validation warnings. The table gives each group's lowest contrast ratio,
rounded down to three decimal places.

| Pair | Dark | Light |
| --- | ---: | ---: |
| Selected terminal text | 4.505:1 | 4.501:1 |
| All 16 ANSI inks | 4.639:1 | 6.023:1 |
| Muted text on selection | 4.959:1 | 4.969:1 |
| Focus outline on selection | 6.414:1 | 8.087:1 |
| Control boundary | 3.095:1 | 3.107:1 |
| Status text | 7.065:1 | 5.991:1 |
| Editor syntax | 7.872:1 | 6.754:1 |

The additional checks for accent, focus and status text over all three
selected surfaces measured at least 4.704:1 in Dark and 4.662:1 in Light.
In a deuteranopia simulation, Light's danger, warning and success colors
looked similar. Keep the status words visible alongside the colors.

Static layouts used the 17 shared scenes and bundled fonts. Dashed keyboard
focus stays distinct from the tinted selection. Reduced effects use the
opaque elevated color. Missing blur uses `#383f4e` or `#dfe4ed`. A flat copy
with `flatten(&[])` reopens on solid canvases with no wallpaper directory.

Both images keep the cabin in centered portrait and ultrawide crops.
Portrait trims the outer trees. A simulated working window can hide the
cabin, leaving the sky above and snow behind the dock. Live apps, shell,
compositor effects, trusted surfaces, high-DPI displays and human review
in daylight and darkness remain unchecked.

[palette]: https://github.com/nordtheme/nord/blob/1cef71605416a222e57225b544540ce0fcec18d4/src/nord.css
[terminal]: https://github.com/nordtheme/alacritty/blob/9949642f3903e8fcb62bfc03f09410e3d78440c2/src/nord.yaml
[license-nord]: https://github.com/nordtheme/nord/blob/1cef71605416a222e57225b544540ce0fcec18d4/license
[license-terminal]: https://github.com/nordtheme/alacritty/blob/9949642f3903e8fcb62bfc03f09410e3d78440c2/license
[tag-palette]: https://github.com/nordtheme/nord/blob/7eae58e58b2d076a6013ceae303446d172d08a90/src/sass/nord.scss
[tag-terminal]: https://github.com/nordtheme/alacritty/blob/d4b6d2049157a23958dd0e7ecc4d18f64eaa36f3/src/nord.yml
[old-nord]: https://github.com/nordtheme/nord/blob/7eae58e58b2d076a6013ceae303446d172d08a90/LICENSE.md
[old-terminal]: https://github.com/nordtheme/alacritty/blob/d4b6d2049157a23958dd0e7ecc4d18f64eaa36f3/LICENSE.md
[guide]: https://github.com/nordtheme/web/blob/60ecf4d9e17a84b81c961fac942e4c4a3ffa90ed/content/docs/colors-and-palettes/index.mdx#L101-L109
[proposal]: https://github.com/nordtheme/nord/issues/46
