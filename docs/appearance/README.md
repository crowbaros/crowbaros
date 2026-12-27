# CrowbarOS Appearance

**Design and implementation plan.** The [vision](../VISION.md#appearance)
sets the product direction. The [architecture guide](../architecture.md#appearance)
sets the boundaries. The [redesign](redesign.md) says what comes next.

A person opens the theme switcher over Files and the Editor. They try Nord,
then Afterglow. Their photograph stays in place. Escape brings back their
desktop. A week later they open Nord in Theme Studio and warm its accent.
They apply it, see it on the desktop and can reset Nord to the original at
any time.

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
The top-bar palette button offers [46 choices in 17 families](collection.md#offline-installation)
without a network, including seven other originals, eight community families
and the High Contrast pair.
On a new account, choose **Ember** for its dark palette and Open Vein.
Every theme is dark or light, and all of them sit in one library. In
[Theme Studio](../../apps/theme-studio/README.md) a person opens any of them,
or starts from a picture, an import or a blank palette, and sees each change
in a live preview of the desktop, code and controls. Edits to a shipped theme are kept
apart from the [original](../../GLOSSARY.md#appearance), so a reset brings it
back. Saving changes the library. Only applying a theme changes the desktop.
The Agent has the same [theme actions](../../libs/crowbar-actions/README.md#make-and-edit-themes).
[Install a local folder](../../apps/theme-studio/README.md#install-a-theme)
in Theme Studio or use the [command](../../libs/crowbar-actions/README.md#install-a-theme)
for a tar, tar.gz or a release pinned to a GitHub commit and digest.
Installation leaves the current desktop in place.
The [shell](../../apps/shell/README.md) and
[appearance actions](../../libs/crowbar-actions/README.md#themes-and-backgrounds)
can switch installed themes and cycle backgrounds. Use `crowbar theme list`
to find a theme and its pictures. `crowbar appearance get` shows the saved
choice and revision.

[Studio Settings](../../apps/studio-settings/README.md#appearance) lets you
search the gallery, apply any theme and choose its wallpaper by keyboard or
pointer. Style, density, fonts, text size, icons, cursor and reduced motion
hold for every theme. Each choice applies at once, and Undo takes it back. A new
account starts with Nullkeel Dark and Signal Feather. From the first save,
every reader uses the [same published revision](architecture.md#storage-and-first-save).
[Wallpapers](../../apps/studio-settings/README.md#wallpapers) shows every
wallpaper of every theme and your own images, and makes new ones with the
Agent. The shell, native apps, Settings and portal [subscribe to changes](architecture.md#apply-preview-and-recovery).
They wait for an event while the desktop is still.

For the strongest contrast, apply **High Contrast Dark** or **High Contrast
Light**. **Reduced motion** skips wallpaper fades. **Contrast adjusted**
means the desktop repaired an unreadable palette. The theme keeps its own
colors.

Use **Ctrl+Shift+W** in [Viewer](../../apps/viewer/README.md)
or [Files](../../apps/files/README.md) to pin a personal picture across
themes. **Follow theme wallpaper** (**Ctrl+Alt+W**) in both, or choosing one
of the theme's wallpapers on Appearance in Settings, releases it. In Viewer,
**Ctrl+Shift+K** pins the picture to the lock screen alone and **Follow
desktop wallpaper** (**Ctrl+Alt+K**) releases it. The
[wallpaper commands](../../libs/crowbar-actions/README.md#personal-pictures)
work from a terminal too.

[`crowbar appearance undo`](../../libs/crowbar-actions/README.md#undo)
returns to the desktop before the last change: theme, wallpaper, preferences
and the lock screen's layout and wallpaper together. A second Undo brings the
change back.

To try a theme across the desktop, run [`crowbar theme preview nord`](../../libs/crowbar-actions/README.md#desktop-previews).
The command prints how to keep or cancel that choice. The trial expires
after 30 seconds. It leaves the saved desktop, the portal and app files alone.
The shell, frames and participating native apps follow the preview.
`crowbar appearance get` shows your trial separately from the saved choice.

If you cannot read the desktop, press **Super+Ctrl+Shift+R** while
unlocked, or run [`crowbar appearance reset`](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
in a terminal. You get Nullkeel Dark with Signal Feather. Recovery keeps
reduced motion and every theme in the library, and Undo takes it back. It
pauses automatic appearance changes.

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
- A theme can carry artwork the person chooses to share. Preferences stay
  local.
- New code follows the [repository rules](../../AGENTS.md). The plan leaves
  existing validation records intact. An implementation that changes a
  durable boundary amends the plan of record in the same pull request.
