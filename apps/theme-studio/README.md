# Theme Studio

One list holds every theme: the ones CrowbarOS ships, the ones you install
and the ones you make. Click a theme to open it, change it in place and
watch a live preview beside your edits. **Save** keeps the theme. **Apply**
saves it and shows it on the desktop. Until then the desktop stays as it is.

![Nord open between the list of themes and the live preview](docs/assets/editor.webp)

A window of about 880px shows the library, the editor and the preview side
by side, and a wider one gives them more room. Below that the library folds
behind the list button, and below about 620px the preview moves to a tab.
Every part works down to 213 × 133px. In a window under 300px high, the menu
beside the preview's tabs holds what stands below the preview otherwise. In
an even lower window than 133px, press F11 for the full screen.

## Open a theme

Theme Studio opens on the theme your desktop shows. Search the library, or
choose **All**, **Dark** or **Light**. A check marks the theme on the
desktop, a dot marks unsaved changes and a pencil marks a shipped or
installed theme you have edited.

Opening another theme never asks and never loses work. Your unsaved edits
wait, and they are there when you open that theme again. Only closing the
window asks, and it names every theme that still has something to save.

- Ctrl+B shows or hides the library and Ctrl+F searches it. In the list, use
  Up, Down, Home and End, and press Enter to open a theme.
- The list follows changes made elsewhere. Ctrl+R reads it again.
- If something else changes or deletes the open theme, Theme Studio shows
  the new version or the theme on your desktop. If you have unsaved edits,
  or undid some that Redo can bring back, it keeps them and offers **Edit a
  copy** and **Discard edits**.
- Restore a theme that was deleted while you had edits of it, and they are
  there. If you save a new theme under its name instead, the edits become a
  new theme called a copy.
- A theme with a damaged picture stays in the list. Open it to see which
  file to repair, or to delete the theme or reset it.

## Start a theme

**New theme** offers four ways to start. Each leaves the theme you had open
as it was.

- **From image…** (Ctrl+O) takes a palette from a picture, which becomes the
  first wallpaper. You can also choose **Create theme…** (Ctrl+Shift+P) for a
  picture in [Files](../files/README.md).
