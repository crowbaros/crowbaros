# Dracula

[Dracula 1.0.0](theme.json) pairs two open-source palettes with views of the
same cloister. In Moonrise, the last lit windows look out over a violet lake.
First Bell brings warm light through the stone arches. Each variant has a
complete palette, both wallpaper choices and a solid canvas.

| Official name | Cursor label | Variant | Appearance | First wallpaper | Future installed ID |
| --- | --- | --- | --- | --- | --- |
| Dracula Classic | Dracula Theme (Classic) | `classic` (default) | dark | Moonrise | `dracula-classic` |
| Alucard Classic | Dracula Theme (Alucard) | `alucard` | light | First Bell | `dracula-alucard` |

The v2 family ID is `dracula`. CrowbarOS has no shipped Dracula v1 choice
to migrate. [Catalog registration](https://github.com/crowbaros/crowbaros/issues/877)
will use the IDs above. Personal themes and saved choices stay in place.

## Sources and rights

Zeno Rocha created Dracula. Lucas de França and Zeno Rocha authored the
[Classic](https://github.com/dracula/cursor/blob/21e4edd687bdd5f38e1607c69f19f30cbde22c36/dev/src/classic.yml)
and [Alucard](https://github.com/dracula/cursor/blob/21e4edd687bdd5f38e1607c69f19f30cbde22c36/dev/src/alucard.yml)
reference themes. The [source swatches](source/swatches.json) preserve
each file's 11 base colors, eight UI colors and 16 ANSI slots in numerical
order. Hex is lowercase throughout.

- The [Dracula Theme OSS tables](https://github.com/dracula/dracula-theme/blob/f7dd2bb6a8a35637a398e8a8a3a0bab5174aa18d/README.md#color-palette-oss)
  publish both **Dracula** and **Alucard** under [MIT](https://github.com/dracula/dracula-theme/blob/f7dd2bb6a8a35637a398e8a8a3a0bab5174aa18d/LICENSE).
  Each table matches the 11 base colors plus the `oss` entry for Current Line.
  The older [v1.2.5 tag](https://github.com/dracula/dracula-theme/tree/ad3191b11603898d275450e5f7fca711617c82c8)
  covers only the dark palette.
- [Collection revision f7dd2bb](https://github.com/dracula/dracula-theme/tree/f7dd2bb6a8a35637a398e8a8a3a0bab5174aa18d/themes)
  pins [dracula/cursor 1.0.1](https://github.com/dracula/cursor/blob/21e4edd687bdd5f38e1607c69f19f30cbde22c36/package.json)
  under its own [MIT notice](https://github.com/dracula/cursor/blob/21e4edd687bdd5f38e1607c69f19f30cbde22c36/LICENSE).
  The Cursor theme has a package version and no Git tag. Both ANSI tables
  match the [published VSIX](https://github.com/dracula/cursor/tree/21e4edd687bdd5f38e1607c69f19f30cbde22c36/dist)
  and the [official specification](https://github.com/dracula/draculatheme.com/blob/00ee86fe46294646e7b17137c4982b6a835b3e18/content/spec.mdx#ansi-color-palette).
  The dark YAML calls its palette block `pro`, but its published label is
  Classic and its base colors match the OSS table.
- The [specification](https://github.com/dracula/draculatheme.com/blob/00ee86fe46294646e7b17137c4982b6a835b3e18/content/spec.mdx#current-line-rendering)
  assigns Current Line to Comment (`#6272a4` and `#6c664b`). The dark OSS
  table uses Selection (`#44475a`) there. Cursor's opaque line highlights
  are `#353747` and `#e2deca`. CrowbarOS draws selections with a focus tint.
- Alucard also appears in [Dracula Pro](https://draculatheme.com/pro).
  This family uses only the public MIT sources above and excludes all Pro
  files, fonts, icons, logos, screenshots and upstream art.
  [Dracula Soft](https://github.com/dracula/visual-studio-code/blob/9726e1f6b51a4382334bc36e03128fcf02c3fb45/scripts/generate.js#L34-L54)
  is an editor-specific desaturation in the MIT VS Code port v2.24.3.
  This family follows the two variants in the specification.

## Desktop roles

Canvas and text preserve the original Background and Foreground.
The other assignments below are CrowbarOS choices.
A percentage mixes the first color toward the second with
[`mix`](../../src/color.rs), rounding each sRGB channel to the nearest byte.
White and black mean `#ffffff` and `#000000`.

| Role | Dracula Classic | Alucard Classic |
| --- | --- | --- |
| `canvas` | Background | Background |
| `surface` | BackgroundColorDark | TabDropBackgroundColor |
| `surface_elevated` | BackgroundColorLight | Background → white 75% |
| `text` | Foreground | Foreground |
| `muted` | Comment → Foreground 65% | Comment → Foreground 20% |
| `line` | Comment → Foreground 12% | Comment → Background 22% |
| `accent` | Purple | Purple |
| `on_accent` | Background | Background |
| `focus` | ANSI 14, bright cyan | Cyan → black 45% |
| `danger` | Red → white 55% | Red → black 22% |
| `warning` | Orange | Yellow → black 22% |
| `success` | Green | Green → black 10% |

The adjusted inks keep labels and status text legible on selected rows.
Focus contrasts with both the selection tint and the meter track. The
line also serves as the terminal selection background. The shared editor
uses focus for keywords, success for strings, warning for numbers and
muted for comments and punctuation.

Only the seven source ANSI inks below fall short of 4.5:1 on their canvas.
All other ANSI slots stay exact, including Purple in the blue slot.

| Variant | ANSI | Original | Mix toward | Desktop |
| --- | ---: | --- | --- | --- |
| Classic | 0 | `#21222c` | Foreground 54% | `#959697` |
| Classic | 8 | `#6272a4` | Foreground 40% | `#9ea8c3` |
| Alucard | 0 | `#fffbeb` | Foreground 80% | `#4c4b48` |
| Alucard | 9 | `#d74c3d` | black 8% | `#c64638` |
| Alucard | 10 | `#198d0c` | black 8% | `#17820b` |
| Alucard | 11 | `#9e841a` | desktop danger 35% | `#9e661c` |
| Alucard | 14 | `#047fb4` | black 6% | `#0477a9` |

## Offline distribution

CrowbarOS contributors authored the adaptation, [renderer](source/cloister.py)
and both 2560 × 1440 static WebPs under [MIT](../../../../LICENSE). The
renderer draws the architecture, mountains and reflections from geometry
and seeded noise. It reads no input artwork.

| File | Seed | Bytes |
| --- | ---: | ---: |
| [theme.json](theme.json) | | 2,262 |
| [wallpapers/moonrise.webp](wallpapers/moonrise.webp) | 91701 | 240,164 |
| [wallpapers/first-bell.webp](wallpapers/first-bell.webp) | 91702 | 258,552 |
| [NOTICES.txt](NOTICES.txt) | | 3,397 |
| **Total** | | **504,375** |

Include the copyright and permission notices with copies or substantial
portions. Ship **NOTICES.txt** with the bundle and with any shared export,
including a palette alone. The validator checks attribution fields.
`flatten` returns a private draft containing the manifest and selected art.
An exporter must copy the notices separately or keep the draft private.
The source directory and this README stay outside the offline payload.

## Reproduction and review

From the repository root with the Python packages cached, run

```sh
family=libs/crowbar-theme/collection/dracula
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 --python 3.14 \
  python "$family/source/cloister.py" target/dracula/rebuild
diff -qr "$family/wallpapers" target/dracula/rebuild
cargo test --locked --all-features -p crowbar-theme --test dracula
```

Two runs with Python 3.14.10, Pillow 12.3.0, NumPy 2.5.5 and libwebp 1.6.0
(quality 89, method 6) matched both files byte for byte. Different encoders
may produce different bytes.

The [offline tests](../../tests/dracula.rs) check the mapping, both
standalone palettes without art, credits and artwork. Each variant passed
all 76 [review checks](../../src/review/mod.rs) without warnings, including
reduced effects, missing blur, reduced motion and high contrast.

| Minimum contrast | Dracula Classic | Alucard Classic |
| --- | ---: | ---: |
| Muted on selected rows | 4.782:1 | 4.722:1 |
| Syntax and statuses on selected rows | 4.647:1 | 4.722:1 |
| Focus outline on selected rows | 6.910:1 | 8.013:1 |
| Control boundary | 3.110:1 | 3.068:1 |
| ANSI text | 4.531:1 | 4.544:1 |
| Selected terminal text | 4.531:1 | 4.557:1 |

Static review used sample code, terminal text, status labels, focus, a bar
and a dock. Some status hues converge in simulated color vision deficiencies.
Keep the text labels. Centered 9:16 crops keep the tower and moon or sun
inside the middle arch. At 4:3 both columns remain. At 21:9 and 32:9 the
arch tips leave the frame and the latter loses the floor. A centered
window can cover the island and sky. A left window leaves the moon visible
and a right window leaves the tower visible.

Live desktop behavior, high-DPI scaling, physical lighting, human visual
approval and the size impact on a built Base image remain unverified.
