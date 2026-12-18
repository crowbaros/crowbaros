# Proposed Appearance issues

[Roadmap and acceptance journeys](roadmap.md) · [Architecture](architecture.md)

These are local drafts. A code such as A01 identifies a row on this page.
Each row gives a proposed title, direct prerequisites and the test or
observation that closes it. A dash means the work can start independently.
Use the linked milestone for context and the detailed design for behavior.

When authorized to publish, check for existing work first. Use the
[issue tracker conventions](../agents/issue-tracker.md) for parent issues
and blocking relationships and the [triage roles](../agents/triage-labels.md).
Split repeatable work by app, asset family or format as indicated. Keep
each pull request focused on one outcome, including its tests and docs.
Claim a free issue before implementation.

## 1. Foundation

Start with [A01](#first-issue-brief). It needs neither new theming features nor Lever changes.
A02 and A03 can be designed against the same fixtures. Land changes to the
shared readers and writers in dependency order. Use the existing action
discovery path for the Agent. Keep work on harnesses and thread state separate.

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A01 | Preserve the selected theme on unrelated Settings saves | — | Reproduce the reset via Settings, then keep custom colors, ID and wallpaper through a motion edit and a Studio Mode round trip |
| A02 | Record the full identity and source of an appearance | — | Resolve two dark IDs, a bundle image, a personal photo and an image with unknown origin distinctly in shared reader fixtures |
| A03 | Serialize catalog, Settings and Viewer writes | A01, A02 | Interleave two saves under a common lock. Merge disjoint edits and report overlapping fields without losing a draft |
| A04 | Save each appearance in one versioned record | A03 | Test fresh defaults, first save, restart, concurrent edits, interrupted writes, damaged or unsupported records and missing assets |
| A05 | Make app settings recoverable after a commit | A04 | Inject failures before and after publication. Retry only the newest managed outputs without duplicating history |
| A06 | Expose catalog identity and application through named actions | A04 | CLI, generated schemas, launcher service and library select and report identical IDs and revisions |
| A07 | Select any installed theme in Studio Settings | A06 | Include custom themes and all their backgrounds. Changing motion preserves a selection made elsewhere |
| A08 | Publish committed appearance changes to participating clients | A04 | Remove periodic checks in the UI, shell and portal. Verify initial subscription, coalescing, reconnect and idle behavior |
| A09 | Preview a desktop appearance without saving it | A05, A06, A08 | Try, cancel, expire and terminate an owner. Preserve other edits and leave generated files and portal state untouched |
| A10 | Keep private revision history and support selective Undo | A04 | Restore a named change, detect overlaps and retain the last 30 appearances plus pins across restart |
| A11 | Provide a known-good appearance from the terminal and Fulcrum | A06, A10 | Use embedded defaults with a corrupt catalog. Keep custom work and accessibility settings. Test the chord and protected surfaces |
| A12 | Prove one change through every interface | A07, A09, A10, A11 | Cover the [foundation journey](roadmap.md#1-foundation) with contract and integration tests. Identify which visual observations still need a requested run |

### First issue brief

**A01 · A motion or Studio Mode edit keeps the installed theme.** Start in
[Settings](../../apps/studio-settings/src/pages/appearance.rs) and the
[save path](../../libs/crowbar-actions/src/appearance/store.rs). Install a
fixture theme with a distinctive palette and second background. Use the
same checked save as the page. Prove the failure by reading the resulting
active identity, colors, wallpaper and motion preference. Repeat with
Studio Mode enabled and then disabled. An explicit switch to a built-in
must still work. Include the unsaved preview in the regression coverage.
Do not introduce a new file format or action for this fix.

## 2. Everyday experience

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A13 | Give Appearance a live preview and searchable installed gallery | A07, A09 | Select, inspect and reset by keyboard with visible focus, selection and dirty state |
| A14 | Browse live themes and backgrounds in the shell | A09 | Try favorites and recents, type to filter, cancel and restore focus. Preserve Super+W with modifiers |
| A15 | Pin a personal photo and return to theme wallpapers | A07, A09 | Viewer, Files and Settings agree on source and pin. Cycling respects the pin. Unpin restores the last theme background |
| A16 | Restore a prior appearance from safe thumbnails | A10, A13 | Browse, compare, pin and remove entries with fixture-only thumbnails and clear missing-asset handling |
| A17 | Coordinate transitions and skip stale images | A14, A15 | Rapid arrows end on the correct selection, reduced motion is immediate and rendering stops when still |

## 3. Signature collection

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A18 | Publish the versioned schema and offline validator | — | Parse both [examples](theme-spec.md), reject bad IDs, unknown fields, duplicate keys and broken color or asset references |
| A19 | Resolve variants, pinned parents and v1 imports | A18 | Preserve existing IDs and colors. Reject cycles, missing ancestors and over-budget chains. Flatten a derived theme |
| A20 | Build the repeatable visual review scenes | — | Use synthetic content and test contrast, focus, ANSI and status roles across variants. Document the requested capture procedure |
| A21 | Deliver the full Nullkeel family | A19, A20 | Check Dark, Light, Black, Paper and Mono, legacy Warm Paper and independent Studio Mode against the brand kit |
| A22 | Curate each additional original and community family | A19, A20 | One issue per family. Verify provenance, license, authored colors, light treatment where available and wallpaper crops |
| A23 | Keep the core collection usable offline | A21, A22 | Audit all sixteen families, report installed bytes and confirm default art, fonts and fallback behavior without a network |

## 4. Personalization

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A24 | Explain and lock individual appearance values | A13, A19 | Test every [precedence rule](architecture.md#which-value-wins), remembered theme adjustments, reset and lock release |
| A25 | Add independent visual styles and density | A24 | Preview six styles and three densities with opaque fallbacks, including bar and dock choices. Preserve interaction and window placement |
| A26 | Negotiate frame materials and effects with Fulcrum | A09, A25 | Exercise both sides of wire fixtures, opaque fallback and reduced effects. Protected asks remain unchanged |
| A27 | Apply typography, icon and cursor choices | A24 | Split by component. Verify preset overrides, missing fonts, small icons, cursor sizing and readable fallbacks |
| A28 | Keep access preferences above custom styling | A24 | High contrast and reduced motion survive profile inputs, app overrides, custom variants and recovery |
| A29 | Style the Agent drawer while preserving its signals | A20, A24 | Check code, messages, action output, activity and attention states with the mark and Stop still recognizable |

## 5. Creation

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A30 | Create editable drafts from a blank theme, duplicate or image | A19, A24 | Picker, drop and Files produce the same deterministic four studies. Save without applying and reopen the draft |
| A31 | Edit semantic colors and linked roles | A28, A30 | Exercise all color formats, eyedropper, relinking, companion generation, contrast repair and simulation with Undo |
| A32 | Compare two drafts in the desktop simulator | A20, A30 | Compare representative scenes by keyboard or divider, preview on desktop and cancel without persisting |
| A33 | Generate local wallpapers from palette and seed | A30 | Reproduce each generator with the same seed, change composition and enforce bounded work and idle rendering |
| A34 | Export a portable design with attribution | A19, A30 | Flatten dependencies, show exclusions, omit personal assets and reload permitted content in an empty catalog |

## 6. Agent integration

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A35 | Prepare and compare Agent-created alternatives | A12, A31, A32 | Ask for three warmer variants, respect locks, expose editable drafts and leave saved appearance alone |
| A36 | Restore an Agent edit without disturbing later work | A16, A35 | Resolve a dated request, clarify ambiguous matches and surface conflicts when undoing only one change |
| A37 | Offer artwork where a harness supports it | A33, A35 | Respect sharing choices, support cancellation and keep local creation usable without a Model |

## 7. Ecosystem

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A38 | Validate and install local and pinned remote releases | A18, A19, A34 | Test archive limits, asset paths, ID collisions and digest mismatch. A refusal changes no installed or active design |
| A39 | Preview, pin, accept and roll back theme updates | A10, A24, A38 | Retain compatible overrides, explain conflicts and never silently change the active release |
| A40 | Import existing color formats | A30, A38 | One issue per [source format](theme-spec.md#assets-and-interchange). Show inferred roles and skipped fields without running source scripts |
| A41 | Choose an appearance per app | A05, A24 | Follow, light, dark, specific theme and opt-out honor locks and preserve existing personal configs |
| A42 | Support each compatible app or toolkit | A41 | One issue per target below. Exercise reload, restart, failure, opt-out and clean removal using isolated fixtures |
| A43 | Fetch optional art and font packs on demand | A23, A38 | Show size and rights before download. Verify integrity and keep offline fallback usable after interruption |

Start A42 with the existing Foot, Ghostty, GTK 3 and GTK 4 integrations
and the portal's color preference. Evaluate Qt, Chromium, Firefox, Neovim,
VS Code, Zed, btop, tmux and OpenCode separately. Record supported versions
and the actual scope of each integration. Where no supported mechanism
exists, state the limitation and leave personal files alone.
Google Chrome follows the portal's color scheme. CrowbarOS writes no Chrome
file, and Chrome's `Classic` theme with an explicit mode is the opt-out
([record](../development/google-chrome-appearance-2026-12-18.md)).

## 8. Advanced experience

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A44 | Inspect and edit a desktop element in place | A25, A26, A29, A32 | Select each allowed component by pointer and keyboard. Cancel and restore focus. Exclude protected surfaces |
| A45 | Save and restore named appearance profiles | A24, A41 | Compare two profiles, apply one and preserve global locks and local display settings |
| A46 | Schedule variants and profiles with visible rule order | A11, A45 | Exercise time, solar times, weekdays, display, power and app launch. Test missing location, time changes, simultaneous matches, manual edits and pause |
| A47 | Manage wallpapers per display and time of day | A15, A24 | Test hotplug, fit modes, brightness, dimming, blur, rotation and optional accent extraction under a lock |
| A48 | Share chosen personalization across paired machines | A39, A45 | Requires OS pairing and the Agent's home. Test explicit asset selection, offline conflict handling and exclusion of local history and display assignments |

## 9. Community

| ID | Proposed issue | Needs | Proof |
| --- | --- | --- | --- |
| A49 | Define a curated catalog and contribution checks | A20, A38, A39 | Validate attribution, preview images, release digest, supported apps and review process on sample submissions |
| A50 | Browse and try community designs in Theme Studio | A32, A49 | Browse without an account, try, cancel, install and roll back. Preserve installed choices when the catalog is unavailable |
