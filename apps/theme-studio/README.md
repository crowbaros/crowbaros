# Theme Studio

Theme Studio creates a desktop palette from an image, or applies an installed
theme. The shell's palette button opens the Quick Theme Switcher for everyday
changes and background cycling.

Start with **Choose image…** (Ctrl+O) to open Files. Pick an accent from
the picture and choose **Dark** or **Light** (Ctrl+L). The sample desktop
shows the selected wallpaper and the draft palette. **Change image…**
replaces that picture and extracts a new palette. **Add image…**
(Ctrl+Shift+O) keeps the palette and adds a wallpaper, up to 16. Select
a thumbnail to make it the first wallpaper. Scroll the row or use Tab
to reach more pictures. Removing a picture keeps the palette.

Give the theme an unused name and choose **Save & apply** (Ctrl+S).
Theme Studio checks the source files again before saving. If one has
changed, choose it again. Canceling the picker or choosing an unreadable
image leaves the draft intact.

![A dark draft with Rain delay selected from six wallpapers](docs/assets/create.webp)

Use Up, Down, Home and End in **Installed themes** to browse. Enter or
a click applies a theme. Ctrl+R refreshes the list. The × next to a
personal theme opens a confirmation with Cancel focused. Deleting the
active theme restores the system design with the same ID, or Nullkeel
Dark if no such design exists. Its wallpaper replaces the removed theme's
pixels.

Tab and Shift+Tab move through controls. Enter or Space activates a
button. Closing an unsaved draft with Ctrl+Q or the window controls
offers **Keep editing** or **Discard & close**. Escape keeps the draft.

PNG, JPEG, WebP, GIF (first frame), BMP, and TIFF are supported. Decoding rejects
special files, files over 64 MiB, and images over 40 megapixels; wallpapers are
normalized to at most 4,194,304 pixels. Transparent pixels do not vote for
colors. Extraction uses deterministic, alpha-weighted dominant colors. Text,
muted text, and accent/status foregrounds reach 4.5:1 on the generated
surfaces, and focus/lines reach 3:1. Existing named palettes keep their colors.

The desktop preview applies the current Studio Mode and high contrast
settings. **Contrast adjusted** means a label or edge needed a readability
repair. The swatches keep the design's colors. Changing a switch in
Studio Settings updates the preview without editing your draft. **Review
scenes** measures the original palette even while an access preference
changes the controls around it.

![The original dark swatches keep their colors beside a light preview in high contrast.](docs/assets/contrast-preview.webp)

