# Use and customize the desktop

[Appearance](README.md) · [Visual choices](design.md) · [How settings combine](architecture.md#which-value-wins)

## Choose

Open the palette button in the bar. The **Quick Theme Switcher** opens
along the bottom edge with the current theme selected. See up to five
desktops at once. Select a tile, scroll over the strip or use Left and
Right to try a theme. Choose **Wallpapers** or press Down to try its
artwork. Up returns to the designs. Type to search or open **•••** for
favorites, recent themes and defaults. **Customize** opens Appearance
with the current trial intact.

![One Light on the desktop with One Dark marked Saved in the switcher](assets/quick-themes.webp)

- Moving through the row changes the shell, frames and participating apps.
  Skip intermediate frames when the person moves quickly. A slow image
  from a previous choice must never replace the current one.
- Enter keeps the choice. Escape or dismissal drops the trial and restores
  focus. Opening and closing without changing anything leaves no history.
- Existing personal locks remain visible. A trial with the person's photo
  pinned shows that photo. **See theme defaults** compares the author's
  version without clearing any locks.
- Some apps may need reopening after **Keep**. If nothing matches a
  search, **Show all themes** clears it without ending the trial.

Use **Super+Shift+T** for themes, **Super+Shift+B** for wallpapers and
**Super+Shift+A** for Appearance. These shortcuts are unavailable on the
lock screen and during a protected ask. **Super+W** closes the focused
window with or without Shift. In the [switcher](../../apps/shell/README.md#quick-theme-switcher),
Ctrl+1 shows all themes, Ctrl+2 favorites and Ctrl+3 recent choices.
Ctrl+D toggles a favorite. Ctrl+L clears the search and filters.
Ctrl+E takes the displayed preview into Studio Settings.

**Reduced motion preference** is on by default. Turn it off and save to
allow a brief [wallpaper fade](../../apps/shell/README.md#wallpaper-transitions)
when high contrast is off. Rapid browsing and cancellation are immediate.
Text and surface colors change together throughout the fade.

**High contrast** keeps labels and focus visible on opaque surfaces.
It skips the fade even if you allow motion. Turn it off to see the
theme, accent and material you chose. Both switches apply across themes,
including desktop previews. Recovery keeps both settings.

A private design can put text and its background too close together.
Look for **Contrast adjusted** or **Safer colors** in a narrow preview.
You can still cancel. The original colors stay available in Theme Studio.

### Install a theme

In [Theme Studio](../../apps/theme-studio/README.md#install-a-theme),
open **Themes** and choose **Install theme…** (Ctrl+I). Pick the
folder's `theme.json` in Files. Check the name, version, variant IDs
and any readability warnings. If an ID is taken, Studio offers a
separate copy. Escape cancels. **Install** adds the choices to your
library and leaves your draft open. Select a variant and choose **Apply**
when you want it on the desktop.

For an archive or a [pinned GitHub release](../../libs/crowbar-actions/README.md#download-a-theme),
use the command. Downloading saves a private copy. You can review
and install it later without a connection.

## Customize

**Studio Settings → Appearance** opens on a large desktop preview, the
active theme and variant, then the installed gallery. Show the real active
name even when a personal adjustment or Studio Mode changes what it draws.
Browse the installed artwork with the wheel or the page arrows. Keep
the draft intact until a person chooses a tile. **Customize** reveals
the accent, sources, locks, reset action and **Style…**. **History**
compares saved palettes and styles with sample windows and no personal
pictures.

![Customize open on Nullkeel Dark with the accent swatches and a link to Style](assets/appearance.webp)

**Desktop preview** shows each edit on the shell and in participating
apps. Choosing a theme also tries its remembered wallpaper or the first
picture it offers. Try an accent or a different font and watch the
windows change together. **Save changes** keeps the draft in one revision.
**Undo** returns to the latest saved design. A preview ends when the
editor closes, the screen locks, another app saves the appearance or
two minutes pass without an edit.
**Settings preview** means the draft is visible only inside Settings.

Open [**Style…**](../../apps/studio-settings/README.md#desktop-style-and-density)
to preview a different shape, material or density with the same colors.
Try Glass with Spacious density, then open **Fine-tune style** to keep the
bar small. Change the palette and the bar stays small. Choose **Inherit**
to take its height from the density again. **Reset style** keeps the
palette. **Reset theme** keeps the style. The bar, dock and window
frames follow the preview. Choose **Minimal** under **Effects** to
hide shadows and use opaque surfaces without losing the selected style.

![Trying Glass with square corners, a bold frame and Full effects in Settings](assets/settings-preview.webp)

Open [**Icons & cursors…**](../../apps/studio-settings/README.md#icons) to try
Duotone with Gold folders. Save with **Lock icons** on, then choose
another theme. Folders in Files keep their color. Set a local color
while locked and unlock to use it. **Inherit** clears one row.
**Reset theme** keeps the lock.

Press **Ctrl+Shift+P** for [cursor settings](../../apps/studio-settings/README.md#cursors).
Try Duotone at 48 px, turn on **Lock size** and save. Choose Light.
Its own pointer appears at 48 px. Set the size to 32 px, then turn off
the lock to see Light's 32 px choice. The preview shows the effective
cursor and the rows show this theme's choices.

The following sections describe the broader customization plan. The
[Settings guide](../../apps/studio-settings/README.md#appearance) lists the
controls available in this build.

| Section | Decisions the person can make |
| --- | --- |
| Themes | Choose a theme, style and variant, favorite it, reset it or open it in Theme Studio |
| Wallpapers | Browse, drop an image, set a solid color, change fit or follow the theme |
| Colors | Choose an accent, inspect linked colors, turn on high contrast or neutral Studio Mode |
| Typography | Choose a pairing or edit interface and monospace fonts and weight, and set one text size |
| Windows & effects | Set corners, borders, shadows, opacity, blur, density, motion and effects budget |
| Bar & dock | Set height, size, shape, spacing, icon treatment and transparency |
| Icons & cursors | Choose packs, folder colors, cursor and size |
| Applications | Set a visual preference per app and inspect integration status |
| Profiles & automation | Save a combination, see what changes it and pause rules |
| History | Compare, restore, pin or remove saved appearances |

A changed setting shows its source and offers **Use inherited value**.
**Lock across themes** keeps a particular value everywhere. **Reset theme**
clears personal adjustments to that theme and preserves global locks.
Switching back recalls the last variant, wallpaper and adjustments.
**Save as new theme…** puts a copy in the personal library.
[**Export…**](#create) reviews what can travel in a separate folder.

Use Undo and Redo within a draft. **Apply** records the whole edit once.
Closing a dirty editor offers **Keep editing** and **Discard**. Preserve
the draft on a failed save, name the affected setting and offer a retry.
If another writer changed the same value, show both choices before saving.
A changed value elsewhere stays intact.

**Customize desktop** gives the same controls a second entry point.
Select the bar, a frame, the dock, wallpaper or Agent drawer to open its
inspector. Highlight the affected part. Keep Apply, Cancel and Save as theme
reachable by keyboard. A trusted ask takes precedence and cannot be inspected.

### Choose a personal accent

Open **Customize** in Appearance. Try **Orange** on Nullkeel Dark. The
**Accent** line gives the color and its source. Choose **Lock across
themes** and try a light theme. If the color needs more contrast, the
line shows both the readable color and the orange you chose. Studio Mode
keeps the choice under its neutral colors.

Choose **Green** on that theme while the lock is on. **This theme**
shows green. Turn off **Lock across themes** to reveal it. **Default**
clears just the selected theme's adjustment. **Save changes** keeps
the draft together. The [inspector guide](../../apps/studio-settings/README.md#personal-accents)
lists the keyboard controls.

### Wallpapers and time of day

Choosing a personal picture in Viewer or Files pins it across theme
changes. Settings previews pinning, replacing and unpinning in the draft
until **Save changes**. Show **Follow theme wallpaper** beside the pin. Choosing
a theme background remembers it for that theme. If pinned, offer to release
the pin before replacing the picture. Cycling and rotation respect the pin.

Support per-display choices, fit, fill, stretch, center and tile, brightness,
dimming and blur. Remember display assignments locally. Losing a display
must leave the others usable. Rotation, time-of-day artwork and deriving
an accent from each image are opt-in. A locked accent always wins.

**Automatic** can switch variants by clock time or sunrise and sunset.
Use a location the person chooses for solar times. Offer fixed times when
it is unavailable. Show which variants exist. Keep a single-variant theme
as authored until the person picks a paired alternative or creates one.

### Applications and profiles

Open [**Customize → Apps…**](../../apps/studio-settings/README.md#application-colors)
to choose colors for Editor, Foot and Ghostty. All three start with
**Follow desktop**. Choose **Always dark**, **Always light** or
**Specific theme**. Settings explains missing variants and shows
which programs update live or need a new window. A terminal can also
**Leave unchanged**. Existing personal files stay in the person's control.

Use [**Profiles**](../../apps/studio-settings/README.md#appearance-profiles)
or **Ctrl+P** to name the current combination. Work might use compact
Nord and Evening might use Warm Paper with soft corners. Compare two
names or start from the current desktop. **Cancel** leaves the desktop
untouched. **Apply profile** takes the **To** choice and **Undo** brings
the previous desktop back. Profiles preserve text size, accessibility,
global locks, pinned pictures, app choices and display settings. They
never rewrite the theme.

A rule may use time, day, sunrise or sunset, display connection, power
source or app launch. Show the next change, the winning rule and a pause
control. Give rules a visible order. Run the first matching rule on a
transition. A manual choice holds until the next transition. While a
person edits, defer rules and skip missed changes when they finish.
An explicit schedule can run unattended. The Agent never invents one.

## Create

Open **Theme Studio** from the switcher, Appearance, Files or the launcher.
[Start blank](../../apps/theme-studio/README.md#start-a-draft), duplicate a
theme, choose an image with the picker, drop one from Files or use
**Create theme…** in Files. An image yields four local studies.
**Natural** follows its colors, **Muted** reduces saturation, **Vivid**
emphasizes accents and **Monochrome** explores tone. Pick a study, change
the accent and choose Dark, Light or Paper. Name the result and choose
**Save draft**. Reopen it from **Drafts**. **Save as new theme…** copies
the design to **Themes**, where **Apply** is a separate action. To do
both together, choose [**Apply…**](../../apps/theme-studio/README.md#apply-a-draft)
on the saved draft, review the settings and confirm **Apply draft**.

Choose **Import colors…** (Ctrl+P) to start from
[Base16 YAML](../../apps/theme-studio/README.md#import-a-base16-scheme),
[Base24 YAML](../../apps/theme-studio/README.md#import-a-base24-scheme),
a [Ghostty theme](../../apps/theme-studio/README.md#import-a-ghostty-theme)
or an [Omarchy theme](../../apps/theme-studio/README.md#import-an-omarchy-theme).
Choose a local file or paste the public GitHub URL for an Omarchy
theme and choose **Preview draft**. A download opens in the editor
without changing the desktop. Cancel to keep your current design.
Inspect the preview, credits, inferred roles, skipped fields and sharing
limits. For Base24, the report shows which desktop roles use the extra
shades and how the bright colors line up in the terminal. For Ghostty,
check the cursor and selection colors and any missing ANSI slots.
Previewing and saving leave the live terminal configuration alone.
Edit the colors or choose a wallpaper before saving. A palette works
without any pictures.

Choose [**Generate**](../../apps/theme-studio/README.md#generate-a-wallpaper)
to draw a wallpaper from the draft colors. Pick a style and change the
seed to explore layouts. Move the main detail with **Composition**,
then set **Contrast** and **Complexity**. **Add wallpaper** selects
the result in the draft. **Edit wallpaper** reopens the saved settings
and colors. Try the current draft colors, update the wallpaper or keep
both with **Add as new**. Escape discards the preview.

For an original picture, [**Agent artwork…**](../../apps/theme-studio/README.md#agent-artwork)
checks availability. Enter a prompt and optionally choose a reference
image. Check the destination before choosing **Generate**. Cancel or
press Escape to stop generation. Review the result in **Drafts**, try
the colors and choose **Keep draft** or **Discard artwork…**. Keeping the
draft leaves the desktop alone. If Lever needs a default, choose it in
Lever Settings or use the local wallpaper generator, which works offline.

Open [**Edit colors**](../../apps/theme-studio/README.md#edit-colors)
to choose a role and see its uses. Inspect the linked value, type a
color, pick a tone or sample the draft picture. Lock colors to hold them
across variants. Unlock to reveal the earlier choice. Relink to follow
the palette. Generate a companion to see how the colors translate to a
different tone. A private draft keeps the pair. Save each tone under its
own name to put both in the library.

[Contrast](design.md#color-and-accessibility) shows the measured ratios
for the selected color and any failing pairs. Cycle through the vision
simulations or preview a correction. Undo and Redo restore both the
swatches and their links. The shell and participating apps follow valid
edits in Theme Studio, including the selected wallpaper unless a personal
picture is pinned. Saving a private draft releases the preview. **Apply**
keeps the design on the desktop.

Choose [**Compare**](../../apps/theme-studio/README.md#compare-drafts)
to see the same files, code, terminal output, notifications and Agent
thread in two designs. Select A or B with Left or Right. In a narrow
window the new side takes the same place in the scene. Change the tone
of either side or choose a different draft. Press N or P to step through
the changed colors. An underline points to the affected control.

**Try A on desktop** or **Try B on desktop** starts a temporary preview
of that saved draft in the tone shown. Escape ends the preview and
leaves the comparison open. Escape again returns to the editor with
the work and Undo history intact. To keep the design, save the desired
tone in the editor and apply the draft.

To share a saved draft, choose [**Export…**](../../apps/theme-studio/README.md#export-a-theme).
Check the name and all three palettes. Supply a public credit and choose
terms for your work. Include generated wallpapers only if you want to
share their editable recipes. Pick a new folder name in Files. Review
the credits, pictures that stay private and the first wallpaper or canvas
color. Choose **Export** to create a verified copy. Escape returns to
the options without writing. The library and desktop stay as they were.

Further creation work includes these tools.

- Warn before deleting a custom theme and identify the replacement if it is active.
  Preserve designs referenced by pinned history.
- **Theme Gallery** in Theme Studio eventually adds author credit, license,
  screenshots, app coverage, downloads and **Try**. Keep the installed
  collection available offline.

## Work with the Agent

For “Give me three warmer versions of Nord and keep my font”, the
[suggestion action](../../libs/crowbar-actions/README.md#warmer-suggestions)
returns Honey, Clay and Rosewood with the original and proposed colors
for each changed role. The same three choices appear in
[Theme Studio](../../apps/theme-studio/README.md#compare-warmer-versions).
Use **Warmer** on an installed theme to start there without a Model.
The examples use sample content and your fonts. The action takes no
picture or window input.

Compare the designs, keep a draft or dismiss the set. Apply only the
design the person chooses, after checking the draft and desktop revisions.
The new theme stays available after Undo. A pinned picture stays put.
If the desktop changed during review, show the current settings and
ask for a new choice.

| Request | Result |
| --- | --- |
| “Switch to Nord.” | Apply the installed theme immediately and offer Undo |
| “Make this warmer.” | Apply a reversible adjustment and identify what changed |
| “Show me three warmer versions.” | Prepare three editable suggestions from the current theme without changing the desktop |
| “Design a theme from this picture.” | Open an editable draft using the supplied image |
| “Draw a sunset over a bay for my desktop.” | Check Lever's image generation capability, return one picture for review or offer local generation |
| “Compare this update with my theme.” | Show the releases, sources, changes, missing assets and conflicts. Wait for approval and keep Apply separate |
| “Go back to Friday.” | Look up retained local history, distinguish multiple matches and say if none remain |
| “Undo the Agent's style change.” | Review the named edit and ask before replacing settings you changed later |

Use named actions and the same conflict handling as the controls. A request
to design or compare grants no additional access to windows or files.
Use local pictures on this computer unless the person explicitly chooses
a reference to send to the disclosed image generator. The Agent can set
up a requested rule, which the person can inspect and change in Settings.

## Take it back

In [Theme Studio](../../apps/theme-studio/README.md#review-theme-updates),
select an installed theme and press **Ctrl+U**. **Pin version** keeps
that release in the library. **Roll back** lets you compare and return
to the previous release. Confirming either leaves the desktop alone.
Choose **Apply** to use the selected release. Use **Undo** to reverse
a desktop change. Pinning a history entry protects that saved appearance
independently of the release pin.

History keeps the last 30 committed appearances locally plus permanently
pinned entries. Label the time, theme and source of a change. Generate
thumbnails from sample scenes, never screenshots of the person's windows.
Restore as a fresh change. Offer a comparison when a later edit overlaps
an Agent change being undone. Show unavailable assets before substitution.

In [Studio Settings](../../apps/studio-settings/README.md#appearance-history),
**Ctrl+H** opens History. Browse beside the current choice with the
arrows. **P** pins an entry or asks before releasing a pin. **Delete**
asks before permanently removing a prior unpinned choice. **Enter**
on the comparison offers to restore it. Check the confirmation for
changes to high contrast or reduced motion. **Escape** cancels.
**Undo restore** reverses the latest restore.

For “Go back to Friday”, the Agent can use the
[history command](../../libs/crowbar-actions/README.md#history-and-undo)
to find the most recent Friday, including today. If several choices
remain, compare local times and changes. A repeated hour shows two
different UTC offsets. Choose a revision before restoring. If no
match remains, the Agent explains which entries history keeps.

To [undo one Agent edit](../../apps/studio-settings/README.md#undo-one-agent-edit),
select it and press **E**. Review the settings it changed. Keep or
replace any later edits to those settings. Changes to other settings
stay in place. **Escape** leaves the desktop as it was.

![Reviewing an Ember restore beside One Dark, with Cancel focused](assets/restore.webp)

If the desktop becomes unreadable, press **Super+Ctrl+Shift+R** while
unlocked and outside a protected ask, or run
[`crowbar appearance reset`](../../libs/crowbar-actions/README.md#recover-a-readable-desktop).
Recovery restores Nullkeel Dark, default fonts, the 13 px text size,
icons, cursor, opaque surfaces and standard frames. Pause appearance rules
until resumed. Keep accessibility protections, custom themes, profiles and
history. Bypass incompatible overrides in recovery and let the person
review them before restoring them.
