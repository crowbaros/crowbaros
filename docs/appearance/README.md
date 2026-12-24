# CrowbarOS Appearance

**Design and implementation plan.** The [vision](../VISION.md#appearance)
sets the product direction. The [architecture guide](../architecture.md#appearance)
sets the boundaries. The nine milestones here belong to Appearance and leave
the [OS milestones](../VISION.md#what-we-build-first) in their existing order.

A person opens the theme switcher over Files and the Editor. They try Nord,
then Afterglow. Their photograph stays in place. Escape brings back their
desktop. A week later they ask the Agent to make a warmer version of Nord.
The result opens in Theme Studio, where they can change one color, keep it
under a new name and switch back to the original at any time.

That trip through the desktop should require one choice at a time. Someone
who only wants a new wallpaper can stop there.

## Where to start

| For a question about | Read |
| --- | --- |
| The streamlined Appearance, Wallpapers, and Theme Studio redesign plan | [Appearance, Wallpapers, and Theme Studio redesign](redesign.md) |
| What a person sees, what sticks and what Escape does | [Use and customize the desktop](experience.md) |
| What an author can distribute and how a palette resolves | [Theme specification](theme-spec.md) |
| Who owns a change, how clients agree and how to recover | [Architecture and action contracts](architecture.md) |
| What ships, how it looks and how to review it | [Art direction and quality](design.md) |
| Palette sources, wallpaper choices, notices and review gaps | [Collection review](collection.md) |
| What to deliver first and how to tell each milestone is done | [Roadmap](roadmap.md) |
| What can proceed independently and what each change must prove | [Proposed issues](issues.md) |

## What exists

The [theme library](../../libs/crowbar-theme/README.md) and
[shipped catalog](../../base/desktop/themes/) include the full [Nullkeel family](nullkeel.md) and Warm Paper.
The top-bar palette button offers [44 choices in 16 families](collection.md#offline-installation)
without a network, including seven other originals and eight community families.
On a new account, choose **Ember** for its dark palette and Open Vein.
[Theme Studio](../../apps/theme-studio/README.md) starts from a blank design,
an installed theme or a picture. [Edit linked colors](../../apps/theme-studio/README.md#edit-colors),
generate a companion and review the contrast in your design.
[Try three warmer versions](../../apps/theme-studio/README.md#compare-warmer-versions)
of a theme with your fonts. The same [suggestions](../../libs/crowbar-actions/README.md#warmer-suggestions)
are available through the action catalog.
[Compare two drafts](../../apps/theme-studio/README.md#compare-drafts)
in the same scenes or try a saved draft on the desktop for up to two
minutes. Save a private draft, reopen it and add a copy to the library
without changing the desktop. [Apply a draft](../../apps/theme-studio/README.md#apply-a-draft)
to add it to the library and select it in one reversible desktop change.
[Install a local folder](../../apps/theme-studio/README.md#install-a-theme)
in Theme Studio or use the [command](../../libs/crowbar-actions/README.md#install-a-theme)
for a tar, tar.gz or a release pinned to a GitHub commit and digest.
Installation leaves the current desktop in place.
The [shell](../../apps/shell/README.md) and
[appearance actions](../../libs/crowbar-actions/README.md#themes-and-backgrounds)
can switch installed themes and cycle backgrounds. Use `crowbar theme list`
to find a theme and its pictures. `crowbar appearance get` shows the saved
choice and revision, even in Studio Mode.

[Studio Settings](../../apps/studio-settings/README.md#appearance) lets you
search the gallery, try any installed or personal design and choose its
wallpaper by keyboard or pointer. Inspect the variant and picture source,
reset the theme or open Theme Studio with your draft still in Settings.
The desktop preview stays local until you save. Studio Mode keeps the
underlying choice visible by name. A new account starts with
Nullkeel Dark and Signal Feather. From the first save, every reader uses the
[same published revision](architecture.md#storage-and-first-save).
The shell, native apps, Settings and portal [subscribe to changes](architecture.md#apply-preview-and-recovery).
They wait for an event while the desktop is still.

[High contrast and reduced motion](../../apps/studio-settings/README.md#high-contrast-and-reduced-motion)
apply across themes and previews. Either switch skips wallpaper fades.
**Contrast adjusted** means the desktop repaired an unreadable palette.
Theme Studio keeps the original colors.

Use **Ctrl+Shift+W** in [Viewer](../../apps/viewer/README.md),
[Files](../../apps/files/README.md) or Studio Settings to pin a personal
picture across themes. **Follow theme wallpaper** (**Ctrl+Alt+W**)
returns to that design's last background. The [wallpaper commands](../../libs/crowbar-actions/README.md#personal-pictures)
work from a terminal too.

Press **Ctrl+H** on Appearance to [compare two saved choices](../../apps/studio-settings/README.md#appearance-history)
on sample desktops. Pin a choice, remove an old entry or restore a
revision and undo the restore. You can also find a change with
[`crowbar appearance history`](../../libs/crowbar-actions/README.md#history-and-undo).
`crowbar theme undo` reverses the latest edit.
Give it a revision number to undo an earlier edit and keep unrelated work.
History stays on this account. Pin a choice to keep it past the last 30 changes.

To try a theme across the desktop, run [`crowbar theme preview nord`](../../libs/crowbar-actions/README.md#desktop-previews).
The command prints how to keep or cancel that choice. The trial expires
after 30 seconds. It leaves history, the portal and app files alone.
The shell, frames and participating native apps follow the preview.
`crowbar appearance get` shows your trial separately from the saved choice.

If you cannot read the desktop, press **Super+Ctrl+Shift+R** while
unlocked, or run [`crowbar appearance reset`](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
in a terminal. You get Nullkeel Dark with Signal Feather. Recovery keeps
high contrast, reduced motion, personal designs and history. It pauses
automatic appearance changes.

The [headless foundation check](../../libs/crowbar-theme/tests/fixtures/saved-appearance/README.md#one-account-through-the-desktop)
follows the [first acceptance journey](roadmap.md#1-foundation) from
Theme Studio through a desktop restart. The rest of these pages describe the target.
Proposed commands, manifest fields and shortcuts need implementation before use.

## Boundaries

- A theme describes a visual design. It cannot change key bindings, window
  behavior, workspace layout, resolution, scaling, permissions, software,
  the Agent's behavior or the person's choice of Model.
- The person can reach the same actions with a pointer, keyboard, terminal
  or the Agent. They can choose and create themes offline without a Model.
- Trusted asks and the confirm gesture stay under Fulcrum's control.
  Recovery must work even with an unreadable theme.
- A theme can carry artwork the person chooses to share. History and
  machine-specific preferences stay local.
- New code follows the [repository rules](../../AGENTS.md). The plan leaves
  existing validation records intact. An implementation that changes a
  durable boundary amends the plan of record in the same pull request.
