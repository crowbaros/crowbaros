# crowbar-portal

Base's backend for the portal's Settings and FileChooser.
It tells apps whether the desktop is dark or light and whether the person
has chosen high contrast. Base's [README](../README.md#the-portal) explains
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
keys in `org.freedesktop.appearance` describe one saved revision. The theme
and Studio Mode set `color-scheme`.

| Saved appearance | `color-scheme` |
| --- | --- |
| Dark | 1, dark |
| Light, Warm Paper | 2, light |
| Studio mode, over any theme | 1, dark, as its neutral colours are dark and foot's theme takes it |
| Nothing saved, or a file it cannot read | 1, dark, the default theme, Nullkeel Dark |

The `contrast` key is 1 for High contrast and 0 for no preference. Correcting
an unreadable private palette leaves this preference alone. A desktop trial
does not change either key.

Google Chrome follows `color-scheme` for its window and web content while it
runs, and stays light when it cannot reach the portal. Web content does not
see `contrast`. The [Chrome record](../../docs/development/google-chrome-appearance-2026-12-18.md)
covers Chrome's own themes and modes.

The backend subscribes to the [active revision](../../libs/crowbar-theme/README.md#saved-revisions)
before reading the initial values. A worker waits for filesystem
notifications, including the first save on an empty account. It publishes
both values before sending one `SettingChanged` per changed key. Switching
between two light themes with the same contrast sends no signal. Losing the
bus or the backend name stops the worker.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests need no root. Some serve the backend on a private
`dbus-daemon` of their own, with its own configuration and environment in the
system's temporary directory, which starts nothing else. They run only with
`CROWBAR_HOST_BUS_TESTS=1`, as CI sets it, and otherwise print that they were
skipped, so a test run on a person's desktop starts no bus there.

```sh
CROWBAR_HOST_BUS_TESTS=1 cargo test --locked
```
