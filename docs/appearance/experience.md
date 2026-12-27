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
- A trial with a pinned wallpaper shows that wallpaper.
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

**Reduced motion** is on by default. Turn it off to allow a brief
[wallpaper fade](../../apps/shell/README.md#wallpaper-transitions). Rapid
browsing and cancellation are immediate. Text and surface colors change
together throughout the fade.

A theme can put text and its background too close together. Look for
**Contrast adjusted** or **Safer colors** in a narrow preview. You can still
cancel. The original colors stay available in Theme Studio.

### Install a theme

In [Theme Studio](../../apps/theme-studio/README.md#install-a-theme),
choose **Import** and pick the folder's `theme.json` in Files.
Check the name, version, variant IDs and any readability warnings. If an ID
is taken, Studio offers a separate copy. Escape cancels. **Install** adds
the themes to your library and opens the first. Choose **Apply** when you
want it on the desktop.

For an archive or a [pinned GitHub release](../../libs/crowbar-actions/README.md#download-a-theme),
use the command. Downloading saves a private copy. You can review
and install it later without a connection.

## Customize

**Studio Settings → Appearance** opens on the active theme and its
wallpapers, then a gallery of every theme that fills the window. Choosing a
theme or wallpaper puts it on the desktop at once and keeps it. **Undo** takes
the last change back, and a second Undo returns it. Scrolling, searching and
moving with the keyboard change nothing.

A theme comes with the wallpaper last used with it or the first picture it
offers. **Customize** opens it in Theme Studio. The
[Settings guide](../../apps/studio-settings/README.md#appearance) lists the
controls.

[**Style & Text**](../../apps/studio-settings/README.md#style--text) holds the
choices that stay with every theme. A piece of the desktop stays in view
beside them.

- Try Soft with Spacious density, then open **Fine-tune** and set **Bar and
  dock size** to Small. Change the theme or the style and the bar stays
  small. **By density** gives it back to the density.
- Open **Monospace font**, search for `nerd` and install one. The list shows
  its size and source first, and Enter chooses it once it is there. Foot opens
  its next window in it.
- With Gold folders, Files stays gold when the theme changes. Install an icon
  pack and choose it, and the dock shows other apps in its icons at once.

A change made in another app appears in an open Settings window, and the next
choice there keeps it. If a choice cannot be applied, Settings returns to what
the desktop shows and says why.

[The redesign plan](redesign.md) describes where these controls are going.

### Wallpapers

**Wallpapers** in Settings is where a person looks for a picture without
thinking about themes. It lists every wallpaper of every theme, generated
ones and the person's own images in one gallery. A click applies one at once
and leaves the theme alone. **Undo** takes it back.

A wallpaper goes with the theme unless the person turns **Keep across theme
changes** on. That one switch covers pictures, solid colors and gradients. A
picture set from Viewer or Files starts with it on. Moving to the next
wallpaper respects it. On Appearance, choosing one of the theme's own
wallpapers returns the desktop to that theme's wallpapers and turns it off.
Choosing one of a theme's wallpapers remembers it for that theme.

Appearance and Wallpapers are two views of one desktop. What a person
chooses, undoes or cannot have on one shows on the other at once.

**Fit**, **Dim** and **Tint to theme** hold for every wallpaper, so a person
who likes a dimmed desktop sets it once.

Adding an image copies it to a folder the person can open. Removing one asks
first, names the picture and uses the Trash. Generating names the Model and
who runs it before anything is sent, can be cancelled and never changes the
desktop by itself.

### Applications

Editor, Files, Viewer and the other participating apps follow the theme.
Foot and Ghostty follow it too, and existing personal files stay in the
person's control. Some programs need a new window for the new colors, and
Settings names them after a change.

## Create

Open [**Theme Studio**](../../apps/theme-studio/README.md) from the switcher,
Appearance, Files or the launcher. Every theme is in one library: shipped,
installed and personal. Opening a theme edits it in place. A shipped or
installed theme can always be reset to its original.

Theme Studio is one window with the library, the editor and a live preview.
Opening another theme keeps unsaved work in the one before it, so looking
around never asks a question. **New theme** starts from an image, a picture
the Agent makes, an import or a blank palette. **Create theme…** in Files
sends an image there too. Images dropped on the window join the open theme
as wallpapers and leave its colors alone.

Pick a [mood](../../apps/theme-studio/README.md#palette) and an accent, or open
[any color](../../apps/theme-studio/README.md#edit-colors) right where it
stands. Type a value, drag, take a shade or sample the wallpaper. The preview
follows at once. A color set by hand stays while other colors are edited, and
can be told to follow its source again. A new mood, tone or accent builds the
whole palette anew. Undo covers every step. To have the theme in the
other tone, create its counterpart, which is a new theme.

**Save** keeps the theme in the library and leaves the desktop alone.
**Apply** puts it on the desktop with the wallpaper selected in the editor,
and rests as **Applied** while that would change nothing. **Preview on
desktop** shows it there while a person works, beside a pinned wallpaper if
there is one, and nothing else does.

[Contrast](design.md#color-and-accessibility) is mentioned only when a pair of
colors is hard to read. One click repairs it and Undo takes that back.

Choose **Import** to start from
[Base16 YAML](../../apps/theme-studio/README.md#import-a-base16-scheme),
[Base24 YAML](../../apps/theme-studio/README.md#import-a-base24-scheme),
a [Ghostty theme](../../apps/theme-studio/README.md#import-a-ghostty-theme)
or an [Omarchy theme](../../apps/theme-studio/README.md#import-an-omarchy-theme),
from a local file. It opens unsaved with its credits, the roles that were
inferred and the fields that were skipped. An Omarchy theme also comes from a
link or from the [marketplace](../../apps/theme-studio/README.md#browse-the-omarchy-marketplace),
one click away from the library.
Importing and saving leave the live terminal configuration alone.

For an original picture, [**Generate with Agent…**](../../apps/theme-studio/README.md#agent-artwork)
names the destination before anything is sent. Enter a prompt and optionally
choose a reference image. Cancel or Escape stops generation. If no Model can
make pictures, the page says what to change in Lever Settings.

To share a theme, choose [**Export…**](../../apps/theme-studio/README.md#export-a-theme).
Check the name and the palette. Supply a public credit and choose
terms for your work. Pick a new folder name in Files. Review the credits and
the pictures that stay private. **Export** creates a verified copy. Escape
returns to the options without writing. The library and desktop stay as they
were.

A shipped or installed theme that a person deletes is hidden and can be
restored. If a deleted theme was on the desktop, Nullkeel in the same tone
takes its place, or another theme of that tone if Nullkeel is the one deleted.

## Work with the Agent

| Request | Result |
| --- | --- |
| “Switch to Nord.” | Apply the theme immediately and offer Undo |
| “Make my text bigger.” | Change that one setting and leave the rest alone |
| “Make this theme warmer.” | Edit a copy of the theme, show what changed and apply it only when asked |
| “Design a theme from this picture.” | Save a new theme from the supplied image without applying it |
| “Draw a sunset over a bay for my desktop.” | Check Lever's image generation, return one picture as a new theme or say how to set generation up |
| “Compare this update with my theme.” | Show the releases, sources, changes, missing assets and conflicts. Wait for approval and keep Apply separate |
| “Undo that.” | Reverse the last change to the desktop |

Use named actions and the same handling of concurrent changes as the
controls. A request to design or compare grants no additional access to
windows or files. Use local pictures on this computer unless the person
explicitly chooses a reference to send to the disclosed image generator.

## Take it back

**Undo** reverses the last saved change to the theme, wallpaper or
preferences, whether a person or the Agent made it. A second Undo brings the
change back. In [Studio Settings](../../apps/studio-settings/README.md#undo)
it sits at the end of the row of tabs, and **Ctrl+Z** does the same. From a
terminal, use [`crowbar appearance undo`](../../libs/crowbar-actions/README.md#undo).
Undo covers the desktop. It leaves theme files, favorites and hidden themes
alone.

To take back edits to a shipped or installed theme, reset it to its original
in Theme Studio. For an installed theme, [review its
versions](../../apps/theme-studio/README.md#review-theme-updates) there.
**Pin this version…** keeps a release in the library. **Roll back** returns to the
previous one. Neither changes the desktop until you choose **Apply**.

If the desktop becomes unreadable, press **Super+Ctrl+Shift+R** while
unlocked and outside a protected ask, or run
[`crowbar appearance reset`](../../libs/crowbar-actions/README.md#recover-a-readable-desktop).
Recovery restores Nullkeel Dark with the default wallpaper, fonts, text size,
icons, cursor and style, and a centered lock screen that follows the desktop.
It keeps reduced motion and every theme, and Undo returns to the desktop from
before if its record could be read.
