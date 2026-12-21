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

Nullkeel includes Dark, Light, Black for OLED, Paper and Mono. Retain the
existing Warm Paper name and selection. Mono is an authored variant.
Studio Mode temporarily neutralizes any underlying design for work where
colored surroundings distract. It makes no display calibration claim.

## The collection

Base ships [sixteen families](collection.md#offline-installation) with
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
Offer a solid color too. Judge each under a working window, behind the
dock and on wide and narrow crops. Keep high-detail regions away from
busy controls. [Generate](../../apps/theme-studio/README.md#generate-a-wallpaper)
offers gradients, geometry, contours, landscapes, grain, waves and patterns.
Show all seven with the same controls and colors in a wide window. A
narrow window keeps the preview visible as the person moves through
the controls. A check marks the chosen style and a dashed outline marks
keyboard focus. Changing the seed, composition, contrast or complexity
requests a fresh preview. A finished picture costs no idle frames.

## Independent choices

- **Style.** Crowbar uses quiet opaque surfaces and gently rounded controls.
  Minimal pares back borders. Glass uses translucency with an opaque
  fallback. Sharp uses square corners and crisp edges. Soft emphasizes
  radius and gentle shadows. Classic uses solid, traditional framing.
  Each offers Compact, Comfortable and Spacious density. Styling never
  changes workspace layout, dock position or auto-hide.
- **Icons.** Draw a family for native apps, settings, folders, actions,
  and status indicators. Offer Outline, Solid and Duotone. Keep
  silhouettes legible at small sizes and recognizable app identities for
  other software. Use the [shared drawings](../../libs/crowbar-ui/assets/icons/README.md)
  for functional symbols. Keep [brand marks](../../apps/shell/assets/README.md)
  separate. Distinguish folders from files and muted from active audio by
  shape, including in Studio Mode.
- **Cursors.** Choose [Outline, Solid or Duotone](../../libs/crowbar-ui/assets/cursors/README.md)
  independently of the icon treatment. Show the pointer at its chosen
  size, from 20 to 48 logical pixels. Give the light and dark shapes a
  contrasting edge and keep the same click point across families.
  The family and size can each stay locked across themes.
- **Text size.** One body size in pixels, from 11 to 20, for every theme
  and display. Every other text size keeps its proportion to it. It is
  separate from display scale and from density: type grows, and spacing
  and icons stay. A theme cannot set it and a theme change cannot move it.
- **Motion.** Aim for a coordinated 200–300 ms crossfade and palette
  transition on a settled selection. Skip it during rapid browsing or when
  reduced motion or high contrast is on. Keep text readable in every frame.
  Automatic effects follow capability, Full uses supported effects and
  Minimal keeps legible opaque surfaces. End redraws when motion stops.
- **Agent drawer.** Theme its elevation, text, spacing, code, messages
  and action results. Keep activity, Stop and requests for attention
  recognizable. Fulcrum draws [trusted asks](../../DESIGN.md#trusted-surfaces)
  with its own light, dark or neutral palette. The palette stays with the
  question until it ends. Geometry, mark and fonts stay the same in every
  variant.

| Typography preset | Interface | Technical text |
| --- | --- | --- |
| Crowbar | Manrope | IBM Plex Mono |
| Modern | Inter | JetBrains Mono |
| Industrial | IBM Plex Sans | IBM Plex Mono |
| Geometric | Space Grotesk | Space Mono |
| Traditional | Source Sans 3 | Source Code Pro |

Keep the first pair bundled. Preview optional pairs with the person's
chosen weight and text size. Explain unavailable fonts and use the bundled
fallback until installation. Check glyph coverage and line metrics.

## Color and accessibility

Group the editor by backgrounds and surfaces, text, interactions, structure,
status, terminal and syntax. Include HEX, RGB, HSL, OKLCH, an eyedropper
within permitted content and automatic tonal ramps. Preserve a locked
value while recomputing linked hover, pressed, focus, selection, foreground,
ANSI and companion variant roles. Preview the affected controls together.

[Theme Studio's color editor](../../apps/theme-studio/README.md#edit-colors)
groups the roles by purpose. The swatch and value show the author's
choice. Underlined examples show where the selected ink or fill appears.
A row can show both a check for selection and a dashed ring for keyboard
focus. The tone strip takes one Tab stop. Arrows move between swatches
without committing a color. In a short, narrow window, group the role and
format above the field, with one line for feedback. Keep the complete
error available to assistive technology.

The [draft eyedropper](../../apps/theme-studio/README.md#sample-a-color)
stays inside the selected picture or the draft palette. Give it a
two-color target, a sample chip and a hex value. The color vision
control changes the working example and measurements. Leave the editor
controls, swatches and saved colors alone.

Test normal and muted text on every intended surface and labels on filled
controls at 4.5:1 or better. Require 3:1 for focus indicators and meaningful
control boundaries against adjacent backgrounds. Check transparency after
compositing. Use text or shape alongside color. Keep the selected state
distinct from keyboard focus. On pale surfaces use a dedicated focus color.
Native `TextInput` fields underline the selected range with a solid edge
at 3:1 against the tinted background. GPUI component inputs share the
selection tint. Editor uses the focus color for the active line number,
which needs 4.5:1 against its line.

Show failing pairs, their measured ratios, color vision simulations and a
one-step repair preview. Allow private low-contrast experiments with a
warning and reachable Cancel. Never weaken high contrast, reduced motion or
recovery. If a canonical swatch fails in a particular role, retain the source
and use a documented accessible role mapping before shipping.

Keep the author's swatches in Theme Studio. Use the readable mapping in
the working preview and mark it **Contrast adjusted**. Keep that warning
with the way back when the preview title scrolls out of view. In high
contrast use a solid surface, distinct focus ink and an outline in place
of a shadow. A check, switch position or filled shape marks the choice
when focus moves away. Around a screenshot selection, pair the edge with
a contrasting stroke so a matching picture cannot erase the boundary.

## Review a release

Open **Review scenes** in Theme Studio or run
`crowbaros-theme-studio --review-themes` for the same embedded palettes
without a window. The [review guide](../../apps/theme-studio/README.md#review-scenes)
explains the measured pairs, static fallbacks and requested captures.

Use the same synthetic documents, terminal output, notifications and Agent
thread in Theme Studio and the repeatable review suite. Exercise each variant
with light and dark content, active and inactive windows, hover, disabled,
selected, keyboard focus, errors and long labels. Include every default app,
the bar, dock, launcher, all 16 ANSI colors and representative code.

For a [draft comparison](../../apps/theme-studio/README.md#compare-drafts),
keep each pair of scenes aligned as the reader scrolls. On a narrow
screen switch sides in place. Show the changed role and mark its use
without relying on color. Check an individual code token, a button
state and a numbered terminal slot. Verify that trying either saved
side and canceling leaves both designs and desktop history intact.

Automate palette checks, deterministic scene inputs and fallback tests.
Inspect small screens, high DPI, ultrawide crops, reduced motion and reduced
effects. Compare trusted surfaces before and during a trial. Verify the source,
license and attribution of every asset, and measure the offline payload.
Report incomplete coverage explicitly. Follow the [lab rules](../../AGENTS.md#checks)
for requested captures. Dated evidence remains unchanged.
