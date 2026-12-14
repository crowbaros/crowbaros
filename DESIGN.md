---
name: CrowbarOS
description: Quiet surface. Sharp mind. — the approved identity extended into native Studio Settings.
colors:
  void: "#080D12"
  abyss: "#17212B"
  ice: "#49D7E8"
  steel: "#6D8191"
  frost: "#D8E5EC"
  secondary-text: "#A8BAC7"
  dark-line: "#667781"
  dark-focus: "#79EAFA"
  light-canvas: "#F4F7F9"
  light-surface: "#EAF0F3"
  light-secondary-text: "#3E515D"
  light-line: "#748695"
  light-accent: "#086A78"
  light-on-accent: "#FFFFFF"
  light-focus: "#003C48"
  paper-canvas: "#F7F2E8"
  paper-surface: "#EAE3D7"
  paper-text: "#211F1C"
  paper-secondary-text: "#585246"
  paper-line: "#8C8071"
  paper-accent: "#476765"
  paper-on-accent: "#FCF9F2"
  paper-focus: "#243934"
  studio-background: "#111111"
  studio-surface: "#212121"
  studio-text: "#E5E5E5"
  studio-secondary-text: "#B8B8B8"
  studio-line: "#767676"
typography:
  title:
    fontFamily: "Manrope"
    fontSize: "28px"
    fontWeight: 700
  section:
    fontFamily: "Manrope"
    fontSize: "14px"
    fontWeight: 600
  body:
    fontFamily: "Manrope"
    fontSize: "13px"
    fontWeight: 400
  label:
    fontFamily: "Manrope"
    fontSize: "13px"
    fontWeight: 600
  supporting:
    fontFamily: "Manrope"
    fontSize: "12px"
    fontWeight: 400
  technical:
    fontFamily: "IBM Plex Mono"
    fontSize: "11px"
    fontWeight: 400
  selection-label:
    fontFamily: "Manrope"
    fontSize: "10px"
    fontWeight: 600
rounded:
  control: "10px"
  theme-card: "10px"
  theme-preview: "5px"
  circle: "50%"
spacing:
  space-4: "4px"
  space-8: "8px"
  space-12: "12px"
  space-16: "16px"
  space-20: "20px"
  space-24: "24px"
components:
  button-primary:
    backgroundColor: "{colors.ice}"
    textColor: "{colors.void}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "0 16px"
    height: "40px"
  button-secondary:
    backgroundColor: "{colors.abyss}"
    textColor: "{colors.frost}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "0 16px"
    height: "40px"
  navigation-selected:
    backgroundColor: "{colors.ice}"
    textColor: "{colors.void}"
    typography: "{typography.label}"
    rounded: "{rounded.control}"
    padding: "0 16px"
    height: "40px"
  theme-card:
    backgroundColor: "{colors.abyss}"
    textColor: "{colors.frost}"
    typography: "{typography.label}"
    rounded: "{rounded.theme-card}"
    padding: "8px"
  toggle-row:
    backgroundColor: "{colors.void}"
    textColor: "{colors.frost}"
    typography: "{typography.section}"
    rounded: "{rounded.control}"
    padding: "8px 12px"
  switch-off:
    backgroundColor: "{colors.dark-line}"
    padding: "0 3px"
    width: "44px"
    height: "26px"
  switch-on:
    backgroundColor: "{colors.ice}"
    padding: "0 3px"
    width: "44px"
    height: "26px"
  save-footer:
    backgroundColor: "{colors.void}"
    textColor: "{colors.secondary-text}"
    typography: "{typography.supporting}"
    padding: "16px 24px"
  inline-error:
    backgroundColor: "{colors.void}"
    textColor: "{colors.frost}"
    typography: "{typography.supporting}"
    padding: "12px 24px"
  window-titlebar:
    backgroundColor: "#181D22"
    textColor: "#E5E5E5"
    padding: "0 10px"
    height: "30px"
  window-control:
    textColor: "#E5E5E5"
    rounded: "0px"
    width: "20px"
    height: "20px"
---

# Design System: CrowbarOS

