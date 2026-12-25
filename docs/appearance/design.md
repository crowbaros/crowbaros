# Art direction and quality

[Appearance](README.md) · [Design system](../../DESIGN.md) · [Brand kit](../branding/crowbaros-brand-kit/)

A person should recognize CrowbarOS in a screenshot with a different
palette. Keep the hierarchy, control behavior, focus cues and placement of
important signals familiar. Give each theme its character through color,
type, materials, icons and original art.

## The default

Start with **Nullkeel Dark** and the **Crowbar** style. Use Void
`#080D12` for the canvas, Abyss `#17212B` to separate surfaces, Frost
`#D8E5EC` for text and Ice `#49D7E8` for purposeful selection and action.
Steel stays decorative. Preserve the approved Rookslash masters and give
the engraved crow room in artwork. Keep it out of functional icons.

Nullkeel includes Dark, Light, Black for OLED, Paper and Mono. Each is a
theme of its own. Mono keeps the surroundings neutral for work where color
distracts. It makes no display calibration claim.

## The collection

Base ships [seventeen families](collection.md#offline-installation) with
local palettes, default icons, fonts and a selection of art. Keep
additional high-resolution sets and font packs optional. Record asset
size, provenance and redistribution terms before inclusion.

| Original | Art direction | Palette and material |
| --- | --- | --- |
| Nullkeel | Engraved feathers at midnight | Precise cyan on deep blue-black |
| Graphite | Concrete, machined metal and architectural shadows | Nearly monochrome, fine borders |
| Afterglow | Desert ridges at sunset | Copper and apricot on warm charcoal |
| Glacier | Arctic water and crystalline ice | Cool white, translucent blue and slate |
| Evergreen | Layers of forest and mist | Muted greens with pale highlights |
| Porcelain | Soft daylight across a quiet interior | Warm whites, ink and restrained detail |
| Ember | Volcanic rock and lava | Deep black and red-orange edges |
| Dusk | Distant city lights at twilight | Lavender across muted indigo |

Community families are Catppuccin, Tokyo Night, Nord, Gruvbox, Rosé Pine,
Dracula, One Dark and Solarized. Preserve canonical values, variant names
and credit. Offer one entry per variant with an unambiguous catalog ID.
Any inferred CrowbarOS roles must be identifiable.
Give light variants their own surface hierarchy, shadows, focus colors,
wallpaper and syntax tests. Keep standalone variants usable.

Aim for five images per original family. Include a signature composition,
landscape, abstraction, minimal study and restrained branded artwork.
Judge each under a working window, behind the
dock and on wide and narrow crops. Keep high-detail regions away from
busy controls. A solid color and a gentle gradient of the theme's own colors
come with every theme and need no picture. For anything else the person
[describes a wallpaper](../../apps/studio-settings/README.md#generate-a-wallpaper)
to the Agent.

## Independent choices

- **Style.** Crowbar has rounded corners and a thin line. Sharp has square
  corners and a bold line. Soft has wide curves and a deep shadow without a
  line. Minimal has neither line nor shadow.
  Each offers Compact, Comfortable and Spacious density. Styling never
  changes workspace layout, dock position or auto-hide.
- **Icons.** Draw a family for native apps, settings, folders, actions,
  and status indicators. Offer Outline, Solid and Duotone. Keep
  silhouettes legible at small sizes and recognizable app identities for
  other software. Use the [shared drawings](../../libs/crowbar-ui/assets/icons/README.md)
  for functional symbols. An [icon pack](architecture.md#fonts-and-icon-packs)
  can dress other apps in the launcher, dock and switcher. Keep [brand marks](../../apps/shell/assets/README.md)
  separate. Distinguish folders from files and muted from active audio by
  shape.
- **Cursors.** Choose [Outline, Solid or Duotone](../../libs/crowbar-ui/assets/cursors/README.md)
  independently of the icon treatment. Show the pointer at its chosen
  size, from 20 to 48 logical pixels. Give the light and dark shapes a
  contrasting edge and keep the same click point across families.
- **Text size.** One body size in pixels, from 11 to 20, for every theme
  and display. Every other text size keeps its proportion to it. It is
  separate from display scale and from density: type grows, and spacing
  and icons stay. A theme cannot set it and a theme change cannot move it.
- **Motion.** Aim for a coordinated 200–300 ms crossfade and palette
  transition on a settled selection. Skip it during rapid browsing or when
  reduced motion is on. Keep text readable in every frame. End redraws when
  motion stops.
- **Agent drawer.** Theme its elevation, text, spacing, code, messages
  and action results. Keep activity, Stop and requests for attention
  recognizable. Fulcrum draws [trusted asks](../../DESIGN.md#trusted-surfaces)
  with its own light, dark or neutral palette. The palette stays with the
  question until it ends. Geometry, mark and fonts stay the same in every
  variant.

**Fonts.** Any installed font can be the interface font or the monospace
font. Manrope and IBM Plex Mono are bundled and come first. Offer a few
well-made families with open licenses to install, among them Nerd Fonts for
terminal programs. Say when a chosen font is missing and use the bundled
one until it is back. Check glyph coverage and line metrics before drawing
the interface in a font.

## Color and accessibility

Group the editor by surfaces, text, accent and focus, status, terminal and
syntax. Include HEX, RGB, HSL, OKLCH, an eyedropper
within permitted content and automatic tonal ramps. Preserve a color set by
hand while recomputing linked hover, pressed, focus, selection, foreground
and ANSI roles. Preview the affected controls together.

[Theme Studio's color editor](../../apps/theme-studio/README.md#edit-colors)
shows every role with its swatch and value, and opens the picker right below
the role a person chooses, never on another page. The swatch and value show
the author's choice. Opening a role shows a preview scene that uses it. All
roles together take one Tab stop, and so do the shades. Arrows move between
them without changing a color. A valid value shows as it is typed, and one
burst of typing, one drag or one held key is one step to undo.

The [eyedropper](../../apps/theme-studio/README.md#sample-a-color)
stays inside the selected picture or the open theme's palette. It takes the
preview's place, so the color being edited stays in view. Give it a
two-color target, a sample chip and a hex value. The color vision
control changes the preview and the picker's contrast line. Leave the
editor's controls, swatches and saved colors alone.

Test normal and muted text on every intended surface and labels on filled
controls at 4.5:1 or better. Require 3:1 for focus indicators and meaningful
control boundaries against adjacent backgrounds. Check transparency after
compositing. Use text or shape alongside color. Keep the selected state
distinct from keyboard focus. On pale surfaces use a dedicated focus color.
Native `TextInput` fields underline the selected range with a solid edge
at 3:1 against the tinted background. GPUI component inputs share the
selection tint. Editor uses the focus color for the active line number,
which needs 4.5:1 against its line.

Say nothing while every pair passes. Otherwise name the worst pair with its
measured and needed ratio and how many more fail, and offer a repair in one
step that can be undone. Allow private low-contrast experiments. Never weaken reduced motion or recovery. If a canonical swatch fails in a particular role, retain the source
and use a documented accessible role mapping before shipping.

Keep the author's colors in Theme Studio, in the swatches and in the preview,
so that a change is always seen where it was made. The desktop uses the
readable mapping, and the contrast notice says when the two differ. For a High
Contrast theme use distinct focus ink, a stronger frame and an outline in
place of a shadow. A check, switch position or filled shape marks the choice
when focus moves away. Around a screenshot selection, pair the edge with
a contrasting stroke so a matching picture cannot erase the boundary.

## Review a release

Run `crowbaros-theme-studio --review-themes` to measure the embedded
palettes without a window. The [review guide](../../apps/theme-studio/README.md#review-scenes)
explains the measured pairs, static fallbacks and requested captures.

Use synthetic documents, terminal output, notifications and Agent threads
in Theme Studio's preview and in the repeatable review suite. Exercise each variant
with light and dark content, active and inactive windows, hover, disabled,
selected, keyboard focus, errors and long labels. Include every default app,
the bar, dock, launcher, all 16 ANSI colors and representative code.

Automate palette checks, deterministic scene inputs and fallback tests.
Inspect small screens, high DPI, ultrawide crops and reduced motion. Compare trusted surfaces before and during a trial. Verify the source,
license and attribution of every asset, and measure the offline payload.
Report incomplete coverage explicitly. Follow the [lab rules](../../AGENTS.md#checks)
for requested captures. Dated evidence remains unchanged.
