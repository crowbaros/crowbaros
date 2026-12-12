# crowbar-theme

Pure Rust theming library for CrowbarOS with zero GPUI or Wayland dependencies.

## What it provides

- **Built-in palettes** (`src/builtin.rs`): Nullkeel Dark, Nullkeel Light, Warm Paper, neutral Studio Mode, plus built-in dark palettes (`catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox-dark`) with exact `DESIGN.md` tokens.
- **WCAG 2.1 contrast helpers** (`src/color.rs`): RGB/HSL conversion, hex formatting/parsing, `relative_luminance`, `contrast_ratio`, and hue-preserving `ensure_contrast`.
- **Theme store** (`src/store/`): Built-in, system (`/usr/share/crowbaros/themes`), and user (`$XDG_CONFIG_HOME/crowbaros/themes`) discovery; atomic activation (`current-theme.json` + schema-1 `appearance.json` compatibility); and fast `(mtime, size)` change fingerprinting.
- **Saved appearance** (`src/preferences.rs`): The one definition of what `appearance.json` holds: the person's theme, wallpaper, Studio Mode, and reduced motion, with the built-in theme and background each choice stands for. A save decodes the file strictly. The programs that only show it read it leniently, and each names how its reading differs. [`tests/fixtures/saved-appearance/`](tests/fixtures/saved-appearance/README.md) records what every reader makes of a file.
- **Appearance identity** (`ThemeStore::load_identity`) pairs the active catalog ID and theme background with the built-in wallpaper choice or the revision and origin of the displayed pixels. Studio Mode neutralizes colors and keeps the catalog selection. The [shared cases](tests/fixtures/saved-appearance/README.md) cover two dark IDs, personal and bundled images, a retained image from a different theme and unmarked pixels.
- **Wallpaper** (`src/wallpaper.rs`) stores bounded RGBA pixels in `wallpaper.rgba`. The 32-byte header holds an eight-byte signature, two little-endian 32-bit dimensions and a fresh 16-byte revision. Catalog apply uses `CBWPBG02` and Viewer uses `CBWPPH02`. The reader accepts the original `CBWPRG01` as ambiguous. Removing the file restores the built-in selection.
- **Per-app config renderers** (`src/generators.rs`): `render_ghostty` (`crowbaros/ghostty.conf`), `render_foot_ini` (`foot/theme.ini`), `render_gtk_css` (`gtk-3.0/colors.css`, `gtk-4.0/colors.css`), and `render_gtk_settings`, which sets GTK 3's dark preference, `gtk-application-prefer-dark-theme`, in `gtk-3.0/settings.ini` and keeps the person's other GTK settings.

## Test

```sh
cargo test --locked
```

The optional `images` feature adds bounded raster decoding on the person side.
`extract` itself accepts RGBA pixels with no image dependency and derives
deterministic, contrast-tested palettes. Run
`cargo test --locked --features images` for both paths.
