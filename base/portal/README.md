# crowbar-portal

Base's backend for the portal's Settings
([ADR 0041](../../docs/adr/0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md)).
It tells apps whether the desktop is dark or light. Base's
[README](../README.md#the-portal) says how it fits with the portal and GTK's
backend.

It serves `org.freedesktop.impl.portal.Settings` at
`/org/freedesktop/portal/desktop`, under the name
`org.freedesktop.impl.portal.desktop.crowbar`, on the person's session bus,
which starts it when the portal first asks for it. It has one setting,
`org.freedesktop.appearance` `color-scheme`:

| Saved appearance | `color-scheme` |
| --- | --- |
| Dark | 1, dark |
| Light, Warm Paper | 2, light |
| Studio mode, over any theme | 1, dark, as its neutral colours are dark and foot's theme takes it |
| Nothing saved, or a file it cannot read | 1, dark, the default theme, Nullkeel Dark |

It reads the appearance with `crowbar-theme`'s store, from the files Studio
Settings saves in `~/.config/crowbaros`. Every 600 ms it looks at whether the
newer of those files has changed. When the scheme it gives has changed, it
sends `SettingChanged` once, and the portal passes that on to apps. It stops
when the session bus does.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests need no root. Two of them serve the backend on a private
`dbus-daemon` of their own, with its own configuration and environment in the
system's temporary directory, which starts nothing else. They run only with
`CROWBAR_HOST_BUS_TESTS=1`, as CI sets it, and otherwise print that they were
skipped, so a test run on a person's desktop starts no bus there.

```sh
CROWBAR_HOST_BUS_TESTS=1 cargo test --locked
```
