# Tokyo Night

[Tokyo Night 1.0.0](theme.json) is a standalone CrowbarOS v2 family.
It opens on `night` and **Last Local**. All three variants work offline
with either study or a solid canvas. Catalog registration belongs to #877.

## Source and identity

Enkia's [VS Code release 1.1.2](https://github.com/tokyo-night/tokyo-night-vscode-theme/blob/7c0f11eaef322f293621ca7befe462214b7ea468/CHANGELOG.md#112)
is pinned to commit `7c0f11eaef322f293621ca7befe462214b7ea468`. Upstream
records the release in the changelog and [package.json](https://github.com/tokyo-night/tokyo-night-vscode-theme/blob/7c0f11eaef322f293621ca7befe462214b7ea468/package.json)
without a Git tag. The three labels and tones follow that package. Light
registers as `vs` and has a pale editor background even though the theme
file's internal `type` says `dark`. Moon and Day belong to
[folke's Neovim port](https://github.com/folke/tokyonight.nvim/tree/545d72cde6400835d895160ecb5853874fd5156d).
This family uses Enkia's Light.

| Upstream label | Variant in `tokyo-night@1.0.0` | Future installed ID | Default art |
| --- | --- | --- | --- |
| Tokyo Night | `night` | `tokyo-night-night` | Last Local |
| Tokyo Night Storm | `storm` | `tokyo-night-storm` | Last Local |
| Tokyo Night Light | `light` | `tokyo-night-light` | First Local |

Reserve the bare installed ID `tokyo-night` for the
[shipped v1 design](../../../../base/desktop/themes/tokyo-night/theme.json).
Import it as the single `dark` variant with its original colors,
`signal-feather.png` first and `nightwatch.png` second. Keep the saved
choice. Selecting v2 Night requires an explicit switch. The eight pairs
below target in the [legacy review](../../../../apps/theme-studio/tests/fixtures/review.txt)
remain part of that compatibility palette.

## From editor to desktop

The [source reference](source/upstream.json) records the verified Git
blob IDs, both full README palette tables in order, each theme's named
inputs and every other distinct hex literal outside comments in the three
[theme files](https://github.com/tokyo-night/tokyo-night-vscode-theme/tree/7c0f11eaef322f293621ca7befe462214b7ea468/themes).
`otherSwatches` folds case and retains alpha. The per-theme files settle
differences with the tables. For example, Light's editor foreground is
`#343b59` and the table prints `#343b58`.

CrowbarOS assigns each variant’s swatches to desktop roles and tints the
two dark danger inks for contrast. The canvas always keeps the
authored editor background. Names below refer to the reference's `colors`
keys, token foregrounds or original ANSI slots.

| Role | Night | Storm | Light |
| --- | --- | --- | --- |
| canvas | `editor.background` | `editor.background` | `editor.background` |
| surface | `editor.lineHighlightBackground` | `input.background` | `charts.lines` |
| surface_elevated | `toolbar.activeBackground` | `sideBar.background` | `button.foreground` |
| text | Variables | Variables | `editor.foreground` |
| muted | `editor.foreground` | `editor.foreground` | Plain Punctuation |
| line | `editorInlayHint.foreground` | Comment Doc | `activityBar.inactiveForeground` |
| accent | ANSI 4 | ANSI 4 | ANSI 4 |
| on_accent | `sideBar.background` | `input.background` | `button.foreground` |
| focus | Regular Expressions | Regular Expressions | `tokenColorCustomizations.property.readonly` |
| danger | ANSI 1, 15% white | ANSI 1, 25% white | `#85353e` |
| warning | Number | Number | `semanticTokenColors.parameter` |
| success | String | String | String |

The [mix](../../src/color.rs) uses sRGB bytes. The darker red in Light
comes from its `otherSwatches`. Each danger ink reaches at least 4.5∶1
on the focused Delete button, hovered menu entries and selected rows on
all three surfaces. The terminal keeps the original red in each variant.

Cyan and deep violet give focus an opaque outline. Light raises cool
gray panels to white. Shadows follow the desktop because v2 has no
shadow field. [Review syntax](../../src/review/mod.rs) links plain code
to text, comments and punctuation to muted, keywords to focus, strings
to success and numbers to warning. All three keep the authored string
ink. Light uses the darker parameter swatch for numbers because its
`#965027` number ink measures 3.734:1 on the selected canvas.

The terminal selects with `line`. CrowbarOS [adjusts the selected
foreground](../../src/lib.rs) at runtime to reach 4.5:1 against it.
The resulting inks are `#f3f4fd` in Night, `#081134` in Storm and
`#151723` in Light. These derived inks stay out of the manifest.

The three `terminal.ansi` arrays preserve the VS Code `terminal.ansi*`
slots in ANSI order, 0–7 then 8–15. The separate iTerm preset is included
for comparison as sRGB components rounded to bytes. The desktop uses the
editor canvas for the terminal. Exactly eight of 48 source slots fall
below 4.5:1 there. Only those change.

| Variant | Slots | Source → accessible ink | Replacement source |
| --- | --- | --- | --- |
| Night | 0, 8 | `#363b54` → `#9699a8` | `textPreformat.foreground` |
| Night | 7 | `#787c99` → `#a9b1d6` | `editor.foreground` |
| Storm | 0, 8 | `#414868` → `#9aa5ce` | `debugTokenExpression.value` |
| Storm | 7 | `#8089b3` → `#a9b1d6` | `editor.foreground` |
| Light | 7, 15 | `#707280` → `#606269` | `editorInlayHint.foreground` |

## Offline distribution

The two 2560 × 1440 static WebPs share an imaginary Tokyo platform. Last
Local reflects carriage lamps in wet paving. First Local catches long
shadows in the morning sun. Both are original work without third-party
art, logos, fonts or photographs. No upstream icon or screenshot ships.

| File | Content | Bytes |
| --- | --- | ---: |
| [theme.json](theme.json) | Three palettes and credits | 3,115 |
| [LICENSE-Enkia.txt](LICENSE-Enkia.txt) | Verbatim upstream MIT notice | 1,080 |
| [LICENSE-CrowbarOS.txt](LICENSE-CrowbarOS.txt) | CrowbarOS MIT notice | 1,079 |
| [wallpapers/last-local.webp](wallpapers/last-local.webp) | Last Local · seed 23157 | 319,128 |
| [wallpapers/first-local.webp](wallpapers/first-local.webp) | First Local · seed 51107 | 362,392 |

The five files total **686,794 bytes** before packaging. This guide and
`source/` stay with the source. Base image cost is unmeasured.

Enkia licenses Tokyo Night under MIT. CrowbarOS contributors license the
desktop mapping, renderer and both images under MIT. Keep the
credits and include both copyright and permission notices with any family
distribution, even a palette-only export. Each image can also travel
separately under the CrowbarOS notice. The [flattener](../../src/validation/flatten.rs)
returns a private draft with credits and permitted art. It cannot carry
notice files itself. A publisher must add them separately or withhold
distribution.

## Verification

The [tests](../../tests/tokyo_night.rs) resolve with an empty catalog,
check the legacy selection and reopen flattened copies with both notices,
with and without art. All 76 shared pairs passed in each variant with no
validator warnings. Six syntax inks on all three selected surfaces add
18 checks per variant. Minimum ratios by group are rounded down.

| Variant | Text and labels | Edges | Focus and meters | Status | Syntax | Selected syntax | ANSI | Overlays |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Night | 4.508 | 3.162 | 4.196 | 6.831 | 7.644 | 4.944 | 6.037 | 7.115 |
| Storm | 4.504 | 3.562 | 3.474 | 7.005 | 6.899 | 4.565 | 5.505 | 7.097 |
| Light | 4.500 | 3.208 | 3.567 | 6.054 | 6.054 | 4.615 | 4.502 | 8.393 |

Static mockups used the 17 shared scenes and bundled fonts. The dashed
focus outline remained distinct from selection. Centered 810 × 1440
crops kept the cab and platform edge and lost the clock. At 2560 × 1080
the bar and dock cleared the cab. An 820 × 660 windowed study covered
part of the train. Live apps, the shell, high-DPI displays, compositor
effects, trusted surfaces and human review in daylight and darkness
remain unverified.

Two offline runs of [local_train.py](source/local_train.py) matched the
bundled files byte for byte with Python 3.14.10, Pillow 12.3.0, NumPy
2.5.5 and libwebp 1.6.0. Other encoders may produce different bytes.
From the repository root with those dependencies cached, run

```sh
family=libs/crowbar-theme/collection/tokyo-night
uv run --offline --no-project --with pillow==12.3.0 --with numpy==2.5.5 --python 3.14 \
  python "$family/source/local_train.py" target/tokyo-night/reproduction
diff -qr "$family/wallpapers" target/tokyo-night/reproduction
wc -c "$family/theme.json" "$family"/LICENSE-*.txt "$family"/wallpapers/*.webp
cargo test --locked --all-features -p crowbar-theme --test tokyo_night
```
