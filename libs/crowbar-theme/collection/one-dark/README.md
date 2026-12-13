# One Dark

[One Dark 1.0.0](theme.json) pairs Atom's slate editor with its One Light
companion. Nightside shows a thin blue crescent above gold rings. Dayside
lights up the same planet's cloud bands and a small ochre moon.

This standalone v2 family has no parent or installed predecessor. Both
variants offer both studies, put the matching one first and can use the
solid canvas alone.
Catalog registration belongs to [#877](https://github.com/crowbaros/crowbaros/issues/877).
Keep existing desktop choices intact. Use the family ID `one-dark` and the
variant together when projecting to an installed ID.

| Display name | Variant | Projected ID | Default image |
| --- | --- | --- | --- |
| One Dark (default) | `dark` | `one-dark-dark` | Nightside |
| One Light | `light` | `one-dark-light` | Dayside |

## Palette sources

Atom's standalone **One Dark Syntax** and **One Light Syntax** packages
supply the palettes. The [dark](https://github.com/atom/one-dark-syntax/commits/915922e9051c18b33e5213f7d2cd10f99630aeb2/styles/colors.less)
and [light](https://github.com/atom/one-light-syntax/commits/977085b7c09fce702d2e0010a2258f488e51c001/styles/colors.less)
palette histories credit **simurai**. Both packages include work by Atom
contributors and carry the MIT license, copyright 2016 GitHub Inc.

| Atom package | Tag | Commit | Source |
| --- | --- | --- | --- |
| [one-dark-syntax](https://github.com/atom/one-dark-syntax/tree/v1.8.4) | v1.8.4 | [915922e9051c18b33e5213f7d2cd10f99630aeb2](https://github.com/atom/one-dark-syntax/tree/915922e9051c18b33e5213f7d2cd10f99630aeb2) | [Swatches](https://github.com/atom/one-dark-syntax/blob/915922e9051c18b33e5213f7d2cd10f99630aeb2/styles/colors.less) · [MIT](https://github.com/atom/one-dark-syntax/blob/915922e9051c18b33e5213f7d2cd10f99630aeb2/LICENSE.md) |
| [one-light-syntax](https://github.com/atom/one-light-syntax/tree/v1.8.4) | v1.8.4 | [977085b7c09fce702d2e0010a2258f488e51c001](https://github.com/atom/one-light-syntax/tree/977085b7c09fce702d2e0010a2258f488e51c001) | [Swatches](https://github.com/atom/one-light-syntax/blob/977085b7c09fce702d2e0010a2258f488e51c001/styles/colors.less) · [MIT](https://github.com/atom/one-light-syntax/blob/977085b7c09fce702d2e0010a2258f488e51c001/LICENSE.md) |

[Atom 1.60.0](https://github.com/atom/atom/blob/03c9ad93793b5e78ea7fbcdcdabf38fd4065fcc0/packages/one-light-syntax/styles/colors.less)
also calls its light package 1.8.4 but uses 35° oranges. This family follows
the standalone pair, with One Light's 41° `#986801` and `#c18401`.

In the [palette reference](source/palette.json), `atom` holds the swatches
from `styles/colors.less` and `styles/syntax-variables.less`. Each entry gives
hue in degrees, saturation and lightness in percent, then the rounded sRGB
hex value. Overlays give color and opacity in percent. Aliases share a
swatch, including `syntax-fg` and `mono-1`. Atom uses `syntax-accent` for
the cursor. CrowbarOS uses the blue of function names for actions and the
terminal cursor.

## CrowbarOS mapping

The separate `crowbaros` section of the reference records every role and
ANSI slot as `[source, dark lightness, light lightness]`. A null lightness
keeps the exact swatch. A number replaces only HSL lightness. All desktop
assignments are CrowbarOS choices.

- Both canvases keep `syntax-bg`. Recessed panels and raised surfaces
  bracket the canvas. The line comes from the gutter and doubles as the
  terminal selection. The terminal adjusts selected text independently.
  One Dark keeps the original function blue. Atom's purple gives only
  1.422:1 against the meter track. Lightening it brings that to 3.106:1
  and brightens the selection tint. The original plain text `#abb2bf`
  then reaches only 4.241:1 on a selected raised row, so One Dark also
  lifts body text. One Light keeps the original text and deepens the
  blue for readable labels on filled controls.
- The shared [syntax sample](../../src/review/mod.rs) follows Atom's
  [base scopes](https://github.com/atom/one-dark-syntax/blob/915922e9051c18b33e5213f7d2cd10f99630aeb2/styles/syntax/_base.less)
  for plain text (`mono-1`), comments (`mono-3`), keywords (`hue-3`),
  strings (`hue-4`) and numbers (`hue-6`). Punctuation shares muted comment
  ink across scopes. Purple also marks focus, green signals success and
  orange signals warning. Danger takes its red from variables. This mapping
  covers the six sample tokens only.
- Atom's comments measure just 2.315:1 and 2.468:1 on the original dark
  and light canvases. Adjusted comments and syntax stay readable even on
  selected rows. Purple also keeps the meter distinct from its track.
- Neither package defines an ANSI palette. CrowbarOS infers slots 0–7
  from `mono-3`, red, green, gold, blue, purple, cyan and `mono-1`.
  Slots 8–15 start with `mono-2` and brighten the same six hues and text
  color. Dark lifts black and Light darkens white so every slot works as
  text on the terminal canvas.

## Offline distribution

| File | Purpose | Bytes |
| --- | --- | ---: |
| [theme.json](theme.json) | Two palettes, image choices and credits | 2,264 |
| [LICENSES.txt](LICENSES.txt) | Both MIT notices | 2,241 |
| [nightside.webp](wallpapers/nightside.webp) | One Dark · seed 91801 | 127,278 |
| [dayside.webp](wallpapers/dayside.webp) | One Light · seed 91802 | 110,456 |
| **Total** | | **242,239** |

The two Atom packages have identical MIT notices, reproduced verbatim once.
CrowbarOS contributors license the adaptation, [renderer](source/one_dark.py)
and both original images under the repository's MIT terms. Include both
copyright and permission notices with every distribution of the family,
including a palette-only copy. For the original images alone, keep the
CrowbarOS notice. No third-party art, logos, fonts or downloads are needed.

The validator checks attribution fields. Flattening produces a private
draft and does not copy license files. Supply `LICENSES.txt` alongside
the manifest before sharing any draft. If the destination cannot carry
the notices, keep the draft private. The README and `source/` are
authoring files outside the offline payload.

## Reproduction and review

Run from the repository root with the packages cached. The renderer
draws the planet, moon, cloud bands and tilted rings from geometry, seeded
noise and the Atom swatches. Two separate renders matched the two shipped
2560 × 1440 WebPs byte for byte with Python 3.14.10 and libwebp 1.6.0
at quality 90, method 6. Other encoders can change the bytes.

```sh
family=libs/crowbar-theme/collection/one-dark
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 --python 3.14 \
  python "$family/source/one_dark.py" target/one-dark/rebuild
diff -qr "$family/wallpapers" target/one-dark/rebuild
cargo test --locked --all-features -p crowbar-theme --test one_dark
```

The [family tests](../../tests/one_dark.rs) resolve both variants with an
empty catalog, verify every mapped color and reopen flattened copies
with and without art. Both variants pass all 76 shared checks, including
focus, status, terminal and overlay fallbacks. Validation reports no warnings.
The table rounds ratios down to three decimals.

| Lowest measured contrast | One Dark | One Light |
| --- | ---: | ---: |
| Selected syntax across all three surfaces | 4.774:1 | 4.863:1 |
| ANSI on canvas | 4.754:1 | 4.661:1 |
| Terminal selection text | 4.503:1 | 4.526:1 |
| Focus outline on selected rows | 6.703:1 | 7.997:1 |
| Control boundary | 3.118:1 | 3.188:1 |

Static mockups used the review scenes' code, terminal, status and focus
samples with a bar and dock. Centered 9:16 crops keep both bodies and trim
the rings. The full rings fit at 32:9. At 21:9 a left window leaves both
bodies visible and a right window covers the planet's edge. A large
centered window at 4:3 hides both bodies. Simulated red-green color vision
loss brings the status colors closer, so the text labels matter.

Live desktop behavior, physical lighting, high-DPI rendering, human visual
approval and the size impact on a built Base image remain unverified.
