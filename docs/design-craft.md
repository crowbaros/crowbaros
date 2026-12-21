# Craft guide

Defaults for building UI that is clear and easy to use. They're starting points. Follow the
project's existing design system where one exists, and break a rule when the
brief gives a reason.

## Hierarchy

- One primary action per view, and it's the only filled accent button.
- Squint test: blur the screenshot. The most important thing should still
  stand out, and the eye should land on it first.
- Make secondary things recede with a softer color before making them
  smaller. Change one property (size, weight, or color) at a time.
- Group with space before boxes. Remove boxes inside boxes.

## Layout and spacing

- Use one spacing scale on a 4px base: 4, 8, 12, 16, 24, 32, 48, 64.
- Space between groups is at least twice the space inside a group.
- Align to a few shared edges. Keep body text left-aligned; center only short
  headings or empty states.
- Keep prose to 50-80 characters per line. Cap content width on wide screens.
- Match density to the work: expert tools can be dense (list rows of
  28-36px), occasional-use apps can breathe.
- Keep headers, toolbars, and sidebars the same size on every screen.
- On narrow screens, decide what collapses, what stacks, and what reorders.
  The top task's content comes first; secondary panels move below or behind
  a tab. Tables become lists of key fields, not squeezed columns.

## Typography

- One type family, or two at most. Use monospace only for code and data.
- Use about five sizes, for example 12, 14, 16, 20, 28. App body text is
  usually 14-16px.
- Use weights 400, 500, and 600. Avoid light weights at small sizes. Bold is
  rare.
- Line height 1.4-1.6 for body text and 1.1-1.25 for headings. Tighten
  letter spacing slightly on large headings.
- Use tabular numerals where numbers line up: tables, timers, prices.
  Right-align numbers in tables so the digits line up.
- Use sentence case for labels, buttons, and headings.

## Color

- Neutrals do most of the work. Build a gray ramp of 10-12 steps, tinted
  slightly toward the brand's warmth or coolness.
- Use one accent color, for the primary action, focus, selection, and links.
  Don't use it as decoration.
- Use red, amber, and green only for meaning (danger, warning, success),
  never alone: pair them with an icon or text.
- Contrast: 4.5:1 for text, 3:1 for large text, icons, borders of inputs,
  and focus rings. Muted text that carries information still needs 4.5:1.
- Name colors by role (background, surface, raised, border, text, muted
  text, accent, danger) and use the roles in code, not raw values.
- Dark mode is its own design, not an inversion:
  - App backgrounds around `#0f0f0f` to `#181818`, not pure black.
  - Raised surfaces get lighter, since shadows barely show on dark.
  - Body text around `#e4e4e4` to `#eeeeee`, not pure white.
  - Borders as white at 6-12% opacity.
  - Accents slightly less saturated than in light mode.
- Easy on the eyes means: no large saturated areas, no harsh pure
  black-on-white panels for long reading, no busy backgrounds behind text.

## Depth, borders, and shape

- Separate areas with one main tool: borders, background shifts, or shadows.
  All three together is noise.
- Keep dividers and card borders quiet: about 8-12% lightness difference
  from the surface. A border that is the only edge of an input or control is
  not decoration and needs 3:1 contrast; otherwise give the field a filled
  background.
- Use one radius scale. A nested element's radius is the outer radius minus
  the padding between them.
- Shadows are soft, layered, and share one light direction. Keep elevation
  for things that float: menus, popovers, dialogs, toasts.

## Components and states

- Every interactive element has default, hover, pressed, focus-visible,
  disabled, and loading states where they apply. The focus ring is clear,
  for example 2px accent with a 2px offset.
- Hit targets are at least 24x24px with a mouse and 44x44px for touch.
- Buttons: primary, secondary, ghost, and destructive variants. Each size has
  one height. Labels are verbs that say what happens ("Create project", not
  "OK").
- Inputs: label above, help text below, and an error that says how to fix it.
  Keep what the user typed.
- Empty states say what goes here and offer the action that fills it.
- Loading: show a skeleton shaped like the content if loading takes more than
  about 300ms. Don't let the layout jump when content arrives.
- Errors say what happened and what to do next, without blaming the user.
- Test content at its extremes: empty, one item, hundreds of items, very long
  names, large numbers, missing images. Truncate with an ellipsis and show
  the full text on hover or in detail.

## Icons and images

- Use one icon set at one stroke weight, sized to the text (16, 20, or 24px),
  and centered optically, not just mathematically.
- Label icons for actions that aren't universal, or at least give them a
  tooltip.

## Motion

- 100-200ms for feedback such as hover and press. 200-300ms for panels and
  dialogs. Ease out when things enter.
- Motion shows what changed and where things went. Don't add decoration.
- Respect `prefers-reduced-motion`.

## UX

- Ten-second test: a new user can tell what this is and what to do first.
- Make frequent tasks short. Give expert tools keyboard shortcuts and a
  command palette.
- Give feedback within 100ms of every action. Use optimistic updates where
  it's safe.
- Prefer undo to a confirmation dialog. Confirm only destructive actions that
  can't be undone, and name the thing being destroyed.
- Always show where the user is. Keep navigation in the same place.
- Use the user's words, not the system's. Use one term for each concept.
- Accessibility: semantic elements, labels on every control, a keyboard path
  through every flow, visible focus, alt text, and no meaning carried by
  color alone.

## What makes UI look generic or machine-made

Avoid these unless the brief asks for them:

- Purple-to-blue gradients, glassmorphism, and glow effects with no purpose.
- Emoji used as icons.
- An unchanged component-kit default (stock shadcn/ui, Tailwind UI, or
  Bootstrap look) with nothing of the product in it.
- Every card with a border, a shadow, and a 16px radius.
- A marketing-style hero section on a tool people use every day.
- Grids of identical cards for content that isn't equal in importance.
- Several accent colors competing, or badges and pills on everything.
- Filler copy: lorem ipsum, "Welcome back!", "Unlock your potential".
- Everything centered.
