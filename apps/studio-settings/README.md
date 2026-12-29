# Studio Settings

Studio Settings is a native Rust and GPUI app. The
[Appearance page](#appearance) shows every theme in your library and the
[Wallpapers page](#wallpapers) every wallpaper. Both apply what you choose at
once. **Undo** takes the last change back.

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
[five captures](../../lab/void/README.md#review-an-appearance-change)
for choosing, Undo and relaunch.

On Base, the person opens Settings from the shell's launcher, and Base's
launcher service starts it as the person's account. The
[desktop check](../../lab/void/README.md#the-desktop-check) does the same on a
copy of Base's image. For a same-user rendering experiment, run it in a
development Wayland session. It has also rendered on
[real hardware](../../docs/research/fulcrum-rtx-5060-2026-11-20.md).

Use `--page displays` or `crowbar-studio-settings://displays` to open
Displays directly, and `lock-screen` for the [Lock Screen tab](#the-lock-screen)
of Wallpapers. A second invocation focuses the person's existing
window. With no page it leaves the current page in view. A page request
leaves an unconfirmed display change in place.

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

On a short screen the tabs of Appearance scroll with the page, and each
theme takes one row with a small sample beside its name.

**Error details** opens the full message. **Back** returns to the page.

![The Themes tab in a window 360 pixels wide](docs/assets/themes-compact.webp)

## Appearance

**Super+Shift+A** opens Appearance. **Themes** picks the look of the desktop.
[**Style & Text**](#style--text) holds the choices that stay whichever theme
you use. There is no Save: a choice is on the desktop, and kept across a
reboot, as soon as you make it.

![Every theme in a gallery that fills the window, below the active theme and its wallpapers](docs/assets/themes.webp)

### Themes

The top of the page shows the theme on your desktop: a sample with your
wallpaper, two windows, the bar and the dock, then its name, its tone and its
wallpapers. Click a wallpaper to use it. Settings remembers it for that theme.
**Show all** opens the ones that did not fit. The arrow keys move among them,
also by row, and Down from the last row goes to the gallery.

**Customize** opens the theme in [Theme Studio](../theme-studio/README.md) in a
separate window. If you save changes to the theme there, the line under its
name says so and **Apply edits** puts them on the desktop.

Below is every theme: the [Nullkeel themes](../../docs/appearance/nullkeel.md),
Warm Paper and the two High Contrast themes, the rest of the
[offline collection](../../docs/appearance/collection.md#offline-installation)
and the themes you make. A star marks favorites and a check mark the theme in
use. Click a theme to apply it with the wallpaper last used for it, or its
first one. The gallery fills the window and scrolls with the page.

**All**, **Dark** and **Light** narrow the gallery. Search by name, theme ID,
variant, tone or source. For example, try `personal dark` or `mocha`. Enter
applies the first match, and with an empty search returns to the theme in use.
If the filter hides every match, **Look in all themes** widens it. Escape or
**Clear search** starts over.

**Generate wallpaper** opens the prompt on [Wallpapers](#wallpapers) and
**All wallpapers** opens its gallery, where you add pictures of your own.
A wallpaper from there, or one set in Viewer or Files, comes first among the
theme's. Click any of the theme's own to go back to them. That also turns
[**Keep across theme changes**](#fit-dim-tint-and-keep) off.

While a wallpaper is kept, or the desktop shows a solid color or a gradient,
every card shows its theme over that wallpaper, since that is what choosing
the theme gives you.

If you deleted the theme that is on your desktop, it stays there until you
choose another. **Customize** waits until you do.

### Undo

**Undo** at the top of Appearance and of [Wallpapers](#wallpapers), or
**Ctrl+Z**, reverses the last change to the theme, the wallpaper or a setting
in **Style & Text**, whichever page or app made it. A second Undo brings the
change back. It appears once there is something to undo. If the desktop changed
a moment before, Undo stops and shows the newer one.
[`crowbar appearance undo`](../../libs/crowbar-actions/README.md#undo) does
the same.

In a text field, Ctrl+Z leaves the desktop alone. While you search for a font,
that lasts until you choose one or move into the list.

If a choice cannot be applied, the window returns to what the desktop shows
and the message says why, on both pages, until your next choice. If you have
moved to another page and close the window, Settings returns once so you can
read it.

Closing the window first saves the choices you made and finishes copying the
images you added. A picture the Agent is still making is stopped. If something
could not be saved or copied, the window stays open and says so.

Some open programs keep the old look until you reopen them. The line beside
**Undo** names them and goes when you return to the look they started with.

### If the saved appearance cannot be read

A damaged file, or one from a newer version, leaves the desktop on a readable
theme. Appearance and Wallpapers then offer **Reset appearance**, which starts again from
Nullkeel Dark and keeps the unreadable file. **Try again** reads it once more.

### Contrast

**High Contrast Dark** and **High Contrast Light** are themes. Choose one
for strong labels, bold frame borders and a distinct keyboard focus.

A theme's palette can make its own labels disappear. **Contrast adjusted**
under the name means the desktop repaired the colors or chose readable ones for
the same tone. Theme Studio still shows the original colors.

### Style & Text

The second tab holds the style, text, icons, cursor and motion of the whole
desktop. They stay the same whichever theme you choose. Click the tab, or go
straight to a section with **Ctrl+Shift+I** (style), **Ctrl+Shift+T** (text),
**Ctrl+Shift+O** (icons) or **Ctrl+Shift+P** (cursor).

A piece of the desktop stays in view beside the choices and shows each one
at its real size: the bar, two windows, the dock and the pointer. Behind them
is the middle of your wallpaper, or of its solid color or gradient, with
[**Fit**, **Dim** and **Tint to theme**](#fit-dim-tint-and-keep) as you set
them. In a narrow window it is a strip above the choices. The desktop itself
follows each choice as you make it, and [Undo](#undo) takes it back.

![The sample of the desktop beside the choices](docs/assets/style-and-text.webp)

Tab moves from one choice to the next. Use the arrows, **Home** and
**End** to move among its options and Enter or Space to choose. Moving
changes nothing. Escape closes an open list. Tab goes through an open list
and what is below it.

#### Desktop style and density

| Style | Windows |
| --- | --- |
| Crowbar | Rounded corners and a thin line |
| Sharp | Square corners and a bold line |
| Soft | Wide curves, no line and a deep shadow |
| Minimal | Slightly rounded corners, with no line and no shadow |

**Density** makes the bar, the dock and the space around things smaller or
larger together. Open **Fine-tune** to set the **Corners**, the **Window
borders** or the **Bar and dock size** apart from the rest. **By style**
and **By density** follow the choice above again. A fine-tuned value
survives a new style or density.

High contrast themes always use bold borders and no shadows. Snapped and
maximized windows have square corners and no shadow. With no border, a
line under the titlebar shows which window has the keyboard. The
[command line](../../libs/crowbar-actions/README.md#desktop-style-and-density)
offers the same choices.

#### Typography

**Size** is the size of body text, from 11 to 20 px. The default is 13.
Headings, captions and technical text keep their proportion to it, and the
buttons, rows and fields that hold text grow with it. It is separate from
the [scale](#displays) of each display, which also sizes pictures and icons.

**Interface font** and **Monospace font** list the fonts installed on
this computer, each in its own face. Type to search. **Nerd Font** marks a
font with the symbols terminal programs use. The fonts CrowbarOS brings,
Manrope and IBM Plex Mono, come first.

**5 more to install** below the list goes to a few well-known fonts that
are not here yet, with the size and source of each. Several can install at
once while you go on with something else. Nothing is downloaded until
you choose **Install**. You can cancel, and a cancelled or failed install
leaves nothing behind. A new font waits in the list until you choose it.
**Add font files…** copies your own TTF, OTF or
TTC files. You can also drop them on the page. The bin beside a font takes
away one you installed or added. Files you added go to the Trash.

The interface font is used by CrowbarOS, GTK apps and whatever asks for a
plain sans-serif. The monospace font is used by Editor, Foot, Ghostty and
whatever asks for monospace. A font named in your own
[Foot, Ghostty or Fontconfig settings](../../libs/crowbar-theme/README.md#application-settings),
or in a file they include, stays in charge there. Programs that are already open may need to be
opened again.

If a font you chose is removed, also while the choice is still being saved,
the CrowbarOS font takes its place and your choice is remembered. Undo takes
back a choice. It never installs or removes a font. The same happens in CrowbarOS's own apps with a font
they cannot draw evenly. A line under the choice says so, also when only the
bar, the dock and the Agent cannot show the font. A variable font shows one weight
in CrowbarOS's own apps, so prefer a family with separate files.

The [command line](../../libs/crowbar-actions/README.md#typography) offers
the same choices. [Recovery](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
returns to the CrowbarOS fonts at 13 px.

#### Icons

**CrowbarOS** sets how CrowbarOS draws its own icons: **Outline**,
**Solid** or **Duotone**. **Folders** gives folders the theme's accent, a
color of their own or **Neutral**, the color of the text.

**Other apps** sets the icons of apps CrowbarOS does not make, in the
launcher, the dock and the window switcher. **Each app’s own** is the
default. Choose **Install** to download Papirus, Numix Circle or Tela. Any
icon theme already on the computer that has app icons is listed too. An app
that a pack does not know keeps its own icon. If a pack is removed, every
app shows its own icon again and your choice is remembered. Icons inside an
app belong to that app.

The [command line](../../libs/crowbar-actions/README.md#icons) offers the
same choices.

#### Cursors

Choose the pointer's style and its size, from 20 to 48 px before display
scaling, from pictures of it. The desktop and apps that ask for a standard
pointer shape show it. An app can hide the pointer or draw its own. The
page says when the desktop keeps its own pointer or cannot be asked. The
choice is saved in either case. The lock screen and protected prompts keep
their own pointer.

The [command line](../../libs/crowbar-actions/README.md#cursors) offers
the same choices.

#### Motion

**Reduced motion** starts on. It skips the
[wallpaper fade](../shell/README.md#wallpaper-transitions) and lets pictures in
the gallery appear without one. [Desktop recovery](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
keeps this choice.

## Wallpapers

**Wallpapers**, below Appearance, shows every wallpaper of every theme, the
ones the Agent made for you and your own images. Choose one and it is on the
desktop at once. [**Undo**](#undo) takes the last change back, here and on
Appearance alike. The **Lock Screen** tab does the same for
[the lock screen](#the-lock-screen).

![The Wallpapers page with the wallpaper on the desktop, its controls, the prompt and the gallery](docs/assets/wallpapers.webp)

A wallpaper of another theme does not change the theme. It stays until you
apply another theme, unless **Keep across theme changes** is on. A picture
that several themes share is listed once, with their names below it.

**Solid** and **Gradient** come first. They draw the colors of the theme at
the size of each display and change with it.

Choose **All**, **Current theme**, **Generated** or **My images**, or search
by the name of a wallpaper or a theme. The arrow keys move through the
gallery and Enter chooses. In the search field, Enter applies the first match,
and with an empty search returns to the wallpaper in use. If the filter hides
every match, **Look in all wallpapers** widens it. Each card shows the colors
of its theme until its picture is ready.

### Fit, dim, tint and keep

These choices hold for every wallpaper on every display and take effect as
you change them.

| Choice | Effect |
| --- | --- |
| **Fill** | Covers the display and crops the rest |
| **Fit** | Shows the whole picture on the theme's canvas color |
| **Center** | Shows the picture at its own size, on the canvas color where it is smaller than the display |
| **Dim** | Darkens the wallpaper by up to 80%. Drag, or step with the arrow keys. |
| **Tint to theme** | Draws the wallpaper toward the theme's colors |
| **Keep across theme changes** | Leaves this wallpaper in place when you apply another theme. A solid color or gradient keeps the colors it has now. |

The sample places the wallpaper by the width of the display the window is on.
It is always drawn 16:9, so on a display of another shape **Fill** and **Fit**
show other edges there.

A solid color or gradient has nothing to fit and is never tinted, so both
controls are off for it. In small windows, **Adjust** shows these choices.

### The lock screen

**Lock Screen**, beside **Desktop** at the top of the page, shows the lock
screen as it will look on this display: your theme, the layout, the wallpaper
and today's time. Type “lock screen” in the launcher and choose **Lock
Screen Layout** to open it directly.

![The Lock Screen tab with the preview, the four layouts, the switch that follows the desktop and the gallery](docs/assets/lock-screen.webp)

| Layout | What you see |
| --- | --- |
| **Centered** | The clock above the sign-in controls, in the middle |
| **Left** | Both at the left, with the right side open |
| **Split** | The clock at the top left and the controls at the bottom right |
| **Minimal** | A small clock at the top and small controls at the bottom |

By default, locking shows the wallpaper and clock. The sign-in card and
pointer stay hidden until you press a key, move the mouse or click. After
30 seconds of inactivity they disappear again. **Hide sign-in card** lets
you change the delay to 10 seconds or 1 minute. Choose **Never** to keep
the card visible from the moment you lock.

**Show card with** starts at **Both**. Choose **Keyboard** or **Mouse**
to use just one. Enter always brings the card back. The key that shows
the card does not enter a character, so wait for it to appear before
typing your password.

Turn on **Hide clock with card** to leave just the wallpaper while the card
is hidden. The preview always shows the full layout.

Set **Dim clock** from 0% to 50%. The clock keeps enough contrast to stay
readable. It works with any wallpaper, even when the sign-in card stays
visible. The preview shows the result as you drag. In a small window, choose
**Adjust** to see these controls.

**Follow desktop wallpaper** is on at first. The lock screen then shows what
the desktop shows, with the same Fit, Dim and Tint, whenever that changes.
Turn it off and the lock screen keeps the wallpaper it has now. Its own
**Fit**, **Dim** and **Tint to theme** then work as they do for the desktop
and leave the desktop alone.

The gallery, the search, your images and the prompt are the same on both tabs.
On **Lock Screen** the check marks the wallpaper of the lock screen, and a
click sets it there. If the lock screen followed the desktop, the click also
turns that off. A wallpaper of its own stays when you change the theme, and a
solid color or gradient keeps the colors it had when you chose it. Choose it
again to take the colors of the new theme.

**Lock Now** locks the desktop at once, so that you can see the result. A
change that is still being saved shows there a moment later. Your password
brings you back to the page.

### Your own images

Drop images on the page or choose **Add images…** (Ctrl+O). Settings copies
them to `Pictures/Wallpapers` in your home and leaves the originals as they
are. Choose the new card to use it. Images you put in that folder yourself
appear too, however many there are. **F5** reads it again.

To remove one, focus its card and press Delete, or use the button on the
card. Settings asks first and moves the copy to the Trash. The desktop goes
on showing it until you choose another.

### Generate a wallpaper

Describe a wallpaper, for example “A misty coast at dawn,” and choose
**Generate** or press Enter. As soon as you use the field, the line below it
names the Model and the Provider or Harness that receives your words. What
leaves this computer is:

- your description
- with **Match current theme colors** on, one sentence with six colors of the theme
- the reference picture, if you add one
- the shape asked for, 16:9

Nothing else is sent. Opening the page asks Lever on this computer which
Model would make the picture and sends no prompt.

The gallery stays usable while the picture is made. **Cancel** or Escape
stops the request. The finished picture is saved in
`Pictures/Wallpapers/Generated`, named from your description. If you are
still at the prompt, the gallery shows it. If you went on to something else,
the footer says that it is ready and **Show it** takes you there. The desktop
changes only when you choose it. Your words stay in the field, selected, so
that you can refine them or type new ones.

If no Model can make pictures, the page says so and links to **Lever
Settings**. Everything else on the page works without one.

### Make a theme from a wallpaper

**Create theme from wallpaper** opens the picture in
[Theme Studio](../theme-studio/README.md), which takes colors from it.

## System pages

On pages such as Sound and About, choose **Refresh** or press **F5**
to read the current settings again. The footer shows progress.
Pressing F5 from a control inside the page moves focus to **Refresh**,
except on [Windows](#windows) or when a [Bluetooth](#bluetooth) device or its action has focus.
If no Bluetooth or Wi-Fi adapter remains available, focus moves from
its controls to **Refresh**. The same applies to a Restore button when
the snapshot list changes. In a small window, choose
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

## Remote Access

Open **Remote Access** in Studio Settings or search for **Pair device**
in the launcher. Install Tailscale in Software and sign in on both devices
on the same Tailscale network. The page shows any remaining setup steps.

Choose the **HTTPS port** before turning on **Remote access**. The default
is 8443. If another service uses that port, choose a free one. To change
ports, turn access off first. Enter a **Machine name** and press Enter or
choose **Save name** to change what paired devices call this machine.

Choose **Pair device** to let a device read and operate Lever threads
and answer secret requests. For viewing alone, turn on **Read only**
before pairing. Scan the QR code or use **Copy link**. For manual pairing,
use the HTTPS address shown on the page and **Copy code**. Keep the link
and code private. They work once, for five minutes. **Dismiss** or Escape
hides the code. A copy remains valid until used or expired.

The list shows each device’s permissions, last use and ID. Choose
**Revoke** and **Confirm revoke** to disconnect just that device. It must
pair again to reconnect. Turning off remote access disconnects all devices
and cancels unused codes. The list stays available so you can still revoke
a device. See [remote access to Lever](../../lever/remote/README.md)
for Tailscale requirements and terminal commands.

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
**Refresh**. Press F5 to read the device list again.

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
If it disappears, focus moves to **Refresh**.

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

## MCP Servers

Open **MCP Servers** or run `crowbaros-studio-settings --page mcp-servers`.
Choose **Add server**, name the server and enter its command with any
arguments or its HTTPS address. Quote arguments containing spaces. Lever
runs the program directly. Use only commands and addresses you trust.

**Add field** adds an environment variable for a command or a header
for an HTTP server. Put a credential in **Private value**. The command,
address and field names are visible. Lever keeps values in the desktop
keyring. Leave a saved value blank to keep it. Changing the command or
address requires entering the values again. If the keyring is locked,
unlock the desktop and refresh with **F5**. The thread can still start
without the server.

Turn off a harness under **Where to share** to leave it out. By default,
a thread starts the server when the Agent first calls one of its tools.
Turn on **Start with each session** if the server needs to run as soon
as the harness starts.

Choose **Save server**. For an enabled server that starts on demand,
Lever connects separately to list tools when you save or import it and
to keep the list up to date.
If tools are missing, choose **Check**. It connects and counts the tools
without calling one, even when sharing is off. It also refreshes the
keyring status. The switch beside the name
turns sharing on or off. **Edit** changes the setup and **Remove** asks
before deleting the shared copy and its keyring entry. Running threads
keep their setup until they next start. Delegates limited to reading
never get shared servers.

The harness can also start a server with the same name. Both can run.
Use the [name shown for permission rules](../../lever/README.md#shared-mcp-servers)
to refer to the shared copy. Tab and Shift+Tab move among the controls.
Press Space to change a switch, Enter to activate a button or save from
a field, and Escape to cancel.

### Import from a harness

Choose **Import** to read the [harness settings](../../lever/README.md#import-from-a-harness)
and preview their servers. Look for a program, package or address to tell
servers apart. Lever hides private values and some command and address
details. Check the full original before sharing it. The preview lists
identical entries once and explains which ones Lever cannot copy.
Nothing is selected at first.

If comparing a saved server requires unlocking the keyring, you can still
choose other entries. Unlock and open **Import** again to compare that
server. For names containing spaces or dots, Lever suggests a shared
name with hyphens. You can edit it before saving.

Use Tab and Space to choose the servers to copy. If two different
setups have the same name, choose one or edit **Shared name** for each
copy. Choose **Import selected** to save them, or Escape to cancel.
Check a server before using it. If the source changes or ten minutes
pass, open **Import** again.

The original can still start with its harness and use memory. To stop
it, open the MCP settings in the harness named beside the server and
disable or remove that entry. **Remove** in Studio Settings removes
only the shared copy.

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
| F5 | Refresh a [system page](#system-pages), or read the saved appearance and the wallpapers again |
| Ctrl+F | Search the themes or the wallpapers |
| Ctrl+O | Add images on [Wallpapers](#wallpapers) |
| Delete on one of your wallpapers | Ask to move it to the Trash |
| Ctrl+Shift+I | Edit [desktop style and density](#desktop-style-and-density) |
| Ctrl+Shift+T | Edit [typography](#typography) |
| Ctrl+Shift+O | Edit [icons](#icons) |
| Ctrl+Shift+P | Edit the [cursor](#cursors) |
| Ctrl+Shift+E | Customize the theme in Theme Studio |
| Enter / Space | Activate the focused control |
| Arrow keys, Home / End in [Style & Text](#style--text) | Move among the options of a choice, or the fonts of an open list, without choosing |
| Delete on a font | Take away a font you installed or added |
| Arrow keys on a [volume bar](#sound) | Change the level by five percentage points |
| Home / End on a volume bar | Set the level to 0% or 100% |
| Up / Down in an [Input or Power](#input-and-power) list | Browse choices without applying them |
| Left / Right on the tabs or on the chips above a gallery | Open the previous or next one |
| Arrow keys on **Layout** or **Fit** | Choose the previous or next one |
| Arrow keys, Home, End, Page Up and Page Down in a gallery | Move the focus. Enter or Space applies the theme or the wallpaper |
| Up from the first row of themes, Down from the last row of wallpapers | Move between the wallpapers and the gallery on Appearance |
| Ctrl+Z | [Undo](#undo) on Appearance and Wallpapers |
| Ctrl+Q | Close, once a change on its way is saved |
| Escape | Clear a search, stop a request to the Agent, close a choice list or cancel a prompt |
| Drag title bar | Move the window |
| Double-click title bar | Maximize or restore the window |

Appearance, Wallpapers, Input, Power and Default Apps read, change and watch for external updates
through [`crowbar-actions`](../../libs/crowbar-actions/README.md)
(`appearance::apply` and `undo` with
`AppearanceWatcher::spawn_with_catalog`, `power lock` for **Lock Now**, `input get`/`set` +
`InputWatcher`, `power get`/`set` + `PowerWatcher` and
`default-apps get`/`set` + `DefaultAppsWatcher`), so changes made from
`crowbar` or the Agent appear in an open Studio Settings window without
polling or restart. `src/pages/wallpapers.rs` holds the Appearance page and changes the desktop
through its queue in `src/pages/appearance/state/`, so Themes, Style & Text and
Wallpapers show one desktop, one Undo and one set of small pictures.
The preview on the Lock Screen tab is `crowbar_ui::lock_screen::Face`, which holds the
lock screen's design. `src/pages/wallpapers/lock.rs` only feeds it. `src/fulcrum.rs`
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
`src/async_state.rs` holds the shared async page lifecycle state, `src/pages/` hosts the page-scoped GPUI modules behind
`SettingsPage` (using `crowbar_ui::TextInput` for masked Wi-Fi passphrases), and
`src/main.rs` handles window close requests, page routing and live theme
updates. `src/layout.rs` selects the layout. `src/frame.rs` draws compact
navigation and error details.

At desktop startup, the launcher reads the person's private Input and Power
files for the shell, which validates and restores them through the bounded
settings bridge before accepting live changes. They take effect after a reboot
or compositor restart without opening Settings. Invalid saved files leave the
compositor's defaults in place and are reported in the shell log.

Appearance uses the person's [saved revision](../../libs/crowbar-theme/README.md#saved-revisions).
Before the first save, the desktop shows Nullkeel Dark and Signal Feather.
Opening Settings leaves the saved desktop untouched.

`src/pages/appearance.rs` hosts the page: it loads, applies and undoes.
`tabs.rs` draws the two tabs and Undo, `themes/` the active theme, its
wallpapers and the gallery, `style/` the desktop-wide choices and
`recovery.rs` the reset. `state/` holds the saved desktop and the choices on
their way to it, for Appearance and Wallpapers alike.

The window shows a choice before it is written. `state/queue.rs` holds what is
on its way, in this order: the one write in progress, at most one Undo of it,
the choices that need a write of their own and the newest choice. Ten quick
clicks save the first and the last. A choice for the desktop gets a write of its
own when a lock screen wallpaper waits before it, because a lock screen that
stops following copies the desktop as it was then. So does a wallpaper for the
lock screen while turning **Follow desktop wallpaper** on still waits. A write
sends only what changed, so [changes made
elsewhere](../../libs/crowbar-actions/README.md#concurrent-edits) merge.
`state/choice.rs` takes each act and each result. `state/look.rs` works out
the desktop that this leads to, and that is what the window shows. The
[property tests](src/pages/appearance/state/tests/promises.rs) hold it to
these rules:

- What the window shows after the last act is what the desktop becomes. Undo
  shows the desktop it returns to before it is written.
- A wallpaper is applied to the theme it was chosen under or not at all.
- If another program changed the desktop first, a wallpaper or **Keep across
  theme changes** is given up and the window says so, also when a theme was
  chosen with it. So is every choice about the lock screen's wallpaper, its
  **Fit**, **Dim** and **Tint to theme** included: each is sent with the
  revision that the window shows. A theme alone, the desktop's **Fit**, **Dim** and
  **Tint to theme**, the lock screen's layout, clock and sign-in choices,
  and the settings in **Style & Text** merge with that change.
- One Undo takes back one change, whichever of Themes, Style & Text and
  Wallpapers made it. If it is refused, a second one behind it is dropped too.
- A step of **Dim** or **Dim clock** waits until it settles. The next
  choice, leaving the page and closing the window save it first, and Undo
  drops it.
- A refused choice goes back and later choices still count. The reason stays
  until the next choice.
- Installing, adding or removing a font or an icon pack is no such choice. It
  waits for no write and holds none up, and Undo leaves it alone. A font or a
  pack that is chosen stays chosen when it is removed.
- Closing the window waits for every choice, for the answer to **Lock Now**,
  and for images that are still copied or moved to the Trash. A refusal keeps it
  open, and a reason that was never on show brings the page forward first.

When the control with the keyboard goes away, `Settings::restore_focus` asks
the page on show for the nearest one that is left. If that one is not drawn
either, it asks again after the next frame.

Every notification makes Settings read the store again in the background, after
a write in progress has finished. That way a delayed notification or a store
whose revisions start over cannot show an older desktop.

The gallery draws the rows in view and one more on each side.
[Small pictures](../../libs/crowbar-actions/README.md#small-pictures) come from
the shared cache, the rows in view first. Until one arrives, its card shows the
sample windows on the theme's own colors.

`src/pages/wallpapers.rs` hosts the Wallpapers page and sends its changes
through the queue of Appearance. `library.rs` lists and filters the
wallpapers, `gallery.rs` draws the rows in view, `header.rs` draws the sample
and its controls and `create.rs` talks to Lever.

Fulcrum has no window animations.
`--print-settings` prints the saved appearance as `crowbar appearance get --json`
does.

Every control across
all pages is exposed in GPUI's AccessKit tree with a role, accessible name,
state, and bounds (with passphrases keeping their text out of the tree even when revealed),
and verified by `crowbar_ui::assert_window_tree` (`src/tree_tests.rs`, #542).
IME, third-party themes, and the production Settings API require separate
qualification.
An unverified picture stays pinned until you choose another wallpaper.

Owned source is MIT ([`LICENSE`](LICENSE)). The app draws with the Manrope
and IBM Plex Mono faces `crowbar-ui` embeds, which keep their OFL notices in
[`libs/crowbar-ui/fonts/`](../../libs/crowbar-ui/fonts/). See
[font provenance](../../libs/crowbar-ui/fonts/README.md).