Bundles live in `/usr/share/crowbaros/themes/` or
`$XDG_CONFIG_HOME/crowbaros/themes/<slug>/` (default `~/.config`). Applying
commits the palette, background and bounded wallpaper pixels as one
[saved revision](../../libs/crowbar-theme/README.md#saved-revisions). The
store then writes colors for Foot, Ghostty and GTK, along with GTK 3's
dark preference. Existing Foot and GTK entry configurations are
preserved. New ones include the generated theme files. Apps with existing
custom configurations can include `foot/theme.ini` or import `colors.css`.
If an app needs attention, the window and the command report the saved
choice and name the app. Run [`crowbar appearance sync`](../../libs/crowbar-actions/README.md#retrying-application-settings)
to repair settings without repeating the edit.

The window and the headless commands apply a theme and cycle its background
through `crowbar_actions::appearance::apply_theme` and `cycle_background`,
the functions Base's launcher calls for the shell's theme switcher.
Theme Studio hands them the directories of its own theme store, so they write
where it lists and saves.

Save and Delete share the [appearance lock](../../libs/crowbar-actions/README.md#concurrent-edits).
The editor and `--extract` check every copied
image before adding the design. The editor also applies it. The command
leaves the active choice alone. If a different choice wins during
conversion, review it before trying again.

## Review scenes

Choose **Review scenes** in the toolbar. **Previous theme** and **Next theme**
or Left and Right cycle through the embedded palettes and Studio Mode. After
extracting colors the review opens on **Current draft**, which supplies its
palette and tone. The name, image and paths stay out of the review. Page
Up, Page Down, Home and End move through the samples. Escape or **Back to
editor** returns to the draft. Browsing never saves or applies a theme.

High contrast uses each sample’s light or dark tone. With Studio Mode
also on, all samples stay dark with neutral accents. The contrast report
always measures the original colors.

The [fixed scenes](../../libs/crowbar-theme/src/review/scenes.rs) use the same
harbor survey for documents, code, terminal output, notifications and an
Agent thread. All the sample controls are illustrations. A dashed outline
marks keyboard focus. A tinted row with a solid outline and a **Selected**
label shows selection. The terminal pairs each numbered slot with a swatch
and text in that ink. The browser, document and video samples keep their
own light and dark content across palettes. The shell samples illustrate
common states with the same palette and type as the other cards. Check the
live bar, dock and launcher separately when reviewing their layout.

### Automated checks

From the repository root, with [GPUI prepared](../../third_party/gpui/patches/README.md),
run the tests and print the report without opening a window.

```sh
cargo test --locked --all-features -p crowbar-theme -p crowbaros-theme-studio
cargo run --locked --no-default-features -p crowbaros-theme-studio -- --review-themes
```

The report reads the embedded colors without opening the person's theme
store. It lists pairs below 4.5:1 for text and 3:1 for focus indicators and
meaningful edges. It measures the native selection tint after compositing,
the terminal selection and all 16 ANSI inks, Editor syntax, status colors
and labels on filled controls. Foot, Ghostty and the review use the same
selection ink. If normal text falls below 4.5:1 on the line color, the
terminal adjusts its lightness for that selection only. Each role counts separately. For example, a
control edge and a terminal selection may use the same colors. The report
compares unrounded ratios and rounds down to three decimals for display.

The notification samples use 90% opacity over white and black. Full effects
show the midpoint between the surface and elevated colors. Reduced motion
shows the end immediately. Missing blur makes the surface opaque. Reduced
effects do both. High contrast uses opaque black and white. An outline keeps
each card visible against a matching backdrop. These are static
reference cases for review. They do not exercise compositor rendering,
change accessibility preferences or draw a trusted ask.

A successful command means the report was produced. The
[expected output](tests/fixtures/review.txt) records all 836 passing pairs
for ten embedded choices and Studio Mode. The [collection tests](../../docs/appearance/collection.md#readability)
cover the 38 installed v2 variants. Human review remains open.

### Requested captures

Follow the [checks policy](../../AGENTS.md#checks) and [lab guide](../../lab/void/README.md).
Capture only when asked. Use a clean lab account, the bundled fonts and a
fresh Theme Studio window with no draft. Record the tested revision, its
`main` base, the output scale and the actual client size. Use these targets
for each embedded palette and Studio Mode.

| Layout | Client size in logical pixels | Output scale | Inspect |
| --- | --- | --- | --- |
| Narrow | 820 × 660 | 1× | Long names wrap, state labels remain visible and the toolbar stays reachable |
| High DPI | 1000 × 850 | 2× | Glyphs, dashed focus, control edges and ANSI labels remain sharp at native resolution |
| Ultrawide | 2560 × 1080 | 1× | Window groups, light and dark content and the last column stay aligned and unclipped |

1. Open **Review scenes**, press Home and move the pointer clear of the
   controls. Use Tab to inspect keyboard focus on the toolbar. Keep the
   same control focused for matching shots.
2. With the window uncovered, press [Print](../shell/README.md#screenshots)
   and select only Theme Studio. Save the original PNG at output resolution.
   Dismiss the screenshot preview. Repeat after each Page Down through the
   fallback samples and the last contrast finding. Press Right, then Home,
   and repeat for the next palette.
3. Inspect each image for clipping, unreadable selections or statuses and
   missing focus cues. Keep the images and report in a new dated record,
   using names such as `nullkeel-light-narrow-01.png`. Separate measured
   findings from visual observations. List skipped variants, layouts and
   live desktop checks explicitly. Leave earlier evidence intact.

## Build and run on Void

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
cargo test --locked --manifest-path apps/theme-studio/Cargo.toml
base/void_base.py build --lab-account
lab/void/desktop_check.py
lab/void/compositor_check.py
```

Base builds the app in its Void build root and installs
`com.crowbaros.ThemeStudio.desktop`. Launch **Theme Studio** from the desktop
launcher or the options menu in the shell's theme switcher. The graphical
checks record native screenshots and logs. See [the lab guide](../../lab/void/README.md).

## Headless commands

```sh
crowbaros-theme-studio --review-themes
crowbaros-theme-studio --list-themes
crowbaros-theme-studio --apply-theme nord
crowbaros-theme-studio --apply-theme nord short-day.webp
crowbaros-theme-studio --cycle-background
crowbaros-theme-studio --extract /path/to/image.png 'Ocean' dark /path/to/second.png
crowbaros-theme-studio --apply-theme ocean
```

`--extract` saves without applying. Every command returns nonzero on failure.
A build with `--no-default-features` supports the same commands without GPUI.
Image decoding and persistence run as the person. The shell receives bounded
pixels and palette metadata through Base's launcher service and never opens
a personal background path.
