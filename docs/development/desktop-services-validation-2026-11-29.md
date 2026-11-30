# Desktop services validation — November 29, 2026

The trial's app ran again on Base in the graphical guest, and each failure that
[ADR 0041](../adr/0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md)
records now passes ([issue #457](https://github.com/crowbaros/crowbaros/issues/457)).
The app is an Electron desktop app from a vendor, on Electron 44.10.1 and
Chromium 152.0.7977.169. Its name and its vendor are left out of this record.

Base was built from `main` at `f7e66baa57c67208239f535b99897080d36f4095`, a
clean checkout, with all six of #449's changes merged: the session bus (#468),
the locale (#469), `xdg-foreign` (#470), the portal (#471), the keyring (#472),
and notifications (#473). The guest booted that image under UEFI with
`virtio-gpu` at 1280×960, from `lab/void/guest.py`, and was driven with
`lab/void/desktop_session.py`. Times in the captures are the guest's clock, in
UTC.

## What was seen

| Failure in the trial, on `b1bd4a74` | Now, on `f7e66baa` |
| --- | --- |
| 15 to 18 bus errors at each start | No bus error at either of two starts |
| Electron reported encryption not available | Available after the unlock, with the keyring Base unlocked; no second prompt |
| A notification program from Void could not draw | A notification from the app's Electron is drawn by the shell |
| The app drew light on a dark desktop | It draws dark, and follows Light and Dark while it runs |
| The portal's picker was not attached to the app's window | The picker is the app's window's child: it opens over it and stays above it |

## How it ran

The app ran as the trial ran it: the vendor's AppImage, checked against the
release's digest, copied into the person's `~/Applications`, and mounted with
FUSE at each start, with no flags of our own. Its desktop entry was in the
person's home, at `~/.local/share/applications/`, as
[ADR 0040](../adr/0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md)
puts one, with `Exec` set to the AppImage.

1. The guest booted locked. The person's password, typed at the lock screen,
   unlocked the desktop. The unlock helper's log:

   ```text
   UNLOCK ok=true
   KEYRING unlocked
   ```

   The keyring's `login` collection then answered `Locked` with `false` on the
   session bus.
2. The app was started through the launcher service: the shell's account sent
   the launcher's socket `{"op":"launch","desktop":"…/trial-app.desktop"}`, the
   request the shell sends when a person picks an app. The launcher replied
   `{"ok":true}` and started the app with `gio launch`, in the apps'
   environment. The app's process had `DBUS_SESSION_BUS_ADDRESS`,
   `XDG_CURRENT_DESKTOP`, `XDG_RUNTIME_DIR`, `WAYLAND_DISPLAY`, `LANG`, and the
   rest of that environment, and nothing set by hand.
3. A small Electron program of ours, the probe, ran on the app's own Electron:
   an unpacked copy of the AppImage with the probe in place of the app's code,
   started with `crowbar-launcher as-app`, the launcher's environment for apps.
   It printed what `safeStorage`, `Notification`, and `nativeTheme` report, and
   sent one notification.
4. The person's appearance was saved as Light, then as Dark, as Studio Settings
   writes `appearance.json`, with the app running.
5. In the app, Add project, then Local folder, then Open in Files opened a file
   picker through the portal. It was opened twice.
6. The app was stopped and started again through the launcher.

## No bus error at start

The app's output at its first start was 98 lines in `/var/log/crowbar-apps.log`.
None mentions D-Bus. The one error line is about video decoding, and the trial
had it too:

```text
[ERROR:media/gpu/vaapi/vaapi_wrapper.cc:1801] vaInitialize failed: unknown libva error
```

The second start, after the app was stopped, wrote 86 lines, with the same one
error line and no line about D-Bus. In the trial, each start logged 15 to 18
`Failed to connect to the bus` errors and as many failed `NameHasOwner` calls.

Later in the run, two lines from Chromium's D-Bus code did appear, one for each
time the picker was cancelled:

```text
[ERROR:components/dbus/xdg/request.cc:169] Request cancelled by user.
```

They are the portal's answer to Cancel, not a fault of the bus.

## Secret storage after an unlock

The app logs which store it asks for, and asks for it by name:

```text
INFO (#1): linux password store configured
  passwordStore: gnome-libsecret
  xdgCurrentDesktop: CrowbarOS
INFO (#1): safe storage ready
  backend: gnome_libsecret
```

The trial logged the same two lines while encryption failed, so they show
which store the app chose, not that it works. Two things show that it works.

**The app keeps its key in the keyring.** After the first start, the `login`
collection held an item the app made, labelled `Chromium Safe Storage`, with
the schema `chrome_libsecret_os_crypt_password_v2` and the app's name as its
`application`. Beside it was Chromium's `Chrome Safe Storage Control` item,
which Chromium writes to check that the keyring is unlocked. At the second
start the collection still held the same items, so the app read the key it had
stored.

**Electron's own answer**, from the probe on the app's Electron, started with
the switch the app uses, `--password-store=gnome-libsecret`:

```json
{"electron":"44.10.1","chrome":"152.0.7977.169","passwordStoreSwitch":"gnome-libsecret",
 "dbusSession":"unix:path=/run/user/1003/bus","backend":"gnome_libsecret",
 "encryptionAvailable":true,"cipherPrefix":"v11","cipherContainsPlaintext":false,
 "roundTrip":true,"notificationSupported":true,"shouldUseDarkColorsAtReady":false}
```

`isEncryptionAvailable()` is true, a string encrypts to `v11` ciphertext that
does not contain it, and it decrypts back. In the trial, without a session
bus, the same probe and switch gave `"encryptionAvailable":false`.

**No second prompt.** The person typed one password, at the lock screen. No
prompt opened at any point: the captures show none, and the session bus never
started `gcr-prompter`, GNOME's prompt for a keyring password. The bus logs
each service it starts to the launcher's log.

**An Electron app that names no store still gets none.** Started without the
switch, the probe reported `"backend":"basic_text"` and
`"encryptionAvailable":false`. Electron picks its store from the desktop's
name, and does not know `CrowbarOS`. ADR 0041 saw this in the trial. The
trial's app is not affected, because it asks for `gnome-libsecret` itself.

## A notification appears in the shell

The app sent no notification of its own while nobody was signed in to it, so
the probe sent one, through Electron's `Notification` on the app's Electron.
Electron reported `notificationSupported` true and the event `show`. The
notification service took it from the session bus and passed it to the shell,
which drew a card at the top right and logged:

```text
SHELL notifications connected uid=1003
SHELL notification show id=5 app="electron-probe" urgency=normal stays=8000ms
```

Each of the five notifications sent in the run, by the trial's probe once and
by ours four times, was logged by the shell as shown and, 8 seconds later, as
hidden with `reason=expired`.
`notify-send` was not needed.

![The shell's notification card at the top right, over the app's dark window](assets/desktop-services-2026-11-29/04-notification-card.jpg)

## The app draws dark on a dark desktop

The desktop was Dark, and the portal answered `color-scheme` with `1`, dark,
before the app started. The app drew dark. In the trial the same app, at the
same screen, drew light:

| Before: the trial, on `b1bd4a74` | After: this run, on `f7e66baa` |
| --- | --- |
| ![The app's window, light, on the dark desktop](assets/desktop-services-2026-11-29/01-before-light-on-dark.jpg) | ![The app's window, dark, on the dark desktop](assets/desktop-services-2026-11-29/02-after-dark-on-dark.jpg) |

When Light was saved, the portal answered `2`, and the running app turned light
within seconds, with the shell. When Dark was saved again, it turned dark. The
same process ran throughout.

![The app's window, light, on the light desktop](assets/desktop-services-2026-11-29/03-light-on-light.jpg)

The probe shows the same from inside Electron. `nativeTheme.shouldUseDarkColors`
is false at `ready` and turns true as soon as the portal answers:

```text
PROBE theme-updated {"shouldUseDarkColors":false}
PROBE theme-updated {"shouldUseDarkColors":true}
PROBE after-3s {"shouldUseDarkColors":true}
```

## A picker from the portal opens attached to the app's window

Open in Files asked the portal for a folder. The portal's GTK backend opened
its picker, a window with the app ID `xdg-desktop-portal-gtk` and the title
`Open File`, which took the keyboard. The picker is wider and taller than the
app's window, so Fulcrum centred it over the app's window as far as the screen
allowed: its centre is within 7 pixels of the app's, across, and its frame
stays on screen. In the trial it opened near the top left of the screen, not
centred over the app.

![The portal's picker, centred over the app's window](assets/desktop-services-2026-11-29/05-picker-over-the-app.jpg)

To see the stacking, the picker was moved aside with Super and a drag, and the
app's window was clicked. The app took the keyboard: Fulcrum's snapshot named
it the active window, and its border and the bar's title changed to it. The
picker stayed above it. Fulcrum raises a window that is clicked, and a window
with no parent would have gone under it.

![The app's window has the keyboard, and the picker stays above it](assets/desktop-services-2026-11-29/06-picker-stays-above-the-focused-app.jpg)

The backend logs to the launcher's log. In the trial it warned:

```text
xdg-desktop-portal-gtk-WARNING **: Unhandled parent window type
xdg-desktop-portal-gtk-WARNING **: Failed to associate portal window with parent window
```

This time it logged neither. For the second opening, the backend was started
again by hand with `WAYLAND_DEBUG=1`, as the launcher starts an app, to log
what it asked of Fulcrum. It imported the window the app had exported, made it
the parent of the picker, and was never told the import was destroyed:

```text
-> xdg_toplevel#28.set_title("Open File")
-> xdg_toplevel#28.set_app_id("xdg-desktop-portal-gtk")
-> zxdg_importer_v2#11.import_toplevel(new id zxdg_imported_v2#29, "<handle>")
-> zxdg_imported_v2#29.set_parent_of(wl_surface#22)
```

`wl_surface#22` is the picker's surface. The handle is the app's, a random
token, left out here.

## What could not be run, and what was done differently

- **The shell's launcher was not clicked.** The shell lists system entries,
  and cannot read the person's, which is where ADR 0040 puts a vendor app's.
  The app was started with the launcher service's `launch` request, which is
  what the shell sends when an app is picked.
- **Nobody signed in to the app.** No account's secret was stored. The keyring
  item the app made, the app finding it at its next start, and the probe's
  round trip on the app's Electron are the evidence for secret storage.
- **The notification came from the probe, not from the app.** The app had
  nothing to say without a sign-in. The probe used Electron's own
  `Notification` on the app's Electron, which is what the app would use.
- **The probe** is ours: an unpacked copy of the AppImage with the probe in
  place of the app's code. It is not in the repository.
- **The picker's protocol log** comes from its second opening, with the backend
  started again by hand under `WAYLAND_DEBUG=1`. The first opening, with the
  backend as the bus started it, gave the captures and the stacking check.
  Restarting the backend also stopped `xdg-desktop-portal`, which the bus
  started again when the app next asked.
- **The picker drew light.** Its GTK takes its theme from GTK's settings,
  which Studio Settings writes when it saves. Here the appearance was written
  directly, as Studio Settings writes `appearance.json`, and no GTK settings
  were written. Whether the picker draws dark after Studio Settings saves Dark
  was not checked.
- **A file was not picked.** Both pickers were cancelled. The portal's own
  check covers a file chosen and returned.
- **The desktop check and Base's boot check were not run.** This record covers
  the trial's app alone.
- **One run.** Each criterion was seen in one boot of one image.

The captures are cropped and masked: the inside of the app's window and the
bar's title are blurred, to leave out the app's name and branding, and keep
its colours.
