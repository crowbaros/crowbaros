# Studio Settings

Studio Settings is a native Rust and GPUI app. The
[Appearance page](#appearance) previews the installed catalog and personal
designs. Preview, Undo and Save are separate steps. The window warns
before closing with unsaved changes.

## Build and run on Void

Use the dependencies and compositor command in the
[Void development guide](../../docs/development/local-vms.md). Settings builds
with the shell's copy of GPUI, `gpui-pre` 0.3.15 with our patches
([patches](../../third_party/gpui/patches/README.md)), and needs Rust 1.100. From this directory:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --release --locked
../../target/release/crowbaros-studio-settings --version
```

To check Appearance from the repository root, run
`lab/void/desktop_check.py --only appearance`. Compare the
[six captures](../../lab/void/README.md#review-an-appearance-change)
for preview, Save, Undo and relaunch.

On Base, the person opens Settings from the shell's launcher, and Base's
launcher service starts it as the person's account. The
[desktop check](../../lab/void/README.md#the-desktop-check) does the same on a
copy of Base's image. For a same-user rendering experiment, run it in a
development Wayland session. It has also rendered on
[real hardware](../../docs/research/fulcrum-rtx-5060-2026-11-20.md).

Use `--page displays` or `crowbar-studio-settings://displays` to open
Displays directly. A second invocation focuses the person's existing
window. With no page it leaves the current page in view. A page request
leaves unsaved work and unconfirmed display changes in place. When an
Appearance draft blocks a request, the footer explains how to continue
and focus moves to **Save changes** when available.

## Fjord idle art

Under **Power**, **Start Fjord when idle** plays the silent screensaver
after two minutes without input. Fresh homes have it on with **Automatic**
playback. Press Super, search for **Start Screensaver** and press Enter to
play it once, even with the timer off.

A key dismisses the picture. With **Wake on mouse** on, moving the pointer,
clicking, scrolling or using a touchpad gesture also dismisses it. Turn it
off to use only the keyboard. Neither the wake key nor ignored mouse input
reaches the app underneath. Set **Screen lock** separately to require a
password when you return. Lock and suspend take priority.

These controls need a [verified player and offline pack](../../base/README.md#murmuration-idle-art).
On an image without Fjord, **Use Fjord when available** lets you turn
off a saved automatic start.

Choose **Automatic** to use Eco on a discharging system battery and Balanced
otherwise. Eco caps playback at 30 fps and Balanced at 60 fps. **Fixed
camera** holds the view still. **Gentle motion** reduces movement, **Dim
scene** lowers brightness and **Natural flight** omits spectacles. Manual
and timed visits use the same choices. Turning off automatic starts keeps
those choices for manual playback. The page follows changes made with
`crowbar idle-art` or by the Agent. Studio and the launcher share
`~/.config/murmuration/idle.json` even when a terminal sets
`XDG_CONFIG_HOME`. If another save arrives first, review the updated
choices before trying again.

## Small windows

If only one row fits, choose **Expand** or **Full screen** to use the
whole display. **F11** switches in and out of full screen. Choose
**Exit** or **Exit full screen** to return to the window.

When the sidebar is hidden, click the page name or press **Ctrl+L** to
open the page list. Use the arrow keys, Home or End to find a page,
then press Enter. **Back** or Escape returns to the current page.

![The page list with Appearance selected in One Dark](docs/assets/compact-pages.webp)

In Appearance, the page scrolls between the page name and the draft
actions. **Desktop preview** means you’re trying the draft on the
desktop. **Settings preview** means only Settings shows the draft.
When space is tight, look for **Live** or **Local** by the page name.

**Error details** opens the full message. For a conflict over a style,
accent, font, icon or cursor, compare **Saved** and **Draft** here.
Go back to keep editing or choose **Reload saved** to discard the draft.
If you close Settings with unsaved changes, Escape keeps the draft open.
**Discard** closes the window without saving.

![Nullkeel Light selected in a local Settings preview at 300%](docs/assets/compact-preview.webp)

## Appearance

The desktop preview shows your wallpaper behind two sample windows, the
bar and the dock. It uses the draft's palette and style. The heading names
the design. **Active** marks the saved desktop. After an edit, **Preview**
and the name of the saved choice appear together. **Undo** and **Save
changes** appear at the foot of the window. An outer ring marks
keyboard focus. The check mark stays with the selected card as you Tab.

**Super+Shift+A** opens Appearance. From the shell's
[Quick Theme Switcher](../shell/README.md#quick-theme-switcher), choose
**Customize** to bring a live preview here. Settings checks the saved
revision, design and artwork before accepting the choice as an unsaved
draft. **Desktop preview** means the desktop is trying the same choice.
The switcher preview keeps its original deadline. You can also start
directly in Settings.

Try a theme, edit an accent, change the font or adjust the bar. The
shell and participating apps show the draft as you work. Editor also
previews its own selection in **Apps**. Files for other programs stay
untouched until Save. Studio Mode keeps the window neutral. If the
desktop is unavailable or the preview ends, **Settings preview** means
the draft is visible only in Settings. It stays available for editing.
Only one app can preview the desktop at a time. A preview lasts up to
two minutes from the last edit. Undo, closing the editor or locking
the screen releases it. Leaving Appearance keeps your draft in Settings
and releases the desktop for other apps. A picture that finishes loading
after you leave stays in the draft. When you return, the next edit
starts a new preview. If another app saves a change, the new desktop
stays visible until you make another edit. After desktop recovery, undo
or reload the old draft before starting a new preview.

Nullkeel Dark, Nullkeel Light and Warm Paper come first. The gallery
also shows the rest of the [offline collection](../../docs/appearance/collection.md#offline-installation)
and designs you make in Theme Studio. A star marks favorites from Quick
Themes. Settings reads them when the window opens and when you return
to it. Search by name, catalog ID, variant,
tone or source. For example, try `personal dark` or `mocha`. Enter tries
the first match. With an empty search, Enter returns to the current
choice. **Clear search** reveals your choice again, even after
a search with no results. Filtering leaves your draft alone.

Scroll by row, drag the theme scrollbar, or click above or below its
thumb. The gallery fits one to three rows to the window. In a narrow
window, use the arrows beside search to browse themes. A small sample
sits beside each name. Use the arrows beside the wallpapers to see more
pictures. Page Up and Page Down work on both sets of tiles. In a short
window the wheel scrolls the page first. These gestures leave the draft
alone.

Choose a theme to try its colors and wallpaper together. You see the
picture last saved for that design, or its first picture. Choose a
wallpaper to remember it for that design when you save. Studio Mode covers the
colors and pictures with a neutral preview. The names and selection
marks stay visible. Turn it off to see the underlying choice again.

**Choose image…** previews a personal picture across themes.
**Replace…** tries another picture. **Unpin** reveals the theme wallpaper.
While pinned, you can browse wallpaper cards without changing the photo.
**Save changes** keeps a private copy of the chosen pixels together with
the rest of the draft. You can move the original file after choosing it.
**Undo** restores the saved picture and pin. An unreadable file leaves the
draft intact.

**Customize** shows the theme variant and source, the wallpaper choice,
the personal accent and links to [Style](#desktop-style-and-density),
[Typography](#typography), [Icons & cursors](#icons) and [Apps](#application-colors).
The accessible label for **Variant** includes the theme ID. Press
**Ctrl+I** to open the details and focus **Customize**. While focus is
in the panel, **Shift+Page Down** and **Shift+Page Up** scroll the text
without changing the draft. When a page moves, the focus ring surrounds
the panel. Tab continues to **Reset theme**.

**Reset theme** clears the selected design's local accent, fonts,
icons and cursor, then tries its first wallpaper. It keeps locks, a pinned picture,
the desktop style, Studio Mode, high contrast and reduced motion,
including unsaved changes. Undo can still return you to the saved desktop.

**Theme Studio** opens the [editor](../theme-studio/README.md) in a
separate window. The draft stays in Settings, even if the launch fails.
When the editor opens, Settings releases the desktop for its previews.
A picture still loading in Settings stays local until your next edit
there. The gallery picks up designs you save in the editor.

**Save changes** applies the draft to the desktop and keeps it across a
reboot. **Undo** drops the preview and returns to the latest saved
choice. To reverse a change you already saved, use
[`crowbar theme undo`](../../libs/crowbar-actions/README.md#history-and-undo).
Changing only an access switch keeps the latest saved theme and background,
including changes made in another app. The desktop check covers Save,
Undo and the theme kept across a reboot.

Opening Settings and choosing **Reload saved** read the saved appearance
and catalog in the background. You can leave the page or close the window
as the controls load. A single worker decodes the desktop picture and
up to fifteen theme and three wallpaper thumbnails at up to 384 × 216 pixels each. Saved
artwork comes from its committed pixels, even if the catalog file changes.
A missing preview leaves the name available. If a
catalog file changes after its thumbnail loads, choose the picture again
before saving. The three built-in wallpaper choices on the presets use
the shell's own artwork. Choosing the same theme again keeps the pending
wallpaper. An error keeps the draft open. **Reload saved** discards the
draft after a successful read.

### High contrast and reduced motion

Turn on **High contrast** to preview stronger colors, opaque panels and
distinct keyboard focus. With **Desktop preview**, ordinary window
frames follow the draft too. In a Settings-only preview, the frame keeps
saved high contrast while you try turning it off. Save to keep the
choice across themes. Undo drops the preview. The theme, personal
accent, locks and style remain available underneath the switch.

![High contrast has focus. Checks mark the selected theme and wallpaper.](docs/assets/contrast.webp)

A private palette can make its own labels disappear. **Contrast adjusted**
means the desktop repaired the ink or chose readable colors for the same
tone. In a compact preview look for **Safer colors** beside Undo and Save.
**Local** means a Settings preview. **Live** means a desktop preview.
Theme Studio still shows the original swatches.

**Reduced motion preference** starts on. Either switch skips the
[wallpaper fade](../shell/README.md#wallpaper-transitions). Turn both off
and save to allow it. Switching high contrast on or off leaves the
reduced motion setting alone. [Desktop recovery](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
keeps both preferences.

[High contrast at 300%](docs/assets/contrast-compact.webp) ·
[Safer colors with large bold text](docs/assets/safer-colors.webp)

### Desktop style and density

Choose **Customize → Style…** or press **Ctrl+Shift+I**. Try Crowbar,
Minimal, Glass, Sharp, Soft or Classic. Choose Compact, Comfortable or
Spacious density to set the spacing and sizes. You can change the
palette without giving up these choices.

![Saved Glass style with Minimal effects in Nullkeel Light. Deep shadow and Glass opacity stay selected.](docs/assets/desktop-style.webp)

Open **Fine-tune style** to set the bar height, dock icon size, frame
border, corners, shadow, opacity and effects. These choices survive a
change of style or density. Choose **Inherit** on a size or material row
to follow the style or density again. **Reset style** restores Crowbar,
Comfortable density and Automatic effects. It clears the overrides and
keeps your colors and wallpaper.

The sample shows the bar, dock and two windows. It gives the bar height,
dock icon size and opacity. **Opaque for contrast** means the desktop
needs a solid background to keep text and focus readable. The desktop
uses your chosen opacity again when the palette allows it. With
**Desktop preview**, the bar, dock and window frames show the style
as you work. **Save changes** keeps it.

**Automatic** and **Full** look the same on both current renderers.
They support shadows and keep titlebars opaque because they lack blur.
**Minimal** also makes the bar and dock opaque and hides shadows.
Switch back to restore the opacity and shadow you chose.

Floating windows show the selected top corners and shadow. Snapped and
maximized windows have square corners and no shadow. If you choose
**None** for the border, look for the focus line below the titlebar.

Tab to a row and press Enter or Space. Browse with the arrows, Home or
End. Press Enter or Space to choose, or Escape to leave the row alone.
In a narrow window, press Shift+Tab twice from the closed **Style** row
to see the sample. **Theme details** takes you back to the accent and
wallpaper information. The [command line](../../libs/crowbar-actions/README.md#desktop-style-and-density)
offers the same nine choices.

If another app changes a setting you edited, compare **Saved** and
**Draft** above the sample. Changes to other settings appear in your
draft automatically. To start from the latest saved choices, note the
edits you want to keep, choose **Undo** to discard the entire draft,
then reapply those edits.

| Sample at 300% | Frame border at 300% | Effects at 300% |
| --- | --- | --- |
| ![Keyboard focus around the entire sample in a local Glass preview](docs/assets/style-sample.webp) | ![The focused Frame border row shows Bold above Undo and Save](docs/assets/style-border.webp) | ![Full is selected and Minimal has keyboard focus](docs/assets/style-effects.webp) |

### Typography

Choose **Customize → Typography…** or press **Ctrl+Shift+T** on
Appearance. **Text size** sets the size of body text in pixels. Headings,
captions and technical text keep their proportion to it. The buttons,
rows and fields that hold text grow with it. Spacing, icons and borders
stay as they are. The size is yours alone: it belongs to no theme and
stays through every theme change and **Reset theme**. It is separate
from the [scale](#displays) of each display, which also sizes
pictures, icons and spacing.

Click **−** or **+** to move one stop through 11, 12, 13, 14, 15, 16,
18 and 20 px. The default is 13 px. Click the size or Tab to it to use
the keyboard. **Left** or **Down** makes text one stop smaller.
**Right** or **Up** makes it one stop larger. **Home** sets 11 px and
**End** sets 20 px. **−** is unavailable at 11 px and **+** at 20 px.
Settings shows each step at once. At the largest sizes a window
smaller than 800 × 640 scrolls to reach every control.

Pick a **Font pair** to try two families together. The pair keeps the
weight you chose for each. You can also choose the two families
separately.

| Pair | Interface | Monospace |
| --- | --- | --- |
| Crowbar | Manrope | IBM Plex Mono |
| Modern | Inter | JetBrains Mono |
| Industrial | IBM Plex Sans | IBM Plex Mono |
| Geometric | Space Grotesk | Space Mono |
| Traditional | Source Sans 3 | Source Code Pro |

The sample names the face in use. If an optional family is missing or
cannot draw the sample text reliably, the app uses the corresponding
Crowbar face and remembers your choice. Both Crowbar families work
offline. The app checks all three weights, including the ones it
uses for emphasis. When an exact weight is missing, it checks the
closest match. The sample tells you when two or more weights use
the same face. Some variable fonts expose only one face to the
desktop. For distinct weights, install the separate Regular, Semibold
and Bold faces. Reopen the app to check them again. The shell checks
for installed fonts when it starts.

![Space Grotesk uses one face for all weights. Space Mono uses the same face for Semibold and Bold.](docs/assets/font-weights.webp)

| Inter missing | Inter installed |
| --- | --- |
| ![Manrope stands in for a locked Inter choice](docs/assets/font-missing.webp) | ![The same lock displays Inter after installation](docs/assets/font-installed.webp) |

![Two independent font choices and their bundled fallbacks in Nullkeel Dark](docs/assets/typography.webp)

Choose **Regular**, **Semibold** or **Bold** for each font. Tab to a
row, press Enter or Space and use the arrows to browse. Press Enter to
choose or Escape to cancel. In a narrow window, Tab also visits each
sample. Escape from a closed row returns to theme details.

**Lock** keeps that family and weight across themes. While locked,
the rows edit the selected theme's choice underneath. Turn off the lock
to use it. **Use default** clears just that theme's settings for one
font. With **Desktop preview**, the shell and participating apps
show the text size and fonts as you edit. **Save changes** keeps the
choices. **Undo** discards the whole draft. If another app saves a
conflicting font, compare the saved and draft values, note the edits
you need, then undo and reapply them. If the text size changed
elsewhere after you stepped it, Save names the text size and keeps
your draft: undo to see the saved size, then step again. Unrelated
edits follow the saved settings.

| Interface at 300% | Monospace at 300% |
| --- | --- |
| ![The focused Manrope sample names the missing Source Sans 3 family](docs/assets/font-interface.webp) | ![The focused IBM Plex Mono sample shows similar characters and names the missing Source Code Pro family](docs/assets/font-monospace.webp) |

The [command line](../../libs/crowbar-actions/README.md#typography)
offers the same text size and font choices. [Recovery](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
clears all font choices and locks and returns the text size to 13 px.

### Icons

Open **Customize → Icons & cursors…** or press **Ctrl+Shift+O** on Appearance.
Choose **Outline** for rounded strokes, **Solid** for filled shapes or
**Duotone** for two intensities of the same ink. Choose **Accent** to
follow the current accent, a color such as **Gold** to keep folders
distinct, or **Neutral** for the text color. **Inherit** clears just
that row for this theme. The bundled defaults are Outline and Accent.

![Duotone icons and Gold folders locked across themes](docs/assets/icons.webp)

Tab to a row, press Enter or Space and use the arrows to browse. Enter
chooses the highlighted option. Escape cancels. The sample shows
folders, app controls and status indicators at two sizes. On a narrow
screen, press Shift+Tab from **Icon treatment** to inspect it. The
caption names the displayed choices. Wider screens also show where
they came from.

[Large text at 300% scale](docs/assets/icons-compact.webp)

**Lock icons** keeps both choices across themes. While locked, edits
apply to the theme underneath. Unlock to see them. **Studio Mode**
shows neutral folders and keeps the chosen color. **Undo** discards
the draft. If a save reports a conflict, note your edits, undo and
reapply them to the saved choices.

With **Desktop preview**, [Files and the file picker](../files/README.md#icons),
the shell and other native apps show your icon choices. **Save changes**
keeps them. The Agent mark stays the same. Other
apps keep their launcher artwork. A window symbol stands in for missing
artwork. The [command line](../../libs/crowbar-actions/README.md#icons)
offers the same choices. [Recovery](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
clears every theme's icon choices and the lock.

### Cursors

Open **Customize → Icons & cursors…** or press **Ctrl+Shift+P** to
focus **Cursor family**. Choose Outline, Solid or Duotone independently
of the icons. **Cursor size** offers 20, 24, 32, 40 and 48 logical
pixels before display scaling. **Inherit** clears just that row for
this theme. The default is Outline at 24 px.

![Duotone at 48 px with the size locked across themes](docs/assets/cursor.webp)

The sample draws the effective cursor at the chosen size. On a small
screen, press Shift+Tab from **Cursor family** to focus the sample.
The rows show this theme’s own choices. **Lock family** and **Lock size**
each keep one choice across themes. For example, lock the size at 48 px
and select 32 px on another theme. The sample stays at 48 px until you
unlock the size. [History](#appearance-history) shows both values.

[Large text at 300%](docs/assets/cursor-compact.webp) ·
[Locked size and local choice](docs/assets/cursor-history.webp)

With **Desktop preview**, the desktop and apps that ask for a standard
pointer shape show your cursor. **Save changes** keeps the choice.
An app can hide the cursor or supply its
own. Apps that read the session’s XCursor settings can still show
Vanilla-DMZ at 24 px even with **Lock size** on.
Settings says when the [desktop keeps its own cursor](docs/assets/cursor-unsupported.webp)
or when it [cannot check support](docs/assets/cursor-offline.webp).
You can still preview and save in either case.
The lock screen and protected prompts keep their own pointer.

The [command line](../../libs/crowbar-actions/README.md#cursors) offers
the same controls. [Recovery](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
clears all cursor choices and both locks.

### Application colors

Open **Customize → Apps…** or press **Ctrl+Shift+A**. Choose a palette
for Editor, Foot or Ghostty. The sample shows what the app will receive
after **Save changes**. **Undo** discards the draft.

- **Follow desktop** uses the desktop palette.
- **Always dark** and **Always light** use a matching variant of the
  desktop theme. If a variant is missing, Settings explains why.
- **Specific theme** opens a second list. Pick a built-in, installed
  or personal design. An update or removal leaves the saved colors
  in place. Choose the theme again to use an updated edition.
- **Leave unchanged** stops CrowbarOS from writing a terminal's palette
  or requesting a reload. It keeps the files as they are. Editor has
  no separate color settings.

Editor shows its colors during **Desktop preview**. The terminals keep
their settings until Save. Then open a new Foot window for its colors.
Ghostty can reload when its configuration includes the CrowbarOS palette.
Settings flags an existing personal configuration or an edited palette
that CrowbarOS leaves alone. See [application settings](../../libs/crowbar-theme/README.md#application-settings)
for how the files work. The choices leave the desktop, other apps,
fonts and global locks alone. Studio Mode and high contrast still apply.

### Personal accents

Choose **Customize** or press **Ctrl+I**. The **Accent** line names the
color on screen and what sets it. **This theme** shows the local choice
even under a lock. Choose **Default**, **Blue**, **Orange**, **Green**,
**Violet**, **Rose** or **Custom**. Tab enters the group at the selected
swatch. Use the arrow keys to change swatches, Home or End to reach the
first or last, or Enter or Space to select the focused swatch. The selected
name is bold.

**Custom** opens a six-digit hex field and an OKLCH picker. A custom
accent set on the [command line](../../libs/crowbar-actions/README.md#personal-accents)
opens here too. Opening the field leaves your choices alone. Typing
the displayed hex value sets it for this theme, even when the color
comes from a lock. Drag up for more lightness or right for more chroma.
The muted area lies beyond sRGB. The line marks the contrast limit
against the theme's surfaces. Tab to the hue strip to change hue.
If a different hue or lightness limits chroma, moving back restores it.
Use arrows for small steps, Shift with arrows for larger steps and
Home or End for the limits. Page Up and Page Down move hue by 30°.

Settings previews a drag locally. Release to send a desktop preview.
Esc during a drag restores its starting color. **Done** or Enter in the
hex field keeps the choice in the draft. Esc in the open picker restores
the previous choice. An incomplete or invalid hex value puts the
original choice back in the draft. Correct the value, pick a color
or press Esc before saving. If the page list, a resize or a close
request interrupts a drag, Settings restores the value you started
with. Editing a visible accent control dismisses the close prompt
and keeps the draft.

**Lock across themes** keeps the color you chose. If a theme needs a
different fill for contrast, the inspector shows the adjusted color
and the one you chose. Studio Mode hides the color dots and picker,
keeps the hex field and shows the neutral accent. If another app turns
on Studio Mode during a drag, Settings cancels the drag and returns
focus to **Custom**. You can still edit an individual theme under the
lock. Toggling the lock leaves the picker as you had it. Escape can
still restore the previous per-theme choice.
Turn the lock off to reveal that theme's choice. **Default**
removes its local adjustment and leaves any lock alone.

[Compare the locked green accent with the displayed teal](docs/assets/contrast-lock.webp)

Save changes to recall your choices next time. A personal copy has
its own accent even when the installed theme has the same ID. If
another app changes an accent in your draft, review the saved and
draft colors in the inspector. A lock conflict has its own line.
Select each affected theme to see its two choices. Choosing the
original color, unlocking or returning to inheritance keeps your draft
visible. If the other app restores the original choice, you can save
normally. Otherwise, **Undo** or **Reload saved** discards the entire
draft. To keep your edits, note them first, then choose them again
against the latest saved appearance and save.

### Appearance profiles

Choose **Profiles** beside the theme search field or press **Ctrl+P**.
Save or undo a draft first. Type a name in **Profile name** and press
**Enter** or choose **Save profile**. This saves a copy of your current
choices. The desktop stays as it is. To save a second combination, return
to Appearance, save your changes, then open Profiles again.

**From** starts with the current desktop. **To** names the profile you
can apply. With two or more profiles, choose either name in **To** and
another in **From**. Press **Enter** in the empty name field to reach
the comparison. Open a list with **Enter**, move with **Up** or **Down**
and press **Enter** to choose. The samples show the colors you would
see, followed by the differences between the two choices. Use
**Shift+Page Down** or **Shift+Page Up** to scroll. **Esc** closes a
list, then leaves Profiles. Comparing never starts a desktop preview.

**Apply profile** or **Ctrl+Enter** applies the **To** choice. **Undo**
or **Ctrl+Z** restores the previous desktop in one step while Profiles
is open. The profile remains available. You can edit the applied choices
in Appearance without editing the profile or its theme.

A profile includes the theme and variant, style, theme wallpaper, accent,
fonts, icons and cursor. Text size, Studio Mode, accessibility, locks,
pinned pictures, app choices and display settings stay independent.
If you kept a picture from a different theme, saving a profile leaves
that picture out. Applying the profile keeps your current picture.
With a photo pinned, a profile can change the wallpaper underneath.
Choose **Unpin** to preview it and **Save changes** to release the pin.
Settings shows a renamed theme under its current name. If a required
theme or picture is unavailable, restore it and press **F5** to check
again. The [profile commands](../../libs/crowbar-actions/README.md#appearance-profiles)
and the Agent use the same choices.

### Appearance history

Choose **History** or press **Ctrl+H** on Appearance after saving or
undoing your draft. The left card shows the current revision. The right
card starts on the preceding one when available. The current choice
appears just once at the head of the list. Each card shows the theme,
the source of the change, its pin and any Agent attribution. Local times
include the UTC offset so you can tell repeated hours apart.
Each card explains its accent and shows any local choice beneath a lock.
Compare the style, density, effects and overrides on each card. If both revisions
use the same custom style settings, they appear once below the samples.
Restore brings back those settings from the selected revision.
Shared font choices, Studio Mode, high contrast and reduced motion also
appear there. Restore and Undo name any changes to the two access
switches [before you confirm](docs/assets/contrast-restore.webp).
When a font differs, each card shows its own choice and source.
When the text size differs, each card shows its own size. The revision
that changed it reads **Text size · 13 px → 16 px**. Restore and Undo
name the text size they bring back before you confirm.
The comparison updates when the saved appearance changes.
Press **F5** in the comparison to check again. **Refresh** appears when a
source is unavailable, history cannot load or live updates are unavailable.
If a save also changed other themes, the card names the affected theme,
its origin and the accent or font change. Choose **Next adjustment** to
see each edit. Restore brings back the selected design's adjustments and
the saved locks.
Other designs keep their adjustments. The samples show the saved artwork
from installed designs. Personal themes, pinned pictures and Studio Mode
use a color sample. Your windows, documents and personal pictures stay
private. For a single page of history, the position counts the remaining
entries from oldest to newest. Revision numbers stay the same after removal.

![Nullkeel Light and Nullkeel Dark sharing Glass overrides and Minimal effects in History](docs/assets/style-history.webp)

| Key | In history |
| --- | --- |
| Right / Down, Left / Up | Browse older or newer choices |
| Home / End | First or last entry on this page |
| Page Down / Page Up | Older or newer page |
| Shift+Page Down / Shift+Page Up on the comparison | Scroll without changing the selected revision |
| A | Cycle through changes to other themes' accents and fonts |
| P | Pin the selection or ask to unpin it |
| Delete | Ask to remove a prior unpinned entry |
| Enter on the comparison | Review a restore |
| E | Review Undo for the selected Agent edit |
| U | Review Undo when the latest change was a restore |
| Escape | Cancel a question or return to Appearance |

**Older** and **Newer** keep focus while you browse, even at the end of
the list. Press Tab to move to another control. In a narrow window, the
selected design appears above the current one. The arrow next to
**History** takes you back to Appearance while you compare. Scroll to
the bottom for the actions. **Review restore…** shows the design and
picture you are about to bring back. Focus starts on **Cancel**. Press
Tab and then Enter to **Confirm restore**. The current appearance stays
in history. If you scroll the focused action out of view, focus returns
to the comparison. Tab brings **Cancel** back into view.

In a compact window the question takes the place of the comparison.
For a long question, scroll the text with the wheel, the scrollbar or
Page Up and Page Down. Shift+Page Up and Shift+Page Down also work.
Home and End take you to the first and last lines. The actions stay in
view.

#### Undo one Agent edit

Select the [revision marked Agent](docs/assets/history-agent-compare.webp)
and press **E** or choose **Undo Agent edit…**. Review starts on **Cancel**.
The first group lists what Undo can reverse without disturbing your
later work. If you edited some of the same settings, the next group
shows your current values and what replacing them would bring back.
When two versions of the same theme have different colors, the review
shows one color that differs and how many more would change. These are
the saved colors, even in Studio Mode.

![Undo would revert the corners. The later style and accent are a separate decision.](docs/assets/history-agent-review.webp)

In this example, the Agent changed the style, corners and accent. You
then chose Soft, a different accent and Compact density.

- [Keep later edits](docs/assets/history-agent-kept.webp) reverses only
  the corner change.
- [Replace later edits](docs/assets/history-agent-replaced.webp) also
  restores the original style and accent. Both choices keep Compact density.
- **Cancel** leaves everything as it is. If every change overlaps,
  cancelling keeps all your later work.

With no overlaps, choose [Undo edit](docs/assets/history-agent-undo.webp).
In a [small window](docs/assets/history-agent-small.webp), scroll the
review above **Cancel**, **Keep** and **Replace**. If the
[desktop changes during review](docs/assets/history-agent-stale.webp),
select the edit and review it again.

#### Keep or restore a revision

This account keeps a rolling history of 30 changes. A pin keeps an
older entry until you unpin it. Removing an entry is permanent.
For **Remove** or an **Unpin** that would remove the entry, focus starts
on **Cancel**. Press Tab to review the destructive action, then Enter to
confirm. Removal leaves the desktop alone. A later change can still use
its own Undo data. A history pin and a wallpaper locked across themes are
independent.

If a design has left the gallery, you can restore its saved colors and
artwork. **Picture unavailable** means the saved pixels or installed
wallpaper need repair. Restore checks both pictures so that Undo can
bring back the current one. Choose **Refresh** after repairing the file.
Confirming **Restore** saves the choice as a new revision if it differs
from the current one. [Undo restore](docs/assets/history-agent-restored.webp)
brings back the desktop you had before it. A newer save cancels a
pending confirmation. The
[history commands](../../libs/crowbar-actions/README.md#history-and-undo)
work from a terminal too.

## System pages

On pages such as Sound and About, choose **Refresh** or press **F5**
to read the current settings again. The footer shows progress.
Pressing F5 from a control inside the page moves focus to **Refresh**,
except on [Windows](#windows) or when a [Bluetooth](#bluetooth) device or its action has focus.
If no Bluetooth or Wi-Fi adapter remains available, focus moves from
its controls to **Refresh**. The same applies to a Restore button when
the snapshot list changes. If the window is asking whether to discard
changes, focus moves to **Keep editing**. In a small window, choose
**Error details** to read a message and **Back** to return to the page.
Retrying from **Error details** returns focus to the page selector.

Windows, Input and Power show controls once they have read the settings. If the
first read fails, use **Refresh** to try again. A later read failure
leaves the last known settings in view.

Use the wheel, drag the scrollbar or press **Page Up** and **Page Down**.
**Up** and **Down** move a line at a time, including in single-line
text fields. **Home** and **End** go to the top and bottom. In a text
field, Home and End move the cursor. On a [volume bar](#sound) or the
[display scale control](#displays), the arrow keys, Home and End adjust
the value. Tab reveals the focused control. Scrolling it out of view moves
focus to the page so Enter cannot activate it.

## Displays

The summary shows the monitor name and connector, resolution, refresh
rate, scale and logical desktop size. On a small screen, press **Home**
outside a list or the scale control to see the summary. Hover over a
shortened name to read it in full.

With more than one display, click a screen on the map or open **Display**
and choose a monitor. The list shows each screen’s number and connector
so you can tell identical monitors apart. **Position** places the selected
screen to the left, right, above or below the named screen. If a screen
disconnects, choosing the current position leaves the remaining screens
in place. Settings refuses a position that would cover another screen and
names both.

**Scale** and **Position** apply and save immediately. Click **−** or **+** to
change scale in 5% steps, or choose **100%**, **125%**, **150%** or **200%**.
Click the percentage or Tab to it to use the keyboard. **Left** or **Down**
lowers the scale one step. **Right** or **Up** raises it one step.
**Home** sets 100% and **End** sets 300%. A check mark identifies the
active preset. The logical size shows how much space the desktop has at
that scale.

If the desktop shrinks too far for a floating window, Settings maximizes
to keep the controls in reach. Snapped windows stay in place. On the
smallest displays, use **Full screen** or **F11** to see the page.

**Resolution** lists each size once, largest first. Where the shapes
differ, short aspect ratios help you choose. Changing size selects its
highest refresh rate. **Refresh rate** lists the rates available at that
size. Settings shows decimals only when two rates would otherwise read
the same. A single rate appears as a fixed value.

Tab to a row with a chevron and press Enter or Space. Up and Down move
the focus ring. Home and End move to the first and last choices. The
check mark stays on the current choice. Click or press Enter or Space
to choose, or press Escape to cancel.

Changing the resolution or refresh rate starts a 15-second trial.
**Revert** has focus so pressing Enter or Space restores the previous mode
even if the screen goes dark. Escape, switching pages and closing
Settings also request a revert. Only **Keep** saves the new mode.

Fulcrum sets the deadline shown in the countdown and restores the previous
mode when time runs out, even if Settings stops responding. Restarting
during a trial leaves the saved layout intact.

On first connection, Fulcrum uses the panel's physical dimensions to
recognize a native mode when the preferred mode has the wrong shape.
Scale follows the display's pixel density across resolution changes
until you choose a scale yourself.

A change made elsewhere, as with [`crowbar displays`](../../libs/crowbar-actions/README.md#displays),
shows when you return to the Settings window or choose **Refresh**. Settings
reads the displays again before each scale or position change and sends
nothing if it cannot.

If Settings cannot read the displays back after an apply, the warning stays
visible until you **Refresh**. In a small window, **Error details** replaces
the status and includes the result of the last display operation.

| Scale at 300% | Refresh rates for one size | Confirming a resolution |
| --- | --- | --- |
| ![Scale stepper and presets at 300% with a 640×480 logical desktop](docs/assets/display-scales.webp) | ![Refresh rate choices distinguish 60, 59.991 and 59.94 Hz](docs/assets/displays-refresh.webp) | ![Revert has keyboard focus during the countdown](docs/assets/displays-revert.webp) |

## Windows

Open **Windows** after **Displays**, search Command Launcher for Windows,
or use `--page windows` or `crowbar-studio-settings://windows`.
The miniature desktop shows the opening rectangle and the stagger when
another window occupies it. The numbers give the position and size as
percentages of the usable display and in logical pixels.

Choose **Set with guide window…**. Move and resize the guide on the
display you want to use. **Enter** saves its outer frame and returns to
Settings. **Escape**, closing the guide or leaving the Windows page
cancels an unsaved guide. **Use an open window…**
can take the same measurements from a floating or snapped window.
Turn off **Apply default size** to keep the position and let each app
choose its size. Saving another frame keeps that choice.
**Reset to default** restores CrowbarOS's opening rule.

Choose **Add app override…** for an installed or open app. The picker
uses the exact Wayland app ID from an open window or saved override.
For an app it has yet to see, it uses the desktop file name without
`.desktop`. Save a guide, use one of that app's open windows, or turn on
**Let app choose its own size & place**. Turning the switch back off on
the same visit restores that app's custom frame if it had one.
Otherwise the row stays open
while you choose a frame. **Remove override** returns the app to the global
rule. **Lever** in the picker is the Agent's surface popped out into a
window of its own. Set its placement with the guide. Lever Settings always
opens beside the drawer and has no override.
Tab or use the arrow keys to move through controls, Home and End to reach
the first or last, Enter or Space to choose and Escape to leave a picker.
F5 refreshes the placement and available windows.

For exact values see [window placement actions](../../libs/crowbar-actions/README.md#window-placement).
To review the page, run [the Windows desktop check](../../lab/void/README.md#review-window-placement).

## Network

Network shows connected Ethernet adapters first. If none is connected
and a Wi-Fi adapter is available, Wi-Fi comes first. Each connection
shows its interface and IP addresses. **MAC** identifies the Ethernet
adapter’s hardware address.

Choose **Scan** to look for nearby networks. They appear in the list as
Wi-Fi finds them.

**Current** marks the network in use. **Connecting** marks one Wi-Fi is
still joining. **Saved** marks networks the
system remembers. **Available** marks the other networks in range.
The list shows the security type and, when known, the signal strength.

Click a network or Tab to it and press Enter or Space. Tab through
its actions. Choose **Connect** to join a network, **Disconnect** to
leave the current one or stop joining one, or **Forget** to remove a saved network.
Escape closes the actions and returns focus to the network.

When the passphrase field opens, check the network name above it.
Use **Show** and **Hide** to check what you typed. Press Enter in the
field or choose **Connect** to submit. **Cancel** or Escape clears the
field. Submitting or cancelling returns focus to **Scan**.

Network follows changes to Wi-Fi made with `crowbar`, by the Agent or by
another program. The page, `crowbar` and the Agent use the same
[network actions](../../libs/crowbar-actions/README.md#network). Try
`crowbar network get` to see the same networks. A change elsewhere keeps
the open network, your place and what you typed. **Refresh** reads the
current list again, with any new address or wired connection. A change in
signal strength or list order keeps the same network open. If the network
disappears or its security changes, choose the network again.

While Wi-Fi joins a network, the page says **Connecting to** and its name.
A join started elsewhere offers **Disconnect**, which stops it. One started
on this page ends by itself within 45 seconds, and
`crowbar network disconnect` stops it sooner.

A passphrase field closes, and what you typed is wiped, when the network can
no longer be joined with it. The status says why. The network may have gone
out of range or changed its security. It may have been joined or saved
elsewhere. Wi-Fi may be off, or its adapter may have changed.

![One Light showing example Ethernet and Wi-Fi addresses and a list of five Wi-Fi networks](docs/assets/network-overview.webp)

| Connection status | Current network | Passphrase |
| --- | --- | --- |
| ![Connected Ethernet adapter with IPv4 and IPv6 addresses in One Light](docs/assets/network-status.webp) | ![Disconnect and Forget for the current StudioNet network in One Dark](docs/assets/network-current.webp) | ![Workshop and Conference Rooms above the empty passphrase field and its controls in One Light](docs/assets/network-passphrase.webp) |

## Sound

Sound lists outputs, then microphones. The default device comes first
in each group. Each device shows its level and a **Mute** switch.
Choose **Set default** on another device to use it for that group.
If the first name is too long to fit above the controls in a short window,
point to the name to read it in full.

Click the volume bar or drag its thumb. The percentage follows the
pointer. Release to set the level or press Escape before releasing to
cancel. If the bar moves or changes size during a drag, Sound cancels the
preview. Muting a device keeps its volume setting.

Tab to the volume bar. Left and Down lower the level by five percentage
points. Right and Up raise it by five, up to 100%. Home sets it to 0%
and End to 100%. Sound shows levels set elsewhere up to 150%. Tab to
a switch or **Set default** and press Enter or Space to use it.

Sound follows changes made with media keys, in Quick Settings or through
the [sound actions](../../libs/crowbar-actions/README.md#sound) the Agent
and `crowbar` use. Try `crowbar sound get` to see the same devices. In a
short window, the footer can show the start of a long device name
while you use its controls. If the device disappears, focus returns to
**Refresh** or, during a close confirmation, **Keep editing**. Press F5
to read the device list again.

![Two outputs and two microphones with their volume bars, levels and mute switches aligned in One Light](docs/assets/sound-devices.webp)

| Default output | Another output | Default microphone |
| --- | --- | --- |
| ![Studio Speakers at 65% with Mute off in One Light](docs/assets/sound-output.webp) | ![Muted HDMI Output at 125% with Set default focused in One Dark](docs/assets/sound-default.webp) | ![Muted Headset Mic at 42% with the volume bar focused in One Light](docs/assets/sound-microphone.webp) |

## Bluetooth

If the page says **No Bluetooth adapter**, connect one and its controls
appear. If Bluetooth is unavailable, the page explains why.

Turn Bluetooth on and choose **Scan** to look for nearby devices. New
devices appear below the others as they are found. The scan ends when
you choose **Stop scan**, leave the page or turn Bluetooth off, or after
a minute. The page can stop only its own scan and says when another
program is scanning. In a short window, scroll past the devices for the
adapter’s name and address.

The page follows changes made elsewhere, such as in Quick Settings or
through the [Bluetooth actions](../../libs/crowbar-actions/README.md#bluetooth)
the Agent and `crowbar` use. Try `crowbar bluetooth get` to see the same
devices. If the adapter is removed while a device pairs, the page says so.
Connect it again and the controls return.

Connected devices come first, followed by paired devices and then
other available devices. Each row shows the battery level when known.
If two devices have the same name, check their addresses.

Click a device or Tab to it and press Enter or Space. Only one device
shows its actions at a time. Tab to **Pair**, **Connect** or **Disconnect**.
**Forget** removes a pairing. Press Escape to close the actions and
return to the device. In a small window, closing the actions also
reveals the full name if it was shortened.

An update, **Refresh** and F5 keep focus on the device or action when the
list changes order or a device at the same address reports a new name.
A device moves only when its pairing or connection changes, or on a refresh.
If the pairing or connection changes, focus returns to the device.
If it disappears, focus moves to **Refresh** or, during a close
confirmation, **Keep editing**.

![One Light showing the Bluetooth switch, Scan and four example devices with their connection and battery details](docs/assets/bluetooth-devices.webp)

| No adapter | Connected device | Available device |
| --- | --- | --- |
| ![One Light showing how to check for an adapter with Refresh](docs/assets/bluetooth-adapter.webp) | ![Studio Headphones at 85% battery with Disconnect and Forget in One Dark](docs/assets/bluetooth-connected.webp) | ![Focus on Pair below Workshop and Conference Room Speaker in One Light](docs/assets/bluetooth-pair.webp) |

## Input and Power

Open **Input** to choose a keyboard layout, repeat rate, repeat delay or
pointer speed. Turn on **Natural scrolling** to move the contents in the
same direction as your fingers.

**Check spelling as I type** starts on. Click the switch or Tab to it
and press Space or Enter. The switch applies immediately to writing
fields, even when Fulcrum is offline. Turning it off clears marks and
spelling choices in the shell and [Editor](../editor/README.md#spelling).
Your learned words stay saved. Turning it back on checks open work again.

If the offline US English dictionary is missing or damaged, this row
reports it. You can still send, save and copy pictures. After repair,
choose **Refresh** to check availability here. Writing fields retry on
the next edit. If changing the switch fails, it shows the saved value
and you can try again.

On **Power**, **Screen lock** sets the idle time before the screen locks.
Media playback can delay locking. **Suspend** saves your preferred idle
time. Automatic suspend is unavailable.

Rows with a chevron show the current value. Click one to see the choices,
or Tab to it and press Enter or Space. The check mark stays on the current
value as you browse with Up and Down. Home and End move to the first and
last options. Page Up and Page Down do the same. If no preset matches,
the row shows the actual value and no option carries a check mark.

Click a choice or press Enter or Space to use it. Escape returns to the
row without changing anything. Tab and Shift+Tab close the list and move
to the next or previous control. In a compact window, Ctrl+L closes the
choices and opens the page list. Escape returns focus to the page
selector and brings the original row back into view.

With **Live via Fulcrum**, keyboard, pointer and screen lock changes take effect
immediately. With **Saved locally**, the desktop reads them the next
time it starts. In a small window, look for this status beside **Refresh**.

![Keyboard and pointer settings in One Dark](docs/assets/input-settings.webp)

| Browse keyboard layouts | Check the lock timer |
| --- | --- |
| ![English (UK) has focus while the check mark stays on English (US)](docs/assets/keyboard-layouts.webp) | ![Screen lock set to Never in One Light](docs/assets/power-timers.webp) |

## Date & Time

**Time zone** shows the city whose time every clock on this machine shows,
and the time there. Choose it to search by city, country or region. The list
gives each city's time now. Use the arrow keys, then Enter, or click a city.
Escape closes the list and changes nothing. The new zone takes effect at once
and needs no password. **Time Zone** in the launcher opens the same list.

The arrow keys move into the list, and typing goes back to the search.

**Use 24-hour time** shows times as `15:05` in place of `3:05 PM`. The bar, the
lock screen and open apps follow at once.

**Suggest a new time zone when I travel** starts on. On a network in another
time zone, a notification offers to switch. Each new network is looked up once
at `ipapi.co`, which sees the machine's public address. With the switch off, no
lookup is made ([time zone suggestions](../../base/README.md#time-zone-suggestions)).

**Clock sync** says whether the clock follows a time server that still
answers, and when it last synced. The page reads it again every 15 seconds while it is open.

A zone set by a name outside the list, as `crowbar time-zone set
Asia/Calcutta` does, shows by its city.

![The time zone list open on Date & Time in Nullkeel Dark](docs/assets/date-time.webp)

## Default Apps

Open this page with `crowbaros-studio-settings --page default-apps`.
Choose which apps open web links, folders, text files, images, PDFs,
audio and video. **Terminal** sets the app that opens with
**Super+Enter**. With no terminal set, the shortcut opens foot.
**Web Browser** sets the one **Super+Shift+Enter** opens a new window of. The
Agent can read text in foot. In other terminals it sees pictures.

Click a row with a chevron, or Tab to it and press Enter or Space.
Browse with Up and Down. The check mark stays on the current app.
Click an app or press Enter or Space to save it for the whole category.
Escape closes the list without saving. Tab and Shift+Tab close it and
move to the next or previous control.

**Not set** means the category has no default. **Varies by type**
means its file types or links have different defaults, or only some
have a default. When apps share a name, the desktop file names tell
them apart. A default hidden from the launcher still opens files and
links, so its name shows although it is not in the list. If none of the
defaults is installed, the first is marked **unavailable**. **No apps
available** means there is no installed choice for the category.

The page follows changes from [`crowbar default-apps`](../../libs/crowbar-actions/README.md#default-apps),
the Agent or an edit to the defaults file. When the choices change,
an open list closes and focus returns to its row. If the row has no
other choices, focus moves to **Refresh**.

Choose **Refresh** or press **F5** after installing or removing apps.
Only apps available in the launcher that declare the category or one
of its file or link types appear. If an app disappears while the list
is open, selecting it leaves the defaults alone.

![Default Apps in One Light](docs/assets/default-apps.webp)

| Browsing image and PDF viewers | Last category at 300% |
| --- | --- |
| ![Chromium has focus and Viewer is checked in One Dark](docs/assets/viewer-choices.webp) | ![Media Player with its app and purpose in One Light](docs/assets/media-player.webp) |

## About

Open **About** to see the computer name, operating system, kernel,
processor, memory use, graphics and root storage. Choose **Refresh** or
press **F5** to read the details again.

Press **End** to see the software Studio Settings uses. The version
appears just above it. If only **Software** fits, press **Page Up** to
see **Version**. In narrow windows, values wrap below their labels.

| Studio Settings in One Light | Software at 300% in One Dark |
| --- | --- |
| ![The Studio Settings version and software](docs/assets/about-settings.webp) | ![The software details wrap above Refresh](docs/assets/about-software.webp) |

## Storage & Snapshots

Open **Storage** to see the available space and total size of each
mounted volume. The root volume comes first. In a narrow window the
figures appear below the mount point and file system. Volumes on the
same Btrfs file system can share space.

**System snapshots** shows the root layout and explains whether
snapshots exclude `/home`. Each entry shows its creation time and the
space Btrfs charges exclusively to it. **Exclusive size unknown**
means Btrfs has no estimate, which can happen during a quota rescan.

Tab to **Snapshot name** and enter a unique name of up to 48 ASCII
characters. Start with a letter or digit. The rest can include letters,
digits, hyphens and underscores. Choose **Create snapshot…** to make a
read-only snapshot. To restore one, choose **Restore…** beside or below
its name. The creation time and exclusive size follow. Tab and Shift+Tab
bring each name and its button into view together when they fit. In
very short windows, the names and buttons in a list of snapshots have
matching numbers.

Studio Settings lists snapshots through
[`crowbar-actions`](../../libs/crowbar-actions/README.md) (`snapshots list`).
Reading the list requires no password or `sudo` rule. For `snapshots create`
and `snapshots restore`, Base’s root helper opens Fulcrum’s ask with the
exact change. Press `Ctrl+Alt+Enter` or click **Yes** once the ask is ready.
Press `Escape` or choose **No** to cancel. A cancelled creation keeps the
name so you can try again.

Studio Settings refreshes the list after you answer. In a small window,
if it cannot reread the mounted volumes, open **Error details** to check
which change succeeded. Press `F5` to read the list again.

Studio Settings names the snapshot scheduled for the next boot. In a
small window the footer shows **Restore pending**. Creation and restore
stay disabled until the pending restore clears.
Your home stays on its permanent subvolume, including changes made after
you requested the restore. Older images that share a subvolume with
`/home` can display storage usage but cannot stage a restore.

![Three mounted volumes above the Btrfs layout and empty snapshot list in One Light](docs/assets/storage-overview.webp)

| Root volume | Snapshot scope | Snapshot name |
| --- | --- | --- |
| ![Available and total space on the root volume in One Light](docs/assets/storage-space.webp) | ![The Btrfs top level and the message that snapshots exclude /home in One Dark](docs/assets/storage-scope.webp) | ![Focus in the name field with Create snapshot on its own line in One Light](docs/assets/storage-name.webp) |

## Controls and preferences

| Input | Action |
| --- | --- |
| Tab / Shift+Tab | Move visible focus without choosing a card |
| Ctrl+L | Focus the sidebar or open and close the compact page list |
| F11 | Enter or leave full screen |
| F5 | Refresh a [system page](#system-pages), History or Profiles |
| Ctrl+P | Open or close [Appearance profiles](#appearance-profiles) |
| Ctrl+Enter | Apply the profile shown under **To** |
| Ctrl+H | Open or close [Appearance history](#appearance-history) |
| Ctrl+F | Search the theme gallery |
| Ctrl+I | Open or close Customize |
| Ctrl+Shift+I | Edit [desktop style and density](#desktop-style-and-density) |
| Ctrl+Shift+T | Edit [typography](#typography) |
| Ctrl+Shift+O | Edit [icons](#icons) |
| Ctrl+Shift+P | Edit the [cursor](#cursors) |
| Ctrl+Shift+A | Choose [application colors](#application-colors) |
| Shift+Page Down / Shift+Page Up in theme details | Scroll without changing the draft |
| Alt+R | Reset the selected theme within the draft |
| Ctrl+Shift+E | Open Theme Studio and keep the current draft |
| Ctrl+Shift+W | Choose a personal picture to pin across themes |
| Ctrl+Alt+W | Follow the theme wallpaper again |
| Enter / Space | Activate the focused control |
| Arrow keys on [Text size](#typography) | Make text one stop smaller or larger |
| Home / End on Text size | Set 11 px or 20 px |
| Arrow keys on a [volume bar](#sound) | Change the level by five percentage points |
| Home / End on a volume bar | Set the level to 0% or 100% |
| Up / Down in a [Style](#desktop-style-and-density), [Typography](#typography), [Icons](#icons), [Input or Power](#input-and-power) list | Browse choices without applying them |
| Left / Right | Try the previous or next design or wallpaper, wrapping at either end |
| Home / End | Try the first or last choice in the focused group |
| Down / Up | Move from a theme to its wallpapers or back to the theme |
| Page Down / Page Up | Browse more themes or wallpapers without changing the selection |
| Ctrl+S | Save draft changes on Appearance |
| Ctrl+Z | Undo draft changes on Appearance or the last application in Profiles |
| Ctrl+Q | Close with unsaved-change protection |
| Escape | Clear a focused search, dismiss details, close a choice list or cancel a prompt |
| Drag title bar | Move the window |
| Double-click title bar | Maximize or restore the window |

Appearance, Input, Power and Default Apps read, change and watch for external updates
through [`crowbar-actions`](../../libs/crowbar-actions/README.md)
(`save_checked` and `save_catalog_checked` with
`AppearanceWatcher::spawn_with_catalog`, `input get`/`set` +
`InputWatcher`, `power get`/`set` + `PowerWatcher` and
`default-apps get`/`set` + `DefaultAppsWatcher`), so changes made from
`crowbar` or the Agent appear in an open Studio Settings window without
polling or restart. `src/fulcrum.rs`
provides the `FulcrumControl` port for the Displays page, which calls the
functions the [`displays` actions](../../libs/crowbar-actions/README.md#displays)
share, `src/displays.rs` holds the page's layout
arithmetic, `src/network.rs` calls `crowbar_actions::network` for every read and
change, hands it a typed passphrase in a buffer that is wiped, and reads again
when `crowbar_actions::dbus_props::watch` reports a change to iwd's objects.
`src/latest.rs` dates each reading from before it was read, so an older one
never replaces a newer one on the page.
`src/bluetooth.rs` calls the `crowbar_actions::bluetooth`
functions and reads again when an `ObjectWatcher` reports that BlueZ's objects
changed, `src/sound.rs`
calls `crowbar_actions::sound::get` and `set` and listens to `pw-mon` to
read the devices again after an external change. `src/system_info.rs` reads live
host, OS, kernel, CPU, memory, GPU, and root disk summaries for the About page,
`src/async_state.rs` holds the shared async page lifecycle state, `src/theme.rs`
maps brand tokens, `src/pages/` hosts the page-scoped GPUI modules behind
`SettingsPage` (using `crowbar_ui::TextInput` for masked Wi-Fi passphrases), and
`src/main.rs` handles window close requests, page routing and live theme
updates. `src/layout.rs` selects the layout. `src/frame.rs` draws compact
navigation, preview status, error details and the close prompt.

At desktop startup, the launcher reads the person's private Input and Power
files for the shell, which validates and restores them through the bounded
settings bridge before accepting live changes. They take effect after a reboot
or compositor restart without opening Settings. Invalid saved files leave the
compositor's defaults in place and are reported in the shell log.

Appearance uses the person's [saved revision](../../libs/crowbar-theme/README.md#saved-revisions).
Before the first save, the desktop shows Nullkeel Dark and Signal Feather.
Opening Settings, previewing a choice and undoing a preview leave the
saved revision untouched. Leaving Studio Mode previews the saved palette
even if its bundle is gone. An invalid saved revision blocks a save.

Save checks the draft against a
[revision](../../libs/crowbar-actions/README.md#concurrent-edits) under
the same lock as the catalog and Viewer. Independent changes merge. If
another app changed a field in the draft, the message names that field
and the draft stays open. A catalog selection checks both the design and
the displayed picture. An explicit preset can keep the current picture.
Reload to pick up the saved choice. If a newer choice arrives while
Settings is saving, Settings checks the saved values again and keeps
any warning about the save visible. When a catalog notification reports
a different saved choice, Settings checks the store in the background.
This distinguishes a replacement store from a delayed notification,
even when revision numbers start over. A delayed conflict cannot dismiss
a read error. Settings checks the store again before allowing another save.

[High contrast and reduced motion](#high-contrast-and-reduced-motion)
affect wallpaper transitions. Fulcrum has no window animations.
`--print-settings` reads the compact preference fields headlessly. Use
`crowbar appearance get` for the catalog ID and selected background.

Studio Mode is neutral styling, not display calibration. Every control across
all eleven pages is exposed in GPUI's AccessKit tree with a role, accessible name,
state, and bounds (with passphrases keeping their text out of the tree even when revealed),
and verified by `crowbar_ui::assert_window_tree` (`src/tree_tests.rs`, #542).
IME, third-party themes, and the production Settings API require separate
qualification. The shell follows saved preferences, including Studio Mode.
An unverified picture stays pinned until you explicitly release it.

Owned source is MIT ([`LICENSE`](LICENSE)). The app draws with the Manrope
and IBM Plex Mono faces `crowbar-ui` embeds, which keep their OFL notices in
[`libs/crowbar-ui/fonts/`](../../libs/crowbar-ui/fonts/). See
[font provenance](../../libs/crowbar-ui/fonts/README.md).
