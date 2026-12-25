# Appearance roadmap

[Overview](README.md) · [Proposed issues and dependencies](issues.md)

The [redesign](redesign.md) replaced parts of this plan and orders the work
that remains. These are the delivery milestones for Appearance. The [OS milestones](../VISION.md#what-we-build-first)
keep their order. Each stage leaves a usable desktop. The milestones group
outcomes for review. The issue dependencies identify work that can proceed
in parallel. For example, an artist can prepare wallpapers while the shared
actions are being built.

## 1. Foundation

**Outcome.** All entry points agree on what is active. A person can try a
different appearance and take it back. Use the existing theme format and
controls to prove the behavior before expanding them.

**Acceptance journey**

1. Save a custom theme with two backgrounds in Theme Studio.
2. Select it and the second background in Studio Settings.
3. Check the actual ID, palette and background across Settings, the shell,
   Fulcrum's frame colors, a default app and the terminal query.
4. Change only reduced motion. The ID, colors and second background stay
   intact.
5. Preview another theme and cancel. Repeat with the preview owner killed.
   Compare committed state and generated files before and after.
6. Apply Nord with `crowbar theme apply nord`. See one committed change.
7. Ask the Agent which theme is active. Its action reports Nord.
8. Ask the Agent to restore the previous appearance. Verify the custom
   theme, second background and unrelated motion choice.
9. Restart the desktop and check the same values. On a fresh account,
   interrupt the first save and confirm the desktop sees either the defaults
   or one complete saved choice.

Also exercise a refused Settings choice, failed write, interrupted integration,
missing theme and recovery without a working GUI. One Undo takes back the
last change.

## 2. Everyday experience

**Needs** the catalog, reversible trials and event delivery from stage 1.

**Outcome.** People can switch, keep and recover appearances
without opening a creation tool. Studio Settings, the shell and Viewer use
the [same rules](experience.md#choose).

**Accept when** keyboard search, favorites, recent choices, fast navigation,
Enter and Escape all work. A pinned photo survives a switch. Releasing it
restores the theme background. A stalled decode cannot paint a previous selection. A still
desktop stops drawing. Reduced motion skips transitions.

## 3. Signature collection

**Needs** the catalog and a stable authoring schema for distribution.
Art studies and license review can start independently.

**Outcome.** Nullkeel anchors the [seventeen families](design.md#the-collection).
Publish the v2 schema, validator, reference bundles and asset inventory.

**Accept when** every included release passes format, provenance, contrast,
offline fallback and visual review. All licensed target palettes and core
Nullkeel assets work offline. Measure Base's size impact. Missing rights
or unreviewed assets remain explicit gaps. Existing theme IDs still work.

## 4. Personalization

**Needs** versioned defaults and safe preview.

**Outcome.** Mix any theme with one desktop-wide choice of style, density,
fonts, text size, icons, cursor, spacing, bar and dock settings.

**Accept when** a chosen font survives switching, editing and resetting a
theme. Check a High Contrast theme, long labels and a missing font.
A theme cannot alter protected prompts or window behavior.

## 5. Creation

**Needs** v2 round trips, the component editor and sample scenes.

**Outcome.** Theme Studio opens any theme for editing and supports a blank
theme, duplication, file picker, drop, image studies, linked colors and a
live preview. Authors can save without applying and export a portable copy.

**Accept when** a single local image yields Natural, Muted, Vivid and
Monochrome studies. Edit and relink an accent, repair contrast, create the
light or dark counterpart and save. A clean catalog loads the flattened export with the
same permitted assets. Cancelling leaves the live desktop unchanged.

## 6. Agent integration

**Needs** theme editing actions. Basic action access starts in stage 1.

**Outcome.** The Agent can interpret a request to design, apply or undo
using the [same actions](architecture.md#action-contracts).

**Accept when** “Make me a warmer Nord” produces an editable theme and
leaves the desktop alone. Applying it and undoing brings back the desktop
as it was. Exercise
a harness without image generation and a desktop without a reachable Model.

## 7. Ecosystem

**Needs** validated packages and managed outputs.

**Outcome.** Import existing color schemes, install local and pinned remote
packages, review updates and use supported app integrations.

**Accept when** each supported format has a conversion fixture and a report
of inferred or skipped roles. A malformed package fails before activation.
Existing personal configs survive install and reload failure.
A pinned version stays put and an accepted update preserves the person's
edits of the theme.

## 8. Advanced experience

**Needs** inspection and recovery. Synchronization also depends on paired
machines and the Agent's home in the OS vision. Deliver local editing
independently of pairing.

**Outcome.** Pick a shell element to edit and optionally carry selected
choices to another machine.

**Accept when** recovery pauses wallpaper rotation. A second machine
receives only opted-in themes, favorites, typography and explicitly
selected artwork. Its display assignments, hardware preferences and private
photos remain its own.

## 9. Community

**Needs** remote validation, attribution, update review and a distribution
process. Local themes and direct installs work without a gallery.

**Outcome.** Theme Studio can browse a curated GitHub-backed catalog with
screenshots, author, license and app support. A contributor can submit a
release by pull request. Browsing requires no CrowbarOS account.

**Accept when** a reviewed entry can be tried, canceled, installed, pinned,
updated and rolled back. Reject a digest mismatch. A removed listing or
unreachable catalog must leave installed themes usable.

## Evidence for each change

Use the smallest automated check that can fail for the change. A bug fix
includes a regression test that first fails. Exercise shared contracts in
all readers and run the [repository checks](../../AGENTS.md#checks) for
touched crates and affected callers. Test the schema and package examples
as fixtures when implementing them. Use synthetic content in tests.

The desktop journeys describe what future changes must demonstrate.
Graphical lab runs and captures are by request. Record the exact revision,
evidence and gaps when a run is requested. Keep old evidence intact.
No graphical run is a pull request gate.