## Overview

**Creative North Star: "Quiet surface. Sharp mind."**

CrowbarOS keeps the approved Nullkeel blue-black field, controlled Ice signal, Rookslash crow and proportional Manrope interface. Engraved artwork supplies the identity's organic detail; functional controls remain quiet, precise and readable. This is an extension of that established world, not a replacement identity.

This root record combines shared brand commitments with the implemented Studio Settings surface: a native Linux desktop application built in Rust/GPUI on Wayland. The frontmatter's type, spacing and component values describe that native surface. The [brand-kit design system](docs/branding/crowbaros-brand-kit/DESIGN.md) remains authoritative for logo geometry, artwork, desktop concept compositions and the HTML review viewer. The archived [blueprint design system](docs/archive/fedora-blueprint/crowbaros-page/DESIGN.md) records the retired reading page. Their larger type scales, shadows and layout rules remain scoped to those surfaces.

Sources are [the canonical brand tokens](docs/branding/crowbaros-brand-kit/tokens/crowbaros.tokens.json), [native palette mapping](apps/studio-settings/src/theme.rs), [native controls](apps/studio-settings/src/main.rs), [product commitments](PRODUCT.md) and the [surface brief](.impeccable/surfaces/apps-studio-settings-src-main-rs.md). The first-build captures in [.impeccable/review/studio-settings](.impeccable/review/studio-settings/) establish the four appearance variants, compact layout, About, close protection and error placement. Current source includes the subsequent focus, native-title and error-copy corrections; those captures predate them. This document records implementation, not a final build or validation verdict. Follow the [finish review](.impeccable/review/studio-settings/finish-review.md) for that evidence.

Under the [vision](docs/archive/substrate-vision/VISION.md), this system has a wider job than one settings app. The shell draws every Tool's interface from these tokens and components, so they are the parts all Tool surfaces are made from. Base owns trusted system surfaces (asks, the confirm gesture, previews and the powerbox). A theme cannot style them and a Tool must never imitate them. The ask card is designed, under [Trusted surfaces](#trusted-surfaces); previews and the powerbox are not yet. [PRODUCT.md](PRODUCT.md) lists the constraints.

**Key Characteristics:**

- Quiet opaque surfaces with a controlled signal for selection and action.
- Manrope for human-facing controls; IBM Plex Mono for technical data.
- Dark, Light and Warm Paper choices with a neutral Studio override.
- Familiar native window structure, explicit settings state and visible recovery.

## Appearance direction

