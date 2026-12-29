# crowbar-portal

Base's backend for the portal's Settings and FileChooser.
It tells apps whether the desktop is dark or light, whether the person
has applied a high contrast theme, and how large they keep their text. Base's [README](../README.md#the-portal) explains
how it fits with the portal and GTK's backend.

For ordinary `OpenFile` and `SaveFile` requests on
`org.freedesktop.impl.portal.FileChooser`, the backend starts
`crowbaros-files --pick` as the person. It writes a JSON `Picker` to standard
input and reads a JSON `Selection` of local file URIs from standard output.
Both types live in `crowbar_protocol::picker`. Closing Files without a
selection leaves the pipe empty and returns cancellation. Closing the portal
request stops its own Files process. For a Wayland parent the picker imports
the caller's handle and closes when the parent goes away.

For a single save, Files takes the suggested folder and name, asks before
replacing a regular file and checks the choice again on confirmation. The
caller receives a local URI and does the writing. GTK's backend handles
`SaveFiles`, `current_file`, filters, additional choices, nonmodal dialogs
and other parent types with their options intact.

It serves `org.freedesktop.impl.portal.Settings` at
`/org/freedesktop/portal/desktop`, under the name
`org.freedesktop.impl.portal.desktop.crowbar`, on the person's session bus,
which starts it when the portal first asks for it. The two unsigned integer
keys in `org.freedesktop.appearance` describe one saved revision. The tone of the
applied theme sets `color-scheme`.

| Applied theme | `color-scheme` |
| --- | --- |
| Dark | 1, dark |
| Light | 2, light |
| Nothing saved, or a file it cannot read | 1, dark, the default theme, Nullkeel Dark |

The `contrast` key is 1 when the applied theme's colours are
[high contrast](../../DESIGN.md#high-contrast) ones, as in High Contrast Dark and
Light, and 0 for no preference. Correcting an unreadable private palette leaves
it at 0. A desktop trial
does not change either key.

One more key follows the person's [text size](../../libs/crowbar-theme/README.md#text-size):
`text-scaling-factor`, a double, in `org.gnome.desktop.interface`, the
namespace GTK reads it from. It is the text size over 13, moved to the
nearest factor that keeps GTK's 11 point interface font on a whole point,
so 13 px is 1.0, 11 px is 9/11 and 20 px is 17/11. Two more keys of that
namespace follow the person's [fonts](../../libs/crowbar-theme/README.md#typography):
`font-name` and `monospace-font-name`, each the chosen family at GTK's 11
points. No other key of it is served. GTK 4 apps and Chromium read it here, and Chromium
scales its whole window by it. GTK 3 apps read the same keys from
GSettings, which the [launcher](../launcher/README.md) sets to the same
factor and to the fonts the person chose.

Google Chrome follows `color-scheme` for its window and web content while it
runs, and stays light without a session bus. Web content does not see
`contrast`. The [Chrome record](../../docs/development/google-chrome-appearance-2026-12-18.md)
covers Chrome's own themes and modes.

The backend subscribes to the [active revision](../../libs/crowbar-theme/README.md#saved-revisions)
before reading the initial values. A worker waits for filesystem
notifications, including the first save on an empty account. It publishes
every value before sending one `SettingChanged` per changed key. Switching
between two light themes with the same contrast sends no signal. Losing the
bus or the backend name stops the worker.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

[`portal_settings.json`](../checks/portal_settings.json) holds every setting the
backend serves for one saved appearance. A test here compares the backend's
reply with it, and a test in [`test_void_base.py`](../test_void_base.py) gives
it to the boot check that allows no other namespace and no other GTK key. The
boot check runs only on `main`, so these two tests find a disagreement on the
pull request. Adding or removing a setting changes the backend and the file,
and `PORTAL_GTK_KEYS` or the namespaces in
[`boot_checks.py`](../boot_checks.py). `1` is an unsigned integer there and
`1.0` a double.

The tests need no root. Some serve the backend on a private
`dbus-daemon` of their own, with its own configuration and environment in the
system's temporary directory, which starts nothing else. They run only with
`CROWBAR_HOST_BUS_TESTS=1`, as CI sets it, and otherwise print that they were
skipped, so a test run on a person's desktop starts no bus there.

```sh
CROWBAR_HOST_BUS_TESTS=1 cargo test --locked
```