- **Generate with Agent…** [makes a picture](#agent-artwork) and starts from it.
- **Import…** (Ctrl+P) opens [someone else's theme](#import).
- **Blank** (Ctrl+N) starts from a plain palette.

The menu at the right end of the bar has **Duplicate** (Ctrl+D) and **Create
light counterpart**, or a dark one for a light theme. Both start a new theme
from what you see, with its colors, wallpapers and credits.

## Edit

Undo (Ctrl+Z) and Redo (Ctrl+Shift+Z) cover everything you do to the open
theme: its name, wallpapers, palette and colors. They reach past a save, up
to 128 steps. **Revert** goes back to what is saved and can be undone too.
A new theme has **Discard** in its place.

### Wallpapers

A theme holds up to 16 pictures. The selected one shows in the preview and
on the desktop when you apply the theme, unless you pinned a wallpaper. A
theme opens with the one selected that the desktop has with it, or its first.
Choose another and **Save** puts it first in the theme.

Any wallpaper goes with any theme, so your desktop may have one that is not in
the theme: a solid color, a gradient, a picture of another theme or your own.
If it would stay when you apply the theme, no wallpaper here is selected. The
preview shows yours and a line below the pictures names it. Choose one of the
theme's to show it instead. A copy or a counterpart starts with the wallpaper
of its original selected. It too leaves a solid color or a gradient alone until
you choose a picture in it. The same goes for an imported theme, and for
wallpapers that you [download later](#browse-the-omarchy-marketplace): one of
them is selected only if the theme had none and your desktop has nothing that
would stay.

- **Add** offers a picture from this computer (Ctrl+Shift+O), every other
  wallpaper on this computer, your own images included (Ctrl+Shift+W), or one
  [made by the Agent](#agent-artwork) (Ctrl+Shift+I). You can also drop
  pictures on the window. None of these changes your colors. If one of
  several pictures cannot be used, a message names it and none are added.
- **Use its colors** takes a new palette from the selected wallpaper.
- **Remove**, or Delete on a selected picture, takes it out of the theme and
  selects the one the desktop has, if that is still there.

### Palette

**Tone** makes the theme dark or light (Ctrl+L). **Mood** builds a whole
palette around the accent: **Natural**, **Muted**, **Vivid** or
**Monochrome** (Ctrl+1 to Ctrl+4). A finished theme starts without a mood,
because it has its own palette.

**Accent** offers up to eight colors from the theme or its picture. Each dot
shows the accent it gives in this tone and mood. **+** opens the
[color picker](#edit-colors).

A tone, a mood, an accent and **Use its colors** each build the whole palette
anew, so that everything in it fits and can be read. Colors you set by hand
and repairs go too, and Undo brings all of it back. To change the accent and
keep the rest, open **Accent** under [Accent and focus](#edit-colors).

### Edit colors

![Keyword open in the editor beside code and a terminal in Nord's colors](docs/assets/color.webp)

The 36 colors stand in six groups: Surfaces, Text, Accent and focus, Status,
Terminal and Syntax. Choose one and its picker opens right below it. The
preview moves to a scene that uses the color, unless the one on show does.

- Drag in the plane for lightness and vividness and along the strip for hue.
  The plane is as wide as the hue can get vivid. The line separates colors
  that meet every contrast target from those that do not. The dimmed area
  holds colors the display cannot show.
- Type a value as HEX, RGB, HSL or OKLCH (Ctrl+1 to Ctrl+4 while the picker
  is open). It shows as you type.
- Take one of nine shades, or [sample the wallpaper](#sample-a-color).

Ctrl+E goes to the colors. The arrow keys move among them and Enter opens
one. In the picker, the arrows move the target and Shift moves it faster.
Escape puts a drag back, then closes the picker.

Some colors follow another. **Follows Accent** says so. Set such a color by
hand and it stays as you set it. **Follow Accent** lets it change with the
accent again.

### Sample a color

The eyedropper shows the selected wallpaper in the preview's place. Click a
color, or move the target with the arrow keys and press Enter. Shift moves
ten pixels at a time and Escape cancels. A theme without a wallpaper offers
its own palette. If Undo brings back another wallpaper, the eyedropper shows
that one. It cannot see other windows.

## Preview

The preview draws your theme with your own fonts, text size, icons and
desktop style. It fits, dims and tints the wallpaper as you set in
[Wallpapers](../studio-settings/README.md#wallpapers). **Desktop** shows windows over the wallpaper, **Code and
terminal** the syntax and terminal colors, and **Controls and Agent**
buttons, switches, states and a thread.

- When two colors are too close to read, a notice over the preview names the
  worst pair and its contrast. The preview keeps showing your own colors. The
  desktop shifts unreadable ones, or uses Nullkeel if your surfaces leave no
  color that can be read on all of them, and the notice then says so.
- **Repair** changes only the colors it has to and is one step to undo. A
  surface keeps its hue.
- **Color vision** shows the preview as a person with protanopia,
  deuteranopia or tritanopia may see it. Your colors do not change.
- **Preview on desktop** shows the theme on your whole desktop while you
  work. It ends when you switch it off, save another desktop, lock the screen
  or leave it for two minutes. The switch goes off by itself when the desktop
  shows no preview. A pinned wallpaper stays in place.

## Save and apply

**Save** (Ctrl+S) appears once there is something to save. It checks the
pictures again and copies them into the library, so you can move the
originals. If a picture changed since you added it, add it again. Editing a
shipped or installed theme keeps your version beside the original.

**Apply** (Ctrl+Shift+A) saves your edits and shows the theme in one desktop
change. It reads **Applied** while applying would change nothing: the theme is
saved, and the desktop has these colors and the selected wallpaper, or one
that stays. A wallpaper you chose waits for **Apply**, saved or not,
also if the theme changes somewhere else meanwhile. If you choose one in
[Studio Settings](../studio-settings/README.md) instead, Theme Studio leaves
it on the desktop and selects it. Undo and Revert of other edits keep it, and
a wallpaper that they bring back is chosen only if it was before.
Your fonts, icons, cursor and a pinned wallpaper stay. To go back, use Undo in
[Studio Settings](../studio-settings/README.md) or run
`crowbar appearance undo`. If the desktop refuses, the theme is still saved
and the message says why.

A name belongs to one theme, including a
[hidden](#delete-reset-and-restore) one. Renaming a theme keeps its ID.

## Delete, reset and restore

These are in the menu at the right end of the bar. Each asks first, with
**Cancel** in focus.

- **Reset to original…** removes your edits of a shipped or installed theme,
  including wallpapers you added. The desktop stays as it is until you
  apply the theme.
- **Delete…** removes a theme you made for good. A shipped or installed
  theme loses your edits and moves to **Hidden themes**. If the desktop
  shows the deleted theme, it changes to Nullkeel in the same tone, or to
  another theme of that tone if you delete Nullkeel itself. The question
  names it.
- **Hidden themes**, below the list, holds the shipped and installed themes
  you deleted. Choose one to bring it back.

## Import

Choose **Import** (Ctrl+P), then where the theme comes from.

| Tab | Takes | The theme |
| --- | --- | --- |
| **File** | A file on this computer | Opens as a new one. Nothing is saved until you choose **Save** |
| **Link** | A page of the Omarchy Marketplace, the name of a theme there or a GitHub repository | Goes into your library and opens |
| **Marketplace** | A click on one of the community's Omarchy themes | Goes into your library and opens |

**What was imported** lists the source and credits, the roles Theme Studio had
to infer and what it left out. Your desktop and the original files stay as they
are until you choose **Apply**. If the theme's colors are hard to read, the
[preview](#preview) says so and offers **Repair**.

A file or link that cannot be read leaves your work open and says what is wrong.
Check that you have permission before you share imported colors.

### Browse the Omarchy Marketplace

![The marketplace, with a card for each theme](docs/assets/marketplace.webp)

**Marketplace** shows the themes of [themes.omarchy.org](https://themes.omarchy.org),
featured ones first, then the ones with the most stars. Search by name, author
or tag (Ctrl+F), or choose **All**, **Dark** or **Light**. A card is drawn from
the theme's own colors until its picture is there. The arrow keys, Page Up, Page
Down, Home and End move among the cards. Escape clears the search, then leaves.

Click a card or press Enter to import it. The bar below shows how much has come,
and **Cancel** or Escape stops it and leaves nothing behind. If the theme was in
your library by then, Theme Studio says so and it stays there. A check marks a
theme that is in your library already, and clicking that one opens it. If you
have another theme of the same name, the new one gets a number.

- The theme comes at the version the marketplace has checked by now, which may be
  newer than the list on your screen. If it comes from another repository than
  the card says, nothing is imported. Theme Studio reads the list again and shows
  you the theme as it is now.
- Up to 16 wallpapers come along. If they take more than 25 MB together, only
  the colors come at first. **Download** under [Wallpapers](#wallpapers) gets
  the pictures, while you keep working. The offer stays with the theme, also
  after you close the window, until you save the theme with one of these
  wallpapers, downloaded or added by hand, or delete it.
- Video wallpapers are left out, and so are links, damaged pictures and ones that
  are too large. **What was imported** counts them.
- The credits name the repository, the version, the license and the author. They
  say **See LICENSE** or name another place if the license is no short name, and
  **No license** if there is none. [Export](#export-a-theme) says so too.

If the list cannot be renewed, the one from before stays, with its age and the
reason. **Try again** is there when that can help.

When you come back to **Import**, the tab, your search and your place are as you
left them.

#### What leaves this computer

Nothing does until you open **Marketplace**, import a link or run
`crowbar theme marketplace`. Then these are
asked, over HTTPS, without a cookie, an account or anything that names you or
this computer. Each sees your network's address, as any website does.

| Who | When | What for |
| --- | --- | --- |
| `cdn.themes.omarchy.org` | You open **Marketplace** or run `crowbar theme marketplace`, at most once an hour | The list of themes, or whether it changed |
| `cdn.themes.omarchy.org` | A card comes into view | Its picture, once. If the site is away it is asked again now and then while you look at the card |
| `cdn.themes.omarchy.org` | You choose **Try again**, or a card is no longer what the marketplace has | The list |
| `cdn.themes.omarchy.org` | You import a theme by a name that is not its address there | The list, at most once an hour |
| `cdn.themes.omarchy.org` | You import a theme from its card, page or name | Where it is kept, the version that was checked and its license |
| `api.github.com`, `raw.githubusercontent.com` | You import any theme that is not a file | The colors, the license and the wallpapers. GitHub is told that CrowbarOS asks |

CrowbarOS does not count or report what you look at or import. The list and up
to 64 MiB of pictures stay in `~/.cache/crowbaros/omarchy-marketplace`, so the
tab opens at once and also works offline. It then says how old the list is. You
can delete that folder at any time. Themes then no longer offer the wallpapers
that stayed on GitHub.

### Import a Base16 scheme

Choose one local `.yaml` or `.yml` file with all sixteen entries from
`base00` through `base0F`, for example `base0D: "88baf3"` or
`base0D: "#88baf3"`. The [color mapping](../../docs/appearance/theme-spec.md#base16-import)
says which role each entry becomes.

### Import a Base24 scheme

Choose one local `.yaml` or `.yml` file with every entry from `base00`
through `base17`. Try
[Blue Lagoon](../../libs/crowbar-actions/src/appearance/library/tests/base24/lagoon.yaml)
to see how its six bright terminal colors differ from the regular ones. The
[mapping](../../docs/appearance/theme-spec.md#base24-import) lists them all.

### Import a Ghostty theme

Choose a `.ghostty` or `.conf` file or a theme without a filename extension.
For another filename, such as `Theme 2.0`, use the
[command](../../libs/crowbar-actions/README.md#import-local-colors) with
`--import ghostty`. Try
[Harbor Light](../../libs/crowbar-actions/src/appearance/library/tests/ghostty/harbor.ghostty)
for all sixteen terminal colors. Ghostty itself is left alone.

If a color is missing or an index is wrong, check `background`, `foreground`
and each [`palette` entry](../../docs/appearance/theme-spec.md#ghostty-import).
Use each index from 0 to 255 at most once. For example,
`palette = 12=#97c5ff` and `palette = 0x0c=#97c5ff` set the same slot.

### Import an Omarchy theme

- For a local theme, choose its `colors.toml`. Theme Studio also takes up to
  16 pictures from the `backgrounds` folder beside it.
- For a link, choose **Link** and paste the theme's page, such as
  `themes.omarchy.org/themes/coffee-day`, or a public repository, such as
  `https://github.com/OWNER/REPO`. Add `/tree/REF` for a branch, tag or
  commit. For a marketplace theme its name is enough, as its card or its address
  has it. If several share a name, Theme Studio lists the ones to choose from.
  The search field of **Marketplace** takes a link too.

A marketplace theme comes at the version the marketplace has checked, even if
its author has changed it since. A repository comes as it is now.

Scripts and app settings in the theme are never read. The
[format checks](../../docs/appearance/theme-spec.md#omarchy-import) say what
is accepted. A theme without pictures can get
[one of its own](#agent-artwork). You can also ask the Agent to try a theme.

## Install a theme

A theme folder has a `theme.json`, such as one from
[Export](#export-a-theme). Choose it under **Import**, **File**.

1. Check the name, version, wallpapers, readability warnings, theme IDs and
   SHA-256. If an ID is taken, Theme Studio offers another so you can keep
   both.
2. **Cancel** has focus. Tab and Enter confirm. If the files change in the
   meantime, review the folder again.
3. The new theme opens. Choose **Apply** to see it on the desktop.

For tar and tar.gz archives, or a GitHub release pinned to a commit
and digest, use [the command](../../libs/crowbar-actions/README.md#install-a-theme).

## Review theme updates

For an installed theme, the menu at the right end of the bar has
**Versions…** (Ctrl+U). An update covers the whole family under its
installed ID.

1. Choose **Choose update…** and open the new folder's `theme.json`. Compare
   the versions, authors, sources and color samples, and read what is
   missing, in conflict or changed.
2. Choose **Accept update** to keep the new release, or **Back** to leave the
   library alone. If the files or your settings change, review again.
3. Your own edits of a theme stay on top of the update. Choose **Apply** to
   change the desktop.

**Pin this version…** holds the current release, and you can still compare
while it is pinned. **Roll back…** returns to the previous one without its
source folder. Each asks before it does anything.

For archives and downloaded releases, use
[the command](../../libs/crowbar-actions/README.md#review-theme-updates).

## Agent artwork

**Generate with Agent…** under **New theme** or **Add** makes a wallpaper with
a Model. Opening it checks which one, and sends no words or pictures. If no
Model can make pictures, it says what to change in Lever Settings.

Describe the wallpaper, for example “A sunset over a quiet bay”. You can add
one reference picture. Theme Studio names the Provider or Harness and the
Model before you choose **Generate**. Only your words and that picture go
there. **Cancel** or Escape stops the request and adds nothing. After an
error, your words stay for another try. If the destination changes, check the
new one before you generate again.

Under **Add**, the picture joins the open theme and its colors stay. Under
**New theme**, it starts a theme with its own colors. Nothing is saved until
you choose **Save**. You can also
[ask the Agent](../../libs/crowbar-actions/README.md#agent-artwork) for a
picture. It saves the result as a new theme in the list. For a wallpaper
without a new theme, use
[Wallpapers in Studio Settings](../studio-settings/README.md#wallpapers).

## Export a theme

Save the theme, then choose **Export…** (Ctrl+Shift+E) from the menu at the
right end of the bar.

1. Enter a public credit. It and the theme's name will be visible to anyone
   who gets the folder. Leave out paths, addresses and the characters `:`,
   `@` and `~`.
2. Choose **CC BY 4.0** to let others share and change your work with
   credit, or **CC0 1.0** to waive your rights where possible. Credits and
   notices for a copied palette travel with it.
3. Select **Choose folder…**. In [Files](../files/README.md#picking-files),
   type a new folder name. Nothing is written yet.
4. Check the folder, credit and license, and read **Stays private**.
   Wallpapers are never exported, so the shared theme uses its canvas color.
   Choose **Export** to write the folder, or **Back** to change something.

Keep the folder together when you share it. It contains an editable
[`theme.json`](../../docs/appearance/theme-spec.md#portable-folders)
and any license notices. Export leaves the library and desktop alone.
Nothing is uploaded. To export a local bundle with its parents, use
[`crowbar theme export`](../../libs/crowbar-actions/README.md#export-a-theme).

## Pictures and contrast

PNG, JPEG, WebP, GIF (first frame), BMP, and TIFF are supported. Decoding rejects
links, special files, files over 64 MiB and images over 40 megapixels. Wallpapers are
normalized to at most 4,194,304 pixels. Transparent pixels do not vote for
colors. Extraction is deterministic. It ranks each hue once, by how vivid it
is and how much of the picture it covers, and puts grays last. Text,
muted text, and accent/status foregrounds reach 4.5:1 on the generated
surfaces, and focus/lines reach 3:1. Existing named palettes keep their colors.

The desktop repairs a label or edge that would be hard to read. The editor
and its preview keep the theme's own colors and [say so](#preview).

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
use the same library and pictures as the editor.

## Open from another program

```sh
crowbaros-theme-studio --open crowbar-theme-studio://nord
crowbaros-theme-studio --open "$HOME/Pictures/morning.png"
```

`--open` takes one theme in the library by its link, or one local picture by
its absolute path or `file://` address. A theme opens for editing. A picture
starts an unsaved theme. The desktop entry passes either one, and an ordinary
launch opens the theme on the desktop. If what it names is gone or cannot be
read, the window says so and opens that theme too. Each launch has its own
window.

## Review scenes

`--review-themes` measures the embedded palettes over 17
[fixed scenes](../../libs/crowbar-theme/src/review/scenes.rs) of apps and
shell surfaces. It is a check for releases and opens no window. Use the
[live preview](#preview) to look at one theme.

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
Capture only when asked. Use a clean lab account and the bundled fonts.
Record the tested revision, its `main` base, the output scale and the actual
client size. Open each embedded theme at these sizes.

| Layout | Client size in logical pixels | Output scale | Inspect |
| --- | --- | --- | --- |
| Narrow | 560 × 660 | 1× | The library and the preview fold away, names shorten and Apply stays in reach |
| High DPI | 1000 × 700 | 2× | Text, focus outlines, swatches and the picker's plane are sharp |
| Ultrawide | 2560 × 1080 | 1× | All three regions show, the colors stand in two columns and each scene fills the preview |

1. Open a theme and capture each of the three preview scenes. Open a color in
   Terminal and one in Surfaces to see the picker in both columns.
2. Use Tab and the arrow keys to check that focus is visible and separate
   from the selection.
3. Look for clipping, unreadable labels and missing focus. Keep the images and
   the report in a new dated record. Separate measured findings from what you
   saw, and list what you skipped. Leave earlier evidence intact.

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
