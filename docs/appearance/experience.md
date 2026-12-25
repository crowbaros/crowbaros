# Use and customize the desktop

[Appearance](README.md) · [Visual choices](design.md) · [How settings combine](architecture.md#which-value-wins)

## Choose

Open the palette button in the bar. The **Quick Theme Switcher** opens
along the bottom edge with the current theme selected. See up to five
desktops at once. Select a tile, scroll over the strip or use Left and
Right to try a theme. Choose **Wallpapers** or press Down to try its
artwork. Up returns to the themes. Choose **All**, **Dark** or **Light**
to see one tone, type to search or open **•••** for favorites and recent
themes. The filters combine. **Customize** opens the theme in
[Theme Studio](../../apps/theme-studio/README.md).

![One Light on the desktop with One Dark marked Saved in the switcher](assets/quick-themes.webp)

- Moving through the row changes the shell, frames and participating apps.
  Skip intermediate frames when the person moves quickly. A slow image
  from a previous choice must never replace the current one.
- Enter keeps the choice. Escape or dismissal drops the trial and restores
  focus. Opening and closing without changing anything saves nothing.
- A trial with the person's own picture pinned shows that picture.
- Some apps may need reopening after **Keep**. If nothing matches a
  search, **Show all themes** clears it without ending the trial. When only
  the filter hides a match, **Search all themes** keeps the words. Enter in
  the search field does the same.

Use **Super+Shift+T** for themes, **Super+Shift+B** for wallpapers and
**Super+Shift+A** for Appearance. These shortcuts are unavailable on the
lock screen and during a protected ask. The
[switcher guide](../../apps/shell/README.md#quick-theme-switcher) lists the
keys inside it.

A theme is either dark or light. Families such as Nullkeel offer both as
themes of their own. **High Contrast Dark** and **High Contrast Light** are
themes too. They keep labels, borders and focus distinct on every surface.

**Reduced motion** is on by default. Turn it off and save to allow a brief
[wallpaper fade](../../apps/shell/README.md#wallpaper-transitions). Rapid
browsing and cancellation are immediate. Text and surface colors change
together throughout the fade.

A theme can put text and its background too close together. Look for
**Contrast adjusted** or **Safer colors** in a narrow preview. You can still
cancel. The original colors stay available in Theme Studio.

### Install a theme

In [Theme Studio](../../apps/theme-studio/README.md#install-a-theme),
choose **Install theme…** and pick the folder's `theme.json` in Files.
Check the name, version, variant IDs and any readability warnings. If an ID
is taken, Studio offers a separate copy. Escape cancels. **Install** adds
the themes to your library. Open one and choose **Apply** when you want it
on the desktop.

For an archive or a [pinned GitHub release](../../libs/crowbar-actions/README.md#download-a-theme),
use the command. Downloading saves a private copy. You can review
and install it later without a connection.

## Customize

**Studio Settings → Appearance** opens on a large desktop preview, the
active theme and its wallpapers, then the gallery of themes. Browse with the
wheel or the page arrows. Nothing changes until a person chooses a tile.

**Desktop preview** shows each edit on the shell and in participating
apps. Choosing a theme also tries the wallpaper last used with it or the
first picture it offers. **Save changes** keeps every edit in one step.
**Undo** drops them. A preview ends when the window closes, the screen locks,
another app saves the appearance or two minutes pass without an edit.
**Settings preview** means the edits are visible only inside Settings.

**Customize** shows where the theme comes from and leads to the choices that
hold for every theme. The [Settings guide](../../apps/studio-settings/README.md#appearance)
lists the controls.

- [**Style…**](../../apps/studio-settings/README.md#desktop-style-and-density)
  previews a different shape or density with the same colors. Try Soft with
  Spacious density, then open **Fine-tune style** to keep the bar small.
  Change the theme and the bar stays small. Choose **Inherit** to take its
  height from the density again.
- [**Typography…**](../../apps/studio-settings/README.md#typography) sets one
  text size, a font pair, or each family and weight.
- [**Icons & cursors…**](../../apps/studio-settings/README.md#icons) sets the
  icon treatment, the folder color and the cursor. With Gold folders, Files
  stays gold when the theme changes.

If a change was saved elsewhere while a person edits, their own edits stay
and every other setting follows the saved desktop. After a failed save, keep
the edits, say what went wrong and offer a retry. Closing with unsaved edits
offers **Keep editing** and **Discard & close**.

[The redesign plan](redesign.md) describes where these controls are going.

### Wallpapers

Choosing a personal picture in Viewer, Files or Settings pins it across theme
changes. In Settings, pinning, replacing and unpinning are previews until
**Save changes**. Show how to follow the theme wallpaper beside the pin.
Choosing one of a theme's wallpapers remembers it for that theme. If a
picture is pinned, ask the person to unpin before replacing it. Moving to
the next wallpaper respects the pin.

### Applications

Editor, Files, Viewer and the other participating apps follow the theme.
Foot and Ghostty follow it too, and existing personal files stay in the
person's control. Some programs need a new window for the new colors, and
Settings says so after a save.

## Create

Open [**Theme Studio**](../../apps/theme-studio/README.md) from the switcher,
Appearance, Files or the launcher. Every theme is in one library: shipped,
installed and personal. Opening a theme edits it in place. A shipped or
installed theme can always be reset to its original.

Start blank, duplicate a theme, or choose an image with the picker, by
dropping one from Files or with **Create theme…** in Files. An image yields
four local studies. **Natural** follows its colors, **Muted** reduces
saturation, **Vivid** emphasizes accents and **Monochrome** explores tone.
Pick a study, change the accent, choose Dark or Light and name the result.
**Save** keeps the theme in the library and leaves the desktop alone.
**Apply** puts it on the desktop.

Choose **Import colors…** to start from
[Base16 YAML](../../apps/theme-studio/README.md#import-a-base16-scheme),
[Base24 YAML](../../apps/theme-studio/README.md#import-a-base24-scheme),
a [Ghostty theme](../../apps/theme-studio/README.md#import-a-ghostty-theme)
or an [Omarchy theme](../../apps/theme-studio/README.md#import-an-omarchy-theme).
Choose a local file or paste the public GitHub URL for an Omarchy
theme. A download opens in the editor without changing the desktop.
Inspect the preview, credits, inferred roles, skipped fields and sharing
limits. Importing and saving leave the live terminal configuration alone.
Edit the colors or choose a wallpaper before saving. A palette works
without any pictures.

Choose [**Generate**](../../apps/theme-studio/README.md#generate-a-wallpaper)
to draw a wallpaper from the theme's colors. For an original picture,
[**Agent artwork…**](../../apps/theme-studio/README.md#agent-artwork)
checks availability. Enter a prompt and optionally choose a reference
image. Check the destination before choosing **Generate**. Cancel or
press Escape to stop generation. If Lever needs a default, choose it in
Lever Settings or use the local generator, which works offline.

Open [**Edit colors**](../../apps/theme-studio/README.md#edit-colors)
to choose a role and see its uses. Inspect the linked value, type a
color, pick a tone or sample the picture. A color set by hand stays when
the accent changes. Relink it to follow the palette again. To have the theme
in the other tone, create its counterpart, which is a new theme.

[Contrast](design.md#color-and-accessibility) shows the measured ratios
for the selected color and any failing pairs. Cycle through the vision
simulations or preview a correction. The shell and participating apps follow
valid edits in Theme Studio, including the selected wallpaper unless a
personal picture is pinned.

To share a theme, choose [**Export…**](../../apps/theme-studio/README.md#export-a-theme).
Check the name and the palette. Supply a public credit and choose
terms for your work. Pick a new folder name in Files. Review the credits and
the pictures that stay private. **Export** creates a verified copy. Escape
returns to the options without writing. The library and desktop stay as they
were.

A shipped or installed theme that a person deletes is hidden and can be
restored. If a deleted theme was on the desktop, Nullkeel in the same tone
takes its place.

## Work with the Agent

| Request | Result |
| --- | --- |
| “Switch to Nord.” | Apply the theme immediately and offer Undo |
| “Make my text bigger.” | Change that one setting and leave the rest alone |
| “Make this theme warmer.” | Edit a copy of the theme, show what changed and apply it only when asked |
| “Design a theme from this picture.” | Save a new theme from the supplied image without applying it |
| “Draw a sunset over a bay for my desktop.” | Check Lever's image generation, return one picture as a new theme or offer local generation |
| “Compare this update with my theme.” | Show the releases, sources, changes, missing assets and conflicts. Wait for approval and keep Apply separate |
| “Undo that.” | Reverse the last change to the desktop |

Use named actions and the same handling of concurrent changes as the
controls. A request to design or compare grants no additional access to
windows or files. Use local pictures on this computer unless the person
explicitly chooses a reference to send to the disclosed image generator.

## Take it back

**Undo** reverses the last saved change to the theme, wallpaper or
preferences, whether a person or the Agent made it. A second Undo brings the
change back. In [Studio Settings](../../apps/studio-settings/README.md#save-and-undo)
it sits beside **Customize**, and **Ctrl+Z** does the same when no edits are
waiting. From a terminal, use
[`crowbar appearance undo`](../../libs/crowbar-actions/README.md#undo).
Undo covers the desktop. It leaves theme files, favorites and hidden themes
alone.

To take back edits to a shipped or installed theme, reset it to its original
in Theme Studio. For an installed theme, [review its
versions](../../apps/theme-studio/README.md#review-theme-updates) there.
**Pin version** keeps a release in the library. **Roll back** returns to the
previous one. Neither changes the desktop until you choose **Apply**.

If the desktop becomes unreadable, press **Super+Ctrl+Shift+R** while
unlocked and outside a protected ask, or run
[`crowbar appearance reset`](../../libs/crowbar-actions/README.md#recover-a-readable-desktop).
Recovery restores Nullkeel Dark with the default wallpaper, fonts, text size,
icons, cursor and style. It keeps reduced motion and every theme, and Undo
returns to the desktop from before if its record could be read.
