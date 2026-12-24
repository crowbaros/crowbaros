# Theme Studio

One list holds every theme: the ones CrowbarOS ships, the ones you install
and the ones you make. Select a theme to open it, edit it in place and
**Save** or **Apply** it. Saving never changes the desktop. **Apply** saves
your edits and shows the theme.

While you edit, **Desktop preview** means the shell and participating apps
show the theme too. Type a valid hex color, change the tone or try a
wallpaper to see the result as you work. A pinned desktop picture stays in
place. A theme without artwork uses the built-in wallpaper when there is no
pin.

Undoing your visual edits, closing the window or saving releases the
preview. It also ends when you lock the screen, the saved theme or
wallpaper changes, or two minutes pass without an edit. You can keep
editing if the desktop is unavailable.

![Nord open in the editor beside the list of themes. Export, Save and Apply sit below it.](docs/assets/editor.webp)

## Open a theme

Choose a theme in the list, or move with Up, Down, Home and End and press
Enter. Ctrl+B goes to the list. A check marks the theme on the desktop and
**Edited** marks a shipped or installed theme you have changed. Ctrl+R
reads the library again.

If you have unsaved edits, Theme Studio asks before it opens another theme
or closes. **Keep editing** has focus first and Escape chooses it.

In a narrow window, use **Library** to see the list. Escape returns to the
editor. F11 enters or leaves full screen. Shift+Page Up and Shift+Page Down
scroll the editor.

## Start a theme

Starting from a picture, a copy or a local palette previews the new theme
right away. With a blank theme, an open one or a GitHub import, the desktop
preview starts with your first visual edit.

- Choose **Start blank** (Ctrl+N) to work without a picture.
- Open a theme and choose **Duplicate** (Ctrl+D). The copy has its colors,
  wallpapers and credits, along with any edits you had not saved. The
  original stays as it was saved.
- **Create light counterpart**, or **Create dark counterpart** for a light
  theme, starts a new theme with the same hues in the other tone. Save your
  edits first.
