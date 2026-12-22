CROWBAROS — BRAND KIT 1.0
Created 13 November 2026

START HERE
  CrowbarOS-brand-overview.png — one-page visual overview

All fonts, images and tokens are local. Nothing in this kit installs or
changes a desktop configuration. For what CrowbarOS is, use ../../VISION.md;
for how the identity is applied in native interfaces, use ../../../DESIGN.md.

IDENTITY
  Name: CrowbarOS (one word, capital C, O and S)
  Brand line: Quiet surface. Sharp mind.
  Descriptor: A community-built Linux desktop.
  Void #080D12 / Abyss #17212B / Ice #49D7E8 / Steel #6D8191 / Frost #D8E5EC
  Original colors: Nullkeel. Original crow concept: Rookslash.

LOGOS
  18 true SVG masters with outlined lettering; 31 PNG exports.
  Four colorways: primary (Ice + Frost), dark (Void), frost, ice.
  Horizontal, stacked, mark-only and wordmark-only in each colorway.
  Extra micro mark and app icon. PNG icon sizes: 16–1024 pixels.
  Standard logo PNGs have alpha; app icons have a rounded Void ground.
  Use the dark version on light grounds. Do not use Frost on white.
  Clear space: at least one-quarter of visible symbol height.
  Minimums: horizontal 160 px; stacked 140 px; standard mark 24 px.
  Use the supplied micro mark at 16–23 px.

MASCOT
  mascot/crow-master.png — native 1024 × 1536 RGBA.
  Full engraved crow, right-facing, one cyan wing feather, slate perch.
  Transparency checked on dark and light grounds.

WALLPAPERS
  Signal Feather — 1672 × 941 PNG, native generated raster.
  Nightwatch — 1672 × 941 PNG, native generated raster.
  Signal Feather Mobile — 941 × 1672 PNG, native generated raster.
  Quiet Signal — 3840 × 2160 PNG plus scalable SVG.
  Quiet Signal Ultrawide — 3440 × 1440 PNG plus scalable SVG.
  CrowbarOS Signature — 3840 × 2160 PNG plus scalable SVG.
  Vector wallpaper exports are rendered directly at the listed dimensions.
  Raster originals are not upscaled. Use fit/contain if a display crop removes
  the crow or its perch. Native sizes are recorded in asset-manifest.json.

EXTRAS
  social/ — 1200 × 630 share card and 1500 × 500 profile header.
  fonts/ — unmodified open-source fonts, OFL texts and source URLs.
  tokens/ — CSS, JSON and calculated contrast checks.
  source/ — exact prompts, source artwork provenance, render scripts and checks.

REBUILD
  build_identity.py uses Python 3 + fontTools (temporary import path can be
  adapted). Run it first.
  render_assets.cjs uses Sharp to export the logo and wallpaper PNGs.
  render_layouts.cjs renders the overview and social layouts with Playwright
  and local Chromium.
  Runtime paths reflect the authoring workstation; adjust them for another
  machine. Shipped assets need no build dependencies.

PROVENANCE AND RIGHTS
  Four new raster assets were created with the built-in image generator using
  the approved cyan-crow study as reference. Exact prompts are preserved in
  source/image-prompts.json. SVGs and UI/layouts are editable native artwork.
  The PNG mascot is raster art; it is not an editable vector illustration.
  Fonts retain their included OFL licenses. No blanket artwork license is
  assigned here; the project owner can select the distribution policy.
  No trademark clearance, domain purchase or OS release is implied.
