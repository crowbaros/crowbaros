# Studio Settings

The first Rust/GPUI Settings surface: Dark, Light, and Warm Paper previews,
neutral Studio Mode, explicit Save/Undo, keyboard navigation, inline errors,
and unsaved-close protection. Its source and preference model carry forward;
the Fedora RPM and Hyprland startup hook are
[archived](../../docs/archive/fedora-workflow/README.md).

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

On Base, the person opens Settings from the shell's launcher, and Base's
launcher service starts it as the person's account. The
[desktop check](../../lab/void/README.md#the-desktop-check) does the same on a
copy of Base's image. For a same-user rendering experiment, run it in a
development Wayland session. It has also rendered on
[Void/NVIDIA](../../docs/research/compositor-nvidia-2026-11-15.md). The earlier
[Settings validation](../../docs/development/studio-settings-validation-2026-11-14.md)
is retained as dated evidence.

Save keeps appearance in the person's home, the shell follows the theme they
saved, and a reboot keeps it. CrowbarOS's compositor has no animations:
Settings keeps the reduced-motion preference for other desktops and says it
has no effect here. The desktop check covers Save, Undo, and the theme kept
across a reboot.

Changing reduced motion keeps the active theme and background, including a
theme made in Theme Studio. Studio Mode keeps window chrome gray and preserves muted status and terminal colors.
Turn it off to preview the original colors again. Choosing Dark, Light or
Warm Paper explicitly replaces the installed theme when you save. Choosing
a built-in wallpaper also applies the built-in preset and clears the
separate picture. Opening Settings and choosing **Reload saved** read the
saved appearance and resolve the palette in the background. You can leave
the page or close the window while the controls load.

## Storage & Snapshots

Open **Storage** to see mounted disks, free space, the Btrfs root and its
read-only system snapshots. Studio Settings lists snapshots through
[`crowbar-actions`](../../libs/crowbar-actions/README.md) (`snapshots list`),
which asks Base's root helper with no password and no `sudo` rule. Each entry
shows its creation time and the space Btrfs charges exclusively to it. Btrfs
may temporarily have no size estimate while it rescans quotas.

Enter a unique name and choose **Create snapshot…**, or choose **Restore…**
beside the snapshot you want. Names start with a letter or digit and can
also contain hyphens and underscores, up to 48 ASCII characters. Studio
Settings calls `snapshots create` or `snapshots restore` in `crowbar-actions`,
and Base's root helper raises Fulcrum's ask with the exact change: no
terminal and no password. Press `Ctrl+Alt+Enter` or click **Yes** once the
ask is ready; `Escape` or **No** cancels and changes nothing. Studio Settings
refreshes the inventory after the person answers.

A staged restore takes effect at the next boot. The person's home stays
mounted from its permanent subvolume, including changes made after staging.
Older shared-home images can display storage usage but cannot stage a restore.

## Controls and preferences

| Input | Action |
| --- | --- |
| Tab / Shift+Tab | Move visible focus |
| Enter / Space | Activate the focused control |
| Ctrl+S | Save or apply draft changes on the active page (Appearance or Displays) |
| Ctrl+Z | Undo draft changes on the active page (Appearance or Displays) |
| Ctrl+Q | Close with unsaved-change protection |
| Escape | Cancel the close confirmation or active Wi-Fi passphrase prompt |
| Drag title bar | Move the window |
| Double-click title bar | Maximize or restore the window |

Appearance, Input, and Power read, change, and watch for external updates
through [`crowbar-actions`](../../libs/crowbar-actions/README.md)
(`appearance get`/`set` + `AppearanceWatcher`, `input get`/`set` +
`InputWatcher`, and `power get`/`set` + `PowerWatcher`), so changes made from
`crowbar` or the Agent appear in an open Studio Settings window without
polling or restart. `src/fulcrum.rs`
provides the `FulcrumControl` port for the Displays page and finds the
`CROWBAR_DISPLAY_SOCKET` settings bridge, whose display requests and replies
are `crowbar_actions::displays`, `src/displays.rs` holds the page's layout
arithmetic, `src/dbus_props.rs` shares D-Bus `ObjectManager` property
helpers between `src/network.rs` (Ethernet via `ip -j` and Wi-Fi via `iwd` D-Bus,
passing passphrases only in memory through an `iwd` Agent callback and never
logging them) and `src/bluetooth.rs` (BlueZ D-Bus `org.bluez`), `src/sound.rs`
manages PipeWire sinks/sources through `wpctl` and tracks external changes via
`pw-mon`, `src/default_apps.rs` reads installed `.desktop` entries and updates
`$XDG_CONFIG_HOME/mimeapps.list` atomically, `src/system_info.rs` reads live
host, OS, kernel, CPU, memory, GPU, and root disk summaries for the About page,
`src/async_state.rs` holds the shared async page lifecycle state, `src/theme.rs`
maps brand tokens, `src/pages/` hosts the page-scoped GPUI modules behind
`SettingsPage` (using `crowbar_ui::TextInput` for masked Wi-Fi passphrases), and
`src/main.rs` handles window close requests, sidebar routing, live theme subscription,
and close-guard orchestration.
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
and the draft stays open. Theme and wallpaper choices count separately.
Reload to pick up the saved choice. If a newer choice arrives while
Settings is saving, Settings checks the saved values again and keeps
any warning about the save visible.
Fulcrum has no animations, so Save
keeps the motion preference in the revision and asks nothing of the compositor.
`--print-settings` reads preferences headlessly.

Studio Mode is neutral styling, not display calibration. Every control across
all ten pages is exposed in GPUI's AccessKit tree with a role, accessible name,
state, and bounds (with passphrases keeping their text out of the tree even when revealed),
and verified by `crowbar_ui::assert_window_tree` (`src/tree_tests.rs`, #542).
IME, third-party themes, and the production Settings API require separate
qualification. The shell follows saved preferences, including Studio Mode.
Viewer can set a custom wallpaper. Choosing a built-in wallpaper here and
saving removes that override, including when choosing the same built-in
wallpaper again. A save that changes only theme or motion preserves it.

Owned source is MIT ([`LICENSE`](LICENSE)). The app draws with the Manrope
and IBM Plex Mono faces `crowbar-ui` embeds, which keep their OFL notices in
[`libs/crowbar-ui/fonts/`](../../libs/crowbar-ui/fonts/). See
[font provenance](../../libs/crowbar-ui/fonts/README.md).
