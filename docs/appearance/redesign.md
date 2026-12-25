# Appearance, Wallpapers, and Theme Studio Redesign

[Appearance overview](README.md) · [Design system](../../DESIGN.md) · [Craft guide](../design-craft.md) · [Vision](../VISION.md#appearance) · [Tracker #1806](https://github.com/crowbaros/crowbaros/issues/1806)

This document defines the target architecture, product boundaries, removals,
and phased delivery plan for streamlining CrowbarOS's **Appearance** settings,
elevating **Wallpapers** to a first-class experience, and rebuilding **Theme
Studio** around a single unified theme library.

> **Room for implementation craft.** This plan intentionally fixes product
> boundaries, removals, invariants, and user-facing outcomes while leaving
> exact layout geometry, component structure, state internals, and visual
> polish to each implementing agent. Follow [DESIGN.md](../../DESIGN.md) and
> the [craft guide](../design-craft.md) to make every surface feel quiet,
> cohesive, responsive, and well-proportioned on both compact and large
> displays.

## Guiding principles

1. **Use the full window.** Drop arbitrary width and row caps on wide displays
   so browsing themes, browsing wallpapers, and editing in Theme Studio scale
   naturally to the available screen real estate while remaining usable on
   compact windows.
2. **One home for each job.**
   - **Studio Settings → Appearance** picks the active theme and controls
     desktop-wide visual preferences (*Style & Text*). **Customize** launches
     **Theme Studio** directly with the active theme open.
   - **Studio Settings → Wallpapers** is a dedicated top-level page for
     browsing, generating, and adjusting wallpapers across the whole system.
   - **Theme Studio** is the single place to create, import, edit, preview, and
     export themes.
3. **Themes are just themes.** Remove the divide between *Drafts* and *Themes*
   and between *My Themes* and *Built-in Themes*. Shipped themes are starting
   points that behave identically to themes a person creates or imports:
   selecting any theme opens it immediately, edits apply in place (shadowing
   the shipped bundle under `~/.config/crowbaros/themes/` with a quiet **Reset
   to original** action), and any theme can be deleted or hidden cleanly.
4. **Single-tone themes.** Every theme is explicitly **Dark** or **Light**
   (warm-paper themes classify under **Light**) so Dark/Light filtering is 1:1
   across Studio Settings, Theme Studio, Omarchy imports, and the Quick Theme
   Switcher. Theme Studio can still derive a companion theme on demand
   (**Create Light/Dark counterpart**).
5. **Instant, snappy interactions.** Selecting a theme, wallpaper, or desktop
   style in Studio Settings applies immediately without a two-minute staging
   timer or close-guard dialog, backed by a quiet single-step **Undo**.
   Browsing 50+ themes or wallpapers must feel instantaneous: cache small
   thumbnails on disk, decode in parallel off the UI thread, render palette
   cards immediately while artwork fades in, virtualize scrolling, and keep
   applies non-blocking.
6. **Quiet, restrained UI.** Follow [DESIGN.md](../../DESIGN.md) ("Quiet
   surface. Sharp mind.") and the [craft guide](../design-craft.md): avoid
   pill and button clutter, anchor each view with a single filled primary
   action, use quiet underlined tabs or flat segmented controls, and surface
   contrast warnings only when pairs actually fail.

## Removals and simplifications

The following mechanisms are removed rather than carried forward:

| Removed feature | Replacement / rationale |
| --- | --- |
| Nested `Customize ▾` drawer in Appearance | **Customize** launches Theme Studio directly with the active theme; global desktop preferences move to the **Style & Text** tab. |
| Per-theme overrides and "lock across themes" (accents, fonts, icons, cursors) | Theme colors/accents live in Theme Studio; fonts, style, density, icons, and cursors are simple desktop-wide choices with zero locks. |
| **Theme History** browser (`Ctrl+H`) | Quiet single-step **Undo** for active changes; full history can be revisited independently later. |
| **Profiles** (`Ctrl+P`) | Dropped alongside history; themes + desktop-wide preferences cover everyday switching. |
| Per-app color overrides (Editor / Foot / Ghostty) | All participating apps follow the active theme cleanly. |
| **Studio Mode** | Monochrome themes (such as Nullkeel Mono) cover neutral gray without a global mode overlay. |
| **High Contrast** toggle in Appearance | Covered by built-in **High Contrast Dark** and **High Contrast Light** themes; an OS-wide accessibility override waits for a dedicated Accessibility page. |
| `Drafts` tab, `Themes` vs. `Drafts` lifecycle, `My Themes` vs. `Built-in` split | Single flat Theme Library where every theme opens and edits directly in place. |
| **Warmer** suggestions and dead Themes gutter footer | Removed; workspace header holds clear contextual actions for the open theme. |
| 7-style seed-based **Procedural Art** generator | Replaced by inline **Generate with Agent (AI)** plus an instant offline **Solid / Subtle Gradient** option. |
| Top-bar **Review scenes** page (`+ New draft` / `Review scenes`) | Replaced by an integrated Live Preview and quiet inline contrast check inside Theme Studio; the exhaustive 17-app QA matrix remains CLI/dev-only under `--review-themes`. |
| Unbacked `Glass` / `Classic` styles, `Effects`, `Opacity`, missing-font pairs, and global font-weight overrides | Replaced by genuinely distinct visual presets (`Crowbar`, `Sharp`, `Soft`, `Minimal`), real installed/installable fonts, and concise collapsed fine-tuning. |

## Surface architecture

### Studio Settings → Appearance

Two top-level views inside Appearance using quiet underlined tabs across the
full window width:

- **Themes**:
  - Compact header for the active theme: preview, name, **Customize** (opens
    Theme Studio on the active theme), a quick strip of the active theme's
    wallpapers, and shortcuts to generate a wallpaper or jump to **Wallpapers**.
  - Quiet `All / Dark / Light` filter and search paired with a full-bleed,
    responsive, auto-fit grid of theme cards.
  - Clicking a theme or wallpaper applies it immediately and offers a quiet
    single-step **Undo**.
- **Style & Text**:
  - Full-width layout with a live desktop sample covering desktop-wide
    preferences with zero per-theme locks:
    - **Desktop Style**: visual choices for **Crowbar**, **Sharp**, **Soft**,
      and **Minimal**.
    - **Density**: **Compact**, **Comfortable**, and **Spacious** scaling
      spacing, bar height, and dock size together.
    - **Fine-tune** (collapsed by default): **Corners**, **Window borders**,
      and **Bar & Dock size**, plus the **Reduced motion** switch.
    - **Typography & Fonts**: **Text size** (`11–20 px`), dynamic discovery of
      all installed proportional and monospace/Nerd fonts rendered in their own
      typeface (with Manrope and IBM Plex Mono pinned as defaults), a built-in
      **one-click curated UI & Nerd Font installer** writing to
      `~/.local/share/fonts` (no root required) plus local font file import,
      and OS-wide propagation to CrowbarOS apps, Fontconfig, Foot, and Ghostty.
    - **Icons**: CrowbarOS native SVG treatment (`Outline`, `Solid`, `Duotone`)
      and **Folder tint**, plus an optional XDG **App Icon Pack** selector with
      a small curated set of one-click installable packs.
    - **Cursors**: visual `Outline`, `Solid`, and `Duotone` picker plus a
      visual `20–48 px` size strip.

### Studio Settings → Wallpapers

A dedicated top-level sidebar page directly below **Appearance**:

- **Creation right on screen**:
  - **Generate with Agent (AI)**: inline prompt bar with an optional *"Match
    current theme colors"* toggle and optional reference image, driven through
    Lever's image-generation capability.
  - **Solid / Subtle Gradient**: instant offline minimal option using the
    theme canvas color or a calm 2-stop gradient.
  - **Add image…** file picker and drag-and-drop import.
- **Unified full-bleed gallery**: browse and one-click select *any* wallpaper
  across all themes, AI-generated artwork, and personal images (`All`, `Current
  Theme`, `AI & Generated`, `My Images`, plus search), instant-apply with
  single-step Undo.
- **Wallpaper adjustments**: **Fit** (`Fill`, `Fit`, `Center`), **Dim /
  Brightness**, subtle **Tint to theme**, a simple **"Keep across theme
  changes"** toggle, and a **Create theme from wallpaper →** handoff to Theme
  Studio.

### Theme Studio

A full-window, three-region workspace built around a single unified Theme
Library:

- **Top bar**: `+ New Theme` (*From Image*, *Generate with Agent*, *Import*,
  *Blank*), `Import`, inline editable **Theme Name**, `Save` and `Revert` when
  edited, one filled primary **Apply** action (quietly indicating when already
  active), and a `⋯` menu (`Duplicate`, `Create Light/Dark counterpart`,
  `Export…`, `Reset to original`, `Delete`).
- **Left sidebar (collapsible)**: search, quiet `All / Dark / Light` filter,
  and a flat list of all themes with swatches and an active marker. Clicking
  any theme opens it immediately in the workspace.
- **Main workspace (responsive 2-column split on wide windows)**:
  - **Editor**: theme wallpaper strip (add, pick from any existing wallpaper,
    generate with Agent, or extract colors), quick palette mood and accent
    controls, and an **inline grouped color editor** (**Surfaces**, **Text**,
    **Accent & Focus**, **Status**, **Terminal 16**, **Syntax**) with OKLCH
    picker, eyedropper, and HEX/RGB/HSL/OKLCH inputs without modal sub-pages.
  - **Live Preview**: always visible on wide screens, switching between focused
    realistic views (**Desktop**, **Code & Terminal**, **Controls & Agent**),
    with an optional **"Preview on desktop"** switch and a quiet inline
    contrast notice that surfaces only when pairs fail (offering 1-click
    repair).
- **Omarchy Theme Marketplace import**: accepts a pasted
  `themes.omarchy.org/themes/<slug>` URL, a GitHub repository URL, or a theme
  slug and imports colors and wallpapers automatically, alongside an on-demand
  searchable **Omarchy Marketplace** browser inside Import (network fetch only
  when opened) and existing local `colors.toml`, Ghostty, Base16, and Base24
  file imports.

### Shell Quick Theme Switcher

Light alignment so the shell overlay matches Studio Settings and Theme Studio:
remove Studio Mode and High Contrast references, add Dark/Light filtering, and
point **Customize** directly to Theme Studio for the chosen theme.

## Phased delivery plan

Each phase is scoped to land cleanly in its own pull request and leave a
working, testable desktop. After **Phase 1** establishes the simplified model
and removals, **Phases 2, 3, 4, 5, and 7** can proceed in parallel.

| Phase | Scope | Needs | Issue |
| --- | --- | --- | --- |
| **Phase 1** | Foundation: simplified appearance model, single-tone themes, unified shadow/delete semantics, built-in High Contrast themes, removals, and vision/design-doc amendments | — | [#1807](https://github.com/crowbaros/crowbaros/issues/1807) |
| **Phase 2** | Studio Settings → Appearance (**Themes** tab): full-bleed responsive gallery, Dark/Light filter, instant apply + Undo, Customize → Theme Studio, snappy thumbnail pipeline | Phase 1 | [#1808](https://github.com/crowbaros/crowbaros/issues/1808) |
| **Phase 3** | Studio Settings → Appearance (**Style & Text** tab): simplified Style/Density, dynamic system font discovery + one-click curated font installer + OS-wide sync, native SVG icons + XDG App Icon Packs, simplified Cursors | Phase 1 | [#1809](https://github.com/crowbaros/crowbaros/issues/1809) |
| **Phase 4** | Studio Settings → **Wallpapers**: dedicated sidebar page, unified cross-theme gallery, inline Agent AI generation, instant Solid/Subtle Gradient (removing Procedural Art), Fit/Dim/Tint, simple pin, Theme Studio handoff | Phase 1 | [#1810](https://github.com/crowbaros/crowbaros/issues/1810) |
| **Phase 5** | **Theme Studio**: unified library (removing Drafts, Built-in split, Warmer, gutter footer, Procedural Art, and top-bar Review scenes), full-width 3-region editor + integrated Live Preview + quiet inline contrast check | Phase 1 | [#1811](https://github.com/crowbaros/crowbaros/issues/1811) |
| **Phase 6** | **Omarchy Theme Marketplace import**: paste `themes.omarchy.org` / GitHub URL / slug + on-demand searchable Marketplace browser inside Theme Studio Import | Phase 5 | [#1813](https://github.com/crowbaros/crowbaros/issues/1813) |
| **Phase 7** | **Quick Theme Switcher** alignment: Dark/Light filter | Phase 1 | [#1812](https://github.com/crowbaros/crowbaros/issues/1812) |

### Phase outcomes and acceptance boundaries

#### Phase 1 · Foundation, model simplification, and removals
- **Outcome**: `crowbar-theme`, `crowbar-actions`, and CLI/service contracts
  reflect the streamlined model cleanly so UI surfaces can be rebuilt without
  fighting legacy locks, multi-tone drafts, or removed modes.
- **Key boundaries**:
  - Remove Studio Mode, Theme History browser state/UI hooks (retaining clean
    single-step Undo), Profiles, per-app color overrides, per-theme locks, and
    Warmer suggestions.
  - Remove the High Contrast appearance toggle; ship built-in **High Contrast
    Dark** and **High Contrast Light** themes.
  - Normalize themes to explicit single-tone (`Dark` or `Light`, with Paper
    under `Light`).
  - Support unified in-place editing of shipped themes (transparent user shadow
    under `~/.config/crowbaros/themes/`, reset-to-original, and delete/hide).
  - Support instant-apply + single-step Undo semantics alongside existing
    recovery (`Super+Ctrl+Shift+R` / `crowbar appearance reset`).
  - Amend `DESIGN.md`, `docs/VISION.md`, and `docs/appearance/` to keep the
    plan of record in step.

- **As delivered**:
  - Nothing is carried over from appearances saved in an earlier format. The
    first save replaces them, and drafts and profiles are not read.
  - **Customize** already opens Theme Studio on the chosen theme, through
    `crowbar-theme-studio://<theme-id>`. A picture opens by its absolute path.
  - Undo covers the whole desktop: theme, wallpaper and preferences. A second
    Undo brings the change back, and a reset can be undone.
  - Saving a theme never changes the desktop. An applied theme that was
    edited since shows as changed until it is applied again.
  - The styles are already Crowbar, Sharp, Soft and Minimal, without effects
    or opacity.
  - The Quick Theme Switcher already lost its removed switches, so Phase 7
    adds the Dark/Light filter.

#### Phase 2 · Studio Settings → Appearance (Themes tab) & snappy gallery
- **Outcome**: Opening Appearance fills the window cleanly, lets a person
  filter Dark/Light and switch themes instantaneously without lag or a Save
  bar, shows a compact strip of the active theme's wallpapers with quick
  Generate / All wallpapers entry points, and launches Theme Studio from
  **Customize**.
- **Key boundaries**:
  - Full-bleed responsive grid with no `1056px` / `5×3` caps.
  - Instant apply on click with quiet single-step Undo.
  - Disk-cached small thumbnails, parallel background decode, instant
    palette-rendered cards while artwork loads, smooth virtualized scroll, and
    non-blocking apply.

- **As delivered**:
  - The strip holds as many wallpapers as fit and **Show all** opens the
    rest. A wallpaper that is not the theme's own comes first in it, and
    choosing one of the theme's returns the desktop to the theme.
  - **Generate wallpaper** opens the prompt on the Wallpapers page and **All
    wallpapers** its gallery. A picture of the person's own is added there.
  - A damaged saved appearance is reset from the page itself.
  - Ten quick choices write the first and the last. The window never shows an
    older one over a newer one.

#### Phase 3 · Studio Settings → Appearance (Style & Text tab) & Fonts/Icons
- **Outcome**: All desktop-wide visual choices live in one clean, live-previewed
  tab with zero per-theme locks, real system font discovery, one-click curated
  UI and Nerd Font installation, OS-wide font sync, and optional XDG App Icon
  Packs.
- **Key boundaries**:
  - Visual presets for Style (`Crowbar`, `Sharp`, `Soft`, `Minimal`), 3-way
    Density (`Compact`, `Comfortable`, `Spacious`), collapsed Fine-tune
    (`Corners`, `Window borders`, `Bar & Dock size`), and Reduced motion.
  - Replace hardcoded font enums with validated dynamic discovery of installed
    proportional and monospace/Nerd fonts; install curated fonts to
    `~/.local/share/fonts` without root; propagate to CrowbarOS apps,
    Fontconfig, Foot, and Ghostty.
  - Keep CrowbarOS's native SVG icon treatments (`Outline`, `Solid`, `Duotone`)
    and Folder tint; add XDG App Icon Pack selection with curated one-click
    packs; simplify Cursors to visual style + `20–48 px` size.
- **As delivered**:
  - The shadow, the font pairs and the font weights are gone from the model,
    the command line and the screen. Density sets the bar and the dock with
    what they reserve, and **Bar and dock size** sets both apart from it.
  - A font is any installed family, by name. GTK apps follow it too, through
    the portal and GSettings.
  - The curated fonts are Inter, Geist and IBM Plex Sans, and JetBrains Mono,
    Fira Code, Cascadia Mono, Maple Mono and Iosevka as Nerd Fonts. The icon
    packs are Papirus, Numix Circle and Tela. All of them can also be listed,
    installed and removed with `crowbar fonts` and `crowbar icon-packs`.
  - A variable font shows one weight in CrowbarOS's own apps, which draw no
    weight axis. The curated families have separate files for each weight.
  - An icon pack dresses other apps in the launcher, the dock and the window
    switcher. It is not set as the icon theme of GTK.

#### Phase 4 · First-class Wallpapers page
- **Outcome**: Wallpapers becomes a dedicated Studio Settings page right under
  Appearance where a person can browse every wallpaper on the machine (across
  all themes and personal folders), generate new wallpapers with the Agent
  right on screen, choose an instant Solid/Subtle Gradient, adjust Fit/Dim/Tint,
  and launch Theme Studio from any wallpaper.
- **Key boundaries**:
  - Remove the 7-style seed-based Procedural Art generator across Settings and
    Theme Studio.
  - Inline Agent AI generation uses Lever's image-generation capability with
    explicit Provider/Model disclosure and cancellation.
  - Instant apply with single-step Undo and a single simple *"Keep across theme
    changes"* toggle.

- **As delivered**:
  - The page opens with `--page wallpapers` or
    `crowbar-studio-settings://wallpapers`.
  - Own images are copies in `Pictures/Wallpapers` in the person's home, and
    generated ones are in `Generated` inside it. A picture that several themes
    share is listed once.
  - Appearance and Wallpapers share one queue of changes, one Undo and the
    small pictures, so a choice on one page is right on the other at once.
  - Fit, Dim and Tint hold for every wallpaper. The keep toggle also covers
    solid colors and gradients, which otherwise follow the theme.
  - A picture of another theme stays until the next theme is applied.
  - The terminal and the Agent have the same choices through
    [`wallpaper list`, `set`, `adjust`, `add` and `remove`](../../libs/crowbar-actions/README.md#wallpapers).
  - Packages can no longer hold a wallpaper recipe. The 35 shipped originals
    still draw at each display's own size.

#### Phase 5 · Theme Studio unified library and full-width workspace
- **Outcome**: Theme Studio opens directly into a calm, full-width,
  three-region workspace backed by one flat Theme Library where clicking any
  theme loads it immediately for in-place editing beside a realistic, tabbed
  Live Preview.
- **Key boundaries**:
  - Zero `Drafts` vs. `Themes` or `My Themes` vs. `Built-in` split; no bottom
    gutter bar; no `+ New draft` or top-bar `Review scenes` (`--review-themes`
    stays CLI/dev-only).
  - Follow `DESIGN.md` and `docs/design-craft.md` restraint: single primary
    **Apply** button, quiet tabs and controls, inline color editor (no separate
    modal page), and contrast notices that appear only when pairs fail.
  - Support opening directly on a requested theme or image (for Appearance's
    **Customize** and Wallpapers' **Create theme from wallpaper →**).

- **As delivered**:
  - Theme Studio opens on the theme the desktop shows. There is no start page.
  - Unsaved work stays with its theme when a person opens another one. Only
    closing the window asks, and it names every theme with unsaved work.
  - Undo covers the name, wallpapers, palette and colors, and reaches past a
    save. **Revert** is a step of its own that can be undone.
  - A finished theme has no mood until a person chooses one. A mood, a tone,
    an accent or a picture's colors replaces the whole palette.
  - The desktop changes only through **Apply** or while **Preview on desktop**
    is on.
  - **Import** is a page with one tab for each source, so the marketplace of
    Phase 6 can be another tab. It installs a theme folder too.

#### Phase 6 · Omarchy Theme Marketplace import
- **Outcome**: Importing an Omarchy theme works effortlessly whether the person
  pastes a `themes.omarchy.org/themes/<slug>` link, pastes a GitHub URL, types
  a slug, or browses and searches the Omarchy Marketplace right inside Theme
  Studio's Import flow.
- **Key boundaries**:
  - Marketplace catalog network requests occur strictly on demand when the
    person opens the Marketplace view (respecting CrowbarOS's offline/privacy
    rules).
  - Imported themes land directly in the unified Theme Library with colors,
    wallpapers, credits, and license metadata intact.
  - Preserve existing local `colors.toml`, Ghostty, Base16, and Base24 imports.

- **As delivered**:
  - Import has three tabs, **File**, **Link** and **Marketplace**, and opens on
    the one used last. Only the last one loads the list.
  - A theme from a link or the marketplace is saved into the library at once,
    under a free name. A file still opens unsaved.
  - The published catalog is used, never the site's pages, and a theme is read
    at the commit the marketplace validated. Its colors stand in for a
    repository without a readable `colors.toml`.
  - Wallpapers over 25 MB together wait for a click.
  - The credits hold the repository, the commit and the license. A credit may
    therefore name a public GitHub project.
  - `crowbar theme marketplace` searches the same list, for the terminal and the
    Agent, and `theme create --import omarchy` takes the same links and names.

#### Phase 7 · Quick Theme Switcher alignment
- **Outcome**: The shell's bottom-edge Quick Theme Switcher reflects the same
  Dark/Light filtering, removed switches, cross-theme wallpaper state, and
  **Customize → Theme Studio** handoff without regressions.
- **As delivered**: the tone sits beside search and combines with **Favorites**
  and **Recent** from the menu. On a small desktop it joins them there. A
  preview, its wallpaper and **Keep** are one change to the desktop and one
  **Undo**.

## Verification

Every implementation PR verifies its own changes following [AGENTS.md](../../AGENTS.md):
- Targeted unit and property/invariant tests (`cargo test` on affected crates
  and callers, plus `python3 .github/workflows/verify.py -p <package>` where
  Kani harnesses apply).
- Visual and interactive checks against [DESIGN.md](../../DESIGN.md) and the
  [craft guide](../design-craft.md) on both standard and wide windows, checking
  focus separation, keyboard paths, responsiveness/snappiness, and absence of
  visual clutter.