- Choose **Import colors…** (Ctrl+P) for a [Base16 scheme](#import-a-base16-scheme),
  a [Base24 scheme](#import-a-base24-scheme), a
  [Ghostty theme](#import-a-ghostty-theme) or an
  [Omarchy theme](#import-an-omarchy-theme).
- Use **Choose image…** (Ctrl+O), drop one picture from Files into
  the editor, or select one picture in [Files](../files/README.md) and
  choose **Create theme…** (Ctrl+Shift+P).

Choose a starting color from the circles below **Edit colors** or open
**Custom…** for the [OKLCH picker](#edit-colors). Choose **Done** to keep
the picks or press Escape to return to the starting color. The line
shows where the sample meets 4.5:1 on all three surfaces. It uses
the surfaces from the start of the drag. The study can lighten or darken
that sample. **Theme accent** shows the result and its lowest contrast
on the three preview surfaces as you drag. If you set the accent yourself,
the line disappears. The starting color still changes the study and
leaves that accent alone.

Try **Natural** for the picture's colors, **Muted** for less saturation,
**Vivid** for a stronger accent or **Monochrome** for shades of gray.
Ctrl+1 through Ctrl+4 choose the studies in order. For a theme you opened,
**Natural** is the palette it came with. **Dark** and **Light** (Ctrl+L)
rebuild the palette from the accent in that tone and keep the colors you
set yourself.

**Change image…** replaces the selected picture and extracts new colors.
**Add image…** (Ctrl+Shift+O) keeps the colors and adds a wallpaper, up to
16. Select a thumbnail to make it the first wallpaper. Scroll the row or
use Tab to reach more pictures. Removing a picture keeps the palette.

## Save and apply

Enter an unused **Theme name** and choose **Save** (Ctrl+S). Theme Studio
checks the pictures again and copies them into the library, so you can move
the originals. Editing a shipped or installed theme keeps your version
beside the original. If a picture changed since you chose it, choose it
again before saving.

**Apply** (Ctrl+Shift+A) saves your edits and shows the theme in one desktop
change. Your fonts, icons, cursor and a pinned picture stay. To go back, use
Undo in [Studio Settings](../studio-settings/README.md) or run
`crowbar appearance undo`. If the desktop refuses, the theme is still saved
and the message says why.

A name belongs to one theme, including a [hidden](#delete-reset-and-restore)
one. Renaming a theme keeps its ID.

If something else changes the open theme, Theme Studio shows the new version
when you have no unsaved edits. Otherwise **Edit a copy** keeps your work as
a new theme. To take the other version instead, open the theme again from
the list and choose **Discard & open**.

## Delete, reset and restore

These actions are under **This theme**. Each asks first, with **Cancel** in
focus.

- **Reset to original…** removes your edits of a shipped or installed theme,
  including wallpapers you added. It appears once there is something to
  remove. The desktop stays as it is until you apply the theme.
- **Delete…** removes a theme you made for good. A shipped or installed
  theme loses your edits and moves to **Hidden themes**. If the desktop
  shows the deleted theme, it changes to Nullkeel in the same tone.
- **Hidden themes**, below the list, holds the shipped and installed themes
  you deleted. Choose one to restore it. Escape goes back to the list.

![The Hidden themes list with one theme to restore.](docs/assets/hidden.webp)

## Import a Base16 scheme

Choose **Import colors…** (Ctrl+P)
on the start screen or in the editor. Use **Choose file…** for one local `.yaml`
or `.yml` file. Studio reads the palette and opens an unsaved theme.
The original scheme and saved desktop stay as they are.

1. Keep the suggested **Theme name** or type a new one. Studio suggests
   **Imported colors** if it can’t use the scheme name, for example when
   the name is too long. Renaming the theme
   keeps the original name in **Source** and **Credits**. Any author
   credit stays with the theme.
2. Check the preview and the import details.
   Use Shift+Page Down and Shift+Page Up to read the report. If the name
   scrolls out of view, return to **Theme name** before typing.
3. Choose **Edit colors** (Ctrl+E) to
   inspect the [color mapping](../../docs/appearance/theme-spec.md#base16-import),
   syntax sample, terminal colors and contrast warnings. **Contrast adjusted**
   means the display improves readability. The original values stay editable.
4. Choose **Save** (Ctrl+S) to add it to the library. You can then move
   the YAML file. The credits stay with the theme. The import details
   close with it. Check permission before sharing.

A missing color or an
invalid value leaves your current
work open. Check all sixteen entries from `base00` through `base0F`.
For example, use `base0D: "88baf3"` or `base0D: "#88baf3"`.

## Import a Base24 scheme

Choose **Import colors…** (Ctrl+P)
then **Choose file…** to open one local `.yaml` or `.yml` file. Try
[Blue Lagoon](../../libs/crowbar-actions/src/appearance/library/tests/base24/lagoon.yaml)
to see how the six bright terminal colors differ from the regular ones.

1. Check **Source** and **Credits**. Scroll or press Shift+Page Down
   to see how Studio uses the extra colors,
   which roles it inferred and which fields it skipped. The report
   keeps the original [color mapping](../../docs/appearance/theme-spec.md#base24-import)
   as you edit.
2. Choose **Edit colors** (Ctrl+E). Under **Terminal**, select
   **10 · Bright green**. It starts
   with `base14` (`#9ce8b2`). Set it to `#74ffaa`. The regular green in
   slot 2 and the bright yellow in slot 11 keep their own colors.
   **Contrast adjusted** means the display corrects readability.
   The theme keeps the values you chose.
3. Go **Back to theme** (Escape) and choose **Save** (Ctrl+S). You can
   rename a theme and keep its credits. **Apply** shows it on the
   desktop.

A missing color or
invalid value leaves your work open.
Check each entry from `base00` through `base17` and open the file again.
Keep the credits and check permission before sharing the colors.

## Import a Ghostty theme

Choose **Import colors…** (Ctrl+P).
Use **Choose file…** for a local `.ghostty` or `.conf` file or a theme without a filename
extension. For other filenames, such as `Theme 2.0`, use the
[CLI](../../libs/crowbar-actions/README.md#import-local-colors) with
`--import ghostty`. Try [Harbor Light](../../libs/crowbar-actions/src/appearance/library/tests/ghostty/harbor.ghostty)
to see all sixteen terminal colors. Studio opens an unsaved theme and
leaves Ghostty and your saved desktop alone.

1. Check **Source** and **Credits**. If the file has no theme name,
   Studio can suggest the filename. Choose a name you can share.
   Renaming the theme preserves the credit.
2. Scroll or press Shift+Page Down to read the
   import report. **Desktop** shows
   where the cursor and selection colors went. **Terminal** lists the
   ANSI slots supplied by the file. For a
   partial palette, **Inferred** lists
   the slots Studio filled in and explains how it chose status colors.
   **Terminal** also shows the original selection text color or an
   estimate for a cell reference. CrowbarOS adjusts Text for readability
   on the selection background. **Skipped** lists ignored settings and
   palette entries above 15.
3. Choose **Edit colors** (Ctrl+E). In Harbor Light, the
   cursor color supplies Accent.
   Press Ctrl+G, then End and Up three times to reach
   **12 · Bright blue**. Press
   Enter, select the value and type `#8edaff`. Press Enter to set it.
   Regular blue in slot 4 keeps its own color. **Contrast adjusted**
   means Studio improves readability for display. The original values
   stay editable. Check **Contrast** before sharing a palette.
4. Go **Back to theme** (Escape) and choose **Save** (Ctrl+S). You can
   then move the source file. Check permission before sharing.

If a required color is missing
or an index is invalid, your work
stays open. Check `background`, `foreground` and each
[`palette` entry](../../docs/appearance/theme-spec.md#ghostty-import).
Use each index from 0 to 255 at most once. For example,
`palette = 12=#97c5ff` and `palette = 0x0c=#97c5ff` set the same slot.

## Import an Omarchy theme

Choose **Import colors…** (Ctrl+P).
You can start here or from the editor. If you have unsaved edits,
**Keep editing** has focus first.

- For a local theme, press Enter on **Choose file…** and open
  `colors.toml` in Files.
- For a theme from [Omarchy](https://omarchy.org/themes/), copy its public
  GitHub repository URL. Press Tab, paste `https://github.com/OWNER/REPO`
  under **Omarchy on GitHub** and choose **Preview theme** or press
  Enter. Add `/tree/REF` to choose a branch, tag or commit. **Cancel**
  or Esc stops the download and keeps your current design.

The GitHub preview opens in Studio without changing your desktop.
Check the resolved commit under **Source**. A repository like
`omarchy-bebop-theme` suggests “Bebop” when the palette has no name.
The GitHub owner and a plain `LICENSE` can supply missing credits.
You can also ask the Agent to try a theme. It adds one to the library,
offers a temporary preview and asks separately before applying.

1. Check the preview. Scroll or press Shift+Page Down to read the source,
   credits, inferred roles, skipped
   fields and export limits. **Edit colors** shows the individual roles
   and contrast checks. On v4 palettes, Elevated follows the direction
   from Canvas to Surface, even on light themes. Comment follows Muted.
   Look for `orange` on Number and a readable `brown` on Punctuation.
   Without `mode`, `light.mode` selects Light.
2. Select a wallpaper or keep the
   first one. Studio takes up to 16 compatible pictures from `backgrounds/`
   in filename order. **Skipped** counts extra pictures, videos and
   mismatched extensions. Studio ignores and reports executable bits
   on the palette, light marker, license and pictures.
   A theme without pictures opens on
   its canvas color. [Add a picture or generate one](#generate-a-wallpaper)
   if you like.
3. Name the theme and choose **Save** (Ctrl+S). It copies the pictures,
   so you can move the original folder. **Apply** is separate.

Local imports work offline. Studio leaves scripts and app settings alone.
If a palette or picture fails the [format checks](../../docs/appearance/theme-spec.md#omarchy-import),
the theme you had open stays. If a picture changes
after preview, import again and check the result before saving.

[Export](#export-a-theme) keeps the credits and leaves imported pictures
out. Make sure you have permission to share the colors.

## Install a theme

Choose **Install theme…**, the folder with a plus sign above the list, or
press Ctrl+I. In Files, select the folder’s `theme.json` and choose
**Review**. A [portable export](#export-a-theme) works too.

1. Check the name, version, default choice, wallpaper count and any
   readability warnings. Scroll or use Page Down to read the catalog
   IDs and SHA-256. If an ID is taken, Studio offers a different ID so
   you can keep both.
2. **Cancel** has focus. Press Escape to go back or Tab and Enter to
   confirm. If the files change or another install takes an ID, review
   the folder again.
3. Studio opens the new theme. With unsaved edits it selects the theme in
   the list and leaves your work open. Choose **Apply** to change the
   desktop.

For tar and tar.gz archives, or a GitHub release pinned to a commit
and digest, use [the command](../../libs/crowbar-actions/README.md#install-a-theme).
Download once, then review and install offline. Refresh with Ctrl+R
if Studio was already open.

## Review theme updates

Open any variant of an installed release and choose **Theme versions…**
(Ctrl+U). An update covers the whole family under its installed ID.

1. Select **Choose update…** (**Update…** in a small window). Open
   the new folder’s `theme.json` in Files. Compare the versions,
   authors, sources and color samples. Scroll or use Page Down to see
   missing wallpapers and variants, conflicts and changes by variant.
   Press End to see which choices carry over and check both digests.
   Home returns to the top.
2. **Cancel** has focus. Escape leaves the library unchanged. To save
   the release in your library, select **Accept update** (**Accept**
   in a small window). If the files or your settings change, review again.
3. Studio shows the new release of your variant, or the family’s default
   if the variant is gone. Your own edits of a theme stay on top of the
   update. Choose **Apply** to change the desktop.

**Pin version…** holds the current release. You can still compare while
pinned. Confirm **Unpin version…** before an update or rollback. To swap the
current and previous releases, choose **Roll back…** and confirm. This works
without the source folder. Apply the restored release separately.

For archives and downloaded releases, use
[the command](../../libs/crowbar-actions/README.md#review-theme-updates)
and refresh with Ctrl+R.

## Agent artwork

Choose **Agent artwork…** (Ctrl+Shift+I) at the start or below
**Wallpapers**. The check sends no prompt or picture. If image generation
is off or unavailable, open Lever Settings. If **Automatic** finds several
choices, choose a default there.

Describe the wallpaper, for example “A sunset over a quiet bay.”
**Choose reference…** lets you include one picture. Check the Provider or
Harness, the Model and the selected file before choosing **Generate**. Only the prompt and
that reference go to the displayed Provider or Harness. Choose **Cancel** or
press Escape while the picture is being made to stop the request and add
nothing. After an error, **Check again** refreshes the destination without
sending your prompt or reference. If the destination changes, review
the new one before choosing **Generate** again. If generation is
unavailable, **Generate locally…** opens the pattern editor without
using your prompt or reference.

Studio requests a 16:9 wallpaper. With a theme open, the picture joins its
wallpapers and the colors stay. Otherwise it starts a new theme with colors
taken from the picture. Either way nothing is saved until you choose
**Save**. You can also [ask the Agent](../../libs/crowbar-actions/README.md#agent-artwork)
for a picture. It saves the result as a new theme in the list.

You can always use [**Generate**](#generate-a-wallpaper) to draw a
wallpaper locally without checking first.

## Generate a wallpaper

In **Wallpapers**, choose **Generate** (Ctrl+Shift+G). Theme Studio
draws the preview on this computer using six colors from your theme.
A new wallpaper starts at **Landscape**, seed 37, with the sun on
the right and both contrast and complexity at Medium.

- Choose a thumbnail or use the arrow keys to move through the styles.
  Try a gradient,
  geometry,
  contours, landscape,
  grain, waves or patterns.
  In a small window, move through the same choices with **Style**.
- Tab to **Seed**. Enter a whole number from 0 through
  4294967295. **Next seed** adds
  one, wrapping to zero. An invalid seed
  keeps the last preview visible and disables saving the picture.
- Tab to the other settings. Click or use the arrows to move the main
  detail left, center or right with **Composition**. Increase **Contrast**
  for a stronger difference from the canvas or **Complexity** for more
  detail. Each has Low, Medium and High settings.

Choose **Add wallpaper** (Ctrl+Enter) to select the finished picture in
the theme. The check follows the new picture. Escape goes back without
adding it. Ctrl+S in the editor saves the theme.

### Make a variation

Select a generated picture and choose **Edit wallpaper** (Ctrl+Shift+G)
to reopen its settings. For example, try **Waves** with seed 104729,
Left composition, Low contrast and High complexity.

The wallpaper keeps its original colors when you edit the palette
or switch tones. If they differ, choose **Use theme colors** to try the
new palette on the same layout. **Use saved colors** switches back.

**Update wallpaper** (Ctrl+Enter) replaces the selected picture.
**Add as new** keeps both variations.
They count toward the same 16-picture limit as imported images.

The theme keeps the [settings and colors](../../docs/appearance/theme-spec.md#wallpaper-recipes)
needed to draw each picture again. With **Desktop preview**, the
wallpaper changes as you adjust the controls. A pinned photo stays in
place until you choose **Follow theme wallpaper**.

## Edit colors

Choose **Edit colors** (Ctrl+E) and select a role. For example, **Hover**
shows the fill of a primary button under the pointer. Its source is
**Accent**. The working preview underlines the example and **Contrast**
lists the label and backgrounds to check.

Use Ctrl+G to browse the 36 roles. Up and Down move by role, Left and
Right by group. Home and End go to the first and last roles. Press Enter
to edit. A narrow window shows the list and editor one at a time.

In the OKLCH plane, move up for more lightness and right for more chroma.
The muted area lies outside sRGB. The cursor snaps to the nearest edge.
Near saturated blue, the arrows can skip a narrow gap between two
selectable ranges. The strip below sets hue, which the picker remembers
even when you move to gray. A change in hue or lightness can limit
chroma. The picker restores the chroma you chose as soon as it fits.
The line separates colors that meet all of the role’s contrast targets
from those that miss one or more. It follows **Vision**.

Drag to see the color, measurements and example together. Release to
update **Desktop preview** and add one Undo step. Escape cancels a drag.
If a close request or a resize hides the picker during a drag, Theme
Studio restores the starting color and any unfinished entry.

Use arrows on either control, or hold Shift for larger steps. Home and
End choose gray and the gamut edge on the plane, or 0° and 360° on the
strip. Page Up and Page Down move hue by 30°. Each key sets the color.
Undo reverses a held key in one step.

| Format | Shortcut | Example |
| --- | --- | --- |
| HEX | Ctrl+1 | `#49d7e8` |
| RGB | Ctrl+2 | `73 215 232` |
| HSL | Ctrl+3 | `186 78% 60%` |
| OKLCH | Ctrl+4 | `78% 0.13 186` |

Type a value to preview it. Press Enter to set it or Escape to cancel
the entry. Choosing another role or format also accepts a valid entry.
OKLCH reduces chroma when needed to fit sRGB and shows a notice.
To try a lighter or darker color, Tab to the row of nine tones.
Use Left and Right to move, then Enter to choose.

### Sample a color

Choose the eyedropper beside the value. Click in the selected wallpaper
preview, or move the target with the arrow keys and press Enter.
Shift moves ten pixels at a time. Escape cancels. The coordinates refer
to the preview, with transparent pixels over the window background.
A theme without a picture offers its own palette. The eyedropper has
no access to other windows.

### Linked colors

**Linked** follows another color or the palette. Setting a value makes it
**Custom**, so it stays when the accent or study changes. **Relink**
removes the custom choice. A theme you open keeps every color it came
with. Its custom ones are marked with a pencil.

In the color editor, Ctrl+Z undoes an edit. Ctrl+Shift+Z or Ctrl+Y
redoes it. The last 128 steps include values, links, studies and changes
of tone. Opening another theme or replacing the study picture starts a
fresh history, which lasts only while the theme is open.

### Read the preview

The example combines controls, selected rows, status labels, code and
all 16 terminal colors. A theme also supplies the syntax colors in
Editor once you apply it. If a label or edge needs help to stay readable, the
working example shows the corrected color and says **Contrast adjusted**.
The swatches and measurements always use your own colors.

**Contrast** checks 80 pairs. Each row shows the measured ratio first
and its target second. You see the selected role and every pair below
target. **Selection** sets the tint. The Files save picker also uses
it to underline the selected part of a filename. If that edge blends
into the tint, the display uses **Focus**.

An outline needs 3:1 contrast. Editor also uses **Focus** for the active
line number, which needs 4.5:1 on **Surface**. The desktop aims for
4.5:1 wherever it draws **Focus**, including selected rows. This is why
**Contrast adjusted** can appear even when all 80 pairs pass.

Use **Vision** to cycle through protanopia, deuteranopia,
tritanopia and Original. These simulations illustrate possible changes
in contrast. They leave the design alone.

Return to **Original** to review a warning. When a correction is available, choose **Preview correction**. Compare
the old and proposed colors. The label beside each role shows whether
the result stays linked or takes a custom value. Check how many pairs
still need work. A correction preserves every passing pair.
Choose **Use correction** (**Use** in a small window) to accept it in
one undoable step, or Escape to cancel.

Escape returns to the theme. Ctrl+S accepts a valid entry and saves the
theme. Finish sampling or reviewing a correction before saving.

## Export a theme

Save the theme with Ctrl+S. Choose **Export…** (Ctrl+Shift+E) beside
**Save**, or the package icon in a narrow window.

1. Check the theme name and enter a public credit. Both will be visible to
   anyone who gets the folder. Leave out paths, addresses and the characters
   `:`, `@` and `~`. If Studio selects the theme name, correct it, save the
   theme and choose **Export…** again.
2. Choose **CC BY 4.0** to let others share and adapt your work with
   credit, or **CC0 1.0** to waive your rights where possible. Check that
   you have permission to share the design. Credits and notices for a copied
   collection palette travel with it.
3. Select **Choose folder…**. In [Files](../files/README.md#picking-files),
   open the destination and type a new folder name. **Save** returns the
   name to Studio for review. If Files offers **Replace**, choose
   **Go back** and use a different name. Studio always requires a new folder.

![The export form shows the theme's colors, a public credit and the license.](docs/assets/export.webp)

Read **Stays private**. Wallpapers are never exported, so the shared theme
uses its canvas color. Use Page Down or the wheel to inspect a long list.
**Edit options** or Escape returns to the form without writing. Escape again
returns to the theme.

Choose **Export** to write the folder. With the keyboard, press Tab
from **Edit options** and then Enter. Studio checks the result in an empty
catalog. If the theme changed, open it again and review the export again. If
the name is taken, choose another one.

Keep the folder together when you share it. It contains an editable
[`theme.json`](../../docs/appearance/theme-spec.md#portable-folders)
and any license notices. Export leaves the library and desktop alone.
Nothing is uploaded. To export a local bundle with its parents, use
[`crowbar theme export`](../../libs/crowbar-actions/README.md#export-a-theme).

## Pictures and contrast

PNG, JPEG, WebP, GIF (first frame), BMP, and TIFF are supported. Decoding rejects
links, special files, files over 64 MiB and images over 40 megapixels. Wallpapers are
normalized to at most 4,194,304 pixels. Transparent pixels do not vote for
colors. Extraction uses deterministic, alpha-weighted dominant colors. Text,
muted text, and accent/status foregrounds reach 4.5:1 on the generated
surfaces, and focus/lines reach 3:1. Existing named palettes keep their colors.

**Contrast adjusted** means a label or edge in the desktop preview needed a
readability repair. The swatches keep the theme's own colors, and **Review
scenes** measures them.

Themes you make or edit live under
`$XDG_CONFIG_HOME/crowbaros/themes/<slug>/` (default `~/.config`), over the
shipped ones in `/usr/share/crowbaros/themes/`. They hold copies of the
original pictures, including any metadata. Saving and deleting use the same
[appearance lock](../../libs/crowbar-actions/README.md#concurrent-edits) as
other writers. Applying commits the palette, background and bounded wallpaper
pixels as one [saved revision](../../libs/crowbar-theme/README.md#saved-revisions).
The store then writes colors for Foot, Ghostty and GTK, along with GTK 3's
dark preference. Existing Foot and GTK entry configurations are
preserved. New ones include the generated theme files. Apps with existing
custom configurations can include `foot/theme.ini` or import `colors.css`.
If an app needs attention, the window and the command report the saved
choice and name the app. Run [`crowbar appearance sync`](../../libs/crowbar-actions/README.md#retrying-application-settings)
to repair settings without repeating the edit.

[Theme commands](../../libs/crowbar-actions/README.md#make-and-edit-themes)
use the same library, pictures and recipes as the editor.

## Open from another program

```sh
crowbaros-theme-studio --open crowbar-theme-studio://nord
crowbaros-theme-studio --open "$HOME/Pictures/morning.png"
```

`--open` takes one theme in the library by its link, or one local picture by
its absolute path or `file://` address. A theme opens for editing. A picture
starts an unsaved theme. The desktop entry passes either one, and an ordinary
launch opens the start screen. Each launch has its own window.

## Review scenes

Choose **Review scenes** in the toolbar. **Previous theme** and **Next theme**
or Left and Right cycle through the embedded palettes. With a theme open
the review starts on **This theme**. Page Up, Page Down, Home and End
move through the samples. Escape or **Back to editor** returns to the
theme. Browsing never saves or applies a theme.

The [fixed scenes](../../libs/crowbar-theme/src/review/scenes.rs) use the same
harbor survey for documents, code, terminal output, notifications and an
Agent thread. All the sample controls are illustrations. A dashed outline
marks keyboard focus. A tinted row with a solid outline and a **Selected**
label shows selection. The terminal pairs each numbered slot with a swatch
and text in that ink. The browser, document and video samples keep their
own light and dark content across palettes. The shell samples illustrate
common states with the same palette and type as the other cards. Check the
live bar, dock and launcher separately when reviewing their layout.

### Automated checks

From the repository root, with [GPUI prepared](../../third_party/gpui/patches/README.md),
run the tests and print the report without opening a window.

```sh
cargo test --locked --all-features -p crowbar-theme -p crowbaros-theme-studio
cargo run --locked --no-default-features -p crowbaros-theme-studio -- --review-themes
```

The report reads the embedded colors without opening the person's theme
store. It lists pairs below 4.5:1 for text and 3:1 for focus indicators and
meaningful edges. It measures the native selection tint after compositing,
the terminal selection and all 16 ANSI inks, Editor syntax, status colors
and labels on filled controls. Foot, Ghostty and the review use the same
selection ink. If normal text falls below 4.5:1 on the line color, the
terminal adjusts its lightness for that selection only. Each role counts separately. For example, a
control edge and a terminal selection may use the same colors. The report
compares unrounded ratios and rounds down to three decimals for display.

The notification samples use 90% opacity over white and black. One shows
the midpoint between the surface and elevated colors. The other shows the
end at once, as with reduced motion. An outline keeps each card visible
against a matching backdrop. These are static
reference cases for review. They do not exercise compositor rendering,
change accessibility preferences or draw a trusted ask.

A successful command means the report was produced. The
[expected output](tests/fixtures/review.txt) records all 840 passing pairs
for the twelve embedded themes. The [collection tests](../../docs/appearance/collection.md#readability)
cover the 38 installed v2 variants. Human review remains open.

### Requested captures

Follow the [checks policy](../../AGENTS.md#checks) and [lab guide](../../lab/void/README.md).
Capture only when asked. Use a clean lab account, the bundled fonts and a
fresh Theme Studio window with no theme open. Record the tested revision, its
`main` base, the output scale and the actual client size. Use these targets
for each embedded palette.

| Layout | Client size in logical pixels | Output scale | Inspect |
| --- | --- | --- | --- |
| Narrow | 820 × 660 | 1× | Long names wrap, state labels remain visible and the toolbar stays reachable |
| High DPI | 1000 × 850 | 2× | Glyphs, dashed focus, control edges and ANSI labels remain sharp at native resolution |
| Ultrawide | 2560 × 1080 | 1× | Window groups, light and dark content and the last column stay aligned and unclipped |

1. Open **Review scenes**, press Home and move the pointer clear of the
   controls. Use Tab to inspect keyboard focus on the toolbar. Keep the
   same control focused for matching shots.
2. With the window uncovered, press [Print](../shell/README.md#screenshots)
   and select only Theme Studio. Save the original PNG at output resolution.
   Dismiss the screenshot preview. Repeat after each Page Down through the
   fallback samples and the last contrast finding. Press Right, then Home,
   and repeat for the next palette.
3. Inspect each image for clipping, unreadable selections or statuses and
   missing focus cues. Keep the images and report in a new dated record,
   using names such as `nullkeel-light-narrow-01.png`. Separate measured
   findings from visual observations. List skipped variants, layouts and
   live desktop checks explicitly. Leave earlier evidence intact.

## Build and run on Void

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
cargo test --locked --manifest-path apps/theme-studio/Cargo.toml
base/void_base.py build --lab-account
lab/void/desktop_check.py
lab/void/compositor_check.py
```

Base builds the app in its Void build root and installs
`com.crowbaros.ThemeStudio.desktop`. Launch **Theme Studio** from the desktop
launcher or the options menu in the shell's theme switcher. The graphical
checks record native screenshots and logs. See [the lab guide](../../lab/void/README.md).

## Headless commands

```sh
crowbaros-theme-studio --review-themes
crowbaros-theme-studio --list-themes
crowbaros-theme-studio --apply-theme nord
crowbaros-theme-studio --apply-theme nord short-day.webp
crowbaros-theme-studio --cycle-background
crowbaros-theme-studio --extract /path/to/image.png 'Ocean' dark /path/to/second.png
crowbaros-theme-studio --apply-theme ocean
```

`--extract` creates a theme without applying it. Every command returns
nonzero on failure. A build with `--no-default-features` supports the same
commands without GPUI. Image decoding and persistence run as the person. The
shell receives bounded pixels and palette metadata through Base's launcher
service and never opens a personal background path.
