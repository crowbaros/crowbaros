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
  dark-agent: "#E781D2"
  light-canvas: "#F4F7F9"
  light-surface: "#EAF0F3"
  light-secondary-text: "#3E515D"
  light-line: "#748695"
  light-accent: "#086A78"
  light-on-accent: "#FFFFFF"
  light-focus: "#003C48"
  light-agent: "#981E87"
  paper-canvas: "#F7F2E8"
  paper-surface: "#EAE3D7"
  paper-text: "#211F1C"
  paper-secondary-text: "#585246"
  paper-line: "#8C8071"
  paper-accent: "#476765"
  paper-on-accent: "#FCF9F2"
  paper-focus: "#243934"
  paper-agent: "#981E87"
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
    padding: "0 12px"
    height: "34px"
  theme-card:
    backgroundColor: "{colors.abyss}"
    textColor: "{colors.frost}"
    typography: "{typography.label}"
    rounded: "{rounded.theme-card}"
    padding: "4px"
  toggle-row:
    backgroundColor: "{colors.void}"
    textColor: "{colors.frost}"
    typography: "{typography.section}"
    rounded: "{rounded.control}"
    padding: "4px 8px"
  switch-off:
    backgroundColor: "{colors.dark-line}"
    padding: "0 2px"
    width: "34px"
    height: "20px"
  switch-on:
    backgroundColor: "{colors.ice}"
    padding: "0 2px"
    width: "34px"
    height: "20px"
  status-footer:
    backgroundColor: "{colors.abyss}"
    textColor: "{colors.secondary-text}"
    typography: "{typography.supporting}"
    padding: "8px 24px"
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

This root record combines shared brand commitments with the implemented Studio Settings surface: a native Linux desktop application built in Rust/GPUI on Wayland. The frontmatter's type, spacing and component values describe that native surface. The [brand kit](docs/branding/crowbaros-brand-kit/README.txt) remains authoritative for logo geometry, clear space, minimum sizes and artwork. For general UI defaults not specified here, follow the [craft guide](docs/design-craft.md).

Sources are [the canonical brand tokens](docs/branding/crowbaros-brand-kit/tokens/crowbaros.tokens.json), [native palette mapping](apps/studio-settings/src/theme.rs), [native controls](apps/studio-settings/src/main.rs), [product commitments](PRODUCT.md) and the [surface brief](.impeccable/surfaces/apps-studio-settings-src-main-rs.md). The first-build captures in [.impeccable/review/studio-settings](.impeccable/review/studio-settings/) establish the four appearance variants, compact layout, About, close protection and error placement. Current source includes the subsequent focus, native-title and error-copy corrections; those captures predate them. This document records implementation, not a final build or validation verdict. Follow the [finish review](.impeccable/review/studio-settings/finish-review.md) for that evidence.

Under the [vision](docs/VISION.md), this system has a wider job than one settings app. The shell, the Agent's drawer and every default app are built from these tokens and components. Fulcrum owns the trusted surfaces, such as the ask card and the confirm gesture. A theme cannot style them and no app may imitate them. The ask card is designed, under [Trusted surfaces](#trusted-surfaces). [PRODUCT.md](PRODUCT.md) lists the constraints.

**Key Characteristics:**

- Quiet opaque surfaces with a controlled signal for selection and action.
- Manrope for human-facing controls; IBM Plex Mono for technical data.
- Themes with one tone each, Dark or Light, and two that raise the contrast.
- Familiar native window structure, explicit settings state and visible recovery.

## Appearance direction