The [Appearance design plan](docs/appearance/design.md) extends Nullkeel
into a collection of themes and independent styles. [Studio Settings](apps/studio-settings/README.md#appearance)
offers the full installed catalog, including the six [Nullkeel choices](docs/appearance/nullkeel.md),
alongside personal designs. Preserve the default identity, contrast,
focus and selection cues as the catalog grows. The [trusted surfaces](#trusted-surfaces) keep their own appearance.

## Colors

The five Nullkeel brand colors retain their established names and values. Supporting colors are functional palette roles, not new brand swatches. Frontmatter owns their exact values; the table maps the native palette fields to those tokens.

### Primary

**Ice** marks selected navigation, enabled primary actions and active switches on Dark. It pairs with **Void** on filled controls. Light and Warm Paper use darker teal fills and pale labels. Each has a separate focus ink for outlines, meter fills and code. Studio resolves both accent and focus to **Studio Text**, and uses **Studio Background** for text on the accent.

### Neutral

**Void** and **Abyss** separate the Dark content plane from chrome and controls. **Frost** and **Secondary Text** supply readable text. **Steel** remains an approved decorative brand color; native Studio Settings does not use it for text. The Light and Paper palettes retain distinct cool and warm grounds. Studio keeps window chrome and schematic previews gray. Muted status hues and terminal inks preserve error, success and diff cues. Nullkeel Mono uses grayscale for every role.

| Native field | Dark | Light | Warm Paper | Studio override |
| --- | --- | --- | --- | --- |
| canvas | void | light-canvas | paper-canvas | studio-background |
| surface | abyss | light-surface | paper-surface | studio-surface |
| text | frost | void | paper-text | studio-text |
| muted | secondary-text | light-secondary-text | paper-secondary-text | studio-secondary-text |
| line | dark-line | light-line | paper-line | studio-line |
| accent | ice | light-accent | paper-accent | studio-text |
| on_accent | void | light-on-accent | paper-on-accent | studio-background |
| focus | dark-focus | light-focus | paper-focus | studio-text |

**The Signal Rule.** Reserve Ice and its pale-surface counterparts for purposeful selection and action. Keep Steel decorative and use the palette's readable muted role for supporting text.

**The Choice Rule.** Preserve Dark, Light and Warm Paper as separate choices. Studio neutralizes the current window while retaining the underlying appearance choice.

The sidecar's tonal ramps are generated swatch illustrations, not additional application tokens or approved contrast pairings. Native colors come from the selected design or the neutral Studio Mode palette.

## Typography

**Interface:** Manrope Regular, Semibold and Bold, bundled as local static fonts. **Technical text:** bundled IBM Plex Mono Regular. The native application loads these fonts directly through GPUI. Browser-side component samples name the same families with generic fallbacks; they illustrate native styling, not a web implementation.

The native hierarchy uses the title role for page headings, section for setting names, label for buttons/navigation/theme names, body for introductory and About copy, and supporting for explanations and status. The small technical role is confined to About's stack line. Appearance uses a 21px bold heading for the current choice. The second line of each theme card uses 11px type, and a selected wallpaper adds a 10px selection label. About also uses a regular-weight section-sized introduction. The source does not author a tracking or line-height scale, so neither is invented here.

**The Human Type Rule.** Use Manrope for the interface and IBM Plex Mono for technical information. Use the supplied outlined logo master when a wordmark is required; typed UI text is not a substitute for that asset.

## Layout

Studio Settings opens at 980 × 720 logical pixels and has an 800 × 640 minimum. Fulcrum’s 30px titlebar sits above a sidebar (176px) and flexible content column. The sidebar uses 16px padding; the content uses 24px padding. Three equal columns hold six themes or three wallpaper choices per page with 8px gaps. Appearance uses 12px between groups. These are observed native measurements, not a universal desktop-window template.

The content scrolls vertically as space tightens. The titlebar, sidebar and footer remain outside that scrolling plane; the error band sits immediately above the footer when needed. The app retains its desktop composition at minimum size rather than shrinking the type or adopting a mobile navigation model. No web breakpoint or iOS/Android layout is implied.

**The Stable Actions Rule.** Keep the status and save/recovery actions reachable while the settings content scrolls.

## Elevation & Depth

The native surface authors no shadows, blur, translucent layers or entrance animation. Canvas/surface contrast and quiet one-pixel dividers establish depth. Two-pixel control borders communicate interactive state. Native window framing belongs to the compositor; the rounded, shadowed windows in the brand studies do not establish an app-authored frame here.

Enabled buttons, chips and choice cards underline their labels on hover and keep their fills, borders and text opaque. Setting rows switch to the surface color. Disabled buttons use 50% opacity. The Settings page itself does not animate. A settled wallpaper change in the shell uses a 240 ms fade when motion is enabled. Text and surfaces take the new palette together. Fulcrum has no window animations. The separate viewer's existing shadows and reduced-motion-aware entrance remain governed by its own design record.

## Shapes

Native controls use the established gently rounded control shape. Theme and wallpaper cards use the theme-card radius, with an inset preview at the theme-preview radius. Setting rows share the control radius, with their unfocused border matching the canvas. Switch tracks are fully rounded pills (44 × 26px) with a circular thumb (20px) and horizontal inset (3px). Small schematic rectangles inside theme previews are drawings of UI, not a separate card or icon system.

**The State Separation Rule.** Distinguish focus from selection. Native buttons and theme cards use a dashed focused border; primary buttons use on-accent contrast for that border. A selected theme retains its solid border and “Selected” label when unfocused. Toggle rows use a solid focus border independent of their On/Off state.

## Components

### Buttons and navigation

Buttons are compact and direct: 40px high, with 16px horizontal padding, the control radius, a two-pixel border and semibold label type. Primary uses accent/on-accent; secondary uses surface/text with the line border. Focus uses the State Separation Rule. Enabled hover and disabled opacity are recorded under Elevation & Depth.

Appearance and About reuse these controls in the sidebar; the active destination uses the primary fill. Native tab focus follows visible controls. Native focus/accessibility semantics are not inferred from the HTML examples in the sidecar.

### Window titlebar and controls

Fulcrum draws the same 30px titlebar over floating, snapped and maximized windows, including the popped-out Agent’s surface. Fullscreen hides the bar. A 16px app icon sits at the left. The right end holds Minimize, Maximize, Tile and Close. Tile becomes Restore when the window is snapped or maximized. The controls are 20px squares, spaced 8px apart, with 10px at each end of the bar. The icons have no button fill until hover. Close hovers red. On exceptionally narrow windows the rightmost controls take priority.

The titlebar follows the desktop canvas, including a live theme trial. Its built-in symbols and controls switch between light and dark ink. Studio Mode uses a neutral surface. The 2px frame carries the theme’s focus color. The titlebar colors in the token list describe the default desktop.

![Studio Settings titlebars in One Light, Ember and Studio Mode, from top to bottom](compositor/docs/assets/titlebars.png)

Drag the bar to move the window or double-click to toggle maximize. The resize cursor follows the edges and corners of a floating window and the divider between snapped windows. A drag on that divider adjusts both tiles. If the visible apps’ size limits conflict, the divider keeps enough space for both titlebars where possible. A tile moved to another workspace joins the split there. The dock restores minimized windows.

App toolbars keep their commands and navigation beneath the bar. On a desktop that requests client decorations, `crowbar_ui::titlebar` supplies a fallback with keyboard-accessible controls.

### Minimized window cues in the bar and dock

The 24px bar stays quiet and carries no window taskbar; the dock is the primary surface for restoring minimized windows:

- **Bar workspace chips:** A numbered workspace whose windows are all minimized replaces its filled occupied dot with a 3px hollow ring and muted workspace number, while retaining the accent attention cue if any window on that workspace wants attention.
- **Bar Agent thread chips:** A thread chip's right-click window menu reflects each window's minimized state and offers Minimize or Restore alongside Bring here and Send back.
- **Dock app icons:** When every window of an app is minimized, its dock icon replaces the filled running dot with a 4px hollow ring (preserving attention styling). Clicking the icon cycles visible windows first and restores a minimized window when none is visible; clicking an already-focused window never minimizes it. Right-clicking lists each window (title, workspace when not current, and minimized state) with a subtle Minimize action on visible rows.
- **Dock minimized shelf:** Inside the dock pill, to the right of a 1px vertical `line` divider (omitted entirely when no windows are minimized), every minimized window across all workspaces appears in minimize order — including multi-window apps, windows without a `.desktop` entry (generic window icon), and thread windows on person workspaces (Agent mark). Each shelf item renders at ~65% opacity with a hollow dot underneath and a `"<Title> · Workspace N"` (or thread title) hover tooltip; left-click restores and right-click offers Close. Past five minimized windows, extras collapse into a `+N` pill opening a popover to restore or close the remaining windows.

### Theme choices

The shell centers the Quick Theme Switcher over the current work. Its two horizontal rows show up to three themes and three wallpapers at a time. A dashed outline follows focus. The Saved and Preview labels identify the saved design and the live trial. Comparing theme defaults changes only the cards.

A 196 × 116px desktop preview shared with the switcher uses the selected wallpaper, two sample windows, a bar and a dock. The samples use the draft palette and contain no personal content. Place the design name, active theme, variant and unsaved state beside the preview. Keep Inspect, Reset theme and Theme Studio together. Inspect expands the sources and locks in place. Search sits beside the Themes heading. An empty result keeps the preview, wallpapers and Clear search available.

The [accent inspector](apps/studio-settings/README.md#personal-accents) names each swatch and underlines the selected name. Keyboard focus has a dashed border. Show the displayed hex color and its source together. Keep the local choice visible under a lock. When a contrast adjustment changes the fill, show the requested color as well. Studio Mode hides the color dots and keeps their names.

A 59px theme card pairs a 40 × 36px schematic in the design's colors with its name and source. Each wallpaper card shows a 57px-high crop and the picture's name. The active and previewed choices remain identifiable by name. Duplicate names include the source and catalog ID in the accessible label and heading.

Selection adds the focus-colored border and “Selected” text. Keyboard focus changes the border to dashed. Tab moves focus without changing the draft. The focused group scrolls into view above the footer. Choosing a card previews the design in Settings. Paging and filtering leave the selection alone. Studio Mode makes the schematics gray and replaces wallpaper images with a neutral canvas while keeping the underlying choices labeled.

[Appearance history](apps/studio-settings/README.md#appearance-history) places the current and selected revisions side by side. Show a sample desktop in each palette with the theme, time, source and picture status. Keep personal windows and photos out of both samples. A dashed outline marks keyboard focus on the comparison. Confirm removal and restore in place. Start on **Cancel** whenever the action would permanently remove an entry.

### Setting rows and switches

Each setting row combines a semibold setting name, supporting explanation, explicit On/Off text and a pill switch. The entire row is the interactive control, with 8px vertical and 12px horizontal padding and 20px gaps. Off uses line/text for track/thumb; On uses accent/on-accent. On moves the thumb to the end without authored interpolation. Studio Mode neutralizes the window immediately. Studio Mode does not calibrate a display.

The **Reduced motion preference** row says “Skip the fade when switching wallpapers.” This switch is on by default. Saving it takes effect on the desktop. A line below the switches explains that some applications need to reopen to use new colors.

### Status, errors and close protection

The footer uses supporting text and a top divider, with 24px horizontal and 16px vertical padding. It distinguishes preview, saving and saved states beside Undo and Save changes. Saving disables the actions that would conflict with the in-flight operation. Undo discards the preview and reveals the latest saved choices.

Errors appear in a separate band above the footer, using the current text and line colors rather than an invented error palette. The source's write-permission message names the settings directory, asks the user to restore write permission, and directs them to Save changes again. The text column wraps within the available width while Reload saved retains its width; the error band does not shrink into the footer. The draft remains available. Reload saved re-reads storage and discards the current preview; it does not repair permissions.

Unsaved close replaces the footer actions with Keep editing and Discard & close, preserving the surrounding context. The prompt focuses Keep editing; Escape cancels the close confirmation. No modal overlay is introduced. The theme gallery uses the shared text input for search.

### Identity and artwork

The Rookslash vector masters, engraved crow, palette and font commitments remain unchanged. The gallery pairs schematic color previews with thumbnails of the actual wallpapers. Any later placement of the logo or crow follows the [brand-kit geometry, clear-space and artwork rules](docs/branding/crowbaros-brand-kit/DESIGN.md). The detailed crow remains brand artwork, never a functional assistant or notification icon.

## Trusted surfaces

### The ask card

Fulcrum draws the ask card itself, on the CPU, from root-owned system fonts. Its words are fixed; [#707](https://github.com/crowbaros/crowbaros/issues/707) is its spec. Every colour, type role and measure is named once, in [`compositor/src/ask/look.rs`](compositor/src/ask/look.rs), whose tests hold every text to 4.5 to 1 on its ground, the title and values to 7 to 1, and no text under 12 logical pixels. The values below are in logical pixels.

**Palette.** When a question first opens, Fulcrum uses the same light threshold as the titlebar. A dark canvas with equal red, green and blue channels, including Studio Mode, gets the neutral card. The question keeps that palette through a change of desktop or a return to the queue. Each palette has a 1px edge. The scrim behind the card is black at 77%.

| System palette | Card | Title | Sentence | Act rows |
| --- | --- | --- | --- | --- |
| Light | #F7F8FB | #171D28 | #253041 | #E9EDF4 |
| Dark | #10161C | #F4F8FA | #DCE5EB | #0A0F14 |
| Neutral | #1C1C1C | #F6F6F6 | #E4E4E4 | #121212 |

![The same protected question in One Light, One Dark and Studio Mode](compositor/docs/assets/ask-palettes.webp)

**Type.** Manrope for words and IBM Plex Mono, at normal weight, for machine text alone: commands, paths, package and service names, thread IDs, and "sudo" where Fulcrum's own asks name it. Title 20/26 bold (16/22 on a narrow card); the line beneath it 14/20; a sentence 14/21; a row's label 12 semibold beside a 14 value, or 13 mono; the first sentence of an ask that turns asks off 16/24; buttons 14 semibold with their keys at 12.

**Structure.**

- The authority mark: an amber line (3px) across the card's top, and an 18px amber tile with a keyhole cut from it at the title's right. A Tool must never draw either.
- The head: the title names the act; the line beneath says who asked, naming a thread by its title in quotes and its ID in mono, the ID on a smaller line of its own where it would wrap; "2 more waiting" on a chip left of the mark.
- The body: the act's sentence, then its rows in the well, with one label column for the whole card so values line up from act to act. A batch numbers its acts. A run of machine text that fits a line is kept whole; a longer one wraps at a `/`.
- The foot: No (Esc) and Yes (Ctrl+Alt+Enter) at the right, each key inside its button; on a thread's ask, "Let this thread act as root…" as a quiet underlined link at the left.

**Two weights.** A one-off act has the amber line (#E8A838), a quiet edge and a green Yes (#1A7350). An ask that turns asks off (YOLO mode, a root allowance) adds a 5px amber band, a warm head (#FFF0D2 on light, #332D20 otherwise), an amber edge and an amber Yes with dark words. When the head has to scroll, the amber band stays in place and the text moves over the card’s ground. The keyhole is always #332D20. On light cards, a 1px #936C30 edge separates the amber tile and stripe from the pale background.

**States.** Yes always reads "Yes". Through the half-second wait it is a faint wash of its own colour in a faint outline, its words still readable, with a bar along its foot that fills over a rail. A long act scrolls whatever is asked, and a yes needs no scrolling: a 24px fade at each scrolling edge, a line under the head once scrolled, and a 6px thumb in a track.

**Placement and size.** At most 520 wide and 640 tall, 24 from what it dims for the person's own ask, which dims every display, and 12 for a thread's, which dims the Agent's surface alone. Below 360 wide the card is narrow: 12px padding, labels stacked above values, keys under their words, and "Let this thread act as root…" left out wherever it would make the act scroll. The narrowest region, 240 by 300, holds a two-row act with no scrolling at 1x and 2x.

**Elevation.** The ask card is the one surface with an authored shadow, a soft drop 24px around it, so it stands above the Agent's own cards.

**The Trusted Rule.** Only the canvas tone guides the choice among Fulcrum’s system palettes. Themes supply no ask colors, fonts or artwork. A Tool must never use the amber mark, its keyhole or the card’s layout.

## Do's and Don'ts

### Do:

- Do preserve the approved Nullkeel colors, supplied Rookslash masters and established font families.
- Do pair filled accents with on-accent text and use each palette's dedicated focus color on pale surfaces.
- Do accompany selected and enabled states with visible labels, border treatment and switch position.
- Do keep the native footer reachable as content scrolls at the minimum window size.
- Do describe appearance as an app preview and desktop motion as an apply-on-Save preference.
- Do preserve the existing brand-viewer and blueprint design records within their own surfaces.

### Don't:

- Don't replace the approved identity or redraw the wordmark from ordinary text.
- Don't use Steel for normal body copy or turn the accent into a large reading surface.
- Don't let focus disappear into a selected fill or border.
- Don't claim that neutral Studio chrome calibrates a display or themes third-party applications.
- Don't inherit concept-only controls, artwork treatments or web breakpoints as implemented native behavior.
- Don't treat component-preview HTML as evidence of native accessibility, final runtime validation or a web platform.
