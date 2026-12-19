# Theme Studio

Create a theme, save a draft and come back to it later. A draft stays
private. **Save as new theme…** adds the current tone to the theme
library. [**Export…**](#export-a-theme) prepares a folder you can share.
**Compare** lets you try a saved draft temporarily. Only **Apply**
changes the saved desktop.

While you edit a design, **Desktop preview** means the shell and
participating apps show it too. Type a valid hex color, change the tone
or try a wallpaper to see the result as you work. A pinned desktop
picture stays in place. A design without artwork uses the built-in
wallpaper when there is no pin. Personal locks, Studio Mode and high
contrast still apply. An app with its own palette keeps its colors.

Undoing your visual edits, closing the window or saving the private
draft releases the preview. It also ends when you lock the screen,
another app saves the appearance or two minutes pass without an edit.
You can keep editing locally if the desktop is unavailable.
[Compare](#compare-drafts) has its own controls for trying a saved side.
Artwork from the Agent stays in review until you keep it.

To explore an existing design, [compare three warmer versions](#compare-warmer-versions).
You can open the same suggestions here after asking the Agent for them.

## Start a draft

Duplicating a theme, importing a local palette or starting from a picture
previews the new design right away. With a blank draft, a saved design
or a GitHub import, desktop preview starts with your first visual edit.

- Choose **Start blank** (Ctrl+N) to work without a picture.
- Open **Themes** (Ctrl+Shift+B), select a design and choose **Duplicate**
  (Ctrl+D). The copy starts with the theme's own colors and wallpapers.
  You can save the copy even if someone deletes the original theme.
  Your desktop adjustments stay separate.
- Choose **Import colors…** (Ctrl+P) for a [Base16 scheme](#import-a-base16-scheme),
  a [Base24 scheme](#import-a-base24-scheme), a
  [Ghostty theme](#import-a-ghostty-theme) or an
  [Omarchy theme](#import-an-omarchy-theme).
- Use **Choose image…** (Ctrl+O), drop one picture from Files into
  the editor, or select one picture in [Files](../files/README.md) and
  choose **Create theme…** (Ctrl+Shift+P).

![A draft with three wallpapers, four color studies and a separate Save draft button.](docs/assets/create.webp)

Choose a starting color from the circles below **Edit colors** or open
**Custom…** for the [OKLCH picker](#edit-colors). Choose **Done** to keep
the picks or press Escape to return to the starting color. The line
shows where the sample meets 4.5:1 on all three draft surfaces. It uses
the surfaces from the start of the drag. The study can lighten or darken
that sample. **Theme accent** shows the result and its lowest contrast
on the three preview surfaces as you drag. If you set or lock the accent,
the line disappears. The starting color still changes the study and
leaves that accent alone.
Try **Natural** for the picture's colors, **Muted** for less
saturation, **Vivid** for a stronger accent or **Monochrome** for shades
of gray. Ctrl+1 through Ctrl+4 choose the studies in order. **Dark**,
**Light** and **Paper** set the tone. Ctrl+L switches between dark and light.

**Change image…** replaces the selected picture and extracts new colors.
**Add image…** (Ctrl+Shift+O) keeps the colors and adds a wallpaper, up to
16. Select a thumbnail to make it the first wallpaper. Scroll the row or
use Tab to reach more pictures. Removing a picture keeps the palette.

## Import a Base16 scheme

Choose [**Import colors…**](docs/assets/omarchy-start.webp) (Ctrl+P)
on the start screen or in the draft editor. Use **Choose file…** for one local `.yaml`
or `.yml` file. Studio reads the palette and opens an unsaved draft.
The original scheme and saved desktop stay as they are.

![Night Ferry in Theme Studio with its dark preview, credits, inferred roles and sharing limits.](docs/assets/base16-preview.webp)

1. Keep the suggested **Draft name** or type a new one. Studio suggests
   **Imported colors** if it can’t use the scheme name, for example when
   the name is too long. [Renaming the draft](docs/assets/base16-light.webp)
   keeps the original name in **Source** and **Credits**. Any author
   credit stays with the draft.
2. Check the preview and the [import details](docs/assets/base16-credits.webp).
   Use Shift+Page Down and Shift+Page Up to read the report. If the name
   scrolls out of view, return to **Draft name** before typing.
3. Choose [**Edit colors**](docs/assets/base16-roles.webp) (Ctrl+E) to
   inspect the [color mapping](../../docs/appearance/theme-spec.md#base16-import),
   syntax sample, terminal colors and contrast warnings. **Contrast adjusted**
   means the display improves readability. The original values stay editable.
4. Choose **Save draft** (Ctrl+S). You can reopen the copy without the
   YAML file, add a picture or save a personal theme. **Apply** stays
   separate. Keep the credits and check permission before sharing.

A [missing color](docs/assets/base16-missing.webp) or an
[invalid value](docs/assets/base16-invalid.webp) leaves your current
work open. Check all sixteen entries from `base00` through `base0F`.
For example, use `base0D: "88baf3"` or `base0D: "#88baf3"`.

## Import a Base24 scheme

Choose [**Import colors…**](docs/assets/omarchy-start.webp) (Ctrl+P)
then **Choose file…** to open one local `.yaml` or `.yml` file. Try
[Blue Lagoon](../../libs/crowbar-actions/src/appearance/drafts/tests/base24/lagoon.yaml)
to see how the six bright terminal colors differ from the regular ones.

![Blue Lagoon in an unsaved dark draft. Desktop and Terminal show the original Base24 assignments.](docs/assets/base24-preview.webp)

1. Check **Source** and **Credits**. Scroll or press Shift+Page Down
   to see [how Studio uses the extra colors](docs/assets/base24-mapping.webp),
   which roles it inferred and which fields it skipped. The report
   keeps the original [color mapping](../../docs/appearance/theme-spec.md#base24-import)
   as you edit.
2. Choose **Edit colors** (Ctrl+E). Under **Terminal**, select
   [**10 · Bright green**](docs/assets/base24-terminal.webp). It starts
   with `base14` (`#9ce8b2`). Set it to `#74ffaa`. The regular green in
   slot 2 and the bright yellow in slot 11 keep their own colors.
   **Contrast adjusted** means the display corrects readability.
   The draft keeps the values you chose.
3. Go **Back to draft** (Escape) and choose **Save draft** (Ctrl+S).
   Open the copy from **Drafts** to check the
   [saved bright green](docs/assets/base24-edited.webp). You can
   [rename a draft](docs/assets/base24-light.webp) and keep its credits.
   Choose **Apply** to keep the design on the desktop.

A [missing color](docs/assets/base24-missing.webp) or
[invalid value](docs/assets/base24-invalid.webp) leaves your work open.
Check each entry from `base00` through `base17` and open the file again.
Keep the credits and check permission before sharing the colors.

## Import a Ghostty theme

Choose [**Import colors…**](docs/assets/omarchy-start.webp) (Ctrl+P).
Use **Choose file…** for a local `.ghostty` or `.conf` file or a theme without a filename
extension. For other filenames, such as `Theme 2.0`, use the
[CLI](../../libs/crowbar-actions/README.md#import-local-colors) with
`--import ghostty`. Try [Harbor Light](../../libs/crowbar-actions/src/appearance/drafts/tests/ghostty/harbor.ghostty)
to see all sixteen terminal colors. Studio opens an unsaved draft and
leaves Ghostty and your saved desktop alone.

![Harbor Light in Theme Studio with the cursor, selection and palette assignments below its preview.](docs/assets/ghostty-preview.webp)

1. Check **Source** and **Credits**. If the file has no theme name,
   Studio can suggest the filename. Choose a name you can share.
   Renaming the draft preserves the credit.
2. Scroll or press Shift+Page Down to read the
   [import report](docs/assets/ghostty-report.webp). **Desktop** shows
   where the cursor and selection colors went. **Terminal** lists the
   ANSI slots supplied by the file. For a
   [partial palette](docs/assets/ghostty-light.webp), **Inferred** lists
   the slots Studio filled in and explains how it chose status colors.
   **Terminal** also shows the original selection text color or an
   estimate for a cell reference. CrowbarOS adjusts Text for readability
   on the selection background. **Skipped** lists ignored settings and
   palette entries above 15.
3. Choose **Edit colors** (Ctrl+E). In Harbor Light, the
   [cursor color](docs/assets/ghostty-cursor.webp) supplies Accent.
   Press Ctrl+G, then End and Up three times to reach
   [**12 · Bright blue**](docs/assets/ghostty-terminal.webp). Press
   Enter, select the value and type `#8edaff`. Press Enter to set it.
   Regular blue in slot 4 keeps its own color. **Contrast adjusted**
   means Studio improves readability for display. The original values
   stay editable. Check **Contrast** before sharing a palette.
4. Go **Back to draft** (Escape) and choose **Save draft** (Ctrl+S).
   Open **Drafts** (Ctrl+B) to see the [saved color](docs/assets/ghostty-edited.webp)
   even after moving the source file. Check permission before sharing.

If a [required color is missing](docs/assets/ghostty-missing.webp)
or an [index is invalid](docs/assets/ghostty-invalid.webp), your work
stays open. Check `background`, `foreground` and each
[`palette` entry](../../docs/appearance/theme-spec.md#ghostty-import).
Use each index from 0 to 255 at most once. For example,
`palette = 12=#97c5ff` and `palette = 0x0c=#97c5ff` set the same slot.

## Import an Omarchy theme

Choose [**Import colors…**](docs/assets/omarchy-start.webp) (Ctrl+P).
You can start here or from the draft editor. If you have unsaved edits,
[**Keep editing**](docs/assets/omarchy-guard.webp) has focus first.

- For a local theme, press Enter on **Choose file…** and open
  `colors.toml` in Files.
- For a theme from [Omarchy](https://omarchy.org/themes/), copy its public
  GitHub repository URL. Press Tab, paste `https://github.com/OWNER/REPO`
  under **Omarchy on GitHub** and choose **Preview draft** or press
  Enter. Add `/tree/REF` to choose a branch, tag or commit. **Cancel**
  or Esc stops the download and keeps your current design.

The GitHub preview opens in Studio without changing your desktop.
Check the resolved commit under **Source**. A repository like
`omarchy-bebop-theme` suggests “Bebop” when the palette has no name.
The GitHub owner and a plain `LICENSE` can supply missing credits.
You can also ask the Agent to try a theme. It creates a private draft,
offers a temporary preview and asks separately before applying.

![Estuary’s desktop preview, editable colors, credits and import details.](docs/assets/omarchy-preview.webp)

1. Check the preview. Scroll or press Shift+Page Down to read the source,
   [credits](docs/assets/omarchy-credits.webp), inferred roles, skipped
   fields and export limits. **Edit colors** shows the individual roles
   and contrast checks. On v4 palettes, Elevated follows the direction
   from Canvas to Surface, even on light themes. Comment follows Muted.
   Look for `orange` on Number and a readable `brown` on Punctuation.
   Without `mode`, `light.mode` selects Light.
2. [Select a wallpaper](docs/assets/omarchy-pictures.webp) or keep the
   first one. Studio takes up to 16 compatible pictures from `backgrounds/`
   in filename order. **Skipped** counts extra pictures, videos and
   mismatched extensions. Studio ignores and reports executable bits
   on the palette, light marker, license and pictures.
   A [theme without pictures](docs/assets/omarchy-paper.webp) opens on
   its canvas color. [Add a picture or generate one](#generate-a-wallpaper)
   if you like.
3. Name the design and choose **Save draft** (Ctrl+S). Open the
   [saved copy](docs/assets/omarchy-saved.webp) from **Drafts** (Ctrl+B),
   even if you move the original folder. **Save as new theme…** adds a
   personal copy. **Apply** is separate.

Local imports work offline. Studio leaves scripts and app settings alone.
If a palette or picture fails the [format checks](../../docs/appearance/theme-spec.md#omarchy-import),
your current draft stays open. If [a picture changes](docs/assets/omarchy-changed.webp)
after preview, import again and check the result before saving.

[Export](#export-a-theme) keeps the credits and leaves imported pictures
out. Make sure you have permission to share the colors.

## Install a theme

Open **Themes** (Ctrl+Shift+B). Choose
[**Install theme…**](docs/assets/install-button.webp), the folder with
a plus sign, or press Ctrl+I. In Files, select the folder’s `theme.json`
and choose **Review**. A [portable export](#export-a-theme) works too.

![Harbor’s two catalog IDs, version and full digest below an open draft named Bay. Cancel has focus.](docs/assets/install-review.webp)

1. Check the name, version, default choice, wallpaper count and any
   readability warnings. Scroll or use Page Down to read the catalog
   IDs and SHA-256. If an ID is taken, Studio offers a
   [different ID](docs/assets/install-alias.webp) so you can keep both.
2. **Cancel** has focus. Press Escape to go back or Tab and Enter to
   [confirm installation](docs/assets/install-compact-confirm.webp).
   If [the files change](docs/assets/install-changed.webp) or
   [another install takes an ID](docs/assets/install-conflict.webp),
   review the folder again.
3. Studio [selects the new theme](docs/assets/install-installed.webp)
   and keeps your draft open. To change the desktop, select the variant
   you want and choose [**Apply**](docs/assets/install-applied.webp).
   Undo leaves the theme in your library.

In a small window, open [**Themes**](docs/assets/install-compact.webp)
and use the same controls. The [review](docs/assets/install-compact-review.webp)
scrolls above the buttons.

![An installed copy called Harbor · harbor-2 selected above the separate Apply button at 300% scale.](docs/assets/install-compact-choice.webp)

For tar and tar.gz archives, or a GitHub release pinned to a commit
and digest, use [the command](../../libs/crowbar-actions/README.md#install-a-theme).
Download once, then review and install offline. Refresh with Ctrl+R
if Studio was already open.

## Review theme updates

In **Themes**, select any variant of an installed release. Choose the
[clock](docs/assets/update-clock.webp) or press Ctrl+U. An update covers
the whole family under its installed ID. You can keep a draft open
while you compare.

1. Select **Choose update…** (**Update…** in a small window). Open
   the new folder’s `theme.json` in Files. Compare the versions,
   authors, sources and color samples.
   Scroll or use Page Down to see [missing wallpapers and variants](docs/assets/update-missing.webp),
   conflicts and changes by variant. Press End to see
   [which choices carry over](docs/assets/update-personal.webp)
   and check both digests.
   Home returns to the top.
2. **Cancel** has focus. Escape leaves the library unchanged. To save
   the release in your library, select **Accept update** (**Accept**
   in a small window). If [the files or your settings change](docs/assets/update-changed.webp),
   review again.
3. Studio keeps your variant selected if it’s still available. Otherwise
   it selects the family’s default. Choose [**Apply**](docs/assets/update-applied.webp)
   to change the desktop.

![Harbor’s current and proposed palettes, color changes by variant, and separate Cancel and Accept update buttons.](docs/assets/update-compare.webp)

[**Pin version…**](docs/assets/update-pin.webp) holds the current release.
You can still [compare while pinned](docs/assets/update-pinned.webp).
Confirm **Unpin version…** before an update or rollback. To swap the
[current and previous releases](docs/assets/update-previous.webp),
choose [**Roll back…**](docs/assets/update-rollback.webp) and confirm.
This works without the source folder. Apply the restored release
separately. To reverse a desktop change, use
[Undo](../../docs/appearance/experience.md#take-it-back).

![Both versions and their swatches above Cancel and Accept at 300% scale with high contrast.](docs/assets/update-compact.webp)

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
that reference go to the displayed Provider or Harness. The current draft
and desktop stay private. Choose **Cancel** or press Escape while the
picture is being made to stop the request and leave no new draft.
After an error, **Check again** refreshes the destination without
sending your prompt or reference. If the destination changes, review
the new one before choosing **Generate** again. If generation is
unavailable, **Generate locally…** opens the pattern editor without
using your prompt or reference.

Studio requests a 16:9 wallpaper and opens the result for review. It asks
before leaving unsaved edits. You can also [ask the Agent](../../libs/crowbar-actions/README.md#agent-artwork)
for a picture and open the resulting draft here.

You can always use [**Generate**](#generate-a-wallpaper) to draw a
wallpaper locally and [save your design](docs/assets/agent-artwork-local.webp)
offline without checking first.

![A sample sunset in Drafts with Review artwork selected, four color studies and the choices Discard and Keep draft.](docs/assets/agent-artwork-review.webp)

1. To return to a result, open **Drafts** (Ctrl+B). Press Ctrl+R to
   refresh and choose the design marked **Review artwork**.
2. Inspect the picture, try the color studies or [preview the wallpaper](docs/assets/agent-artwork-preview.webp).
   **Keep draft** (Ctrl+S) saves this private draft with your edits.
   [**Discard…**](docs/assets/agent-artwork-discard.webp) asks before
   removing the trial, including unsaved edits. **Cancel** returns to
   the review. In a small window, use **Keep** or the trash button.
3. To change the desktop, [review and apply](#apply-a-draft) the kept
   draft in a [separate step](docs/assets/agent-artwork-apply.webp).
   A pinned picture stays in place.

![In a small window at 300% scale, the selected sunset appears above the trash button and Keep.](docs/assets/agent-artwork-compact.webp)

The trial stays in **Drafts** if you close Studio. Both choices work
offline and leave the original file alone. If another window already
made a choice, use [**Edit a copy**](docs/assets/agent-artwork-copy.webp)
to keep your changes independently. The copy stays in Studio until you
save it. Your next visual edit can then preview on the desktop. Imported
artwork stays private when you [export a theme](#export-a-theme).

## Compare warmer versions

In **Themes** (Ctrl+Shift+B), select Nord and choose **Warmer**
(Ctrl+Shift+D). You can also ask the Agent for “three warmer versions of
Nord, keeping my font” or use [`crowbar theme suggest`](../../libs/crowbar-actions/README.md#warmer-suggestions).
Open **Drafts** (Ctrl+B) and refresh with Ctrl+R if Studio was already open.

![Nord Honey, Clay and Rosewood shown together with Honey selected.](docs/assets/warmer-gallery.webp)

Honey warms the neutrals toward gold, Clay toward terracotta and
Rosewood toward pink. Each keeps the starting tone. The suggestions
use the palette alone. A pinned picture stays on the desktop.

- Click a preview or choose a draft with Up, Down and Enter. With the
  editor empty, a wide window shows the set together. A small window
  shows [your position in the set](docs/assets/warmer-drafts.webp).
- Open [**Compare**](#compare-drafts) (Ctrl+Shift+C) to see another
  suggestion beside yours. Press N to step through the differences.
  Select B and press Ctrl+B to choose the third draft. A narrow window
  shows [one side at a time](docs/assets/warmer-compact.webp).
- **Keep draft** (Ctrl+S) saves a favorite independently. If you
  [edit the colors](#edit-colors) or name first, **Save draft** does
  the same. You can also [apply a draft](#apply-a-draft) directly.

![Honey and Clay show the same Files and Editor examples with different canvas colors.](docs/assets/warmer-compare.webp)

Suggestions stay private across restarts. Select one in **Drafts** and
choose [**Dismiss set…**](docs/assets/warmer-dismiss.webp) to remove the
remaining temporary choices. Saved drafts and personal themes stay in
the library. Escape cancels. If another client dismisses a draft you
have open, refresh and choose [**Edit a copy**](docs/assets/warmer-copy.webp)
to keep your work.

## Generate a wallpaper

In **Wallpapers**, choose **Generate** (Ctrl+Shift+G). Theme Studio
draws the preview on this computer using six colors from your draft.
A new wallpaper starts at **Landscape**, seed 37, with the sun on
the right and both contrast and complexity at Medium.

![Landscape with the sun above layered hills. A check marks the chosen style in a row of seven thumbnails.](docs/assets/wallpaper-landscape.webp)

- Choose a thumbnail or use the arrow keys to move through the styles.
  Try a [gradient](docs/assets/wallpaper-gradient.webp),
  [geometry](docs/assets/wallpaper-geometry.webp),
  [contours](docs/assets/wallpaper-contours.webp), landscape,
  [grain](docs/assets/wallpaper-grain.webp), waves or patterns.
  In a small window, move through the same choices with **Style**.
- Tab to **Seed**. Enter a whole number from 0 through
  [4294967295](docs/assets/wallpaper-seed.webp). **Next seed** adds
  one, wrapping to zero. An [invalid seed](docs/assets/wallpaper-invalid.webp)
  keeps the last preview visible and disables saving the picture.
- Tab to the other settings. Click or use the arrows to move the main
  detail left, center or right with **Composition**. Increase **Contrast**
  for a stronger difference from the canvas or **Complexity** for more
  detail. Each has Low, Medium and High settings.

Choose **Add wallpaper** (Ctrl+Enter) to select the finished picture in
the draft. [The check follows the new picture](docs/assets/wallpaper-compact.webp).
Escape goes back without adding it. Ctrl+S in the editor saves the draft.

### Make a variation

Select a generated picture and choose **Edit wallpaper** (Ctrl+Shift+G)
to reopen its settings. For example, try **Waves** with seed 104729,
Left composition, Low contrast and High complexity.

![Waves with quiet blue and violet bands. The saved settings are visible and Update wallpaper is disabled until something changes.](docs/assets/wallpaper-waves.webp)

The wallpaper keeps its original colors when you edit the draft palette
or switch tones. If they differ, choose **Use draft colors** to try the
new palette on the same layout. **Use saved colors** switches back.

![A pattern made with the saved warm paper colors. Use draft colors is available.](docs/assets/wallpaper-saved-colors.webp)

![The same pattern in the dark draft colors. Use saved colors has keyboard focus.](docs/assets/wallpaper-draft-colors.webp)

**Update wallpaper** (Ctrl+Enter) replaces the selected picture.
**Add as new** keeps [both variations](docs/assets/wallpaper-variations.webp).
They count toward the same 16-picture limit as imported images.

The draft and personal theme keep the [settings and colors](../../docs/appearance/theme-spec.md#wallpaper-recipes)
needed to draw each picture again. With **Desktop preview**, the
wallpaper changes as you adjust the controls. After saving the draft,
use [Compare](#compare-drafts) to [try it again](docs/assets/wallpaper-desktop.webp).
A pinned photo stays in place until you choose **Follow theme wallpaper**.

## Edit colors

Choose **Edit colors** (Ctrl+E) and select a role. For example, **Hover**
shows the fill of a primary button under the pointer. Its source is
**Accent**. The working preview underlines the example and **Contrast**
lists the label and backgrounds to check.

![Hover follows Accent. The preview underlines Hover and the four measured pairs pass.](docs/assets/color-roles.webp)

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
To try a lighter or darker color, Tab to the [row of nine tones](docs/assets/color-tones.webp).
Use Left and Right to move, then Enter to choose.

### Sample a color

Choose the eyedropper beside the value. Click in the selected wallpaper
preview, or move the target with the arrow keys and press Enter.
Shift moves ten pixels at a time. Escape cancels. The coordinates refer
to the preview, with transparent pixels over the window background.
A draft without a picture offers its own palette. The eyedropper has
no access to other windows.

![The target on the sunset reads #db714c at column 204, row 110 of the wallpaper preview.](docs/assets/color-sample.webp)

### Links and companions

- **Linked** follows the design. Setting a value makes it **Custom** in
  this tone. **Relink** removes the custom choice.
- **Lock** holds a color in every tone. **Unlock** reveals the custom
  or linked color underneath. These locks belong to the draft.
- **Generate light** or **Generate dark** (Ctrl+L) makes a companion.
  Use Ctrl+L again to switch back. A companion takes its starting
  accent from the source and adapts custom colors to its own lightness.
  Local choices and locks win. [A locked accent](docs/assets/color-companion.webp)
  can pass in one tone and need attention in the other.
- A draft keeps one pair. Generating from a third tone replaces the
  link and keeps your custom colors. To put both tones in the library,
  save the draft in each tone and use **Save as new theme…** with
  different names.

In the color editor, Ctrl+Z undoes an edit. Ctrl+Shift+Z or Ctrl+Y
redoes it. The last 128 steps include values, links, locks, studies and
tone changes. Opening another design or replacing the study picture
starts a fresh history. The saved draft keeps the choices. Undo history
lasts only for the editing session.

### Read the preview

The example combines controls, selected rows, status labels, code and
[all 16 terminal colors](docs/assets/color-terminal.webp). A saved
theme also supplies the [syntax colors in Editor](docs/assets/color-syntax.webp)
when you apply it. The working example follows your display settings.
The swatches and measurements use your design.

**Contrast** checks 80 pairs. Each row shows the measured ratio first
and its target second. You see the selected role and every pair below
target. **Selection** sets the tint. The Files save picker also uses
it to underline the selected part of a filename. If that edge blends
into the tint, the display uses **Focus**.

An outline needs 3:1 contrast. Editor also uses **Focus** for the active
line number, which needs 4.5:1 on **Surface**. The desktop aims for
4.5:1 wherever it draws **Focus**, including selected rows. This is why
**Contrast adjusted** can appear even when all 80 pairs pass.

Use **Vision** to cycle through protanopia, [deuteranopia](docs/assets/color-vision.webp),
tritanopia and Original. These simulations illustrate possible changes
in contrast. They leave the design alone.

Return to **Original** to [review a warning](docs/assets/color-warning.webp).
When a correction is available, choose **Preview correction**. Compare
the old and proposed colors. The label beside each role shows whether
the result stays linked or takes a custom value. Check how many pairs
still need work. A correction keeps locks and preserves every passing
pair in this tone.
Choose **Use correction** ([**Use** in a small window](docs/assets/color-compact.webp))
to accept it in one undoable step, or Escape to cancel.

![The correction changes Keyword from #171717 to #7e7e7e. Both code backgrounds pass.](docs/assets/color-correction.webp)

Escape returns to the draft. Ctrl+S accepts a valid entry and saves the
draft. Finish sampling or reviewing a correction before saving.

## Compare drafts

Choose **Compare** beside the picture (Ctrl+Shift+C). **A** starts with
your work. For a saved draft with unsaved edits, **B** shows the
[revision you opened or last saved](docs/assets/compare-edits.webp).
Otherwise B prefers another suggestion from the same set, then another
draft, then a second tone of the same design. You can choose a newer
revision from the draft list.

![The same code in Breakwater and River. The underlined keyword changes from cyan to orange.](docs/assets/compare-code.webp)

Select **A** or **B** with the pointer, Left and Right, or the letter
keys. The check marks the selected side. Use the arrow beside a name
(Ctrl+B) to [choose a draft](docs/assets/compare-chooser.webp). Up,
Down, Home and End move through the list. Press Enter to choose or
Escape to go back. **Change tone** (Ctrl+L) cycles the selected side
through Dark, Light and Warm Paper without editing the draft.

The two sides scroll together through the same 17 [scenes](#review-scenes).
Use the wheel, Up and Down, Page Up and Page Down, Home or End.
In a narrow window you see one side at a time. Switch between them to
compare the same part of a scene. Changing sides keeps your place even
when one draft has unsaved edits.

![Dark and light versions of the same notification and Agent thread.](docs/assets/compare-scenes.webp)

Press N for the next color difference or P for the previous one.
The bracket keys also work. The view moves to an underlined example,
such as a keyword, a button state or [one terminal color](docs/assets/compare-terminal.webp).
The comparison checks all 36 roles, including colors that follow another
role. **Same colors** refers to the palette. Pictures can still differ.

The values beside the arrows come from the designs. The examples use
your fonts and [locked accent](docs/assets/warmer-locked.webp). They follow
[high contrast](docs/assets/compare-compact.webp) and Studio Mode.
In a small window, hover over the role for the scene
name and both hex values. The status label includes those details for
screen readers.

### Try a saved side

Choose **Try A on desktop** or **Try B on desktop** (Ctrl+T). The shell
and participating apps show the chosen tone for up to two minutes.
The desktop keeps a pinned photo and honors your personal locks.
An unsaved side stays in the simulator while Compare is open. Return
to the editor to see unsaved changes on the desktop. For artwork from
the Agent, choose **Keep draft** before trying it on the desktop.
In a narrow window the toolbar shows the next step in place of **Try**.

![A light draft on the desktop with Cancel desktop preview focused above the comparison.](docs/assets/compare-trial.webp)

Choose **Cancel desktop preview**, Ctrl+T or Escape to return to the
saved desktop. Closing the window, locking the screen or reaching the
[time limit](docs/assets/compare-ended.webp) also ends the preview.
Neither draft, desktop history nor saved application settings change.
Press Escape again to return to the editor with your edits and Undo
history intact.

If [the draft changed](docs/assets/compare-stale.webp), return to the
editor, refresh with Ctrl+R and review it again. You can compare drafts
without a running desktop. A live preview needs the CrowbarOS desktop.
To keep a design, choose its tone in the editor and [save](#save-and-reopen)
or [apply](#apply-a-draft) the draft.

## Apply a draft

Open a saved draft or suggestion and choose **Apply…** (Ctrl+Shift+A).
If you've edited it, save first. Review the name, fonts and wallpaper.
In a small window, scroll or press End to [read the last lines](docs/assets/warmer-review.webp).
Cancel has focus first. Escape returns to your draft.

![The confirmation for Rosewood keeps Inter, Space Mono, the locked accent and the pinned picture.](docs/assets/warmer-apply.webp)

**Apply draft** adds a personal theme and selects it in one desktop
change. Your fonts, icons, cursor and locks stay in place. A pinned
picture takes priority over the draft wallpaper. Studio Mode and high
contrast stay on if enabled. The display can adjust a locked accent for
readability while keeping the color you chose.

If the [desktop changed](docs/assets/warmer-stale.webp), choose **Apply…**
again to review the current settings. If the theme name is taken,
rename and save the draft first. To return to your earlier desktop,
use [Appearance history](../studio-settings/README.md#appearance-history).
The [new theme](docs/assets/warmer-applied.webp) stays in your library.

## Save and reopen

1. Enter an unused **Draft name** and choose **Save draft** (Ctrl+S).
   Theme Studio checks the pictures again and copies them into the private
   draft. Once it's saved you can move the originals.
2. Open **Drafts** (Ctrl+B). Use Up, Down, Home and End to browse. Click
   a draft or press Enter to [reopen it](docs/assets/draft-reopened.webp).
   The dot beside each draft shows its resulting accent. Ctrl+R refreshes
   the library.
3. To put a design in the theme library, choose **Save as new theme…**
   (Ctrl+Shift+S). Review the name and choose **Save theme**. The new
   design is selected in **Themes**. Choose **Apply** when you want it
   on the desktop. Editing the draft again leaves that copy alone.

If a [name is in use](docs/assets/draft-collision.webp), type a different
one and retry. A renamed draft keeps its original ID. If you type its
first name, the [message identifies the draft](docs/assets/draft-rename.webp)
that reserves it. You can [review the new theme](docs/assets/draft-created.webp)
before applying it.

If another window saves the draft, or the draft folder disappears or changes,
[**Edit a copy**](docs/assets/draft-conflict.webp) keeps your work under a
new name, including color locks, the companion and wallpapers removed
in the other window. You can [reopen either version](docs/assets/draft-copy.webp).
To use the other window's version, open it from **Drafts** and confirm
**Discard & open**.
If access to the draft is temporarily unavailable, restore access and
press Ctrl+R. If the saved design still matches the one you opened,
**Save draft** is available for your edits again.

If a picture has changed, choose it again before saving. Canceling the
picker or choosing an unreadable image leaves your work in place.

In a narrow window, use **Library** to browse themes and drafts. Escape
returns to the editor. F11 enters or leaves full screen. Tab and Shift+Tab
move through controls. Enter or Space activates a button. Shift+Page Up
and Shift+Page Down scroll the editor. Closing the window (Ctrl+Q) or
opening another design asks before discarding unsaved edits. **Keep
editing** and Escape return to the draft.

![The compact close prompt keeps both choices visible with large bold text.](docs/assets/draft-close.webp)

To remove a personal theme, select it in **Themes** and choose the trash
icon. The [confirmation](docs/assets/delete-theme.webp) names the replacement
for an active theme. Cancel has focus first. Removing the active design
reveals the installed theme with the same ID or falls back to Nullkeel
Dark. The separate draft stays in **Drafts**.

## Export a theme

Save the draft with Ctrl+S. Choose **Export…** (Ctrl+Shift+E) beside
**Save as new theme…**. Look for the [package icon](docs/assets/export-compact.webp)
in a narrow window. The copy includes Dark, Light and Warm Paper.
The mark **first** identifies the tone the theme will open with.

![The export form shows the three palettes, a public designer credit, the license and the optional switch for generated wallpapers.](docs/assets/export-options.webp)

1. Check the draft name and enter a [public credit](docs/assets/export-credit.webp).
   Both will be visible to anyone who gets the folder. Leave out paths,
   addresses and the characters `:`, `@` and `~`. If Studio selects the
   draft name, correct it, save the draft and choose **Export…** again.
2. Choose **CC BY 4.0** to let others share and adapt your work with
   credit, or [**CC0 1.0**](docs/assets/export-cc0.webp) to waive your
   rights where possible. Check that you have permission to share the
   design and artwork. Credits and notices for a copied collection
   palette travel with it.
3. Turn on **Include generated wallpapers** to share the editable
   wallpapers you made in this draft under the same terms. The switch
   starts off and appears only when there's work you can include.
   Imported photos and artwork copied from another theme stay private.
4. Select **Choose folder…**. In [Files](../files/README.md#picking-files),
   open the destination and type a [new folder name](docs/assets/export-picker.webp).
   **Save** returns the name to Studio for review. If Files offers
   **Replace**, choose **Go back** and use a different name. Studio
   always requires a new folder.

![The review lists One Light's palette credit and license file, previews the Geometry wallpaper and identifies two private pictures.](docs/assets/export-review.webp)

Read **Stays private** and check **First wallpaper**. If the selected
picture stays private, the first included wallpaper takes its place.
With [no included artwork](docs/assets/export-canvas.webp), the desktop
uses the canvas color. Use Page Down or the wheel to inspect a
[long list](docs/assets/export-list.webp). **Edit options** or Escape
returns to the form without writing. Escape again returns to the draft.

Choose **Export** to write the folder. With the keyboard, press Tab
from **Edit options** and then Enter. Studio [checks the result](docs/assets/export-done.webp)
in an empty catalog. If the [draft changed](docs/assets/export-stale.webp),
reopen it from **Drafts** and review it again. If [the name is taken](docs/assets/export-taken.webp),
choose another one.

Keep the folder together when you share it. It contains an editable
[`theme.json`](../../docs/appearance/theme-spec.md#portable-folders)
and any listed wallpapers and license notices. Export leaves the
draft, installed themes and desktop alone. Nothing is uploaded.
To export a local bundle with its parents, use
[`crowbar theme export`](../../libs/crowbar-actions/README.md#export-a-theme).

## Pictures and contrast

PNG, JPEG, WebP, GIF (first frame), BMP, and TIFF are supported. Decoding rejects
links, special files, files over 64 MiB and images over 40 megapixels. Wallpapers are
normalized to at most 4,194,304 pixels. Transparent pixels do not vote for
colors. Extraction uses deterministic, alpha-weighted dominant colors. Text,
muted text, and accent/status foregrounds reach 4.5:1 on the generated
surfaces, and focus/lines reach 3:1. Existing named palettes keep their colors.

The desktop preview applies the current Studio Mode and high contrast
settings. **Contrast adjusted** means a label or edge needed a readability
repair. The swatches keep the design's colors. Changing a switch in
Studio Settings updates the preview without editing your draft. **Review
scenes** measures the original palette even while an access preference
changes the controls around it.

![The desktop preview follows high contrast while the color studies keep their original swatches.](docs/assets/contrast-preview.webp)

Bundles live in `/usr/share/crowbaros/themes/` or
`$XDG_CONFIG_HOME/crowbaros/themes/<slug>/` (default `~/.config`). Applying
commits the palette, background and bounded wallpaper pixels as one
[saved revision](../../libs/crowbar-theme/README.md#saved-revisions). The
store then writes colors for Foot, Ghostty and GTK, along with GTK 3's
dark preference. Existing Foot and GTK entry configurations are
preserved. New ones include the generated theme files. Apps with existing
custom configurations can include `foot/theme.ini` or import `colors.css`.
If an app needs attention, the window and the command report the saved
choice and name the app. Run [`crowbar appearance sync`](../../libs/crowbar-actions/README.md#retrying-application-settings)
to repair settings without repeating the edit.

[Draft commands](../../libs/crowbar-actions/README.md#editable-theme-drafts)
use the same pictures, recipes and private revisions as the editor. Drafts
live under `$XDG_CONFIG_HOME/crowbaros/theme-drafts/`. Keep this folder
private. It contains copies of the original pictures, including any
metadata. Drafts are separate from the installed themes and desktop history.

Saving a personal theme and deleting one use the same
[appearance lock](../../libs/crowbar-actions/README.md#concurrent-edits)
as other catalog writers. The saved theme uses the selected picture first,
followed by the others in their existing order. If the design, a wallpaper
or the effect of deleting the theme changes during confirmation, review
it again.

## Open a picture

```sh
crowbaros-theme-studio --open "$HOME/Pictures/morning.png"
```

The desktop entry accepts one local file. An ordinary launch opens the
start screen. Opening a picture creates an unsaved draft in a new window.

## Review scenes

Choose **Review scenes** in the toolbar. **Previous theme** and **Next theme**
or Left and Right cycle through the embedded palettes and Studio Mode. After
extracting colors the review opens on **Current draft**, which supplies its
palette and tone. The name, image and paths stay out of the review. Page
Up, Page Down, Home and End move through the samples. Escape or **Back to
editor** returns to the draft. Browsing never saves or applies a theme.

High contrast uses each sample’s light or dark tone. With Studio Mode
also on, all samples stay dark with neutral accents. The contrast report
always measures the original colors.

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

The notification samples use 90% opacity over white and black. Full effects
show the midpoint between the surface and elevated colors. Reduced motion
shows the end immediately. Missing blur makes the surface opaque. Reduced
effects do both. High contrast uses opaque black and white. An outline keeps
each card visible against a matching backdrop. These are static
reference cases for review. They do not exercise compositor rendering,
change accessibility preferences or draw a trusted ask.

A successful command means the report was produced. The
[expected output](tests/fixtures/review.txt) records all 836 passing pairs
for ten embedded choices and Studio Mode. The [collection tests](../../docs/appearance/collection.md#readability)
cover the 38 installed v2 variants. Human review remains open.

### Requested captures

Follow the [checks policy](../../AGENTS.md#checks) and [lab guide](../../lab/void/README.md).
Capture only when asked. Use a clean lab account, the bundled fonts and a
fresh Theme Studio window with no draft. Record the tested revision, its
`main` base, the output scale and the actual client size. Use these targets
for each embedded palette and Studio Mode.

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

`--extract` creates a personal theme without applying it. To save an editable
draft instead, use `crowbar theme create`. Every command returns nonzero on failure.
A build with `--no-default-features` supports the same commands without GPUI.
Image decoding and persistence run as the person. The shell receives bounded
pixels and palette metadata through Base's launcher service and never opens
a personal background path.