The [Appearance design plan](docs/appearance/design.md) extends Nullkeel
into a collection of themes and independent styles. [Studio Settings](apps/studio-settings/README.md#appearance)
offers the full installed catalog, including the six [Nullkeel choices](docs/appearance/nullkeel.md)
and [High Contrast](docs/appearance/nullkeel.md#high-contrast) Dark and Light,
alongside personal themes. Preserve the default identity, contrast,
focus and selection cues as the catalog grows. The [trusted surfaces](#trusted-surfaces) keep their own appearance.

## Colors

The five Nullkeel brand colors retain their established names and values. Supporting colors are functional palette roles, not new brand swatches. Frontmatter owns their exact values; the table maps the native palette fields to those tokens.

### Primary

**Ice** marks selected navigation, enabled primary actions and active switches on Dark. It pairs with **Void** on filled controls. Light and Warm Paper use darker teal fills and pale labels. Each has a separate focus ink for outlines, meter fills and code.

### Neutral

**Void** and **Abyss** separate the Dark content plane from chrome and controls. **Frost** and **Secondary Text** supply readable text. **Steel** remains an approved decorative brand color; native Studio Settings does not use it for text. Nullkeel Light and Warm Paper are both light, with distinct cool and warm grounds. Nullkeel Mono uses grayscale for every role.

| Native field | Nullkeel Dark | Nullkeel Light | Warm Paper |
| --- | --- | --- | --- |
| canvas | void | light-canvas | paper-canvas |
| surface | abyss | light-surface | paper-surface |
| text | frost | void | paper-text |
| muted | secondary-text | light-secondary-text | paper-secondary-text |
| line | dark-line | light-line | paper-line |
| accent | ice | light-accent | paper-accent |
| on_accent | void | light-on-accent | paper-on-accent |
| focus | dark-focus | light-focus | paper-focus |
| agent (derived) | dark-agent | light-agent | paper-agent |

### High contrast

A palette is a high contrast one when text, muted text, accent, focus and the status colors reach 7:1 on the canvas and both surfaces, and the control line reaches 4.5:1. High Contrast Dark and High Contrast Light do, and so does a person's own copy that keeps those ratios. Windows then get a 2px border and no shadow whatever the chosen style, the drawer strengthens its markdown, and apps are told that the person asked for more contrast. No other shipped theme qualifies.

### The Agent's color

`ThemeColors::agent` derives one color for each palette from its canvas, surfaces, accent, focus and line. It marks the frame and titlebar sign of a window a thread opened. Use it only for what belongs to the Agent, never for selection, status or decoration. It is an orchid where the palette allows, in the nearest tone that is readable and clear of the accent, focus and line, or else a violet, orange or green, or a gray if no tint fits. It keeps 4.5:1 against the canvas and 3:1 against each surface. A palette with a gray accent and focus, such as Nullkeel Mono, gets the gray nearest the middle of its focus and line that is clear of all three.

A custom palette may leave no color that meets every bound. Distance from the accent, focus and line gives way first, then 3:1 against the surfaces. 4.5:1 against the canvas always holds.

In a gray palette the sign tells a thread's window apart. A fullscreen window, or one whose app draws its own titlebar, has no sign there and only a quiet gray ring.

**The Signal Rule.** Reserve Ice and its pale-surface counterparts for purposeful selection and action. Keep Steel decorative and use the palette's readable muted role for supporting text.

**The Choice Rule.** A theme has one tone, Dark or Light. Warm Paper is a light theme like any other. Fonts, style, icons, cursors, text size and motion belong to the person and hold whichever theme is applied.

The sidecar's tonal ramps are generated swatch illustrations, not additional application tokens or approved contrast pairings. Native colors come from the applied theme.

## Typography

The default interface face is Manrope. Technical text uses IBM Plex Mono. GPUI loads Regular, Semibold and Bold for both families from the application. The person can choose any installed font for either. Weight belongs to the role and is no choice of theirs. Browser samples show the defaults with generic fallbacks.

Page headings use the title role, setting names use section, and explanations and status use supporting. Appearance names the current choice in 23px bold type. Theme and wallpaper names use 13px and 12px semibold type. On [About](apps/studio-settings/README.md#about), muted labels sit beside values in technical type. In narrow windows, the values stack below the labels. Long values wrap, and spacing separates the rows. The Studio Settings version and software each have their own row.

Use the person's [interface and monospace choices](apps/studio-settings/README.md#typography) for ordinary text. In a list of fonts, set each name in its own face, and in the ordinary face until that font is ready. When a chosen family is missing or cannot be drawn evenly, keep the choice and name the bundled fallback beside it.

Size every role from the person's [text size](GLOSSARY.md#appearance). The sizes above are designed beside 13px body text. At another text size, each role keeps its proportion to the body and rounds to a whole pixel, and a line height given in pixels scales with it. Text size is one choice for every theme and display, from 11px to 20px, and is separate from display scale. It changes type alone. A row, button, field or bar grows only as far as its text needs and never shrinks below its design. Gaps, padding, icons, borders and corners stay with density and display scale. When text still does not fit, truncate it with an ellipsis before it overlaps a control or clips. A surface too small for larger text draws at 13px at most, in rows of its designed height: an Agent drawer under 560px tall, the bar, notification cards, volume and brightness readout and screenshot surfaces of a display under 600px wide, Applications on a display under 200px tall, Viewer in a window under 1000px wide, and Theme Studio in a window under 340px wide or 240px tall. Keep the lock screen and Fulcrum's confirmation prompts independent of personal fonts and of text size. Use the supplied outlined logo master for the wordmark.

### Times

Show a time of day in the person's own format, 12-hour or 24-hour. 12-hour is the default. Write `3:05 PM`, with no leading zero, a space, and capital AM or PM. In 24-hour write `15:05`. With seconds these read `3:05:09 PM` and `15:05:09`. The bar puts the date first: `Tue, Dec 22 · 3:05 PM`. Use the [shared formatter](libs/crowbar-actions/README.md#time-format) for every time a person reads, and let open windows change with the choice. A timer counts minutes and seconds and takes no format. Names of files, logs, terminal output, saved records and text that Lever writes for the Model, such as when a limit resets, keep their fixed forms.

## Layout

Studio Settings requests a 980 × 720 window with an 800 × 640 minimum and opens maximized on a small display. When Fulcrum gives the app at least 704px of width and 440px of height below the titlebar, use a 176px sidebar with 16px padding, or 8px above and below when the pages need the room. Let the page list scroll when it still does not fit. Allow 24px around Appearance and let its content fill the window at every width. Reduce vertical padding to 12px in short windows.

In a narrower or shorter window, put the current page and a chevron in a 30px header. Open the page list in the space below it. Keep **Back** in the same spot as the page name. If fewer than 88px of height remain, show the page name and a way to enter full screen. During a display mode change, reserve that row for the countdown, **Keep** and **Revert**. Use **Expand** and **Exit** on the narrowest screens.

Keep the header and actions outside the scrolling content. Give keyboard focus room between them. Let the wheel and thumb move away from the focused item. A page scrolls as one: never put a scrolling box inside it. The theme gallery fills the width with equal cards, at least 152px wide in a small window and 264px in a very wide one, 16px apart. Draw only the rows near the view. In a narrow space, give each theme one row with the sample beside the name. Keep the query and first match together when they fit.

Show the page name once in compact windows. Give each system page one **Refresh** action in the footer. Disable it while reading and show progress alongside it. Leave room for a scrollbar at the right edge of long pages.

**The Stable Actions Rule.** Keep the status and recovery actions reachable while the settings content scrolls. In Appearance and Wallpapers, that is the row with the tabs and Undo.

**Tabs.** Where one page holds two or three views, name them in a row of plain text tabs over a hairline: 14px semibold in the muted ink, the open one bold in the text ink over a 2px line in the signal color. No fills, boxes or pills. Put a quiet action that holds for every view, such as Undo, at the end of the row. Left and Right move between tabs, and Tab stops once in the row. In a window under 300px tall the row scrolls with the page.

### Command launcher

Use one column up to 600 logical pixels wide with search above the list
and a stable footer below. Show up to eight 44px rows with 2px gaps.
**Waiting for you** comes before **Recent** on Home. Each heading is
muted and stays out of the keyboard order. Typing searches all items.
Only show the scope prefix when the person types it.

For a Settings result, show the page name, its icon and a muted
**Setting** label. The second line gives the app and page as a
breadcrumb, then a few terms the person can search for.

Give each Agent thread a status dot and a text label. Show the
project and harness when known. For a named project action, show the
target folder and let the person review the full command before
choosing **Run action**. Keep each part readable in compact layouts.

For a question with no strong local match, show the Agent mark and
**Ask Agent** with the query. Explain when Lever is offline or needs
setup. Keep Ctrl+Enter for sending and Shift+Ctrl+Enter for a draft.
**Ask Agent about…** names the selected item in an unsent draft.
Sharing its contents requires an explicit choice.

Offer an app of the catalog that is not installed last, under everything
that is there, and at most three of them. Title the row **Install Spotify**
and begin its second line with **Not installed**. Enter opens the app's page
in Software and never installs anything. Give the row the app's own icon, on
a light plate where a dark theme would hide it, and the symbol for a website
or an app where it has none. Two letters of its name or of its search words
bring it up, never its description. Leave it out of Home. When its name has a
word that starts with what was typed, **Ask Agent** does not come before it.

Enter opens the app that was typed, so move the offers up by what was typed of
a name:

- its whole name: under the titles with a word that starts with what was typed,
  and above everything else. A search word, a part of a word, letters found in
  order and earlier choices do not hold it back.
- one or more whole words of it: under the titles with a word or a part of a
  word that matches, a match by a search word and a result chosen lately for the
  same text. Titles that only have the letters in order come below the offers,
  however close together the letters are.
- the start of a word of it: first when there are only weak matches, such as
  letters scattered through a long title or a word in a description, and
  otherwise last.

The results may change while the person looks at them. An offer that comes never
takes the selection from the row that was there, **Ask Agent** included, whether
or not a key was pressed. The selection goes with a row that moves once the
person has moved it, or once it is not on the first row, and always with an
offer. If such a row is gone, or an offer would take the place of the row that
was selected, select nothing and say **Results changed**, or what happened where
that is known. Until then the first row is selected, whichever result it is.
When the app of the selected offer is installed meanwhile, select the app, or
nothing and say **App installed** if the person had moved the selection or the
app is not among the results.

Use palette swatches for installed themes, a quiet **Theme** label
and separate **Active** and **Favorite** cues. Enter or Tab on
**Themes →** filters the list to installed themes. There, the design
that the arrow keys, Page keys, wheel or pointer select previews on the
desktop. Typing never starts a preview. In the main search, only Enter
or the actions preview a design. Offer **Keep** only when that design is
visible. Escape or Backspace with an empty filter returns to the parent
search and restores the saved desktop.
Losing focus closes the launcher and cancels any uncommitted preview.
An accepted save or handoff continues after the launcher closes.

Align each icon with the title and its muted description. Highlight
matching title characters in the theme's signal color. Keep the
selection visible with a tinted row and use a quiet, right-aligned
label for the type or dock status. On short or narrow desktops, use
30px rows, omit secondary details and drop headings when needed to
preserve space for results. Keep the selected row and its actions in
view at every scale.

Up and Down or Ctrl+P and Ctrl+N move the selection. Page Up and Page
Down move by the visible row count. Enter chooses. Shift+Enter on an
app requests a new window. Tab, Shift+F10, Menu, the ellipsis and
right-click open actions in the same panel. Show the selected item's
name above the actions and keep typing in a separate filter. Escape
or Backspace with an empty filter returns to the selected result.
Escape in search closes the launcher.

For a control, name the change in the title and put its current state
or level below it. If the requested state already holds, say so in
the title. Omit unavailable devices. **Display Scale →** opens steps
for the display under the launcher. Name that display above the list
and mark its current scale. **Text Size →** opens the eight text sizes
and marks the current one. It names no display.

The first choice of **Restart** or **Shut Down** turns the selected
row into a question with a warning icon. Keep Enter to confirm and Esc
to cancel in the footer even at the smallest supported scale. A change
of selection, a query edit or a loss of focus cancels the question.
Keep a failed action's explanation in the panel with its query.

### Applications

The dock's and the bar's **Applications** buttons open every installed app
in the launcher's panel, up to 660 logical pixels wide, from A to Z. Keep
the search field above and the footer below in place, with the number of
apps at the end of the field.

Give each app one tile: a 44px picture over its name, centered on up to two
lines, in columns at least 96px wide with 4px between them. Put the shared
symbol of a CrowbarOS app at 24px in the text color on a 44px square of the
surface color. Let another app keep the colors of its own icon. Widen the
columns with the text size, so that fewer fit. Show up to five rows, scroll
by whole rows and mark the position at the right edge. When fewer than two
rows of tiles would fit, put the names on one line beside 20px icons.

Frame the selected tile with the signal color over the selection tint. Use
the accent for nothing else here, including letters that match a search. The
footer gives the selected app's whole name and its description, then the
keys. On a narrow display it gives the app's place in the count instead,
since the field has no room for the number. Type to narrow the apps. The
arrows move by tile and by row, with or without text in the field. Tab,
Shift+F10, Menu and right-click open the launcher's actions for an app in
the same panel. Escape clears the text, then closes. Do not list commands,
Settings pages, windows or threads here.

End the grid with **Get more apps**, a plus drawn as a CrowbarOS app's symbol
is, which opens Discover in Software. It is not counted as an app and goes
while there is text in the field.

Put **Remove…** after the dock choice in an app's actions where Software can
remove the app. It opens the question in Software and removes nothing itself.
An app that comes with CrowbarOS has none, and neither has one that was put on
the machine without Software or a package.

Sort names by their letters without accents, so É stands among the E's.
When apps are installed or removed, keep the selection on its app. When
the selected app itself is removed, select nothing and say **App removed**
in the footer until the person chooses again. Its open action list says so
in the heading and disables every row. When the app comes back first, as in
an update, select it again. The launcher does the same for an app it lists.

In the launcher, **Applications →** ends **Recent** and opens the grid.

## Elevation & Depth

The native surface authors no shadows, blur, translucent layers or entrance animation. Canvas/surface contrast and quiet one-pixel dividers establish depth. Two-pixel control borders communicate interactive state. Native window framing belongs to the compositor; the rounded, shadowed windows in the brand studies do not establish an app-authored frame here.

Enabled buttons, chips and choice cards underline their labels on hover and keep their fills, borders and text opaque. Setting rows switch to the surface color. Disabled buttons use 50% opacity. The Settings page itself does not animate, except that a [wallpaper's picture](#wallpapers-page) fades in once. A settled wallpaper change in the shell uses a 240 ms fade when motion is enabled. Text and surfaces take the new palette together. Fulcrum has no window animations. The separate viewer's existing shadows and reduced-motion-aware entrance remain governed by its own design record.

## Shapes

Use gently rounded controls. Theme and wallpaper cards have a 10px radius and an inset preview. Switches use a 34 × 20px track, a circular 16px thumb and a 2px inset. Keep the whole row interactive.

**The State Separation Rule.** Distinguish keyboard focus from selection. In the Quick Theme Switcher, on Appearance and on the cards of Wallpapers, an outer focus ring sits clear of the selection border. Use the legible accent or fall back to focus ink. Elsewhere, use a dashed outline for keyboard focus and on-accent contrast for a primary button. Mark a selected tile with a check. Keep its solid outline as focus moves elsewhere. Give the switch row a focus outline independent of its On/Off state.

## Components

### Buttons and navigation

Buttons are compact and direct: 40px high, with 16px horizontal padding, the control radius, a two-pixel border and semibold label type. Primary uses accent/on-accent; secondary uses surface/text with the line border. Focus uses the State Separation Rule. Enabled hover and disabled opacity are recorded under Elevation & Depth.

The Studio Settings sidebar uses left-aligned, 34px-high destinations. Use the primary fill for the active page and leave other destinations unframed. Use 32–34px actions for the theme tools. In a compact window, use 28px rows for the page list and 24px actions. A single primary action anchors each decision.

A notification card's buttons, two at most, sit in one row under its text. They are 26px high with 12px semibold labels, 6px corners and a one-pixel line, on the surface color. None is primary, so a card that comes up on its own never pulls harder than the work under it. The card takes no keyboard. When a button on one of CrowbarOS's own cards changes the machine, the same change must be reachable by keyboard elsewhere, as **Switch** is in Date & Time. A button that changes nothing needs no other route: **Keep** has the same immediate result as leaving the card alone, and only spares the person the next offer.

### Window titlebar and controls

Fulcrum draws the same 30px titlebar over floating, snapped and maximized windows, including the popped-out Agent’s surface. Fullscreen hides the bar. A 16px app icon sits at the left. The right end holds Minimize, Maximize, Tile and Close. Tile becomes Restore when the window is snapped or maximized. The controls are 20px squares, spaced 8px apart, with 10px at each end of the bar. The icons have no button fill until hover. Close hovers red. On exceptionally narrow windows the rightmost controls take priority.

A window a thread opened wears the Agent's color wherever it goes, and so does a dialog of one. A 1px ring in that color runs outside a 1px ring in the usual focus or line color. The inner ring says which window has the keyboard, as on any other window. Both stay within the 2px reserved for a border. A borderless style keeps the Agent's ring and its focus line under the titlebar. The [Agent's sign](apps/shell/assets/robot.svg) sits 8px after the app icon at 16px, in the same color, or in the titlebar's ink where that color has less than 3:1 contrast with the bar. When there is room for only one, it takes the icon's place. Fullscreen hides the bar and the sign and draws both rings inside the display's edge. The Agent's use outline sits inside the rings, and a capture outline covers them around the app's area, below the titlebar, for as long as it shows.

![A person's window beside a thread's, with each focused in turn, in Dark and Light](compositor/docs/assets/frame-agent.webp)

The titlebar follows the desktop canvas, including a live theme trial. Its built-in symbols and controls switch between light and dark ink. The titlebar colors in the token list describe the default desktop.

The four styles differ at a glance. Crowbar has a 1px border and 8px corners. Sharp has a 2px border and square corners. Soft has 14px corners and a deep shadow without a border. Minimal has 4px corners and neither border nor shadow. Density moves the bar, the dock and the space between things as one: a bar of 20, 24 or 28px, dock icons of 16, 20 or 26px in a reservation of 44, 48 or 54px, and gaps of 2, 4 or 6px. Windows, popovers and cards follow the reservation.

Floating windows can have a 1px or 2px border, rounded top corners and a shadow. With no border, a 2px line under the titlebar shows which window has the keyboard. Snapped and maximized windows keep square corners and no shadow. These choices leave the titlebar controls, client area and resize targets in place.

![Studio Settings titlebars in One Light, Ember and a neutral palette, from top to bottom](compositor/docs/assets/titlebars.png)

| Sharp | Rounded with a bold border and deep shadow | Soft |
| --- | --- | --- |
| ![Square corner with a thin border](compositor/docs/assets/frame-sharp.webp) | ![Rounded corner with a shadow over the wallpaper](compositor/docs/assets/frame-glass.webp) | ![Borderless window with a focus line below the titlebar](compositor/docs/assets/frame-soft.webp) |

Drag the bar to move the window or double-click to toggle maximize. The resize cursor follows the edges and corners of a floating window and the divider between snapped windows. A drag on that divider adjusts both tiles. If the visible apps’ size limits conflict, the divider keeps enough space for both titlebars where possible. A tile moved to another workspace joins the split there. The dock restores minimized windows.

App toolbars keep their commands and navigation beneath the bar. On a desktop that requests client decorations, `crowbar_ui::titlebar` supplies a fallback with keyboard-accessible controls.

### The Agent's pointer

Fulcrum draws the [Agent's pointer](GLOSSARY.md) as a solid black arrowhead that points up and to the left, with rounded corners, a notch in its back edge and no tail. It has an even 1.5px outline in #F5FAFC and a glow that is strongest at the outline and fades to nothing 10px out. The arrow is about the size of the person's pointer, and it is drawn at the display's own pixels at every scale.

The arrow and outline stay black and white on every theme. Only the glow takes the theme's focus color. Where that color is darker than 45% lightness, the glow keeps its hue and saturation at 45%, so that it still glows over light and dark windows. The outline and the black arrow keep the pointer clear where the glow is close to the window's own color. The tip of the outline marks the point the Agent clicks. The glow takes no input.

![The Agent's pointer beside the person's on the dark theme, enlarged, over busy, dark and light windows at 100%, 150% and 200%](docs/development/assets/agent-pointer-2026-12-22/dark-theme-enlarged.webp)

### Minimized window cues in the bar and dock

The bar, 24px tall at the Comfortable density beside the default text and taller beside larger text, stays quiet and carries no window taskbar; the dock is the primary surface for restoring minimized windows:

- **Bar workspace chips** use a filled background for the active workspace, a 3px dot for a workspace with visible windows and a hollow ring when all its windows are minimized. An attention underline can sit on either side of the ring. Keep the numbers together in a compact grid under the current workspace when the row no longer fits. Put any displaced shortcuts in one row below the workspaces, with their names beside them while there are at most two.
- **Bar spacing** separates groups without dividers. Keep the full date and centered clock on roomy desktops. Truncate or omit the window title when space is tight. Let the clock show just the time and move off center to keep the shield, timer, activity and Stop legible. Drop AM and PM from that time only where keeping them would hide the timer or the recording mark, fold more of the bar into its menu or push something off the bar, and keep the full date and time in its accessible name.
- **Bar updates icon:** While updates wait, show the refresh symbol first among the tools, before the Agent, in the same muted color and size as Lock, with no count, dot or color of its own. Its accessible name is "Updates, 28 ready". Like the other tools it has no tooltip, which the bar would cut off. A click opens Updates in Software, and the icon goes once nothing waits. Nothing else announces updates. It never costs the bar a tool, the timer or the recording mark. Where the bar has a menu and no room to spare, put it there as a shortcut. Where the numbers still show, let the clock go short for it first, and fold the numbers into their menu only when that is not enough. The bar takes no keyboard focus, so the Command Launcher always offers **Updates**, with how many are ready.
- **Bar Agent thread chips:** A thread chip's right-click window menu reflects each window's minimized state and offers Minimize or Restore alongside Bring here, Send back and Close. **Close all** comes after the windows and asks first, in place of the buttons: it says how many windows close and how many are on the person's own workspaces, with focus on Cancel. Esc or a change in the windows takes the question back.
- **Dock app icons** show a 4px hollow ring when every window is minimized. Tint it with the accent if a window wants attention. Click to cycle visible windows or restore a minimized window when none is visible. A click on the focused window keeps it open.
- **The minimized shelf** starts a small gap after the apps. Show the first five minimized windows on person workspaces in minimize order, including each window of a multi-window app. Use the generic window icon for an unknown app and the Agent mark for thread windows. Dim the icon to 65% and keep a hollow dot below it. Keep the title above the hovered icon and the workspace visible even when the title is long. Click to restore, right-click for Restore and Close, or open `+N` for the remaining windows.
- **Crowded docks** keep Applications on the left and the minimized count, when present, on the right. Shrink the app and window slots together down to 20px. If they still do not fit, page through them with arrows or move by whole slots with the wheel. Keep the item with an open menu in view.
- **Dock menus** keep the windows together above the app commands. Use the running dot, minimized ring and current-window dash when listing several windows from one app. Show shared details once. Keep the commands in reach while a long list scrolls by whole rows. Give keyboard focus a tinted background and keep each secondary action beside its window.

### Activity summary under the Agent’s mark

On hover, show how many requests wait and how many other threads work in a card below **Waiting** or **Working**. Keep the card beside the pointer, 220px wide beside the default text and wider with larger text, and inside the display. It takes no focus or clicks and leaves with the pointer. If the work changes while it shows, say so and let the first click refresh it. **Agent Activity** in the Command Launcher gives the same counts by keyboard.

### Lever and Lever Settings

Group related controls with space, aligned labels and a quiet fill for the current choice. Let more space separate groups. Keep the Model picker, menus and lists free of rules between rows or columns. Reserve visible edges for a field, a floating panel, a resize handle or a focus indicator. Keep keyboard focus distinct from selection. In the Model picker, give each switch of the current Model a full-width row under Effort with its name, what it costs in a sentence, On or Off and the switch. Leave the row out when the Model has no such switch, unless it is on: then keep the row until the person turns it off. Name each one that is on after the effort in the message box, so that a costly choice stays in sight.

For a named project action, show the project, folder and whole command before **Run action**. Keep the state and elapsed time above the output and the actions below it, both in view while the output scrolls. When the drawer is short, let the actions scroll and keep one in view before the command gives up any room. Offer Run only once every line of the command has been in view. Give output and error output a box each, and share the height so the newest lines of both show. Follow new output in each until the person scrolls back in it, then hold its text still and offer one button to the newest lines. When output is long, say how much was left out of the middle. Then say that the output isn't saved. Keep both on one line, with the amount first, so that a narrow drawer still shows it. When no panel is open, one line above the message box names the run and offers **Details** and Stop.

Give the main action the strongest fill. Use short text actions for secondary choices and familiar icons for repeated actions. Keep hover and focus visible across the full target. Put a warning or a lock beside the reason a choice is limited. The switch shows the person's own choice.

### The thread and the message box

Let a thread fill its area. Its content grows to 1300px, wider than the measure prose has elsewhere, then stays centered. Keep 40px on each side from 720px of area, and let that margin ease to 16px at 560px and below, with no jump in width. A thread beside a task, a Side or a subagent follows its own column. Start and end the header, the thread, its notices and requests, and the message box on the same two edges. Text and fields meet the edge itself. An icon button in the header or a notice reaches 8px past it, so its icon sits near the edge.

Fold what a delegate or a subagent was asked to do to one quiet row: an icon, **Brief** or **Prompt**, how it begins and a disclosure chevron, like a run of work. Open, it shows as Markdown in the thread's own text size and color on a quiet block. Draw a subagent's pane as the thread is drawn, with the same rows, type, 12px between items and live footer.

A task that waits for others has a muted clock where a working one has its time. The line below says what it waits for, and what to do when only the person can let it go on. It has no thread yet, so its row is no link and takes no focus. If it can never start, say **Not started** and why.

A delegate that can write says where it works before **Can edit**: **Project folder**, **Parent’s copy** or **Own copy**, with the folder or copy icon and the words whole. The title, the activity and **Can edit** give way first, and only **Waiting for you** may clip it. When the place and the status don't both fit beside the title, put the status on the line below. Leave a place off a delegate that can only read and off one that never started. Its spoken name or tooltip can still say what it reads.

For a system experiment, show **System copy** and **Root in copy**. The session can only read the real folder. When the experiment ends, show the child’s read-only access for follow-ups. Give the copy ID, owner and state room below the title, including after the child ends or is deleted. Name the selected files separately from what took effect. Show how to check an interruption and how to review, undo or discard the work that remains. For a finished task, say what was kept when it ended and how to check which copies still exist.

Leave a ready new conversation blank until the first message. Put the keyboard in the message box and keep its controls in reach. Show help for Side, an unreachable Agent or a harness that needs setup.

Keep cards and menus at 648px beside the default text, wider with larger text, or at their own smaller width. Open a menu over the side of the message box that holds its control.

Rest the empty message box at 140px tall with its controls and 24px below it. Let it grow with the draft, then scroll. A press anywhere in it that is not on a control puts the caret in the text. Give the room back to the thread, down to one line of text and 12px below, as the area narrows from 640px to 480px or the drawer shortens from 720px to 560px. Beside an open request, keep one line of text. These heights grow with larger text.

### Pictures in a thread

Show the pictures the Agent looked at as 96 × 68px tiles, 8px apart, in a wrapping row in line with the icon of the run above it. Fill a tile from the middle of the picture. Show a small icon or a long strip whole, never enlarged. Give a tile its size before the picture is decoded and keep it when the picture can't be read. Keep the focus ring clear of the picture.

Open a picture full size over the drawer on a dimmed ground. Put its name, **Open in Viewer**, the arrows with a count such as `3 / 16`, **Quote** and Close in one row above it, and its size or what went wrong in one line below. Size the frame for the largest picture of the row, so the arrows and Close hold their place. Show the thumbnail while the larger picture loads. Keep Tab inside the view, and return the keyboard to the thumbnail that opened it. **Quote** closes the view and moves the keyboard to the message box instead. Leave it out for a picture already waiting there. While it is off, keep it in the keyboard order with its focus ring at full strength, dim its icon alone, and give the reason in its tooltip and, while it has the keyboard, in the line below.

Show a picture a reply embeds in its place in the answer. Reserve a 240 × 180px frame, shrinking it to fit a narrow drawer. Fit the whole picture inside without enlarging it. Put its alternative text below, or the file name when there is none. Open the same full-size view as a tile. Replace its thumbnail under the work with a muted **In reply** button in the same space. Keep keyboard focus there and open the picture from the reply. Keep a web address as a link. When a local picture cannot be read, show the link and say why.

Show a video a reply embeds in the place where the reply put it, in line with its words. Fit the still whole within 320 × 240px and never enlarge it, with a round play mark in its middle and the file's name below. Without a still, show the video icon, the name and **Open in Viewer** on a quiet fill. Cut a long name in its middle, so its extension stays. Make the card one button, and say below it when the file could not be opened.

### Screenshot controls

Keep capture mode, **Edit first**, **Ask Agent**, Shortcuts and Cancel in a fixed order along one edge of the frozen display. Give **Edit first** its own checkbox. Show the effect of a quick capture and reserve the filled button for confirming a selection. Space moves the controls to the opposite edge. Hide the controls during a drag. Holding Space during a drag moves the whole region.

In Smart and Region, draw a light and dark one-pixel guide across each axis from the moment capture opens. Follow the active corner, even with an aspect ratio. Show native pixel coordinates beside the pointer. Switch to width × height in pixels for a window or drag and keep the dimensions outside the region when space permits. Hide the guides in Window and Display.

Hold Alt, toggle Z or scroll up for a pixel loupe. Start at 8×, step between 4× and 16×, and hide below 4×. Keep the rounded square on screen and away from the pointer. Show the exact frozen pixels, a quiet grid at 8× and above, a box around the center pixel and a monospace readout with coordinates, a swatch and its hex value. **C** copies that color and closes capture. In Smart and Region, arrows show the loupe and move one native pixel, or ten with Shift. In Region, Enter sets a corner and Enter again captures. After a drag, arrows adjust the last corner until you confirm. In Smart, Enter captures the highlighted window or display.

Show the last five session captures down the right edge, newest first. Hide them during a drag. When space is tight, **Recent (N)** opens the thumbnails. At any width, **H** opens the same choices for the arrow keys and Enter. Choose one to edit it in place, with its layers and undo history. **Shift+Print**, **Super+Shift+E** and **Edit Last Screenshot** in Command Launcher open the newest capture. When the list is empty, show **No recent screenshot** briefly in the open picker or on the display under the pointer. Clear the message when a selection starts. Lock clears the list and leaves saved files alone.

Show the four modes together. Distinguish the mode in use from the one with keyboard focus. On a short desktop keep the Shortcuts heading and close control visible while the rows scroll.

Give the screenshot its own opaque background in the editor. Fit the picture and its eight crop handles between the controls. From 640 px wide, group the drawing tools in one top row and follow them with Undo, Redo, Fit with dimensions and Shortcuts. Each icon shows its name and key on hover. Below, show only the variants, color swatches and size stepper that apply to the current tool or selected mark. Name variants in plain words. Let Tab and Shift+Tab cycle through them in either direction. Redact covers the source completely with Solid, Mosaic or Blur. Keep the last ink and stroke width in image pixels for the session.

Keep Cancel, Ask Agent, Pin, Copy, Save and Copy and save below the picture. Below 640 px, keep the tools, style and output sheets on **M**, **P** and **O**. Where two bars cannot fit, use one bottom strip with **Finish** and leave its choices unselected on opening. Hide controls during a drag and show crop or strip measurements below the fitted picture. Return to the label after styling text.

Keep the screenshot preview above the dock on the capture display without taking keyboard focus. Show the thumbnail beside the result and one row of actions. Keep **Copy**, **Edit**, **Pin**, **Ask** and Close in place. After saving, **Open** takes the place of **Save** and needs a fresh click. Ask opens Quote for review. Dismiss the preview after five idle seconds, including unsaved drafts. Pause while hovered.

Offer **Pin** in the preview, the editor’s output bar and **Finish**. Ctrl+P pins the current picture. P still opens color and size. Place each new card in free space on the captured display. Keep pins above windows across workspaces, with no controls over the picture at rest. Draw the edge outside the picture. A click gives the card keyboard focus and a visible ring. Drag anywhere on the picture to move it. Scroll to scale it from 25% to 200% about the pointer. Double-click to return to 100%.

On hover, show **Edit**, **Copy**, **Save**, **Ask** and Close beside the picture. On a focused card, Enter opens the editor, Ctrl+C copies, Ctrl+S saves and Ctrl+Shift+A opens Quote for review. Show the result briefly even when the pointer has moved away. Keep the layers and undo history. **Update pin** and Escape return edits to the same card. Escape deselects a mark first. Copy and Save use the full resolution at any zoom. Close, middle-click or Escape on a focused card removes it. Hide pins while locked and restore them in place on unlock. Include visible cards in subsequent screenshots.

### Recording controls

Record uses the screenshot controls with Region, Window and Display and these switches: **Show pointer** and **Desktop sound**, which start on, and **Microphone** and **Camera**, which start off. Leave **Camera** out on a machine with no camera. With more than one, put a small button beside the switch that opens the choice, and turn the switch on with the choice. The filled button reads **Record**.

Count down from 3 in a small card beside the region or window, or in the middle of a whole display. Name Enter and Escape on it. With reduced motion, change the number without movement. Take the card away before the first frame.

Mark a recording with a filled pill in the danger color, a dot, the time and **Stop**. Keep a space for it to the right of the clock so nothing in the bar is covered. Over a fullscreen window show the same pill alone at the top center. While it starts or saves, use an outlined pill and say **Starting…** or **Saving…**, so the state never rests on color. Super+Print and **Stop Recording** in the launcher are its keyboard paths, since the bar takes no keyboard focus. Keep the mark apart from the Agent's.

Put a microphone in place of the dot while the microphone hears. When paused, use the outlined pill with a pause sign and hold the time still. The mark keeps its width through each. The time opens a menu under the mark, and so does Super+Shift+Print, with **Stop and save**, **Pause** or **Resume**, **Microphone** and **Discard**. Turning the microphone on or off leaves the menu open. Discard is in the danger color and asks nothing, since the file goes to the Trash.

Show the person their camera as a round bubble on the desktop from the moment it gives a picture, in the countdown too. Mirror it there, as a person expects of themselves, and never in the video. Put it in the bottom right corner of what is recorded, 24px from each edge and 200px wide, or smaller in a small region. When the open Agent drawer covers part of what is recorded, start it in the bottom right corner of the part left clear, with the same margin. Where that part is too small for it, keep the usual corner. Once the person sees it, it stays where it is when the drawer opens, closes or changes width. A camera turned off and on again starts clear of the drawer too, unless the person moved or resized the bubble, which keeps its place. It has no edge at rest. On hover, while it moves and while the keyboard moves it, draw a two-pixel accent ring inside it. Drag it to move it. Drag its edge or scroll to resize it from 72px to 480px. It never leaves what is recorded, and it takes no keyboard focus. The mark stays over it, so that the sign and Stop are always in reach.

Put a camera in place of the mark's dot from before the camera is opened until after it is closed, also while a recording is paused or saved, beside the microphone or the pause sign when both show, which makes the mark a little wider. In the countdown, and for as long as a camera takes to close after one that was cancelled, show the outlined pill with the camera and **Camera on**. When the count is over before the camera gave a picture, the countdown shows a camera in place of the number and **Waiting for the camera**, for five seconds at the most. The menu gains **Camera**, which stays open as the microphone's row does, and **Move camera** while the person sees themselves. That puts the keys in the menu's place: the arrows move by 10px, with Shift by 60px, **+** and **−** resize, and Enter or Escape is done. Say the place to assistive technology after each key. A camera that goes away takes the bubble along. Say it in a notification and in the row, **Camera lost. Try again**, which looks for that camera alone. A camera that goes while the keyboard moves it gives the keys back to its row.

Show a finished recording in the card a screenshot uses, on the display it was started from, without taking keyboard focus. Give its length and size beside a frame from it. Say why it ended when the person did not stop it, as **Disk almost full**. Keep the frame's place with a video icon until it is read, and when it cannot be. Offer **Open**, **Copy**, **Trim**, **Ask** and **Delete** in that order. Delete moves the file to Trash without asking and leaves **Moved to Trash** with no actions. A file that went another way leaves **File no longer there**, also with none. After a lock, show the card on unlock with its whole time. A finished recording has a card or a notification, never both.

### Trim controls

Give Trim the whole Viewer window: the picture, a track with small pictures of the whole video, the times, and one row of actions. Draw each handle as a grip at least 24px wide in the accent, outside the part that is kept, so the two never cover each other. Dim what is cut and edge what is kept in the accent. Show the frame at a handle in the picture while the handle moves.

Put **Start**, **Keeps** and **End** under the track in monospace, to the millisecond, since a frame is shorter than a tenth of a second. Let the arrows move a focused handle by one frame and Shift with them by a second.

Keep **Play** and the time at the left of the row and **Cancel**, **Replace original** and **Save** at the right, with Save the one filled button. While saving, put the progress, a percentage, the time left once it is known and **Cancel** in the same row. Give an error, or what the new file will not have, a line of its own above the row, where it wraps in full. Say **Finishing…** when all of the video is written and the file is not yet whole. Take **Cancel** away once it can no longer stop the save, and say **Putting the new file in place…**. Ask about a trim that is not saved in that row too, starting on **Keep editing**. Return the focus to the button that was pressed when a save is stopped or fails.

When the Agent records, put the thread's title before the time where the bar has room, and always in the mark's name and at the top of its menu. The menu then has **Stop and save**, **Turn microphone off** while the microphone hears, and **Discard**. It has no Pause and no camera, and the microphone cannot be turned on. A camera the person chose for their own recording while the Agent's runs comes on once theirs has begun. Super+Print stops the Agent's recording and says that it did and to press again to record. An Agent's recording that begins while the person picks or counts down closes neither. The picker covers its mark and leaves the outline of what it records in sight, and the mark shows from the countdown on. When the person's own starts, say **Stopped the Agent's recording to begin yours.** A row that leaves the menu while it has the keyboard gives it to **Stop and save**.

The Agent asks to record on a share card headed **Record window?**, **Record display?** or **Record desktop sound?**, with **Record once**, **Allow in thread** and **Not now**. Say in the card every sound the recording is to have, whether or not it is shared already: what the desktop plays, calls included, and the microphone, which is asked for next. The microphone gets an ask of its own, which names the microphone, what is recorded, for how long and what else is heard. In the thread, show what was recorded, its length and what is heard in it over **Open recording**. That row is all that tells of it: it has no card and no notification.

### Theme choices

The Quick Theme Switcher sits at the bottom edge of the desktop. The **Themes** and **Wallpapers** tabs share a strip of up to five previews. Only show arrows when more choices are available. Put the tone, **All**, **Dark** or **Light**, in one flat segmented control beside search, with the chosen segment in the canvas color inside a line border. Accent stays with the tab and the selected theme. The control is one Tab stop on the chosen tone, and the footer names its keys while it has focus. Keep **Favorites** and **Recent** in the options menu with Theme Studio, and let the first tab name the one that is on. The two combine, search works inside them, and an empty result names the whole filter and offers one step to widen it, which Enter in the search field also takes. Keep the tiles in the same columns when a filter removes the arrows. The footer names the saved design or the trial and its artwork on one line and the next step on a second, and stays that height through a trial. Offer **Keep** once the trial appears on the desktop. **Close** reads **Cancel** during the trial and stays in place. Show the theme name in place of search on the **Wallpapers** tab.

Keep the strip wherever it fits under the bar at the current text size. On a narrower or shorter desktop, show one choice between the arrows. Put the sample beside the name when space allows and leave just the name and selection mark when it does not. Keep the bar clear. Move **Customize** and the tone into the options menu, name the filter in the status line and the search field, and group the filters in one row on short screens. Name the theme each action affects, since the filtered choice and the desktop can differ. Offer **Keep** only while the visible choice identifies the live preview.

The switcher and Settings share a 16∶9 desktop with two sample windows, a bar and a dock. Settings scales it from 224 to 480px wide where the wallpapers fit beside it, and down to a thumbnail next to the name in a narrow window. Put the name, tone and wallpaper title beside the sample, with **Customize** as the one filled action, level with the end of the sample. Give a long name two lines and show the rest on hover. It opens Theme Studio on that theme. Keep the theme's wallpapers in one row as pictures without captions. Size the sample and the pictures so the row ends at the page's edge and level with the sample. **Show all** at the end of the heading opens the ones that do not fit, below the row. Name each one on hover and for assistive technology. Put **All**, **Dark** and **Light** at the start of the row above the gallery and search at its end. An empty result keeps search in place and offers to widen the filter. Keep **Clear search** inside the field.

Show artwork behind the sample windows and five palette dots. Keep the name below the scene in a large tile and beside it in a compact one, with the check at its end. In Settings a card shows the desktop as the theme would leave it: with the kept wallpaper while one is kept, and dimmed and tinted as the desktop is. The favorite star stands at the end of the name there too, so every name starts on one line. Widen the tile with the text size so that themes told apart by their last word, such as High Contrast Dark and Light, keep their whole names, and shorten a longer name in the middle. Label the wallpaper with its title, the same one on every page. Draw the sample on the theme's own colors at once and let the artwork fade in over 160 ms, or appear at once under reduced motion. When the artwork is unavailable, keep the palette sample. Duplicate design names include the source and catalog ID in the accessible label and heading.

Tab stops once in each group. The arrow keys, Home, End, Page Up and Page Down move the focus without changing the choice, and Enter or Space makes it. A choice in Settings applies at once: mark the tile before the write returns, and if it is refused go back and say why. Paging, scrolling and filtering leave the selection alone.

### Wallpapers page

The [Wallpapers page](apps/studio-settings/README.md#wallpapers) and Appearance are two views of one desktop, so they share their parts: the row that stays in view with the tabs and **Undo**, the desktop sample, the card grid, the chips that narrow a gallery, the search field, the check at the end of a card's name and the words of a refusal. A choice, an Undo or a refusal on one page shows on the other. The row holds two tabs, **Desktop** and **Lock Screen**. The wallpaper on show, the prompt and the gallery follow each other and scroll together. Both tabs share the prompt and the gallery. Only what a click applies to and the check on a card follow the tab, so the search, the filter and the place in the gallery stay when it changes.

Show the desktop sample at a quarter of the width, from 224 to 344px, with the wallpaper's name in 23px bold type beside it. Set Fit and Dim in one column and Tint and Keep in a second one that starts on the same lines. Keep the controls right below the name on both tabs, also where the sample is taller than they are. In a narrow window, that goes for **Adjust** and the button beside it. Put them below the sample only where the column beside it is too narrow for both. Keep **Create theme from wallpaper** as a quiet button at the end of the name's row, disabled, not removed, when there is no picture. **Generate** is the only filled button on the page.

On **Lock Screen**, show the lock screen itself in place of the desktop sample: the real one, drawn small, in the shape of the display the window is on, with the time, the person's name and an empty field. Give it about a third of the width, from 240 to 420px, since its parts are small. Set **Layout** above the other controls. Fit and Dim keep their places, and **Follow desktop wallpaper** stands above Tint where Desktop has Keep. While it is on, Fit, Dim and Tint show the desktop's values at 50% opacity and cannot be changed, and the line below the name says that they are the desktop's. A click in the gallery then turns it off and sets the picture in one step. **Lock Now** is a quiet button at the end of the name's row.

Below the wallpaper controls, keep **Dim clock**, **Hide clock with card**, **Hide sign-in card** and **Show card with** available with either wallpaper. Preview the clock and date at the chosen brightness. Keep the card visible in the preview so the person can see the whole layout.

In windows with 1600px or more for the content, put the prompt beside the controls, as tall as they are and 960px wide at most, so that the gallery starts higher. With less than 748px, keep a row of the gallery on the first screen: fold Fit, Dim, Tint, Keep and Follow behind a quiet **Adjust**, leave Layout in view, and show the prompt's options only once the prompt is in use.

The prompt grows to three rows before it scrolls. Time and **Cancel** take the place of **Generate** while a picture is made, so nothing below moves. Say what went wrong on its own line below the prompt, with an icon. A finished picture comes forward by itself only if the person is still at the prompt. Otherwise the footer offers **Show it**. The footer is there only while it has something to say.

A card is a 16∶9 picture with its name and its theme and, on the person's own images, a remove button while the card has the pointer or the focus. Show a name that is cut, or more than two themes, in full in a tooltip. Until a picture arrives, show the gradient of its theme's own colors at its final size, so that nothing moves.

Use a segmented control for a choice between two to four short words that replace each other, such as Fit. Put the segments on one surface with 2px of padding and lift the chosen one. With a high-contrast theme, also give it a two-pixel border. The arrow keys move the choice. Tab passes the group in one step.

A choice, a slider and a switch on this page act at once. A slider shows every step on the sample and saves the one it rests on. Name what a request sends and who receives it beside the button that sends it, before the person presses it.

### Theme Studio

Put the library, the editor and the live preview side by side from about 880px. Below that fold the library behind its button, and below about 620px put the preview behind a tab. Give the editor 340 to 760px and the preview the rest. From 640px of editor width, let the colors stand in two columns. Under 300px of height, move the switches below the preview into a menu beside its tabs. Keep one toolbar with the theme's name in it and no bottom bar. **Apply** is the only filled button. Show **Save** and **Revert** only when there is something to save, and turn **Apply** into a quiet **Applied** with a check while applying would change nothing.

Show a theme in the library as one line: a strip of its canvas, elevated surface, text and accent, its name, and at most a dot for unsaved work, a pencil for an edited original and a check for the desktop. Keep the words for these in the tooltip and the accessible value.

Open a color's picker below its row and keep the row and the preview in view. Lay a contrast notice over the lower edge of the preview, so that the preview holds still while a person drags. Say nothing about contrast while every pair passes. Draw the preview with the shared buttons, switches and icons, the person's fonts and style and the theme's own colors, even when the desktop would repair them, and say so in the notice. Let each scene fill the space it has: the desktop and the controls over the wallpaper, and code and terminal in windows that end on a whole line. Fit, dim and tint the wallpaper as the desktop does.

Mark the wallpaper that **Apply** would put on the desktop. When the desktop keeps one from elsewhere, such as its gradient, mark none, show that one in the preview, and name it in one quiet line below the strip.

Fill an accent dot with the accent it gives in the chosen tone and mood, and leave out a dot that would look like another. Show the theme's name as text that ends in an ellipsis and turns into a field when a person chooses it.

Let the marketplace in Import fill the window like the gallery of Appearance: cards at least 176px wide in a small window and 264px in a very wide one, 16px apart, with the picture, the name and one line for the author and tone. Draw each card from the theme's own colors at once and let its picture fade in over it. Keep the tone, the count and search on one row while they fit. Otherwise give search its own row above the others, and never let a label wrap. Under 300px of height, give each theme one 48px row and let search scroll away with the list. Show a fetch as one bar with its name, the amount and **Cancel**, at the bottom of the page or in the place it belongs to, and leave the rest still. Where they do not fit beside each other, put the amount below the name. Dim the other cards while one is imported. Never reorder the cards under a person who has begun to look, and keep an old list with its age and the reason when it cannot be renewed. Offer **Try again** only where that can help. Say what a click costs before it costs more than a moment: import the colors, name the size of heavy wallpapers and wait. Keep that offer the same height while it downloads, and show it again when the theme is opened later. In a High Contrast theme, outline the chosen segment in the line color.

Never ask when a person opens another theme. Keep the unsaved work and mark its row. Prefer a step that Undo takes back to a question. Ask only before work is gone for good, in a card over the dimmed window with the safe choice in focus.

### Software

Use the 176px sidebar with **Discover**, **Installed** and **Updates** at the top and **System packages** at the bottom. The search field stays above every page. Content is at most 896px wide, 28px between its parts and 8px between a heading and its list. In a narrow or short window a 34px bar holds the page's name, a chevron and how many updates wait. It opens the page list in place, and the page's own heading goes.

Give each view one filled button at most. In a list, **Install** is a 32px button with a 1px edge and **Open** has no edge, so that what is not there yet stands out. On an app's page the same action is the primary one, beside a 72px icon, the name and one line. Put facts below in two columns, the label 132px wide, or stack them in a narrow window.

Draw an app's own icon at 36px in a list and 28px in the result of an update. Set one that a dark theme would hide at 72% of its place in both themes, on a light plate in the dark one. Once an app is installed, show the icon it brings, or its website's. An app from a recipe of the person's own that has an icon keeps that one. The catalog's icon stands in for one that can't be drawn or is still loading. An app with no icon of its own gets the shared symbol on a surface tile of the same size, and a web app the globe.

Show a Void package that has an app by that app's name and icon, with the package's own name beside it in the technical type, small and muted. When there is little room, shorten the app's name first, and the package's only when it does not fit alone. Say below what the package is, in Void's words. Draw these icons at 28px, as the symbol of the packages between them, so that the names line up. Keep a package's own name and symbol when it has several apps and is named for none. In a search, name the other apps in it that match first. List the other apps in a package at the end of its page, each with its icon at 28px, its name and one line, and with a quiet **Open** once it is installed. Name the package, never its app, wherever something installs or removes it.

Mark a web app with **Web app**, small and muted, beside its name in a list. Where a line would name a version and a maker, **Web app** stands in their place. Show no version, size or offer of the Trash for one, since the browser holds all of it.

Put **Add a website** at the head of the **Web apps** tab, in a panel that says what it does. In the form, set the label above each field, 460px wide at most, with 6px between them. Give the address a link symbol and keep its one next step, **Look up**, **Stop**, **Try again** or **Show it**, as a link at its end. The line under the address always holds something, so that the form does not move while a site is read: what to do, how far it is, what is wrong, and in the end the website's host. Never show the name or icon of a website the person adds without its host. The end of a host says whose it is, so never cut a host off at its end: let its line go on in the next, in a row, in the sidebar and in a narrow window's bar. In the sidebar, the host has a line of its own. Where one line is too short for a name too, such as a narrow window's bar, show the host alone. Show the icon the app will have, or the symbol for websites with words that say there is none. Keep **Add** disabled while an icon is on its way, and say so beside the icon.

Show progress where the button was: the step in words, the percentage, a 6px bar and **Cancel**. Repeat it in the sidebar, where it leads back to the app, and in short in a narrow window's bar. An update of everything stands there too on every page but Updates. Leave the bar out while nobody can say how far a step is. Keep the focus in that place from **Install** to **Open**. When a control goes and nothing takes its place, move the focus to the page's name.

Offer the Agent where a search finds nothing, as the one filled button with the Agent's sign on it. Say what became of it in a muted line under the button: that the Agent was asked, or why the words wait in a draft. Once it was asked, a plain **Ask again** takes the filled button's place, also when the person comes back to the search. The search stays as it was. Say only what is known of a place CrowbarOS does not vouch for, never that it is the project's own. On the page of an app the Agent found, a panel under the head has the sign in the Agent's color, says that CrowbarOS has not tested it, and leads to the thread. A recipe that names no thread has the file symbol and claims no author. Name an origin CrowbarOS does not vouch for by its whole address, which wraps and is never cut, and show the commands its recipe runs whole, in the technical type. In a list such an app has **Look over**, which leads to its page, where **Install** is. When the recipe of an installed app has changed, a panel says so, holds the new place and commands in two columns of facts, and ends with a plain **Install again**. The page's own facts stay those of what is installed.

Say a failure on the app's page in a panel under the head: what happened and what to do, with what the programs printed folded under **Details**. On every other page one strip says it, with **Details** and **Dismiss** at its end.

Ask before a removal in a bordered panel on the app's page, never in a dialog. **Cancel** has the focus. Say what goes, what stays and how much room each folder takes, and leave the offer to move them to the Trash unticked. For a web app, say that the browser keeps the site's data and sign-in.

Separate rows with a hairline at 38% of the line color. Set versions, sizes and percentages in figures of equal width, and package names in the technical type. Say that the machine is offline in one strip under the search field, and disable only what needs the network. In a window less than 440px high the strips scroll with the page, so that it keeps its room.

### Style & Text

Put every choice that holds for all themes on one page in this order: Style, Density, Fine-tune, Text, Icons, Cursor, Motion. Beside them, or as a 176px strip above them where the page is narrower than 660px, keep a piece of the desktop in view at its real size with the bar, two windows, the dock and the pointer, so that a choice and its effect are never on different screens. Behind them, show the middle of a 16∶9 display with the wallpaper fitted, dimmed and tinted as it is there. Beside the choices it uses the height it has, up to 720px. Its windows end on a whole row or line and stand at least 12px apart, and the dock drops items before it touches the edge. It stays while the choices scroll. A focused control is never under it, and shows its label above it and 24px of room below. A shortcut to a section puts the section's heading at the top and the focus on the choice in force. On a page with 1040px for the choices, set them in two columns. A label takes a 132px column where there is room and sits above its control otherwise.

Show a choice among a few as a row of options that is one Tab stop. Arrows move the focus and Enter or Space chooses, so that looking changes nothing. Words sit on a quiet track with the chosen one raised from it. Things that look different, such as styles, icons and pointers, are pictures of themselves with the chosen one tinted, ringed and checked. Keep the accent for that ring. Focus is a second ring outside it and never a tint, so the two stay apart where a palette gives them one color. Hide what few people change under **Fine-tune**, and name the value that follows another choice for what it follows: **By style**, **By density**.

Open a long list in place under the control that shows the current choice, with a search field that has the focus and at most nine rows. Show half of the next row where there is more. Choosing leaves it open, so that the next one is a key away, and Escape closes it. Offer what is not installed after what is, under its own heading that names the source, with the size of each, and say below the list how many more there are. Only its **Install** button downloads it. Show how far it is and **Cancel** in the same row, and say what went wrong below the list.

### Setting rows and switches

A switch row pairs its semibold name and explanation with On/Off text and a switch. Group each Appearance switch with its label on a quiet surface with 8px vertical and 12px horizontal padding. Off uses line/text for the track and thumb. On uses accent/on-accent and moves the thumb to the end.

The **Reduced motion** row says “Skip the fade between wallpapers.” This switch is on by default. It takes effect at once.

On [Displays](apps/studio-settings/README.md#displays), lead with the monitor name and keep the connector beside it. Show scale, resolution, refresh rate and logical desktop size together. Give Scale a stepper and preset buttons that wrap in narrow windows. Show Resolution and Refresh rate separately, with a chevron only where a choice exists. Start a mode confirmation on **Revert**. With several displays, fit their arrangement to the available space and use the same numbers on the map and in the Display list.

On [Network](apps/studio-settings/README.md#network), lead with the connected interface and let long addresses wrap. Give each Wi-Fi network one row with a chevron, its status, security type and signal strength. Put the details below the name in narrow windows. Show actions for one network at a time. Keep its name in view with the actions or the passphrase field when they fit.

On [Sound](apps/studio-settings/README.md#sound), the default device comes first in each group. Each device has a name, a percentage, a volume bar and a mute switch. In wide windows, the volume bars line up with a percentage beside each one. The volume bar takes keyboard focus and previews a drag until release. Only the other devices have a **Set default** button. In a compact window, leave room for the first device’s controls. Shorten its name if necessary and show the full name on hover. The other names wrap. The footer identifies a focused device when its name scrolls out of view.

On [Bluetooth](apps/studio-settings/README.md#bluetooth), put power and **Scan** ahead of the device list. Show the connection state and battery level with each name. Include addresses to distinguish identical names. Show actions directly below one device at a time. On a short screen, give the open device the space between the page selector and footer. Let the name wrap in full when the actions close.

On [Input and Power](apps/studio-settings/README.md#input-and-power), give each list of choices one row with the current value and a chevron. Put the value below the name in narrow windows. Open one list at a time, directly below its row. Put a check mark next to the current choice while the focus ring follows the keyboard. In a narrow window, hide the repeated value while its checked option is in the open list. Keep **Natural scrolling** as a single switch and show its On or Off label where it fits. In compact windows, put the live or saved status beside **Refresh**.

On [Default Apps](apps/studio-settings/README.md#default-apps), each category shows its purpose and the name of the app that handles it. Only rows with a choice have a chevron and a tab stop. The open list uses the same check mark and focus ring as Input and Power. The footer explains when choices take effect.

On [Storage](apps/studio-settings/README.md#storage--snapshots), show the root volume first. Give available space more weight than the total. In a narrow window, stack the figures below the mount point and file system, give the snapshot name field a full line and place each Restore button below its snapshot name. Scroll the name and button into view together when they fit. If the window is only tall enough to show the button, match it to the snapshot by number.

### Status, errors and Undo

The footer uses supporting text on the surface color with 8px vertical padding, or 4px in compact windows. Appearance has none: a choice there needs no confirmation, and what shows is what is saved.

**The Undo Rule.** Where a choice applies at once, offer Undo in place of a question before it. Show it as one quiet action with Ctrl+Z, only while there is something to undo. A second Undo brings the change back. If open apps need reopening, name them beside it until the desktop looks as it did before.

Show errors in a separate band above the footer. Let the message wrap. Say what was not done and what to do next, and leave system codes and socket paths to the log. A permission error names the settings directory and explains how to restore permission and retry. In compact windows, open the scrollable message from **Error details**. When the saved appearance cannot be read, put the reason and **Reset appearance** in place of the page, with **Try again** beside it.

### Identity and artwork

The Rookslash vector masters, engraved crow, palette and font commitments remain unchanged. The gallery pairs schematic color previews with thumbnails of the actual wallpapers. Any later placement of the logo or crow follows the [brand-kit geometry, clear-space and artwork rules](docs/branding/crowbaros-brand-kit/README.txt). The detailed crow remains brand artwork, never a functional assistant or notification icon.

### Lock screen

The lock screen shows the time, the date and the sign-in controls over a wallpaper, and no logo. The person picks one of four layouts:

| Layout | Clock and date | Sign-in |
| --- | --- | --- |
| **Centered**, the default | Centered, above the controls | Centered |
| **Left** | At the left | Below them, at the left |
| **Split** | Top left | Bottom right, so the middle stays open |
| **Minimal** | Small, at the top | Compact, at the bottom, without the avatar |

**Wallpaper.** The lock screen follows the desktop: the same picture or plain color with the same Fit, Dim and Tint. The person can give it one of its own from the same gallery, with its own Fit, Dim and Tint. That one stays when the theme or the desktop's wallpaper changes, and a plain color keeps the colors it was chosen in. Every picture is placed the same way as on the desktop, Nightwatch included. If a picture cannot be read, show the desktop's wallpaper, then the canvas color, and never hold back the sign-in controls.

**Color and contrast.** Use the applied theme's palette and style. Put the sign-in controls on a themed surface, with the accent for the caret and the enabled submit button. The field's border is the focus color, and danger after an error. Behind the clock and the date, add only as much soft backing as the picture needs, and only where it needs it: 3:1 for the clock and 4.5:1 for the date, or 7:1 for both in a high contrast theme. A calm picture that passes gets none. Their ink is the theme's text color, or its canvas color where that needs clearly less backing.

**Dim clock** softens the ink of the time and date together, from normal at 0% to 50% dimming. Keep the same contrast minimums. For light ink, darken the backing where needed. For dark ink, stop where further dimming would brighten the backing. Leave the wallpaper and the card alone.

**Type.** Keep Manrope and the lock screen's own sizes, whatever the person's fonts and text size.

**Controls.** Give the name, the masked field and its submit button one place each. An account without a password gets **Unlock** in place of the field. Below them, keep room for a message of two lines, so an error or the quiet **Caps Lock is on** moves nothing. Caps Lock also has its sign in the field, which stays beside an error. On a small display, keep the time on one line, make the card smaller, and let the date and the avatar drop away before the controls crowd.

**Inactivity.** By default the lock screen opens with the sign-in card and pointer hidden. A keypress, mouse movement or a click shows them. Hide them again after 30 seconds of inactivity. Let the person choose a different delay or **Never** to keep them visible from the start. Keep the card up while the field has text or an unlock is pending. Leave the clock and date in place unless **Hide clock with card** is on, in which case only the wallpaper remains.

**Waking the card.** **Show card with** defaults to **Both**. The person can restrict it to **Keyboard** or **Mouse**. Enter can always bring the card back. The key that reveals the card, including its repeats, leaves the field empty. The next key starts the password. A gesture that reveals the card never submits it.

**Displays.** Draw the wallpaper on every display. The clock and the controls are on the primary one, the display with the bar, and move to another when the person clicks anywhere on it. What was typed, the progress, an error and Caps Lock go with them. When their display goes away, they move to another at once. Every other independent display shows only the wallpaper. A mirror repeats its source, including any sign-in controls on it, centered with black bars where needed to keep the picture in proportion.

## Trusted surfaces

### The ask card

Fulcrum draws the ask card itself, on the CPU, from root-owned system fonts. Its words are fixed; [#707](https://github.com/crowbaros/crowbaros/issues/707) is its spec. Every colour, type role and measure is named once, in [`compositor/src/ask/look.rs`](compositor/src/ask/look.rs), whose tests hold every text to 4.5 to 1 on its ground, the title and values to 7 to 1, and no text under 12 logical pixels. The values below are in logical pixels.

**Palette.** When a question first opens, Fulcrum uses the same light threshold as the titlebar. A dark canvas with equal red, green and blue channels, such as Nullkeel Mono, gets the neutral card. The question keeps that palette through a change of desktop or a return to the queue. Each palette has a 1px edge. The scrim behind the card is black at 77%.

| System palette | Card | Title | Sentence | Act rows |
| --- | --- | --- | --- | --- |
| Light | #F7F8FB | #171D28 | #253041 | #E9EDF4 |
| Dark | #10161C | #F4F8FA | #DCE5EB | #0A0F14 |
| Neutral | #1C1C1C | #F6F6F6 | #E4E4E4 | #121212 |

![The same protected question in One Light, One Dark and a neutral palette](compositor/docs/assets/ask-palettes.webp)

**Type.** Manrope for words and IBM Plex Mono, at normal weight, for machine text alone: commands, paths, package and service names, thread IDs, and "sudo" where Fulcrum's own asks name it. Title 20/26 bold (16/22 on a narrow card); the line beneath it 14/20; a sentence 14/21; a row's label 12 semibold beside a 14 value, or 13 mono; the first sentence of an ask that turns asks off 16/24; buttons 14 semibold with their keys at 12.

**Structure.**

- The authority mark: an amber line (3px) across the card's top, and an 18px amber tile with a keyhole cut from it at the title's right. No app may draw either.
- The head: the title names the act; the line beneath says who asked, naming a thread by its title in quotes and its ID in mono, the ID on a smaller line of its own where it would wrap; "2 more waiting" on a chip left of the mark.
- The body: the act's sentence, then its rows in the well, with one label column for the whole card so values line up from act to act. A batch numbers its acts. Changed files are shown the same way. The first section lists every file and whether it is added, changed or removed, so the whole of the act is at the top. A section for each file follows, with a row for each line that goes or comes. An app's system files are shown so too: the first section says what changes, and the ones after it, each named for the app, list every file. In a batch these are parts, and the title counts both: "2 acts as root, in 9 parts". A run of machine text that fits a line is kept whole; a longer one wraps at a `/`.
- The foot: No (Esc) and Yes (Ctrl+Alt+Enter) at the right, each key inside its button; on a thread's ask, "Let this thread act as root…" as a quiet underlined link at the left. An ask to apply files from a delegate’s system copy names that copy and omits this link. Only the person can answer it.

**Two weights.** A one-off act has the amber line (#E8A838), a quiet edge and a green Yes (#1A7350). An ask that turns asks off (YOLO mode, a root allowance) adds a 5px amber band, a warm head (#FFF0D2 on light, #332D20 otherwise), an amber edge and an amber Yes with dark words. When the head has to scroll, the amber band stays in place and the text moves over the card’s ground. The keyhole is always #332D20. On light cards, a 1px #936C30 edge separates the amber tile and stripe from the pale background.

**States.** Yes always reads "Yes". Through the half-second wait it is a faint wash of its own colour in a faint outline, its words still readable, with a bar along its foot that fills over a rail. A long act scrolls whatever is asked, and a yes needs no scrolling: a 24px fade at each scrolling edge, a line under the head once scrolled, and a 6px thumb in a track.

**Placement and size.** At most 520 wide and 640 tall, 24 from what it dims for the person's own ask, which dims every display, and 12 for a thread's, which dims the Agent's surface alone. Below 360 wide the card is narrow: 12px padding, labels stacked above values, keys under their words, and "Let this thread act as root…" left out wherever it would make the act scroll. The narrowest region, 240 by 300, holds a two-row act with no scrolling at 1x and 2x.

**Elevation.** The ask card is the one surface with an authored shadow, a soft drop 24px around it, so it stands above the Agent's own cards.

**The Trusted Rule.** Only the canvas tone guides the choice among Fulcrum’s system palettes. Themes supply no ask colors, fonts or artwork. No app may use the amber mark, its keyhole or the card’s layout.

### The identity check

Fulcrum also draws the card that asks for the person's password when an app such as 1Password wants to know that it is them. It uses the ask's palettes, type, shadow and scrim, and must never pass for an ask, since the two are answered in different ways.

| An ask | An identity check |
| --- | --- |
| The amber line and the keyhole | Neither. A plain 1px edge all round, and a 36px round person mark at the title's left |
| Yes, with Ctrl+Alt+Enter, and never a password | A password field, **Continue** on Enter and **Cancel** on Esc |
| A green or an amber Yes | Continue in the title's color on the card's, with no green and no amber |

- **Words.** The title is always "1Password wants to check that it's you", with the app's name. The sentence under it is fixed for each thing the app asks for, and says that nothing changes on the machine. The words that came with the request stand in a well under "The request says", never under the app's name, since another program can have chosen them. They show as a caller's words do in an ask: escaped, on no line of their own making, and cut at 160 characters.
- **The field.** Its label is above it: "Your CrowbarOS password". A 2px ring in the title's color says that it has the keyboard. It shows one 8px dot for each character, 22 at most. Room kept free below it, enough for the longest of these at the card's width, says "Wrong password. Try again.", "Caps Lock is on.", "Checking…" or "1Password stopped asking.", so nothing moves. What went wrong is red, #FF8A80 on dark and #B3261E on light, and always in words.
- **Continue** is a quiet wash until something is typed.
- **When the app stops asking**, the card says so and stays until Esc, Enter or 3 seconds with no key, and 10 seconds at most, so the rest of a password does not land in the window beneath. A card nobody has seen yet goes without a word.
- **Size.** 520 wide, on the display with the pointer. It never scrolls. Where it has too little height it takes the narrow ask's spacing, then leaves out the request's words, then the sentence. The title, the field and both buttons always show.

## Do's and Don'ts

### Do:

- Do preserve the approved Nullkeel colors, supplied Rookslash masters and established font families.
- Do pair filled accents with on-accent text and use each palette's dedicated focus color on pale surfaces.
- Do accompany selected and enabled states with visible labels, border treatment and switch position.
- Do keep the native footer reachable as content scrolls at the minimum window size.
- Do preserve the existing brand-viewer design record within its own surface.

### Don't:

- Don't replace the approved identity or redraw the wordmark from ordinary text.
- Don't use Steel for normal body copy or turn the accent into a large reading surface.
- Don't let focus disappear into a selected fill or border.
- Don't claim that a neutral theme calibrates a display or themes third-party applications.
- Don't inherit concept-only controls, artwork treatments or web breakpoints as implemented native behavior.
- Don't treat component-preview HTML as evidence of native accessibility, final runtime validation or a web platform.
