# Appearance roadmap

[Overview](README.md) · [Proposed issues and dependencies](issues.md)

These are delivery milestones for Appearance. The [OS milestones](../VISION.md#what-we-build-first)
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
4. Change only reduced motion. Toggle Studio Mode twice. The ID, colors
   and second background return intact.
5. Preview another theme and cancel. Repeat with the preview owner killed.
   Compare committed state, history and generated files before and after.
6. Apply Nord with `crowbar theme apply nord`. See one committed change.
7. Ask the Agent which theme is active. Its action reports Nord.
8. Ask the Agent to restore the previous appearance. Verify the custom
   theme, second background and unrelated motion choice.
9. Restart the desktop and check the same values. On a fresh account,
   interrupt the first save and confirm the desktop sees either the defaults
   or one complete saved choice.

Also exercise a stale Settings draft, failed write, interrupted integration,
missing theme and recovery without a working GUI. Deliver basic Undo here.
The visual history browser follows in stage 2.

## 2. Everyday experience

**Needs** the catalog, reversible trials and event delivery from stage 1.

**Outcome.** People can switch, compare, keep and recover appearances
without opening a creation tool. Studio Settings, the shell and Viewer use
the [same rules](experience.md#choose).

**Accept when** keyboard search, favorites, recent choices, fast navigation,
Enter and Escape all work. A pinned photo survives a switch. Releasing it
restores the theme background. History shows safe thumbnails, pins and
restore. A stalled decode cannot paint a previous selection. A still
desktop stops drawing. Reduced motion skips transitions.

## 3. Signature collection

**Needs** the catalog and a stable authoring schema for distribution.
Art studies and license review can start independently.

**Outcome.** Nullkeel anchors the [sixteen families](design.md#the-collection).
Publish the v2 schema, validator, reference bundles and asset inventory.

**Accept when** every included release passes format, provenance, contrast,
offline fallback and visual review. All licensed target palettes and core
Nullkeel assets work offline. Measure Base's size impact. Missing rights
or unreviewed assets remain explicit gaps. Existing theme IDs still work.

## 4. Personalization

**Needs** field resolution, versioned defaults and safe preview.

**Outcome.** Mix styles, palettes, fonts, icons, cursor, window materials,
spacing, bar and dock settings. Inspect and lock individual values.

**Accept when** a locked font survives switching themes, changing profile
inputs in a fixture and resetting a theme. Check Glass with and without
blur support, a high-contrast override, long labels and a missing font.
A theme cannot alter protected prompts or window behavior.

## 5. Creation

**Needs** v2 round trips, the component editor and sample scenes.

**Outcome.** Theme Studio supports a blank design, duplication, file picker,
drop, image studies, procedural art, linked colors and an interactive
simulator. Authors can save without applying and export a portable copy.

**Accept when** a single local image yields Natural, Muted, Vivid and
Monochrome studies. Edit and relink an accent, repair contrast, compare
variants and save. A clean catalog loads the flattened export with the
same permitted assets. Cancelling leaves the live desktop unchanged.

## 6. Agent integration

**Needs** draft and comparison actions. Basic action access starts in stage 1.

**Outcome.** The Agent can interpret a request to design, compare, apply
or undo using the [same actions](architecture.md#action-contracts).

**Accept when** “Give me three warmer versions of Nord and keep my font”
produces three editable choices, respects the lock and commits nothing.
Applying one and undoing it preserves an unrelated manual change. Exercise
a harness without image generation and a desktop without a reachable Model.

## 7. Ecosystem

**Needs** validated packages, application preferences and managed outputs.

**Outcome.** Import existing color schemes, install local and pinned remote
packages, review updates and opt into supported app integrations.

**Accept when** each supported format has a conversion fixture and a report
of inferred or skipped roles. A malformed package fails before activation.
Existing personal configs survive install, reload failure and opt-out.
A pinned version stays put and an accepted update preserves adjustments.

## 8. Advanced experience

**Needs** inspection, profile resolution and recovery. Synchronization
also depends on paired machines and the Agent's home in the OS vision.
Deliver local editing, profiles and rules independently of pairing.

**Outcome.** Pick a shell element to edit, save a profile, schedule it
and optionally carry selected choices to another machine.

**Accept when** a manual edit wins over a scheduled switch, conflicting
rules have a visible winner and recovery pauses automation. A second
machine receives only opted-in designs, favorites, profiles, adjustments,
typography and explicitly selected artwork. Its display assignments, local
history, hardware preferences and private photos remain its own.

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
