# `crowbar-actions` and the `crowbar` command

The library of CrowbarOS OS actions and the `crowbar` command that exposes them
at a terminal, at a console, over SSH, and to Lever's tool server.

## Decisions settled by the first slice (#552)

Future slices (the remaining Studio Settings pages, apps/windows/workspaces,
vendor apps, `crowbar-snapshots`, services, and system acts) follow these
conventions:

1. **Crate location and packaging.** The library is `libs/crowbar-actions/`,
   and the command is the crate inside it, [`cli/`](cli/README.md):
   - Library: `crowbar_actions` (package `crowbar-actions`), linked directly
     by CrowbarOS apps (such as `apps/studio-settings`). It builds no binary.
   - Command: `crowbar` (package `crowbar-cli`, in `cli/`), installed by Base
     at `/usr/local/bin/crowbar`. It links this library and the vendor-app
     engine, [`crowbar-vendor-apps`](../crowbar-vendor-apps/README.md), and
     hands that engine to dispatch.
   - Zero heavyweight CLI dependencies: arguments and JSON schemas are defined
     in plain Rust alongside each action's typed structs.
2. **Action names.** Every action has a two-word lowercase name:
   `<thing> <act>` (kebab-case words).
   - Appearance actions:
     - `appearance get` (`mutates: false`, `needs_root: false`)
     - `appearance set` (`mutates: true`, `needs_root: false`)
     - `appearance sync` (`mutates: true`, `needs_root: false`)
     - [`appearance reset`](#recover-a-readable-desktop) (`mutates: true`, `needs_root: false`)
     - [`theme list`](#themes-and-backgrounds) (`mutates: false`,
       `needs_root: false`) reads the catalog and the saved selection.
     - [`theme favorite`](#themes-and-backgrounds) (`mutates: true`,
       `needs_root: false`) adds or removes a catalog favorite.
     - [`theme preview` and `theme cancel`](#desktop-previews)
       (`mutates: true`, `needs_root: false`) start and end a desktop trial.
     - [`theme suggest`](#warmer-suggestions) (`mutates: true`, `needs_root: false`)
       prepares three private drafts or dismisses a set.
     - [`theme artwork`](#agent-artwork) (`mutates: true`, `needs_root: false`)
       checks Lever, generates or imports a picture for review and handles Keep or Discard.
     - `theme apply`, `wallpaper set` and `wallpaper next`
       (`mutates: true`, `needs_root: false`) apply a catalog design,
       [add and apply a chosen draft](#apply-a-draft) or choose a background.
     - [`wallpaper pin` and `wallpaper follow`](#personal-pictures)
       (`mutates: true`, `needs_root: false`) pin a local image across
       themes or return to the theme's own wallpaper.
     - [`profile list` and `profile compare`](#appearance-profiles) (`mutates: false`, `needs_root: false`)
     - [`profile save` and `profile apply`](#appearance-profiles) (`mutates: true`, `needs_root: false`)
     - [`appearance history`](#history-and-undo) (`mutates: false`, `needs_root: false`)
     - `appearance pin`, `appearance remove`, `appearance restore` and
       `theme undo` (`mutates: true`, `needs_root: false`)
     - [`theme validate`](#theme-validation) (`mutates: false`,
       `needs_root: false`) checks a local bundle offline.
     - [`theme export`](#export-a-theme) (`mutates: true`,
       `needs_root: false`) reviews a portable design and writes a new
       folder on confirmation.
     - [`theme download` and `theme install`](#install-a-theme)
       (`mutates: true`, `needs_root: false`) save a pinned archive or
       add a checked release to the catalog. Apply stays separate.
     - [`theme update`](#review-theme-updates) (`mutates: true`,
       `needs_root: false`) compares installed releases and confirms
       updates, pins and rollback.
   - App actions:
     - `apps list` (`mutates: false`, `needs_root: false`) — lists startable
       desktop applications from `~/.local/share/applications` and
       `$XDG_DATA_DIRS` (defaulting to `/usr/local/share:/usr/share`), with
       each app's ID, localized name,
       description, and declared `MimeType` entries, using the same XDG
       precedence, masking, visibility, locale, and `TryExec` rules as the
       shell's launcher.
     - `apps start` (`mutates: true`, `needs_root: false`) — starts an app by
       its desktop entry ID (optionally with `files` or a `link`). Called by a
       thread, it starts the thread's own app, whose windows open in the
       thread's Agent's workspace; with `for: "person"` (`--for person`), the
       person's app on the person's workspace. Called by the person, it starts
       the person's app. See [Apps](#apps) below.
     - `apps open-folder` (`mutates: true`, `needs_root: false`) opens an
       absolute directory in Files or a terminal. It uses the same `for`
       choices and keyboard protection as `apps start`.
   - [Default apps](#default-apps) run as the person. `default-apps get`
     lists the current apps and eligible choices. `default-apps set`
     saves one category.
   - [Nearby transfers](#nearby-transfers) run as the person.
     `transfer status` and `transfer devices` read state. `transfer set`
     changes settings and `transfer send` starts a transfer.
   - [`git clone`](#clone-a-git-repository) (`mutates: true`,
     `needs_root: false`) checks out a repository into a new folder.
   - [Copies of the system](#copies-of-the-system) need no root.
     `system-copy create`, `system-copy run` and `system-copy discard`
     change only a copy. `system-copy list` and `system-copy changes` read.
     [Bringing changes to the real system](#bring-changes-to-the-real-system)
     does: `system-copy apply` and `system-copy undo` (`mutates: true`,
     `needs_root: true`) go behind Fulcrum's ask. `system-copy applied`
     (`mutates: false`, `needs_root: true`) lists what they did.
   - Input actions:
     - `input get` (`mutates: false`, `needs_root: false`) — reads keyboard
       layout, key repeat rate/delay, pointer speed, and natural scrolling live
       from Fulcrum's settings bridge (`CROWBAR_DISPLAY_SOCKET`) when available,
       or from `$XDG_CONFIG_HOME/crowbaros/input.json`.
     - `input set` (`mutates: true`, `needs_root: false`) — validates inputs
       strictly against Fulcrum's bounds, applies live via Fulcrum's settings
       bridge when configured, and saves `input.json` atomically under
       `input.lock`.
   - [Sound actions](#sound) run as the person and need no root.
     `sound get` lists outputs and inputs. `sound set` picks a default
     device, changes a volume or mutes or unmutes one device.
   - [Bluetooth actions](#bluetooth) run as the person and need no root.
     `bluetooth get` lists the adapter and its devices. `bluetooth set`
     turns the adapter on or off. `bluetooth scan` looks for devices.
     `bluetooth pair`, `bluetooth connect`, `bluetooth disconnect` and
     `bluetooth remove` act on one device.
   - [Network actions](#network) run as the person and need no root.
     `network get` reads the wired interfaces and Wi-Fi. `network set`
     turns the radio on or off. `network scan`, `network connect`,
     `network disconnect` and `network forget` act on Wi-Fi networks.
   - [Display actions](#displays) go to Fulcrum and need no root.
     `displays list` reads each connected display. `displays configure`
     sets one display's mode, place or scale. `displays keep` and
     `displays revert` end a mode's trial.
   - [Screen recording](#screen-recording) needs no root. `record start`,
     `record stop`, `record status`, `record pause`, `record resume` and
     `record discard` are the person's alone.
   - [Spelling](#spelling) needs no root. `spelling get` reads the
     preference. `spelling set`, `spelling add` and `spelling remove`
     save an explicit choice.
   - [Time format](#time-format) needs no root. `time-format get` reads
     whether times show in 12-hour or 24-hour. `time-format set` saves
     the choice.
   - [Time zone suggestions](#time-zone-suggestions) need no root.
     `zone-suggestions get` reads the setting and `zone-suggestions set`
     turns it on or off.
   - Power actions:
     - `power get` (`mutates: false`, `needs_root: false`) — reads idle screen
       lock and suspend timers live from Fulcrum's settings bridge when
       available, or from `$XDG_CONFIG_HOME/crowbaros/power.json`.
     - `power set` (`mutates: true`, `needs_root: false`) — validates
       `lock_after_secs` (`0..=7200`) and `suspend_after_secs` (`0..=14400`),
       applies live via Fulcrum's settings bridge when configured, and saves
       `power.json` atomically under `power.lock`.
     - `power restart`, `power off`, and `power sleep` (`mutates: true`,
       `needs_root: true`) — run Void's `reboot`, `poweroff`, or `zzz` through
       Base's root helper behind Fulcrum's ask. `power sleep` locks the desktop
       first and returns when the machine wakes. Quick Settings reaches them
       through Base's launcher (`crowbar_actions::power::run_act`).
   - Idle-art actions:
     - `idle-art get` (`mutates: false`, `needs_root: false`) — reads the saved
       Fjord playback choices from `$HOME/.config/murmuration/idle.json`.
       The launcher starts before the person's shell, so `XDG_CONFIG_HOME`
       does not redirect these actions or Studio's watcher. The answer separates
       automatic starts (`enabled`) from a verified player and pack
       (`installed`). A manual start only needs the verified pair and
       an eligible desktop.
     - `idle-art set` (`mutates: true`, `needs_root: false`) — saves choices
       atomically under `idle.lock`. A playback choice enables automatic
       starts. Changing only `wake_on_mouse` leaves automatic starts alone.
       `fixed` holds the camera still. `natural` omits spectacles.
       The lock covers reading and merging the saved choices. Studio Settings
       checks its displayed choices under the same lock before saving.
     - `idle-art disable` (`mutates: true`, `needs_root: false`) — stops
       automatic starts and keeps custom settings for **Start Screensaver**
       in the launcher. With default choices, the file is removed.
   - Snapshot actions:
     - `snapshots list` (`mutates: false`, `needs_root: true`) — lists read-only
       Btrfs system snapshots and any pending rollback through Base's root
       helper (`/run/crowbar-root-helper/socket`, or
       `CROWBAR_ROOT_HELPER_SOCKET` for tests) with no password and no ask.
     - `snapshots create <label>` and `snapshots restore <label>` (`mutates:
       true`, `needs_root: true`) — make a read-only snapshot of the system
       files, or stage one to restore at the next boot, through Base's root
       helper behind one Fulcrum ask each. The person's home is never in a
       snapshot and stays as it is on a restore.
   - Software actions (see [Software](#software) below):
     - `software search` (`mutates: false`, `needs_root: false`) — searches
       Void's repositories for packages matching a name or description as the
       person with no root and no ask (`crowbar software search <query> [--limit <1..500>]`),
       returning each match's version, description, and installed version if
       installed.
     - `software show` (`mutates: false`, `needs_root: false`) — shows one Void
       package's repository version, description, installed and download sizes,
       license, homepage, repository, architecture, and whether and what
       version is installed, as the person with no root and no ask
       (`crowbar software show <package>`).
     - `software install` (`mutates: true`, `needs_root: true`) — installs one
       or more Void packages through Base's root helper behind Fulcrum's ask
       (`crowbar software install <pkg>... [--sync true|false]`), streaming
       XBPS output directly from the root helper to stdout/stderr in human mode
       or returning a typed JSON result in `--json` mode.
     - `software remove` (`mutates: true`, `needs_root: true`) — recursively
       removes one or more Void packages (`xbps-remove -Ry`) through Base's
       root helper behind Fulcrum's ask (`crowbar software remove <pkg>...`).
     - `software update` (`mutates: true`, `needs_root: true`) — syncs
       repositories and applies all pending system package updates
       (`xbps-install -Suy`) through Base's root helper behind Fulcrum's ask.
   - Vendor app actions (see [Vendor apps](#vendor-apps) below):
     - `vendor-apps list` (`mutates: false`, `needs_root: false`) — lists
       every known vendor-app recipe (shipped in `/usr/share/crowbaros/recipes`
       and the person's own in `~/.config/crowbaros/recipes`, plus any
       installed app whose recipe is missing), with installed status and
       reported version (`crowbar vendor-apps list`).
     - `vendor-apps show` (`mutates: false`, `needs_root: false`) — shows one
       vendor app's recipe details, TOML source, installed version, and any
       `[root]` acts (`crowbar vendor-apps show <name>`).
     - `vendor-apps save` (`mutates: true`, `needs_root: false`) — validates
       and atomically writes a person's recipe to
       `~/.config/crowbaros/recipes/<name>.toml` from a typed `recipe` object
       or raw `toml`, with optional `check_release = true` to verify the live
       upstream release, asset, and checksum before saving.
     - `vendor-apps install` (`mutates: true`, `needs_root: false`) — carries
       out a recipe as the person; if the recipe declares `[root]` acts, sends
       the whole ordered list to Base's root helper behind one Fulcrum ask
       before downloading or modifying anything in home, and runs nothing on a
       `no`.
     - `vendor-apps remove` (`mutates: true`, `needs_root: false`) — removes
       an installed vendor app's files, links, install-step paths, and launcher
       entries while keeping its own settings/data; runs recorded `root_remove`
       commands behind one Fulcrum ask first, and removes nothing on a `no`.
     - `vendor-apps update` (`mutates: true`, `needs_root: false`) — updates
       installed vendor apps that do not update themselves (all, or named ones).
     - `vendor-apps check` (`mutates: false`, `needs_root: false`) — looks up
       the latest release of those apps as `update` does and installs nothing,
       saying which have a newer release and whether each is running
       (`crowbar vendor-apps check [<name>...]`).
   - Service actions (see [Services](#services) below):
     - `services list` (`mutates: false`, `needs_root: false`) — every runit
       service enabled in `/var/service`, with its state, process, how long
       it has been in that state, and, for a service Base keeps up, what it
       is, read from Base's report with no root and no ask
       (`crowbar services list`).
     - `services show` (`mutates: false`, `needs_root: false`) — one service
       from the same report (`crowbar services show <name>`).
     - `services start`, `services stop`, and `services restart`
       (`mutates: true`, `needs_root: true`) — run `sv` on the service
       through Base's root helper behind Fulcrum's ask
       (`crowbar services <start|stop|restart> <name>`). Stopping or
       restarting a service Base keeps up is refused before any ask.
   - `diagnostics core` (`mutates: true`, `needs_root: true`) — copies one
     core dump from `/var/log/crowbar-cores`, where Base keeps them for root
     alone, to `~/.cache/crowbaros/cores/<name>`, through Base's root helper
     behind Fulcrum's ask (`crowbar diagnostics core <name>`; see
     [Diagnostics](#diagnostics) below).
   - Time zone and clock actions ([`src/time_zone.rs`](src/time_zone.rs)):
     - `time-zone get` and `time-zone list` (`mutates: false`,
       `needs_root: false`) — the machine's zone, and the zones it can be set
       to, by city, or those that match a search
       (`crowbar time-zone list sweden`).
     - `time-zone set` (`mutates: true`, `needs_root: true`) — points
       `/etc/localtime` at a zone the system has, through Base's root helper
       (`crowbar time-zone set Europe/Paris`). The person's own program on the
       desktop needs no ask. A thread's change goes behind Fulcrum's ask, as
       does one from a program the session bus started.
     - `clock status` (`mutates: false`, `needs_root: false`) — whether the
       clock follows a time server and when one last set or confirmed it, as
       [chrony](src/chrony.rs) says.
   - Window and workspace actions,
     through Fulcrum's `crowbar_windows_v1` and the settings bridge
     ([Windows and workspaces](#windows-and-workspaces) below).
     - [Window placement](#window-placement) exposes `windows placement-get`,
       `windows placement-set`, `windows placement-capture` and `windows placement-reset`.
       Only the first is read-only. None needs root.
     - `windows list` (`mutates: false`, `needs_root: false`) — each window's
       ID, app, title, workspace, and display, whether it has the keyboard, and
       whether it is minimized, as the desktop context gives them, never what a
       window holds, and the workspace that shows (`crowbar windows list`). A
       window in its thread's Agent's workspace has workspace 0, which the table
       shows as `agent`.
     - `workspaces show` (`mutates: true`, `needs_root: false`) — shows a
       workspace, 1 to 9 (`crowbar workspaces show <1..9>` or
       `--workspace <1..9>`).
     - `windows move` (`mutates: true`, `needs_root: false`) — moves a window
       to a workspace; the workspace that shows does not change
       (`crowbar windows move <window> <1..9>` or
       `--window <0x...> --workspace <1..9>`).
     - `windows focus` (`mutates: true`, `needs_root: false`) — shows the
       window's workspace, unminimizes it if minimized, raises it, and gives it
       the keyboard (`crowbar windows focus <window>` or `--window <0x...>`).
     - `windows close` (`mutates: true`, `needs_root: false`) — asks the
       window to close as its own close (Super+W) would; the app may ask the
       person first, or refuse (`crowbar windows close <window>` or
       `--window <0x...>`).
     - `windows minimize` (`mutates: true`, `needs_root: false`) — hides the
       window in place on its workspace, preserving its workspace and layout
       mode (`crowbar windows minimize <window>` or `--window <0x...>`).
     - `windows unminimize` (`mutates: true`, `needs_root: false`) — restores
       a minimized window in place on its workspace without switching
       workspaces or moving the person's keyboard
       (`crowbar windows unminimize <window>` or `--window <0x...>`).
   - When Lever turns an action into an MCP tool on its `crowbar` tool server,
     the tool name is `<thing>_<act>` with hyphens normalized to underscores
     (for example `appearance_get`, `appearance_set`, `appearance_sync`,
     `appearance_history`, `appearance_pin`, `appearance_remove`, `appearance_restore`,
     `profile_list`, `profile_save`, `profile_compare`, `profile_apply`,
     `theme_list`, `theme_apply`, `theme_undo`, `theme_validate`,
     `theme_download`, `theme_install`,
     `wallpaper_set`, `wallpaper_next`, `wallpaper_pin`, `wallpaper_follow`,
     `apps_list`, `apps_start`, `git_clone`, `sound_get`, `sound_set`,
     `bluetooth_get`, `bluetooth_set`, `bluetooth_scan`, `bluetooth_pair`,
     `bluetooth_connect`, `bluetooth_disconnect`, `bluetooth_remove`,
     `network_get`, `network_set`, `network_scan`, `network_connect`,
     `network_disconnect`, `network_forget`,
     `displays_list`, `displays_configure`, `displays_keep`, `displays_revert`,
     `record_start`, `record_stop`, `record_status`,
     `record_pause`, `record_resume`, `record_discard`,
     `input_get`, `input_set`, `power_get`, `power_set`, `power_restart`,
     `power_off`, `power_sleep`, `snapshots_list`, `snapshots_create`,
     `snapshots_restore`, `software_search`, `software_show`,
     `software_install`, `software_remove`,
     `software_update`, `windows_list`, `workspaces_show`, `windows_move`,
     `windows_focus`, `windows_close`, `windows_minimize`,
     `windows_unminimize`, `services_list`, `services_show`,
     `services_start`, `services_stop`, `services_restart`, `vendor_apps_list`,
     `vendor_apps_show`, `vendor_apps_save`, `vendor_apps_install`,
     `vendor_apps_remove`, `vendor_apps_update`; OpenCode prefixes
     the server name as `crowbar_appearance_get`, `crowbar_apps_start`,
     `crowbar_software_install`, `crowbar_vendor_apps_install`, and so on).
3. **Description format (`crowbar describe`).** `crowbar describe` prints a compact
   versioned JSON catalog (`schema_version: 1`) to stdout:

   ```json
   {
     "schema_version": 1,
     "actions": [
       {
         "thing": "appearance",
         "act": "get",
         "summary": "...",
         "description": "...",
         "mutates": false,
         "needs_root": false,
         "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
         "output_schema": { "type": "object", "properties": { ... }, "required": [ ... ], "additionalProperties": false }
       }
     ]
   }
   ```

   - `crowbar describe <thing> <act>` prints the same document with only that
     action, and `crowbar describe <thing>` with every action of the thing:

     ```sh
     crowbar describe theme edit
     crowbar describe theme
     ```

     Each entry is the one the full catalog has. An unknown name exits `2`
     and lists the names there are. Use these forms to look an action up.
     The full catalog is for a program, such as Lever, that reads all of it.
   - The document's types, `CatalogDescription` and `ActionDescriptor`, and
     `DESCRIPTION_SCHEMA_VERSION` are defined once, in
     `crowbar_protocol::describe`. This crate builds and prints them and offers
     them again under its own paths. Lever, which does not link this crate,
     reads the same types.
   - Give each action a distinct one-line `summary` with its purpose and any
     consequence the person needs to know before choosing it. The command's
     help, request cards and [Lever's tools](../../lever/README.md#how-harnesses-find-os-actions)
     use it. Keep the details in `description` and argument rules in the schema.
   - `input_schema` and `output_schema` are standard JSON Schema objects so
     Lever hands `input_schema` directly to MCP `tools/list` without per-action
     code.
   - An input field that may hold a secret, such as a passphrase, says
     `"writeOnly": true` in its schema (`ActionDescriptor::secret_inputs`).
     The Agent's surface never draws it on the card of the request about
     the act.
   - `ActionId::ALL` is the exhaustive source of truth for both `describe()`
     and CLI dispatch; unit and integration tests fail if an action is missing
     from `describe()`.
   - Generic invocation for programs and Lever: `crowbar <thing> <act> --json --input -`
     reads the JSON arguments object from stdin (up to 256 KiB), prints the
     typed JSON answer to stdout on exit `0`, or prints
     `{"error":{"kind":"...","message":"..."}}` to stderr on non-zero exit.
   - Exit codes:
     - `0`: success
     - `2`: `invalid-input`
     - `3`: `conflict`
     - `4`: `unavailable`
     - `5`: `permission-denied`
     - `6`: `corrupt-state`
     - `1`: `io-error` / `internal`
4. **Thread identity contract for Lever and the root helper.**
   Whenever Lever runs `crowbar <thing> <act> --json --input -` for a thread's
   (or subagent's) MCP tool call, and whenever Lever spawns a thread's harness
   process:
   - Lever places the child into `<cgroup-dir>/threads/<thread_id>` (on Base,
     `/sys/fs/cgroup/crowbar-lever/threads/<thread_id>`) before `exec` when
     thread control groups are active.
   - Lever sets `CROWBAR_THREAD_ID=<thread_id>` in the child's environment
     (stripping it for `crowbar describe`, thread-less probe harnesses, and
     one-shot session discovery commands).
   When `crowbar` calls the root helper for a `needs_root` action, `crowbar`
   forwards a non-empty `CROWBAR_THREAD_ID` (treating empty as unset) as
   Lever's thread tag, and the root helper attributes the caller as follows:
   - **Control group first:** read the peer's Linux control group (preferring
     `SO_PEERPIDFD`, or `SO_PEERCRED` PID, against `/proc/<pid>/cgroup`). If
     the peer is in `<cgroup-dir>/threads/<thread_id>`, attribute the act to
     that `<thread_id>` — if `CROWBAR_THREAD_ID` disagrees, the control group
     wins.
   - **Fallback tag:** if the peer is not in a `threads/<thread_id>` group,
     honor a non-empty `CROWBAR_THREAD_ID` tag only when the peer is in
     Lever's own control group (`<cgroup-dir>/lever`) or when
     `<cgroup-dir>/threads` does not exist (thread control groups unavailable).
   - **Person's own program:** any caller outside Lever's control groups while
     `<cgroup-dir>/threads` exists — or any caller with no thread control group
     and `CROWBAR_THREAD_ID` unset/empty — is treated as the person's own
     program (desktop app, terminal, console, or SSH). One that the person's
     session bus started is attributed so too, but always waits for Fulcrum's
     ask, since a thread may have asked the bus for it.
5. **How a program with a setting on screen learns that it changed.**
   `crowbar_actions::watch` provides an event-driven Linux `inotify` watcher
   (`DirFileWatcher`, `AppearanceWatcher`, `DefaultAppsWatcher`,
   `InputWatcher`, and `PowerWatcher`)
   with automatic ancestor directory promotion (for fresh accounts whose config
   folder does not exist yet) and a fixed 60 ms coalescing window from the first
   event. Appearance uses the [theme store's watcher](../crowbar-theme/README.md#change-notifications)
   and shares [snapshot delivery](../crowbar-fs/src/dir_watcher/snapshot.rs)
   with the other settings. A published revision is visible even while the
   writer still holds the lock. The catalog watcher also reports a
   replacement store whose revision numbers start over. Studio Settings
   verifies changed choices in the background before updating a draft.
   Idle windows do no polling.

## Settings a sandbox hides

A harness can run its terminal commands in a sandbox that covers
`~/.config`. Antigravity does. The person's settings then look like those of
a new account, which has none. `crowbar` tells the two apart and refuses any
action that would read or write the hidden settings. Nothing is read or
changed. The error is `unavailable` (exit `4`) and names the tool to use:

```json
{"error":{"kind":"unavailable","message":"This command cannot see the person's settings here, so use the Crowbar tool theme_drafts instead."}}
```

Lever runs the tool outside the harness's sandbox, so it reaches the real
settings.

`crowbar_fs::is_covered` looks at the mount that holds the settings folder,
`~/.config/crowbaros`, or would hold it. A whole temporary filesystem without
that folder hides the settings if it is read-only, or is mounted on the
folder's own place or on `~/.config`. A read-only mount, or a temporary
filesystem mounted on either place, also hides them if nothing of its own can
be seen in it.

Links, the places of other mounts and the folders leading to those are not a
mount's own, since a sandbox can leave Git's settings readable that way in a
folder it covers. A link in the settings folder counts if it leads to
something that can be reached.

An `XDG_CONFIG_HOME` takes the place of `~/.config`. Links to the settings
folder are followed, even when the cover leaves them leading nowhere. No
service is asked and no environment variable of Lever's is read. An account
with no settings yet still gets empty lists and defaults, also when its home
is read-only and holds files of its own.

If you keep `~/.config` on a temporary filesystem of its own, create
`~/.config/crowbaros` there, since `crowbar` refuses until it exists.
`default-apps` looks for `~/.config/mimeapps.list` and `idle-art` for
`~/.config/murmuration`, each checked by itself.

Limits:

- These look like a new account, and are treated as one: a new writable home
  folder, a folder from elsewhere over `~/.config` that holds other files or
  can be written to, and a temporary filesystem where a program has made its
  own `~/.config/crowbaros`.
- So does a writable temporary filesystem over a folder higher up than the one
  the settings folder belongs in, such as one over `~/.config` when
  `XDG_CONFIG_HOME` is `~/.config/work`, or a sandbox's own writable root when
  `~/.config` links to a folder it leaves out. A change made there is lost with
  the sandbox.
- A cover over only part of the settings still reads as empty. That can be
  `~/.config/crowbaros/theme-drafts`, or the file a link in the settings
  folder leads to.
- A sandbox that also hides `/proc` leaves nothing to tell a cover by, so
  hidden settings look like a new account's.
- Where a sandbox hides `~/.config` but mounts `~/.config/crowbaros` back,
  `appearance set` also reports the GTK and foot files it writes beside it.
  Those reach only the sandbox.

These actions keep settings: all of `appearance`, `wallpaper`, `profile`,
`spelling`, `time-format`, `zone-suggestions`, `input`, `idle-art`,
`default-apps`, `vendor-apps` and `windows placement`, all of `theme` except
`theme validate`, and `power get` and `power set`. `apps open-folder` is
refused too when a thread opens a folder for its Agent, since a terminal
needs the person's default. A new action takes
its settings folder or file from `settings_store`, or passes it to
`visible_settings` from another crate, before it uses anything in it.

## Acts as root off the desktop

An act as root raises Fulcrum's ask on the desktop. At a text console or
over SSH, or with Fulcrum away, Base's root helper takes the person's password
instead, as `sudo` does ([the root helper's README](../../base/helpers/README.md#the-root-helper-crowbar-root-helper)).
It sends a `password` reply with the exact act, and the caller answers with one
password frame.

- The `crowbar` command hands `root_helper::set_password_source` its terminal
  as it starts, and answers at its controlling terminal (`cli/src/terminal.rs`;
  with no source set, an act that needs a password is refused as needing a
  terminal): it opens
  `/dev/tty`, so piped output still asks there, and holds it quiet (echo,
  line editing, and keyboard signals off) for the whole exchange. Before
  each prompt it drops what was typed ahead and shows the act, then reads
  the password, at most 4096 bytes. Enter ends it, `Backspace` and `Ctrl+U`
  edit it, and `Ctrl+C`, or `Ctrl+D` on an empty line, cancels
  (`permission-denied`, exit `5`), as `Ctrl+C` does while the root helper
  checks it. A word from the root helper, such as
  that it gave up waiting, ends the prompt and is shown. A `SIGTERM`,
  `SIGHUP`, `SIGQUIT`, or `SIGINT` from elsewhere ends the prompt, or the
  wait for the root helper's answer, and then `crowbar`, by that signal. The
  terminal is put back as it was first, with what was typed and not read
  dropped.
  With no terminal, as `ssh host crowbar …` with no `-t`, the act is
  `unavailable` (exit `4`). Three wrong passwords are `permission-denied`.
  It sends the password only to a socket root serves (`SO_PEERCRED`), and is
  `permission-denied` at any other.
- An app, or Lever, never says it may ask, so it hangs up at the password
  and gets `unavailable`. Nothing runs either way.
- The password is held only in a `crowbar_ipc::secret::Secret`, which never
  grows and is zeroed when dropped, from the terminal to the socket.

## Nearby transfers

The four `transfer` actions use the [person's service](../../base/README.md#nearby-transfers).
None needs root. Discovery starts off. Turn it on to find nearby LocalSend
devices, send files or receive requests. Turning it off stops LocalSend transfers.

```sh
crowbar transfer status
crowbar transfer set --alias Desk --download-dir "$HOME/Downloads" --discoverable true
crowbar transfer devices --json
crowbar transfer send Phone ./photo.jpg ./album
crowbar transfer send Phone --text 'Meet me at the library'
crowbar transfer send Phone --url https://example.org/
crowbar transfer set --revoke-peer "$fingerprint"
crowbar transfer set --discoverable false
```

`status` returns `config` with `schema`, `discoverable`, `alias`, `download_dir`
and `trusted_peers`, plus `active` progress, `pending` requests, `recent`
receipts and `outgoing` results. Pending requests include `total_bytes` and
`verified`, with `text` set to `null` until the person accepts the request.
The review window can preview pending text. Treat sender details, filenames
and received text as untrusted data, even for a verified device.

The `browser_drop` object reports only `active` and `staged_count`.
The person starts and stops browser sharing independently in Transfer.
The private link and staged file details stay with the window that started
the session.

`devices` returns a `devices` array with each device's name, model,
type, address, port, protocol, certificate fingerprint, expiry and `trusted`
flag. These two actions take no arguments. `set` changes only the supplied
settings and returns the resulting configuration. Supply at least one of
`discoverable`, `alias`, `download_dir` or `revoke_peer`. Revocation takes the
64 hexadecimal digits of a SHA-256 certificate fingerprint. The person's
review client handles approval and granting trust.

`send` takes a device fingerprint or an unambiguous alias and at least one
item. When a trusted device has that name, the discovered certificate
fingerprint must match a saved pin for that name. A fingerprint selects
only that device. Use `--` before paths that begin with a dash. The command
makes relative paths absolute. JSON input requires absolute paths. Both
forms reject parent components (`..`) and symbolic links. A file or folder
item has a `path`, a text item has `text`, and a URL item has `url`. Text and
HTTP(S) URLs are limited to 32 KiB each. LocalSend represents folders
through relative paths on files. It omits empty directories. Paths must be
UTF-8, and a batch can contain up to 256 files after expanding folders.
The service reopens each selected file for upload and checks that its
identity, length and change time still match the offer.
For example, to send a link with JSON input, run

```sh
crowbar transfer send --json --input - <<'JSON'
{"peer":"Phone","items":[{"kind":"url","url":"https://example.org/"}]}
JSON
```

A successful `send` returns the job's `id` as soon as the service starts it.
Look up that ID in `status` under `active` while the job runs and `outgoing`
when it finishes. Each result includes the destination alias, fingerprint,
timestamp and `result`. Only `completed` confirms delivery. A `failed`
result includes a `message` with the reason. A `cancelled` result records a
stopped job. If the ID is missing, the outcome is unknown.
The [socket contract](../crowbar-protocol/README.md)
also offers completion and failure events. To keep JSON replies within
Lever's 256 KiB limit, `status`, `devices` and `set` report `truncated: true`
when they omit details or list entries. The service keeps its full records.

## Clone a Git repository

`crowbar git clone <remote> <destination>` checks out the default branch.
The JSON input has two strings, `remote` and `destination`. The reply
contains only `destination`. Opening a project is a separate Lever operation.

Use an HTTPS address, `git@example.org:team/book.git`,
`ssh://git@example.org/team/book.git`, an absolute local path or a local
`file:///` URL. Leave out credentials, query parameters and fragments.
The action hides the remote on request cards and keeps Git output out
of errors. HTTPS can use Base's system Git credential helper. SSH requires
a known host and noninteractive access. Git prompts, hooks, templates
and recursive submodule checkout are disabled.

Give the full path of a new folder under an existing, writable parent.
The path must be the real one: a parent reached through a symbolic link is
refused. `check_clone_destination` accepts such a parent and returns the
resolved path to clone to. A refusal in the library is a `CloneRefusal`, which
names the part of the request to change: the remote, the parent or the name.
A missing `~/Projects` is created with the clone. If the clone fails, the
action removes it again when it is empty and has not been replaced.

The action clones in a private folder beside the destination, then renames
it without replacing anything. An existing file, folder or symbolic link
wins even if it appears during the clone.
Cancellation stops the Git process group. Failure and cancellation clean
up the private folder. A completed checkout stays on disk. For a drawer
clone, the [launcher service](../../base/launcher/README.md#cloning-a-repository)
runs this action as the person. The staging folder and the published
checkout both have mode `0700`. The library gives the launcher the
identity of the private folder so Lever can verify the checkout before
opening it. The command and the Agent receive only the destination.

## Copies of the system

A thread or the person can try a change as root in a disposable copy of the
system. No ask is needed, because nothing in it runs with more authority than
the person's account
([an act as root](../../docs/architecture.md#an-act-as-root)).

```sh
crowbar system-copy create
crowbar system-copy run c-1a2B3c4D -- sh -c 'echo hello > /etc/motd'
crowbar system-copy changes c-1a2B3c4D --json
crowbar system-copy discard c-1a2B3c4D
```

`system-copy create` answers with the copy's ID, how much it holds and how
many files it left out. The copy shares its disk blocks with the system
through `FICLONE`, so it takes seconds. A disk that cannot share blocks is
`unavailable`, and no copy is made. It leaves out:

- `/home`, `/root`, `/run`, `/tmp`, `/var/tmp`, `/boot`, `/var/log` and
  `/var/cache/xbps`, which are empty folders in it;
- what the account cannot read, what another file system is mounted on,
  sockets, pipes and devices, each counted in `left_out`;
- owners other than root, access lists and file capabilities.

Links are copied and never followed. Copies are in
`$XDG_STATE_HOME/crowbaros/system-copies/<id>/`, or
`~/.local/state/crowbaros/system-copies/<id>/`, which only the account may
open. A thread may have 2 and use only its own. There may be 16 in all, and
the person may use any of them. A copy lasts until it is discarded, even after
its thread is deleted.

`create`, `changes` and `discard` stop when they are told to, or after 150
seconds. A stopped `create` clears its copy for 3 seconds at most. What it, a
stopped `discard` or a killed `crowbar` leaves cannot be used. `system-copy
list` gives its ID under `unfinished`, and the next `create` or `discard`
clears it, for 3 seconds at most each time. What is left after that does not
keep others from their copies. Discard its ID to learn why it stays.

`system-copy run` runs one program with its arguments. There is no shell
unless you name one. The command is root of the copy alone, has no network and
starts with empty `/home`, `/root`, `/run` and `/tmp` each time. Other changes
stay for the next command. It cannot reach the keys of the person's session,
make a Btrfs subvolume or snapshot, or open a socket that is not a Unix, TCP,
UDP, ICMP or route netlink one. Nor can it ask for a bridge, a VLAN, another
line discipline for a terminal, or TLS or authentication keys on a TCP socket,
for which the kernel could load a module
([everything it is refused](src/system_copy/filter.rs)). It ends after 120 seconds, or after
`--timeout-seconds`, 150 at most. Stop, the deadline and the command's own end
each end every process it started. A program that crashes in the copy leaves
no core, and nothing in the copy can change its core limit. If `crowbar`
itself is killed in the few milliseconds while the command starts, the command
can go on in the copy until the next action on that copy ends it.

| What happened | Answer |
| --- | --- |
| The command ended | `ending: "exited"` with its own `exit_status`, whatever it is. `crowbar` exits with 0. |
| It took too long | `ending: "timed_out"` and no `exit_status` |
| The program or `--cwd` is not in the copy | `invalid-input`, and nothing ran |
| Isolation could not be set up and checked | `unavailable`, and nothing ran |
| It ended with no word of how, as when its isolation was killed | `io-error`, and it may have run |
| It was stopped | `unavailable`, and it says so. Stopped by a signal, `crowbar` ends by that signal and prints no answer. |
| Another action is using the copy | `conflict` |

Up to the last 64 KiB of `stdout` and of `stderr` is given.
`stdout_left_out` and `stderr_left_out` count the bytes before that. The
command would inherit a file that the program which started `crowbar` left
open, so such a file is refused as `unavailable`. Close it and run again.

`system-copy changes` compares the copy with the system as it was when the
copy was made. It applies nothing. A plain text file under `/etc` that could
be applied has its whole text and permissions in `before` and `after`. Either
is absent when there was no file. Everything else has a `reason`:

- it is outside `/etc`, or is a folder, a link or a special file;
- it is a file for accounts, sign-in, SSH or startup, one root or the desktop runs
  or loads, or CrowbarOS's own;
- it is larger than 32 KiB, or is not plain text;
- its name or text has invisible characters or unusual spaces, so it would not
  look like what it is;
- not everyone may read it, or others than root may write it;
- it has an access list or attributes, in the system or in the copy;
- the system's file belongs to another account or group than root, or has more
  than one name;
- the copy left the system's own file out, so the two cannot be compared;
- the changes before it already hold 8 MiB of text.

The files root runs or loads are those a mistake in which could run a program
as root or keep the machine from starting: `sv`, `rc.*`, `fstab`, `crypttab`,
`udev`, `modprobe.d`, `dracut.conf`, `default`, `cron*`, `profile`,
`environment`, `ld.so.*`, `sysctl.*` and
[the others by name](../crowbar-ipc/src/root_helper/system_copy.rs). `sysctl` is among them
because `kernel.core_pattern` names a program the kernel runs as root. The
settings of a program can be applied, such as `hosts`, `hostname`,
`resolv.conf` and `chrony.conf`. The list holds those known in what Base ships
and in some common software, and cannot be complete. The settings of any other
program may name something it runs, so read the text before you apply it.

A folder that was added or removed stands for all it `holds`. The answer comes
in pages. Pass `next` as `--from` for the following one. `digest` is the
SHA-256 of every change that could be applied, on any page, so it changes when
one of them does.

### Bring changes to the real system

```sh
crowbar system-copy apply c-1a2B3c4D --digest 5f1c… -- /etc/motd /etc/issue
crowbar system-copy applied
crowbar system-copy undo a-0123abcz
```

`system-copy apply` takes the files you choose, 16 at most, and the digest that
`system-copy changes` gave. It compares the copy again and refuses with
`conflict`, before any ask, when the digest is another or a file cannot be
applied. Then it sends both sides of each file to the root helper, which
[checks everything itself](../../base/helpers/README.md#changed-files). The
person sees every file first, then every line that goes or comes, and one yes
covers all of it. If a real file is not what the copy began with, none of them
changes.

The answer names the files that `changed` and the `record`, which
`system-copy undo` takes. An undo also asks, and lists under `left` the files
something else changed since. It gives back files, not what a running program
did with them.

`system-copy applied` lists the last 32 acts, newest first. Each has a `state`
and one for each file. `partial` means that the act was cut short, by an error,
a crash or a power loss, after some files had changed. Read it when an answer
never came, as the error says when the root helper went away during an act. An undo takes back the files that did change.

The act as root holds text from the copy, which its arguments do not. The
catalog names such an action in `prepared`. With `--prepare`, `crowbar` prints
that act and asks for nothing. Lever does this and sends the act itself, so an
ask that outlives the turn or a restart of Lever stays the same act. A second
send of an act that was applied is a `conflict` and changes nothing.

## Spelling

```sh
crowbar spelling get
crowbar spelling set --enabled false
crowbar spelling add Northwind
crowbar spelling remove northwind
```

For JSON input, `get` takes `{}`, `set` takes `{"enabled":true}` and
`add` and `remove` take `{"word":"Northwind"}`. Use `--json --input -`
to keep a word off the command line and out of shell history. The Agent
uses these actions on explicit request. Lever shows the word for approval
while the request waits and omits it from saved action and request details.
Any word typed into a message remains part of that message.
All four return only `enabled`, which defaults to true.

The person's `$XDG_CONFIG_HOME/crowbaros/spelling.json` holds the switch
and the learned words together in schema 1. The file is private (0600).
Each writer locks `spelling.lock`, rereads the current file and atomically
replaces it. Reads and writes are bounded at 64 KiB, including room to
turn checking off. Invalid files are left intact. A word is at most 128
UTF-8 bytes. [The checker](../crowbar-spelling/README.md) supplies the
comparison key. Repeated adds keep the first spelling. Removal touches
only the personal set. The read-only shipped dictionary always takes
precedence, including when a dictionary update adds a learned word.

`SpellingWatcher::spawn_with` subscribes to the directory with inotify
before reading the initial snapshot. It delivers that snapshot and then
changes, including failures and recovery, without polling. A subscriber
takes a fresh snapshot on reconnect. Editor subscribes directly. The
[launcher](../../base/launcher/README.md#spelling) subscribes for the
separate shell account and sends only the switch and needed vocabulary.
Drafts, routine checks and temporary ignores stay in the field's process.

## Time format

```sh
crowbar time-format get
crowbar time-format set 24-hour
```

For JSON input, `get` takes `{}` and `set` takes `{"format":"24-hour"}`.
Both return `format`, which is `12-hour` until the person chooses.

`time_format::clock` writes a time of day in the
[designed style](../../DESIGN.md#times), and `clock_with_seconds` adds the
seconds. Every app formats a time a person reads with one of them. Trash
records, capture names, logs, the times this command prints and the time
`appearance history --at` reads keep their fixed forms.

The person's `~/.config/crowbaros/time-format.json` holds the choice
in schema 1. The file is private (0600). `set` locks `time-format.lock`
and replaces the file atomically. A file it cannot read is reported and
left intact.

To read, save and follow the choice, call `time_format::get`,
`time_format::set` and `TimeFormatWatcher::spawn_with`. The watcher
delivers the first choice before it returns, then each change and each
failure to read. `TimeFormatWatcher::for_user` delivers only choices it
could read, which suits an app that shows times. The
[UI toolkit](../crowbar-ui/README.md#time-format) redraws the app's
windows. The [launcher](../../base/launcher/README.md#time-format)
subscribes for the shell.

## Time zone suggestions

```sh
crowbar zone-suggestions get
crowbar zone-suggestions set off
```

For JSON input, `get` takes `{}` and `set` takes `{"enabled":false}`. Both
return `enabled`, which starts as true. The setting is
`~/.config/crowbaros/zone-suggestions.json`, private (0600), in schema
1. A file that cannot be read is an error for `get`, and `set` replaces it.
`crowbar_actions::zone_suggestions::{get, set}` are the functions, and
`ZoneSuggestionsWatcher::spawn_with` delivers the setting at once and then
each change.

`zone_suggestions::look_up` asks `https://ipapi.co/timezone/` for the time zone
of the network the machine is on and returns it only if the system has it. It
reads the setting itself, before it starts and while it runs, and makes no
request while that is off or cannot be read.
[Base's service](../../base/README.md#time-zone-suggestions) is its one
caller. No action or tool makes the lookup.

## Input and power files and Fulcrum's settings bridge

`FulcrumBridge::supports_cursor` asks the shell for `frame_capabilities`.
A version 1 reply without the cursor flag means the desktop keeps its
own cursor. An unreadable reply or unreachable bridge leaves support
unknown. The query never changes the saved appearance.

`input get|set` and `power get|set` are the single reader and writer of
`$XDG_CONFIG_HOME/crowbaros/input.json` and
`$XDG_CONFIG_HOME/crowbaros/power.json` (schema 1, mode `0600`, written
atomically under `input.lock` / `power.lock`).

- Every argument is validated against Fulcrum's accepted bounds before taking
  any lock or writing any file (`layout`: 1–32 lowercase ASCII letters, digits,
  `-` or `_`; `repeat_rate`: `10..=80`; `repeat_delay`: `150..=1000`;
  `pointer_speed`: `-10..=10`; `lock_after_secs`: `0..=7200`;
  `suspend_after_secs`: `0..=14400`). Bad values fail with `invalid-input`
  (exit `2`) and leave both files and Fulcrum untouched.
- Live application goes through Fulcrum's bounded settings bridge
  (`CROWBAR_DISPLAY_SOCKET`, falling back to `/run/crowbar-displays/socket`
  only when the variable is unset and that socket is live; setting
  `CROWBAR_DISPLAY_SOCKET=""` forces offline mode). Changes are staged in a
  private temp file before calling Fulcrum, and Fulcrum is restored if the
  atomic rename fails.

## Sound

Run `crowbar sound get` to choose an output or input. Use the ID and exact
name it gives for that device. For example, on a system with these devices,
each command changes one setting.

```sh
crowbar sound get --json
crowbar sound set output 32 'Studio Speakers' --volume 65
crowbar sound set input 68 'USB Mic' --mute true
crowbar sound set output 45 'HDMI Output' --default
```

Both actions return `outputs` and `inputs` in PipeWire's order. Each device
has an `id`, `name`, `volume_percent`, `muted` and `is_default`. Either list
can be empty or have no default. Setting the default for one group leaves
the other group alone. Muting keeps the volume. Use `--mute false` to unmute.

The Agent calls `sound_get` with `{}`. The first volume change above takes
this input through `sound_set` or `crowbar sound set --json --input -`.

```json
{
  "target": {"kind": "output", "id": 32, "name": "Studio Speakers"},
  "change": {"type": "volume", "percent": 65}
}
```

For the other changes, use `{"type":"mute","muted":true}` or
`{"type":"default"}` in `change`. Volume is a whole percentage from 0 to
150. A value outside that range gives `invalid-input`. Levels above 100%
amplify the sound. The [Sound page](../../apps/studio-settings/README.md#sound)
shows levels up to 150% and raises the level only up to 100%.

The [actions](src/sound.rs) and the Sound page check the kind, ID and name
against a fresh device list before writing. If the device is gone, the ID
is ambiguous or the name has changed, the result is `conflict`. Read the
list again and choose a device. A setting already in effect needs no write.
After a change, the actions read both lists back from PipeWire. A new
default succeeds only once PipeWire reports it. If it does not follow
within half a second, the result is `io-error`. If the
audio service is down, `sound get` gives `unavailable`.

## Bluetooth

Run `crowbar bluetooth scan` with the device in pairing mode. Use the
address it gives. The name after it is optional. With a name, the action
runs only if the device at that address still has that exact name.

```sh
crowbar bluetooth get --json
crowbar bluetooth set --powered true
crowbar bluetooth scan --seconds 15
crowbar bluetooth pair 02:00:00:00:00:10 'Studio Headphones'
crowbar bluetooth disconnect 02:00:00:00:00:10
crowbar bluetooth connect 02:00:00:00:00:10
crowbar bluetooth remove 02:00:00:00:00:10
```

The Agent calls `bluetooth_pair` with this input. The other three actions on
a device take the same.

```json
{"address": "02:00:00:00:00:10", "name": "Studio Headphones"}
```

Every action returns `adapter` and `devices`. The adapter has a `name`, an
`address`, `powered` and `scanning`. It is `null` when the machine has none.
Each device has an `address`, `name`, `icon`, `paired`, `trusted`,
`connected`, `signal_dbm` and `battery_percent`. Connected devices come
first, then paired ones, then the others from the strongest signal down.
BlueZ gives a signal only for a device seen in the current scan. When there
are several adapters, the actions use the one BlueZ numbers first. If one
with a lower number appears during a call, the action ends as if its own had
gone.

- **`set`** succeeds once BlueZ reports the new state, which it waits up to
  three seconds for. Pass `--adapter` with the address you read to leave
  another adapter alone.
- **`scan`** runs for 8 seconds, or 1 to 30 with `--seconds`. BlueZ ends a
  scan when the program that started it leaves the bus, so the action stays
  connected until it returns. It stops only its own scan. If `scanning` is
  still true in the answer, another program is scanning. BlueZ forgets a
  device that is not paired about 30 seconds after the last scan.
- **`pair`** also trusts the device, so it can connect by itself, and
  connects to it. A device can pair and not connect. That is a success with
  `connected` false. `trusted` is false when BlueZ did not take the trust.
  Some devices show another address once they are paired,
  so take the address for the next action from the answer. While the device
  pairs, the action answers BlueZ's questions for that device alone. It has
  no screen or keys, so a device that needs a PIN typed cannot be paired this
  way. If BlueZ refuses the action's offer to answer, or says nothing to it
  for five seconds, nothing is paired.
- **`connect`** needs a paired device.
- **`remove`** forgets the pairing.

An action whose result is already so changes nothing and succeeds: pairing a
paired device, connecting a connected one, disconnecting one that is not
connected, removing one that is not paired or setting the power it has.

Pairing is cancelled after 60 seconds. A connection is given up after 30
seconds, so `pair` can take about 90 in all. If the adapter or the device
goes away or `bluetoothd` stops during a call, the action ends within a
second with `unavailable`. A pairing that finished before the adapter went is
kept, and `pair` can then succeed with `connected` false.

| Kind | When |
| --- | --- |
| `unavailable` | `bluetoothd` is not running, the radio is off or blocked by rfkill, or BlueZ is busy. Every action but `get` gives it when there is no adapter |
| `conflict` | BlueZ does not know the address, the name or the adapter has changed, or `connect` is given a device that is not paired. Scan or read the list again |
| `invalid-input` | The address, the name or the number of seconds is malformed |
| `permission-denied` | The account may not use BlueZ |
| `io-error` | The device refused to pair, could not be reached or took too long |

[Studio Settings → Bluetooth](../../apps/studio-settings/README.md#bluetooth)
calls the same [functions](src/bluetooth.rs). It holds a
`bluetooth::Discovery` for as long as it scans. The launcher keeps the
shell's own switch in Quick Settings.

## Network

`crowbar network get` shows the wired interfaces, the Wi-Fi network in use
and the networks in range.

```sh
crowbar network get
crowbar network scan
crowbar network connect 'Corner Cafe'
crowbar network connect --security psk -- '-odd name-'
crowbar network disconnect
crowbar network forget 'Corner Cafe'
crowbar network set --powered false
```

Every action returns `ethernet` and `wifi`. On a machine with no Wi-Fi
adapter, or with iwd stopped, `network get` still succeeds. `wifi` then has
the `status` `unavailable` and a `reason`. Otherwise it has the `adapter`,
whether the radio is `powered`, whether a scan is under way, the network in
use and its addresses. Each entry of `networks` gives the `ssid`,
`security`, `signal_dbm`, and whether it is `connected`, `joining` or
`known`, which means saved. A network iwd is still joining is `joining` and
not yet `connected`.

A network is named by its SSID and its security, as in iwd. Give
`--security` when two networks share a name. Put `--` before a name that
starts with a dash. Give `--adapter` with the name `network get` showed to
be refused if another adapter is in use by now. Hidden networks are not
supported.

`network scan` returns as the scan begins. While `scanning` is true, read
`network get` again after a few seconds. `network set --powered false` turns
off every adapter that can join networks. `network disconnect` leaves the
network in use, or stops iwd joining one. After it, even with none to leave,
iwd joins no network by itself until you join one or turn the radio off and
on.
`network forget` also takes a saved network that is out of range.

### The passphrase

A saved network or an open one needs no passphrase. Another `psk` network
does. It never goes in an argument, the JSON input, the answer or an error.
There are three ways to give it.

- At a terminal, `crowbar` asks for it once it has found the network. What
  you type is not shown. Ctrl+C cancels. A thread's own command is never
  asked there. The network is checked again once you have typed it.
- `--passphrase-file` or `passphrase_file` names a private file with the
  passphrase on its one line. The Agent calls Lever's
  [`request_secret`](../../docs/architecture.md#external-credentials), which
  asks the person in the drawer, and gives the path it returns.
- The [Network page](../../apps/studio-settings/README.md#network) passes
  what the person typed in its masked field, in process.

The file must be a regular file of the caller's that no one else can read,
at an absolute path, and not a link. A passphrase is 8 to 63 printable ASCII
characters. Only a `psk` network takes one. A passphrase for a saved network
is refused, since iwd normally joins it with its saved passphrase. Forget the
network first to use a new one. A network with 802.1X needs a provisioning
file for iwd.

[`src/network/bus.rs`](src/network/bus.rs) answers iwd from an agent on the
connection that joins. The agent answers once, for that network alone, and
is withdrawn when the call ends. The buffers that hold the passphrase here
are zeroed. The bus library's copy of that one answer is not, nor is iwd's
own.

### What can go wrong

Each change checks a fresh read of iwd first and succeeds only once iwd
reports it. Every change but joining has three seconds to show.

Joining has 45 seconds, after which iwd is asked to stop. As after
`network disconnect`, iwd then joins no network by itself, not even the one
you were on before. Join that one again, or turn the radio off and on. If iwd
could not be asked, the error says that it may still be joining.

`network connect` to a network iwd is joining already waits up to 45 seconds
for that join and does not start another. It asks for no passphrase and
refuses one. `network disconnect` stops the join.

iwd has 10 seconds to answer any other call. The wired interfaces come from
`ip`, which has three seconds. After that, or if `ip` fails, `ethernet` is
empty.

| Result | When |
| --- | --- |
| `conflict` | The network is out of range, neither in use nor being joined, not saved, or shares its name with another. A passphrase was given for a saved network or one being joined. The adapter changed. |
| `invalid-input` | A passphrase is needed and none was given, the one given does not fit the rule, or the network is not `psk` and takes none. |
| `unavailable` | There is no adapter, iwd is not running or is busy, or the radio is off. |
| `permission-denied` | The account is not in the `netdev` group, or the person canceled the prompt. |
| `io-error` | iwd could not join. It does not say why, so check the signal, and the passphrase if you gave one. The passphrase of a saved network may be out of date. Forget the network and join it again with the new one. Or iwd did not report a change in time. |

## Displays

Fulcrum owns the layout of displays and keeps it by monitor, so these actions
([`src/displays.rs`](src/displays.rs)) read and write no file. They speak to it
over the same settings bridge as [input and
power](#input-and-power-files-and-fulcrums-settings-bridge) and fail
`unavailable` without it.

```sh
crowbar displays list
crowbar displays configure DP-1 --scale 150
crowbar displays configure DP-2 --place 2560,0
crowbar displays configure DP-1 --mode 1920x1080@59.951
crowbar displays keep DP-1 TRIAL_ID
```

`displays list` gives each display's connector and monitor, its mode, place and
scale, the desktop it covers at that scale and the modes it has. `refresh` is
in millihertz. `scale_percent` runs from 100 to 300 in steps of 5. Places and
the desktop a display covers are in logical pixels.

`displays configure` changes the fields it is given and leaves the rest. It
reads the displays first. A display that is not connected, a mode the display
does not have, a scale between steps or a place that would overlap another
display is `invalid-input` and Fulcrum hears no change. So is a place or scale
that carries a display more than 1,000,000 pixels from the origin. If Fulcrum
itself refuses, as when the display has just been unplugged or a trial is
running, the error is `conflict`. A place or a scale is saved at once.
`changed` is false when the display already had the mode and place asked for. A
named scale is always saved, since Fulcrum otherwise picks a scale of its own
when the mode changes.

The check covers a place that was asked for. A scale or mode change moves the
displays to the right along and can still make two overlap. Two callers that
change displays at the same moment are each judged against the layout they
read.

A new size or rate starts Fulcrum's 15-second trial and saves nothing. A new
size without a rate takes its highest one. Send a mode on its own, since a
trial restores only the mode. Until it ends, `displays list` gives the mode on
trial as the current one and asking for it again changes nothing. The answer's
`trial` has the `trial_id` that `displays keep` and `displays revert` take with
the display's name. Without a keep in time, Fulcrum restores the old mode, even
if the caller has gone. A trial that ran out or lost its display cannot be
kept. A keep sent before the display has switched is a `conflict` too, and can
be sent again until the trial ends. In a thread that asks first, the time the
person takes to allow the keep counts against the trial.

Studio Settings' Displays page calls the same functions, so it refuses an
overlap in the same words. It can move several displays at once, and
`apply_outputs` judges where they all end up before it sends the first. Fulcrum
accepts any place, so the overlap rule holds for callers of this library. The
shell's own scale controls set no place.

## Screen recording

The [recorder service](../../base/README.md#screen-recording) captures, encodes
and saves. These actions ([`src/record.rs`](src/record.rs)) ask it over
`/run/user/<uid>/crowbar-recorder/socket` (`CROWBAR_RECORDER_SOCKET` for tests).

```sh
crowbar record start
crowbar record start --display DP-1 --no-pointer
crowbar record start --window 0x2a
crowbar record start --region DP-1:0,0,1280x720
crowbar record start --microphone
crowbar record start --no-sound
crowbar record status
crowbar record pause
crowbar record resume
crowbar record stop
crowbar record discard
```

`record start` takes one of a display, a window and a region, which is in the
display's logical pixels. With none it records the display when there is exactly
one, and otherwise names the displays to choose from. There is no countdown. It
answers once the recording runs, and `record stop` once the file is saved, with
its path and why the recording ended.

What the desktop plays is recorded unless `--no-sound` is given. The default
microphone is recorded only with `--microphone`. `record pause` answers once no
source is heard, and `record resume` once they are again. Both say what the
recorder is doing, as `record status` does. `record discard` ends the recording
and moves its file to the Trash. When the recording is
[the Agent's](../../lever/README.md#recording), `record status` names its
thread. `record stop` and `record discard` end it. It cannot be paused.

A start while the Agent records ends that recording, saves it and then begins.
A second start of the person's own, or a stop with nothing recording, is
`conflict`. So is a start that the person stopped before it began. A display or
window that is not there is `invalid-input`. A locked desktop, a nearly full
disk or a missing service is `unavailable`. The catalog has no mark for an
action only the person may take, so Lever lists these six to the Agent. The
recorder refuses every one from a thread as `permission-denied`, and their
summaries say so. It refuses a program that the session bus started the same way,
in a terminal the portal opened for the person too, since the bus does not say
who asked for it.

## Services

`services list` and `services show` ([`src/services.rs`](src/services.rs))
read what Base publishes for Monitor: root's `crowbar-monitor-status` writes
`sv status` of every enabled service to `/run/crowbar-monitor/services` every
five seconds (`CROWBAR_SERVICES_REPORT` for tests). A report older than 20
seconds, empty, or missing is `unavailable`; one longer than 64 KiB is
`corrupt-state`. Each line gives a service's `state` (`run`, `down`,
`finish`, or `unknown` with runit's words in `detail`), `pid`, `seconds` in
that state, `normally_up`, `paused`, and `want`; what its log service does is
left out. `report_age_secs` says how old the report is, so a caller that has
just started or stopped a service knows the list may lag by up to five
seconds.

`services start`, `services stop`, and `services restart` send
`{"name": "<service>"}` to Base's root helper, which shows the exact act,
`sv` command included, at Fulcrum's ask and runs it only on a yes. `sv`'s
output streams back as it comes. These three take a service name of 1 to 64
letters, digits, dots, hyphens, underscores, or `@`, starting with any of them
but a dot or a hyphen; a name that is not enabled is `invalid-input` at the
root helper, before any ask. `services list` and `services show` compare names
and run nothing, so they take every service Base reports: any name of 1 to 255
bytes with no `/` or control character, not starting with a dot. Monitor lists
one whose name the three refuse, with no button.

Base keeps the desktop's services and what they stand on up
(`crowbar_ipc::root_helper::KEPT_UP_SERVICES`, listed in
[the root helper's README](../../base/helpers/README.md#the-services-base-keeps-up)).
Each may be started, and `services stop` and `services restart` refuse it.
The library refuses that `permission-denied`, with what the service is,
before it connects, and the root helper refuses it again on its own, which
covers Lever's calls straight to the root helper. `services list` marks each in
`kept_up`. The stop and restart summaries flag this restriction. Each
service action's full description in `crowbar describe` names the services.

## Diagnostics

`diagnostics core` ([`src/diagnostics.rs`](src/diagnostics.rs)) sends
`{"name": "<core>"}` to Base's root helper. A core holds what its program
held: a core of the shell, the unlock helper, or the root helper may hold the
person's password, and one of Lever, a harness, or the keyring's daemon values
from the keyring, so Base keeps cores for root alone
([Base's README](../../base/README.md#when-something-fails)). The `socklog`
group, the person among it, lists `/var/log/crowbar-cores`, and the system's
log says when a program dumped core and where. The name is the one Base's core dump handler gave,
`core.<program>.<process>.<time>`, and any other is `invalid-input` before
anything is sent; a core that is not there is `invalid-input` at the root
helper, before any ask. The ask names the core, its program, its size, and
where the copy goes, and says what a core holds. On a yes the root helper
reads the core, never through a link, and the person's own account writes
the copy beside its place, checks it holds as many bytes as the ask showed,
and moves it in whole, so nothing is written in their home as root and no
part of a core is left at the copy's path. Programs running as the person,
the Agent among them, can read the copy. It answers the core, its program,
the copy's path, and how many bytes it holds.

## Software

`software search` and `software show` ([`src/software/`](src/software/mod.rs))
spawn `/usr/bin/xbps-query` (`CROWBAR_XBPS_QUERY` for tests) as a child process
of the caller as the person, with no root and no ask:

- Both check `xbps-query -L` first and switch to `-MRs` / `-MR` (in-memory
  repository sync) when any configured repository lacks a local index (`-1`),
  or fail `unavailable` (exit `4`) when no repositories are configured or a
  mirror fails to fetch. Both pass `--` before the query or package operand so
  a leading hyphen never parses as an option.
- `software search` returns `{"query", "packages", "total", "truncated"}`,
  joining `-Rs` / `-MRs` matches with `xbps-query -l` so older installed
  versions still report `installed: true` and `installed_version` (only
  XBPS's `installed` / `ii` state counts as installed, never `half-removed`,
  `unpacked`, `broken`, or `not-installed`). Through `crowbar` and `--json` /
  Lever, `limit` defaults to `200` and accepts `1..=500` (so broad queries stay
  well below Lever's 256 KiB output limit), while Packages passes `limit: None`
  in-process to browse all matches. Queries over 256 characters, queries
  containing control characters, or `limit: 0` fail `invalid-input` (exit `2`)
  before invoking `xbps-query`; a search with no matches succeeds with
  `packages: []` and `total: 0`.
- `software show` queries the repository record (`-R` / `-MR`) and looks up
  the canonical `pkgname` in the local database (`xbps-query -- <pkgname>`),
  falling back to the local database alone if a package is only installed
  locally (`state: installed`). Invalid package selectors (verified locally;
  versions may include `~`) and missing packages fail `invalid-input`
  (exit `2`); mirror failures or a missing `xbps-query` binary report
  `unavailable` (exit `4`), spawn I/O failures report `io-error` (exit `1`),
  and unparseable `xbps-query` output reports `corrupt-state` (exit `6`).

## Apps

Use `crowbar apps open-folder files "/work/Book notes"` to see a folder
or `crowbar apps open-folder terminal "/work/Book notes"` to start the
chosen terminal there. The input accepts an app, a full path and an
optional `for`. It accepts no terminal command. The result names the app,
the resolved path and whose app started. A thread uses `--for person`
only when opening the folder on the person's desktop. Opening a folder
grants no access to a window's contents.

`apps start` ([`src/apps/`](src/apps/mod.rs), #612) starts a desktop entry for
whoever calls it, and its `for` input says whose app it is:

- **A thread's own app, by default.** When `CROWBAR_THREAD_ID` is non-empty,
  the call is a thread's, and `apps start` runs `gio launch` itself, with
  `WAYLAND_DISPLAY` set to the thread's own Wayland socket, in a process group
  of its own so the app outlives the call, and in the thread's control group,
  where Lever ran `crowbar`. The app's windows open in the thread's Agent's
  workspace, where the thread uses them with no share, and never take the
  person's keyboard.
  The app outlives the thread's harness going idle. Deleting the thread, or a
  stop Lever has to force, ends it, as it ends anything else the thread runs. Its output goes into the apps' pipe,
  as the person's apps' does, and `gio`'s own line in the apps' log
  (`/var/log/crowbar-apps/current`) is the error's message when the launch fails. A thread with no socket of its own starts nothing
  (`unavailable`). The answer has `"for": "agent"`.
- **The person's app, when a thread passes `for: "person"`** (`--for person`),
  for an app the person is to use, such as Files at their Downloads. It goes
  through Base's launcher service (`$CROWBAR_LAUNCH_SOCKET`, otherwise
  `$XDG_RUNTIME_DIR/crowbar-launcher/socket` or
  `/run/user/<euid>/crowbar-launcher/socket`), so it runs as the person's app,
  on the person's workspace, outside the thread's control group, and outlives
  the thread. The answer has `"for": "person"`.
- **The person's own call** always starts the person's app through the
  launcher, as before. `for: "agent"` is refused `invalid-input`: only a thread
  has an Agent's workspace.

**The person's keyboard.** Before a thread starts any app, `apps start` sends
`starting_app` on Fulcrum's `crowbar_windows_v1` (version 2) on the thread's
own socket, and starts nothing if Fulcrum does not answer (`unavailable`).
For a while after, a window of the person's apps that opens while the person
types does not take their keyboard: it opens beneath the window their keys
go to and wants attention ([Fulcrum's README](../../compositor/README.md) says for how long). Once the
person has stopped typing, it takes the keyboard as any new window does. This
covers the person's app a thread starts for them, and a thread's start that an
app hands to a copy of itself the person already runs.

**An app that hands its start elsewhere.** An app that the session bus starts
(`DBusActivatable=true`), or that passes a second start to a copy already
running, opens its window where that copy runs, whatever socket the thread's
`gio` had. Base's own apps do neither. A thread's Chromium and Google Chrome
each have a profile of the thread's own for this reason.

## Default apps

Use `crowbar default-apps get` to find a desktop entry ID for a category.
The categories are `browser`, `terminal`, `file-manager`, `text-editor`,
`viewer` (images and PDFs) and `media-player` (audio and video).
For example, when foot is listed for Terminal, these two forms save the
same choice.

```sh
crowbar default-apps set terminal foot.desktop
crowbar default-apps set --input '{"category":"terminal","id":"foot.desktop"}' --json
```

Both `get` and `set` return the six categories. With `--json`, each row in
`categories` has a `category`, a `current` desktop ID and a list of
`candidates` with an `id` and a display `name`. If `current` is null,
`varies_by_type` distinguishes a category with different defaults
(`true`) from one with none (`false`). `current` is the app that opens
files and links: the first installed default in the person's list, then in
the system's. If none of them is installed, it is the first ID listed. An
installed default that does not declare the category or that its entry
hides from the launcher is missing from the candidates, and
`current_name` gives its name. The launcher's browser shortcut skips a
hidden default and opens the next one.
Terminal follows the [launcher's Super+Enter choice](../../base/launcher/README.md#the-shells-open_terminal-request),
including its fallback to foot.

[`default_apps::get` and `set`](src/default_apps/mod.rs) use the
launcher's rules for personal overrides, hidden entries, localized
names and `TryExec`. A choice must declare one of
the category's MIME types or its desktop category. For example, a
terminal can declare `x-scheme-handler/terminal` or `TerminalEmulator`.
`set` checks the entry again before writing. A missing or hidden app
returns `unavailable`. An app for a different category returns
`invalid-input`. Both leave the file alone.

The actions read the person's `~/.config/mimeapps.list` and the system's
`/etc/xdg/mimeapps.list` in that order, like Base. `XDG_CONFIG_HOME`
does not redirect the launcher's choices. A save rereads the personal
file and atomically replaces the defaults for every type in the chosen
category. Other entries, comments and sections survive. The personal
file must be a regular file owned by the person, without links, and fit
in 64 KiB. A missing list starts empty.

[Studio Settings](../../apps/studio-settings/README.md#default-apps)
subscribes with `DefaultAppsWatcher::spawn_with` before the first read.
It calls `get` again when either list changes, including a file created
or replaced while the page is open.

## Open with

[`open_with::apps_for`](src/open_with/mod.rs) gives the installed apps one
choice of files can be opened in: the default they share, the other apps that
take the type of every one of them, and the rest the launcher lists that take
files at all.
[`open_with::open`](src/open_with/mod.rs) opens the files in one of them, as
`apps start` does. Files uses both for
[Open With](../../apps/files/README.md#open-with). They add no action: the
`crowbar` command and the Agent have `apps list` and `apps start`.

The default is the app `xdg-open` starts on Base, found the way it finds it.
`mimetype` gives the type. `xdg-mime query default` gives the default. When it
has none, as for most source code, `xdg-open` leaves the file to `mimeopen`,
which goes through the type and then each type it is directly a kind of. For
each it takes the last installed app the person's `mimeapps.list` names, and
then the first in a `mimeinfo.cache`. It does not read
`/etc/xdg/mimeapps.list` for that. When no app is found so, `xdg-open` tries
the web browsers it knows, and no app is marked as the default. Nor is one
marked when the person's own entry for the app `mimeopen` takes has no
command, since `xdg-open` then opens nothing.

An app takes files when its `Exec=` has a `%f` or `%F` field code or its
`MimeType=` has a type of file, which `x-scheme-handler/`, `inode/` and
`x-content/` types are not. `gio launch` adds a file to the end of a command
with no field code, so a terminal would run it and an app that knows no
arguments would ignore it or exit. An app with `%u` that declares no type of
file takes links alone. Neither is given, not even as the default, and `open`
refuses to start it with a file.

An app takes a type when its entry declares it or `mimeapps.list` adds it, and
`mimeapps.list` does not remove it. The person's list comes before the
system's, and both before the entry. An app that takes a type also takes
every type that is a kind of it in the shared MIME database. The nearest kind
that says anything of the app decides. An app its entry hides from the
launcher, with `NoDisplay=true` or `Hidden=true`, is given only when it is the
default. `xdg-open` reads neither key. Where the person's entry has too little
to start the app, it takes the system's.

A file that is gone or cannot be read, and whose name gives no type, is an
error that says so. So is a lookup that takes more than 8 seconds in all.

[`open_with::draw_icon`](src/open_with/mod.rs) draws the icon an app names. It
looks in the places [the launcher service](../../base/launcher/README.md) does,
and both draw with `apps::draw_icon`, at one small size whatever the file
declares. It needs the `icons` feature.

## Viewer

Use `crowbar describe viewer` to discover the same actions Lever exposes as
`viewer_info`, `viewer_frame`, `viewer_page`, `viewer_text`, `viewer_open`,
`viewer_compare` and `viewer_jump`. Command-line paths resolve from the
working directory. Give absolute paths with `--input` and through the tools.

```sh
crowbar viewer info file.pdf --json
crowbar viewer frame clip.mp4 --at 12.5 -o frame.png --json
crowbar viewer page file.pdf --page 2 --dpi 144 --region 10,30,400,90 -o crop.png --json
crowbar viewer text file.pdf --search "table of contents" --json
crowbar viewer open file.pdf --page 2 --json
crowbar viewer compare before.png after.png --mode onion --json
crowbar viewer jump 0x2 --page 2 --highlight "table of contents" --json
```

The first four commands run without a display. `info` reports image
dimensions, animation and metadata, PDF page count, metadata and outline,
or media streams, chapters and timing. Unknown times, including an
unavailable resume position, are null. Times in reports use milliseconds.
Give `--at` in seconds or `[HH:]MM:SS` with up to six fractional digits.

The actions use the same checked regular files and bounded readers as
Viewer. Image dimensions refer to the oriented source, even for a large
picture that opens at a reduced scale. For a large scan, request just
the region you need. Frame and page write a new PNG at the requested
resolution and return its path, width and height.

`crowbar_actions::viewer::stills` is no action. It has Viewer give up to four
small PNGs spread across a video, with its length, for a program that shows or
hands on the file. The launcher service uses it for the shell's
[recording card](../../apps/shell/README.md#screen-recording).
`crowbar_actions::viewer::preview` is no action either. It has Viewer give one
picture as a small PNG, turned as Viewer shows it, and stops when the caller
cancels. Files uses it for
[HEIC photos](../../apps/files/README.md#features).
[`crowbar_actions::ffmpeg`](src/ffmpeg.rs) holds the command lines Viewer reads
media with, and [`ffmpeg::trim`](src/ffmpeg/trim.rs) those it writes a
[trimmed video](../../docs/architecture.md#trim) with.

Existing entries, including symlinks, stay untouched. Pages start at 1.
The default is 144 dpi and the range is 36 to 432. A region is
`x,y,width,height` in rendered pixels from the top left, up to 4096 pixels
per side. Text returns pages with words or matches with boxes in PDF
points from the displayed top left. Use `--page` to read one page or
`--search` to query the document. Narrow the request if the result exceeds
255 KiB. In JSON, use `path`, `output`, a string for `at` and a four-integer
array for `region`.

Open takes one folder or a list of files in order. Choose a page or media
time. Compare takes two files in `side-by-side` (the default), `swipe` or
`onion` mode. Use `grid` for 2–12 files. The `--thread` quote destination
defaults to the calling thread and a thread may name only itself. Jump
takes a Viewer ID from `crowbar windows list` and a time or page. A page
can carry a highlight query or `x,y,width,height` in PDF points from the
displayed top left. A query highlights matching words on that page. A
rectangle also works on a scan. A missing match or out-of-bounds rectangle
leaves the page alone. A media jump pauses at the requested time. Jump
preserves keyboard focus, window placement and minimized state.

A person's command goes through Base's launcher. Inside a thread, open
and compare default to `--for agent`. Use `--for person` to offer inspection.
Jump follows the window's workspace. A thread targeting the person gets
`status: offered` and an `inspect` request. Lever records **Inspect in Viewer**
when it receives this result from its tool call. Running the CLI alone
returns the offer without recording a card. Only a click or keyboard
activation sends the card to the launcher. A launch reports `started`
and an acknowledged jump reports `jumped`. A jump card expires when its
Viewer window closes. A new window with the same ID needs a new card.

## Windows and workspaces

`windows list`, `workspaces show`, `windows move`, `windows focus`,
`windows close`, `windows minimize`, and `windows unminimize`
([`src/windows/`](src/windows/mod.rs)) each make one request on Fulcrum's
private Wayland protocol
[`crowbar_windows_v1`](../../compositor/protocols/crowbar-windows-v1.xml),
with a small blocking client on `fulcrum-wire`. It connects, reads the registry,
binds the highest version both speak, sends the request and reads Fulcrum's
answer within 4 seconds. `windows list` works from version 1.
[`apps start`](#apps) needs version 2 for `starting_app`, and `windows close`
answers need version 3. Version 4 supports minimizing and restoring windows
and reports `window_minimized`. Version 5 adds `inhibit_idle` for playback.
Version 6 identifies the caller's own windows by peer process and thread.
Viewer uses this to address jumps without
guessing by title or focus. Version 7 adds optional `geometry` to each
listed window on a person's workspace with a display. It carries the
state, the outer frame relative to the usable area in logical pixels,
the usable width and height, and the four fractions in basis points.
A socket that does not offer the protocol is
`unavailable`.

**The door.** Who calls decides which socket the call goes to:

- **A thread's call.** When `CROWBAR_THREAD_ID` is non-empty, the call is that
  thread's, and goes to the thread's own Wayland socket in `WAYLAND_DISPLAY`
  (an absolute path, or a name under `XDG_RUNTIME_DIR`, as Wayland resolves
  it). Lever sets both for every thread's tool call. With no `WAYLAND_DISPLAY`
  the call is `unavailable`: it never falls back to the person's door.
- **The person's call.** Otherwise the call goes to `CROWBAR_ACTIONS_SOCKET`
  when set, or to Fulcrum's person's actions socket,
  `/run/crowbar-apps/actions`, which answers at a desktop terminal, at a
  console, or over SSH while the desktop runs. An explicit empty
  `CROWBAR_ACTIONS_SOCKET` means the person's door is not available here
  (`unavailable`).

**Input.** Workspaces are `1..=9`; window IDs are `0x` and 1 to 16 lowercase
hex digits, as `windows list` and the desktop context give them; unknown fields
are refused. Bad input is `invalid-input` (exit `2`) and nothing is sent.

**Fulcrum's refusals.** Fulcrum's message is kept as the error's message:

| Fulcrum's reason | Error kind | Exit |
| --- | --- | --- |
| `locked`: the desktop is locked (every action, listing too) | `unavailable` | `4` |
| `typing`: the person is typing, and the action would move their keyboard | `conflict` | `3` |
| `not_found`: no such window, or one no action may reach | `invalid-input` | `2` |
| `invalid_request`: the request is not well formed | `invalid-input` | `2` |

Arranging needs no share. A thread's action that would change where the
person's keys go while the person is typing is refused `typing`. What counts
as typing is defined in [Fulcrum's README](../../compositor/README.md): a key
of the person's own is down, or went down or came up less than five seconds
ago. A thread's `windows close` is refused then too, since the app may answer
with a window of its own that takes the keyboard. A thread's `windows minimize`
is refused `typing` when the target window holds the person's keyboard or is
the focus-return target behind the Agent's surface, launcher, or an ask.
`windows unminimize` restores a window in place on its workspace without
switching workspaces or moving the keyboard, so it is never refused for typing.
An action that leaves the keyboard where it is goes ahead, and the
person's own call, on the person's actions socket from outside Lever's control
group, is never refused for typing. No action reaches the bar, the Agent's
surface, an ask, or the lock screen: they are never listed, and an action that
names one is refused `not_found`.

**Answers.** `windows list` gives
`{"workspace": n, "windows": [{"id", "app_id", "title", "workspace", "display" (string or null), "focused", "minimized", "geometry" (when available)}]}`.
The changes echo what they did, as `apps start` does:
`{"workspace": n, "shown": true}`,
`{"window": "0x...", "workspace": n, "moved": true}`,
`{"window": "0x...", "focused": true}`,
`{"window": "0x...", "minimized": true}`,
and `{"window": "0x...", "unminimized": true}`. `windows close` says what
became of the window: `{"window": "0x...", "closed": true}` when it went, or
`{"window": "0x...", "closed": false}` when it is still open after Fulcrum
watched it for up to one and a half seconds, with `"dialog": "0x..."` when its
app opened a dialog for it.

The shell keeps its control channel for its bar and the person's keys, so no surface moves onto these actions. The parity rule for them
holds that no desktop surface speaks `crowbar_windows_v1` or the person's
actions socket with code of its own.

### Window placement

The CLI accepts the following spellings for the four catalog actions.
A basis point is 0.01% of the usable width or height, inside the bar and
dock. The rectangle includes the titlebar and both frame edges.

```sh
crowbar windows placement get --json
crowbar windows placement set --x-bp 2000 --y-bp 1000 --width-bp 6000 --height-bp 7500
crowbar windows placement set --apply-size false
crowbar windows list --json
crowbar windows placement capture --window 0x2 --app-id foot
crowbar windows placement set --app-id foot --mode app_default
crowbar windows placement reset --app-id foot
crowbar windows placement reset
crowbar windows placement reset --all
```

Omit `--app-id` to set, capture or reset the global rule. A capture with
an app ID requires a matching window. Use a floating or snapped window
on workspaces 1–9. A guide saves through Studio Settings. A custom
rectangle takes all four fields together and must have positive dimensions
and fit within 10,000 basis points on both axes. Size applies by default.
Changing just `--apply-size` keeps the saved rectangle. Capturing another
frame keeps the target's saved size switch. The `app_default`
mode takes only the app ID. Removing that override restores inheritance.
The Agent's surface, popped out into a window, takes rules under the app ID
`com.crowbaros.Agent`. `crowbar windows list` omits it, so set its rectangle
by its fields. Lever Settings and placement guides manage their own placement
and do not accept app overrides.

Each answer contains `settings` and `live`. Schema 1 in
`$XDG_CONFIG_HOME/crowbaros/windows.json` (normally under `~/.config`)
holds a nullable `global` and up to 128 entries in `apps`, keyed by
Wayland app ID. Each entry has a `mode` and, for `custom`, a `placement`.
The 64 KiB limit applies to reads and writes. Under `windows.lock`, the
action syncs a private temporary file, applies the update through the
settings bridge and renames the file. If the rename fails it attempts
to restore the previous live rule. With the bridge unconfigured the
action saves locally. The shell requests the file from the launcher
and replays it when the desktop starts.

## Vendor apps

Vendor app recipes
are in two crates. This one holds what makes a vendor app an action, in
`src/vendor_apps/`: the seven actions' arguments and answers, the recipe model
and its checks (`recipe/`), and `VendorAppsPort`, the port the actions are
carried out through. The engine that finds a release, downloads and checks
it, unpacks it, and keeps its record is
[`crowbar-vendor-apps`](../crowbar-vendor-apps/README.md), which depends on
this crate and implements the port. This crate does not depend on the engine,
so a program that links the actions and installs nothing links no HTTP client
and no archive reader. Base installs the TOML files in
[`recipes/`](recipes/) to `/usr/share/crowbaros/recipes/`. See
[`recipes/README.md`](recipes/README.md) for the complete recipe key reference,
format/origin/checksum rules, `[root]` schema, and crash-recovery guarantees.

- **Dispatch reaches the engine through a port.** `DispatchContext` carries
  `vendor_apps: &dyn VendorAppsPort` for the seven `vendor-apps` arms.
  The command supplies `crowbar_vendor_apps::Engine` here and in the
  separate `theme_packages` port for reading theme archives and downloads.
- **`crowbar vendor-apps` is the one command at a terminal.** The person
  installs, lists, updates, and removes a vendor app at a terminal or over
  SSH with `crowbar vendor-apps install <name>`, `list`, `update [<name>...]`,
  `check [<name>...]`, and `remove <name>`, the same actions the Agent calls, and Base's boot check
  and the lab's checks install with them too. Run as the system's root, each
  refuses: nothing a vendor ships is installed as root. Off the desktop, a
  recipe's root acts take the person's password at the terminal.
- **Creating recipes from Lever or the CLI.** `vendor-apps save` publishes the
  complete recipe schema through `crowbar describe` so Lever and any Model can
  author and validate a new recipe (`recipe` object or raw `toml`, with
  optional `check_release: true` to verify the live release, asset, and
  checksum before saving) into `~/.config/crowbaros/recipes/<name>.toml` without
  guessing paths or TOML keys.
- **Root acts behind one ask.** What a recipe does as the person runs as the
  person with no root and no ask (all shipped recipes need no root). A
  recipe may declare an optional `[root]` table (`packages = [...]` for Void
  XBPS prerequisites and `[[root.install]]` / `[[root.remove]]` explicit
  `argv` + `cwd` commands, never shell strings). Before downloading or changing
  anything in home, `vendor-apps install` and `vendor-apps update` send the
  entire ordered list of root acts to Base's root helper behind one Fulcrum ask
  (`RootRequest::Act` for one act, `RootRequest::Batch` for several). On a `no`
  nothing downloads and nothing runs. Expanded `root.remove` commands are
  recorded in `.crowbar-install.json` and run behind one ask before removal.
- **Software parity.** Packages (`apps/software`) lists, inspects, installs,
  checks, updates, and removes vendor apps in its own process through
  `crowbar_vendor_apps`, with the answers' types from
  `crowbar_actions::vendor_apps`.

## Parity rules (extending for new pages and apps)

The parity rules in [`xtask/src/parity.rs`](../../xtask/src/parity.rs)
hold every act to one name, which the person and the Agent both call,
across every app and Base's launcher: the `src` directory of each `apps/*`
member of the root workspace, read from the root `Cargo.toml`, and
`base/launcher/src`. A new app is scanned from the day it joins the
workspace. No covered surface may
write a setting file or run a system command with code of its own where an
action exists. Monitor lists and changes services only through
`crowbar_actions::services`, and no surface reads Base's service report, runs
`sv`, or reaches `/var/service` itself. Software searches, shows details,
installs, removes, and updates Void packages only through
`crowbar_actions::software`, never spawning a terminal, `sudo`, or its own
repository `xbps-query` calls.

One table, `COVERED_SURFACES` in `xtask/src/parity.rs`, lists every covered
page or app and the actions that own it. A rule names its actions as the
variants of `ActionId`, each by its name in a string, as
`actions: &["PowerGet", "PowerSet"]`. The check reads the variants from this
crate's source, where `src/describe/mod.rs` declares the enum, and fails
when a variant has no rule in `COVERED_SURFACES` or a rule names an action
that is no variant. `xtask` links no crate of the desktop, so the rules read
this crate and never build it.

Follow these steps when moving another page or app onto `crowbar-actions`.

1. Add the new `ActionId` variants to `src/describe/` and `src/dispatch/`,
   and their flags and help to `cli/src/`.
2. Append one `ParityRule` entry to `COVERED_SURFACES` in
   `xtask/src/parity.rs`:
   - `surface`: the page or app name;
   - `actions`: the names of the new `ActionId` variants;
   - `required_calls`: the production source file(s) and the function(s) each
     must call, each by its full path. The call meets it, or the function
     handed to the one that calls it; a `use` of it alone does not;
   - `forbidden_writes`: `(scan, forbidden_tokens)` pairs naming the
     setting filenames, lockfiles, bridge op names, or external commands that
     must not appear in production Rust code (test code and comments are not
     read), with `Scan::EveryDesktopSurface` for every app and the launcher
     or `Scan::Only` for named paths;
   - `forbidden_files`: any deleted legacy module paths that must not return;
   - `only_options`: a file that still runs a command itself, and the only
     command-line options its production source may spell.
3. Run `cargo test --locked -p xtask` from the repository root. CI's
   `Guardrails` job runs it on every change to code.

A bypass that stays for now is an entry in `EXCEPTIONS`, beside the rules,
which names the app, the rule it trips, the file, the token, and what the
file does with code of its own. The check fails when an exception no
longer matches anything, so a bypass that is fixed takes its exception
with it. The Default Apps rule requires the page to call both actions
and subscribe to changes. It also checks for a second writer.

## Theme validation

Check a local v1 or v2 folder or manifest, including its referenced files.
For a derived theme supply its standalone v2 parent. These examples use
the [reference bundles](../crowbar-theme/tests/fixtures/theme-v2/README.md)
from the repository root.

```sh
examples=libs/crowbar-theme/tests/fixtures/theme-v2/valid
crowbar theme validate "$examples/harbor"
crowbar theme validate "$examples/harbor-amber" --parent "$examples/harbor" --json
```

The action takes a required `path` and optional `parent` in `--input`.
Both must be absolute local paths in JSON so the Agent can identify a
bundle independently of the working directory. The command resolves
relative arguments from the shell's working directory.
The validator reads no installed catalog or personal preferences,
fetches no assets and writes nothing. The same action is
`crowbar_actions::theme::validate` in Rust.

Success reports the bundle schema version, ID, variants, default variant
and any release and parent pin. V1 uses its appearance as its variant name.
`warnings` lists readability problems with both field paths, the measured
contrast ratio and the minimum. Human output rounds ratios down to three
decimal places so a warning cannot appear to meet the minimum. JSON keeps
the full measurement. `export_restrictions` lists attribution
and license information to check before sharing. Neither changes the exit
status or any colors. A structural error names the field in the standard
`invalid-input` response and exits with code 2.

## Install a theme

Installation adds an author's release to the catalog for this account.
It keeps the current theme, wallpaper, drafts and appearance history.
In [Theme Studio](../../apps/theme-studio/README.md#install-a-theme)
choose a local `theme.json`. The command can also read a folder, tar,
tar.gz or [pinned download](#download-a-theme).

### Check the release

From the repository root, review the [Harbor example](../crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json).

```sh
folder=libs/crowbar-theme/tests/fixtures/theme-v2/valid/harbor
crowbar theme install "$folder" --review --json
```

Review writes nothing. It checks the whole package, resolves installed
parents and checks the proposed catalog IDs. Read the name and version,
the variant-to-ID map, the number of readability warnings and `sha256`.
For a folder, the digest covers all included files, including notices.
For an archive, it covers the original archive bytes. A local review
identifies those bytes. Check their origin and permissions separately.

### Install and apply

Put the reviewed digest in `sha256`. Passing it makes a change to the
source a conflict. For a local package you can also install directly
without a prior review or digest. The same validation runs either way.

```sh
crowbar theme install "$folder" --sha256 "$sha256" --json
crowbar theme list --json
```

The report has `installed: true` only after publication. The default
variant gets the family ID. Other variants use `ID-VARIANT`. If any
ID is taken, review and install with `--as` and a free ID such as
`harbor-copy`. This keeps both designs. The original manifest, author
and license notices stay with the copy. To change the desktop, choose a
reported ID in the switcher or run a separate command.

```sh
crowbar theme apply harbor
```

[Undo](#history-and-undo) reverses that choice and keeps the release.
For the accepted files, limits and digest calculation, see the
[package rules](../../docs/appearance/theme-spec.md#installable-packages).

### Download a theme

Use a public GitHub repository containing one package at its root.
Start with a trusted release record giving the full 40-character Git
commit and the 64-character SHA-256 of the archive from
`https://codeload.github.com/OWNER/REPO/tar.gz/COMMIT`, both in
lowercase hex. A branch, tag, short commit or checksum of a checkout
cannot identify those archive bytes. If GitHub regenerates the archive
with different bytes, verify the new digest with the publisher.

```sh
crowbar theme download "$repository" --revision "$commit" --sha256 "$sha256" --json
```

Use a repository address like `https://github.com/example/harbor`.
The download saves the verified archive privately and reports its
`download` ID and byte count. A repeat checks and reuses the cached
copy. It never unpacks or installs it. Copy the ID into `download`.
The remaining steps work offline.

```sh
crowbar theme install --download "$download" --review --json
crowbar theme install --download "$download" --sha256 "$sha256" --json
```

Each call checks the receipt and the archive against the original pin.
If the saved copy has changed, the download stops and leaves it alone.
Check the commit and digest with the publisher. To retry, move only
`$XDG_CONFIG_HOME/crowbaros/theme-downloads/ID` aside and run the
download again with the verified values.

No call runs a setup script, checks out a repository or fetches parents.
Ctrl+C before publication cancels the operation.
After a hard stop a hidden staging directory can remain outside the
catalog. A published release no longer needs its source or download.

### Action inputs

`theme download` takes `repository`, `revision` and `sha256`.
`theme install` takes `source` and optional `alias`, `sha256` and
`review` (default false). For `--input` use an absolute path or the
download ID as `source`. Shell path arguments may be relative. Use
`--as` for `alias` on the command line. The response includes `id`,
`name`, `version` (null for v1), `variants`, `sha256`, `warnings` and
`installed`. Both actions run as the person. The Agent can use
`theme_download` and `theme_install` with the same inputs.

## Review theme updates

Use the installed family ID, including any alias chosen at installation.
For example, if the variants are `harbor` and `harbor-day`, both belong
to `harbor`. Start with the selected release and its pin status.

```sh
crowbar theme update harbor --json
```

To compare releases, put a local folder, manifest or archive path in
`path`. For a previously [downloaded release](#download-a-theme), use
`--download "$download"` in place of the path on both calls.

```sh
crowbar theme update harbor "$path" --json
```

Read `current` and `proposed` for the version, family, author, source
and full SHA-256. A downloaded release also shows its commit. The six
`swatches` show the default variant's canvas, surface, text, accent,
danger and success colors. Check the color and file changes, retained
choices, `missing` entries and `conflicts`. For example, a release can
drop a wallpaper. If it was selected, applying that variant uses the
new default. A missing file still required by the manifest stops review.

A conflict leaves `review` null. Keep the same family, default variant
and source. Local packages must have the same declared author. Check
their origin separately. Downloaded packages must use the same GitHub
repository. To keep both designs, [install](#install-a-theme) under a
different ID.

After approving the comparison, repeat the proposal with `--accept`
and the returned `review` code. A changed release, pin, catalog conflict
or saved appearance can require another review.

```sh
crowbar theme update harbor "$path" --accept "$review" --json
```

The reply has `accepted: true`. It describes the comparison you accepted.
Inspect again to see the current and previous selections. Your desktop,
drafts and history stay unchanged. A separate `crowbar theme apply harbor`
uses the selected release with compatible personal choices. If the
installed wallpaper differs from the file you accepted, Apply stops
and leaves your desktop unchanged.

### Pin or roll back a release

Review each decision, then repeat it with that decision's own code.

| Proposal | Effect on confirmation |
| --- | --- |
| `crowbar theme update harbor --pin --json` | Hold this version. Comparisons remain available |
| `crowbar theme update harbor --unpin --json` | Allow reviewed updates and rollback |
| `crowbar theme update harbor --rollback --json` | Exchange the current and previous versions without a download |

For example, after reviewing a rollback, confirm with
`crowbar theme update harbor --rollback --accept "$review" --json`.
Rollback uses the retained files even if the original source and
parents are gone. It remembers the previous version’s wallpaper choices
even if the update removed a picture or variant. Older editions stay
on disk. A [history pin](#history-and-undo) protects a saved desktop
independently of a release pin.

The Agent's `theme_update` action and `--input` take `id`, optional
`proposal` and optional `accept`. The proposal is an absolute path,
download ID, `pin`, `unpin` or `rollback`. Inspect with `id` alone.
Review with `id` and `proposal`. To confirm, add the matching code as
`accept`. No update call downloads or activates a theme.

## Export a theme

Use [Theme Studio](../../apps/theme-studio/README.md#export-a-theme)
or the [export action](src/appearance/export/mod.rs) to prepare a
[standalone v2 folder](../../docs/appearance/theme-spec.md#portable-folders).
The first call reads the source and checks the destination. It writes
nothing. For a saved draft, use its ID and revision from `theme drafts`.
Here the author has chosen to share generated wallpapers.

```sh
crowbar theme export --draft headland --expected-revision 3 \
  --author "Tide Studio" --license CC-BY-4.0 --include-generated \
  --to "Headland" --json
```

Use a public name and credit without paths, addresses, `:`, `@` or `~`.
Export trims spaces around a new credit. Keep an existing v1 author
exactly as written.

Check the public name, attribution, included files, license notices
and reasons for each exclusion. Each variant lists the original
selection, the remaining wallpaper order and the new default.
A null default means the canvas color. Verify permission to distribute
the design and each included image. To proceed, copy the 64 lowercase
hex digits from `review` into `review_code` and repeat the command.

```sh
crowbar theme export --draft headland --expected-revision 3 \
  --author "Tide Studio" --license CC-BY-4.0 --include-generated \
  --to "Headland" --confirm "$review_code" --json
crowbar theme validate "Headland"
```

A successful confirmation reports `written: true`. The new folder and
its files are private to your account until you share them. The destination
must be a new name in an existing local directory, outside the source
folders, CrowbarOS settings and the installed catalog. If the review
no longer matches, review again. A name collision leaves the existing
file or directory intact. Export never installs, uploads or applies the
design.

For a v2 family, name each local parent in order, nearest first. Use
one `--include` per wallpaper ID you have permission to share. Without
those flags the export contains only palettes, credits and any notices.
For a v1 source, retain its author and supply terms for the design.
Export preserves any palette credits. Its backgrounds lack individual
licenses and stay behind.

```sh
crowbar theme export --bundle "Coast" --parent "Bay" --parent "Harbor" \
  --include sea --include mist --to "Coast release"
crowbar theme export --bundle "Harbor v1" --author "Blue Studio" \
  --license CC0-1.0 --to "Harbor release"
```

`--input` takes an object with `source`, `destination` and an optional
`confirm` string. Use absolute paths in JSON. Shell flags also accept
paths relative to the working directory. Supply one source object.

| Source | Required fields | Optional fields |
| --- | --- | --- |
| Saved draft | `draft`, `expected_revision`, `author`, `license` | `include_generated` defaults to false |
| V2 family | `bundle` | `parents` and `include` default to empty arrays |
| V1 theme | `bundle`, `author`, `license` | None |

Use `CC-BY-4.0` or `CC0-1.0` for work you can license. V2 bundles keep
their own terms. Omit unused fields. Explicit nulls, mixing the three
forms and unknown fields are errors. See `crowbar describe theme export`
for both schemas.

## Appearance files and access preferences

The [theme store](../crowbar-theme/README.md#saved-revisions) publishes the
active revision under `$XDG_CONFIG_HOME/crowbaros/appearance/active.json`
(default `~/.config/crowbaros/appearance/active.json`). Until the first
save, `appearance get` and `load_for_edit` return the embedded defaults
without creating files. `load_preferences` returns `None` for that account.
An invalid active reference, record or wallpaper header blocks ordinary
reads and saves. Programs drawing the desktop can use `load_active_theme` to fall
back to Nullkeel Dark.

`appearance get` reads one saved revision. `appearance set`, `appearance reset`, `theme apply`, `profile apply`,
`wallpaper set`, `wallpaper next`, `wallpaper pin`, `wallpaper follow`,
`appearance restore` and `theme undo` return the revision each committed or the current one if unchanged.
These fields identify the saved choice even under Studio Mode.

| Field | Meaning |
| --- | --- |
| `revision` | Saved appearance number, starting at 1. Zero means unsaved defaults. |
| `theme_id`, `personal_theme` | Catalog ID and whether the selected design came from the person's catalog. |
| `theme` | Tonal family, one of `dark`, `light` and `warm-paper`. Nord and Tokyo Night both report `dark`. |
| `background`, `background_revision` | Filename chosen in the theme and the pixel revision published with that selection. Either can be null. |
| `selected_background` | Filename to mark in the switcher, or null when the active picture has no matching entry. |
| `wallpaper` | Built-in wallpaper choice, retained when separate pixels cover it. |
| `wallpaper_origin`, `wallpaper_revision` | [Pixel origin](../crowbar-theme/tests/fixtures/saved-appearance/README.md) and revision. The origin is `built-in` with a null revision, or `bundled`, `personal` or `ambiguous` with a pixel revision. |
| `custom_wallpaper` | Whether the revision includes separate pixels, including bundled artwork. |
| `wallpaper_pinned` | True for personal pictures and pictures of unverified origin. The saved theme background remains available underneath the pin. |
| `accent` | Displayed hex color and its source, plus the requested color and its source. See [Personal accents](#personal-accents). |
| `theme_accent` | The selected design's local accent, or null for inheritance. A lock can hide this on screen. |
| `typography` | Requested [interface and monospace fonts](#typography), their sources and the selected design's adjustments. |
| `icons` | Displayed [treatment and folder color](#icons), underlying choices, sources and local adjustments. |
| `cursor` | [Cursor family and size](#cursors), sources and local adjustments. |
| `apps` | [Application colors](#application-colors), availability and integration support for Editor, Foot and Ghostty. |
| `studio`, `reduced_motion`, `high_contrast` | Saved Studio Mode, reduced motion and high contrast switches. |
| `text_size` | The person's [text size](#text-size): body text in pixels, for every theme and display. |
| `contrast_adjusted` | The displayed palette needed a readability repair. This stays false in Studio Mode and high contrast. |
| `automation_paused` | Whether recovery has paused automatic appearance changes. |

Use `crowbar appearance set --high-contrast true` to make the bar, dock
and frames opaque and skip wallpaper fades. Use `--high-contrast false`
to reveal the saved style and accent. The reduced motion switch is
independent. A fade needs both switches off. JSON input accepts the
same booleans, for example
`crowbar appearance set --input '{"high_contrast":true,"reduced_motion":false}'`.
A design with unreadable ink can trigger a local repair even with both
switches off. The original colors stay in the store.

A motion-only edit preserves the design and skips app configuration when
there is already a revision. Studio Mode masks the saved palette. An
explicit theme or built-in wallpaper selection applies a built-in design.
Returning to a preset can restore its last background. A pinned picture
stays in place unless the command explicitly selects a wallpaper.

Theme changes update `ghostty.conf`, `foot/theme.ini`, GTK 3 and 4
`colors.css` and GTK 3's dark preference. The store creates missing Foot
and GTK entry files and preserves existing ones. Each app gets its own
result. A warning about one app leaves the saved revision active and
the other updates can finish.

### Personal accents

Read the current choice with `crowbar appearance get`. The terminal
and the [Settings inspector](../../apps/studio-settings/README.md#personal-accents)
explain the same value. In JSON, `accent.value` and `accent.source`
describe the displayed color. `accent.choice` and `accent.choice_source`
describe the color you chose before Studio Mode or a contrast adjustment.
The choice comes from the theme author, a local adjustment or a lock.

```sh
crowbar appearance set --accent '#ff8c42' --lock-accent true
crowbar appearance set --accent '#46c992'
crowbar appearance get --json
crowbar appearance set --lock-accent false
crowbar appearance set --accent inherit
```

This locks orange, then sets green for the current theme. The query
shows `#ff8c42` as the locked choice and `#46c992` in `theme_accent`.
Unlocking reveals green. Inheriting clears that theme's adjustment and
leaves any lock in place. Quote the six-digit hex value so the shell
passes the leading `#` to the command.

A lock captures the requested color even in Studio Mode. To change the
lock and the local choice together, supply both in one edit. A theme or
wallpaper flag selects the built-in design for that edit. An accent-only
edit targets the saved design, even if it has left the catalog. The
[store](../crowbar-theme/README.md#personal-accents) remembers up to 128
adjusted designs and distinguishes installed and personal designs with
the same ID.

For an edit based on a reviewed appearance, pass the revision from
`appearance get` as `--expected-revision`. A fresh account uses zero.
Include at least one setting to change. The action rejects a revision
number by itself. The writer checks the revision under the lock and
refuses stale edits. Revision numbers belong to one store. After replacing
the store, read the choice again because a number may be reused.
The equivalent JSON input for a first save is
`{"accent":"#ff8c42","lock_accent":true,"expected_revision":0}`.
Omit settings you want to keep. The fields `accent`, `lock_accent`,
`high_contrast` and `expected_revision` reject an explicit `null`.
When selecting a preset, an explicit accent or lock request conflicts
with a concurrent edit to that choice, even if the request was to
inherit an already inherited accent or release an absent lock.

### Desktop style and density

Choose the shape and spacing independently of the palette. A style
change keeps individual overrides. Use `inherit` to return a control
to the selected style or density.

```sh
crowbar appearance set --style glass --density compact --dock-icons large --effects automatic
crowbar appearance set --input '{"visuals":{"bar_height":"medium","opacity":"opaque"}}'
crowbar appearance set --dock-icons inherit
crowbar appearance get --json
```

| Flag | Key in `visuals` | Values |
| --- | --- | --- |
| `--style` | `style` | `crowbar`, `minimal`, `glass`, `sharp`, `soft`, `classic` |
| `--density` | `density` | `compact`, `comfortable`, `spacious` |
| `--bar-height` | `bar_height` | `inherit`, `small`, `medium`, `large` |
| `--dock-icons` | `dock_icons` | `inherit`, `small`, `medium`, `large` |
| `--frame-border` | `frame_border` | `inherit`, `none`, `thin`, `bold` |
| `--corners` | `corners` | `inherit`, `square`, `rounded`, `soft` |
| `--shadow` | `shadow` | `inherit`, `none`, `soft`, `deep` |
| `--opacity` | `opacity` | `inherit`, `opaque`, `tinted`, `glass` |
| `--effects` | `effects` | `automatic`, `full`, `minimal` |

`--effects minimal` makes the bar and dock opaque and hides shadows.
It preserves your style, opacity and shadow settings. Both `automatic`
and `full` use opaque titlebars on desktops without blur.

Send one or more choices in `visuals`. Omitted keys keep their saved
values. An empty object, `null` and unknown settings are refused. The
reply and the before and after choices in history include all nine
settings. Undo checks for later edits to each control separately.

### Text size

```sh
crowbar appearance set --text-size 16
crowbar appearance set --input '{"text_size":13}'
```

`--text-size` takes 11, 12, 13, 14, 15, 16, 18 or 20: the size of body
text in pixels. Every other text size keeps its proportion to it. Any
other number is refused. It is the person's, so a theme change, a preset
or a wallpaper never moves it, and it is separate from each display's
scale. History records it as `text-size` with the size before and after,
and undo restores the earlier one. Saving it also rewrites foot's
generated settings, so the next terminal window opens at the matching
size, and a linked Ghostty's, which reloads at once.

### Typography

Choose a [font pair](../../apps/studio-settings/README.md#typography)
or edit just one font. The lock in this example keeps the bold
interface font across theme switches. The semibold monospace text
belongs to the current theme.

```sh
crowbar appearance set --font-pair modern --interface-weight bold --lock-interface true
crowbar appearance set --monospace-weight semibold
crowbar appearance get --json
crowbar appearance set --input '{"typography":{"monospace_family":"ibm-plex-mono"}}'
crowbar appearance set --lock-interface false --reset-fonts both
```

Use `--interface-family` or `--monospace-family` for a single family.
Each role also accepts `regular`, `semibold` or `bold` for weight. Size
is not a font's: one [text size](#text-size) sizes both. `--lock-interface` and
`--lock-monospace` take `true` or `false`.

In one request, `reset` clears the local `interface`, `monospace` or
`both` first. Then `pairing` chooses the families and explicit role
settings take precedence. Locks apply last. Editing a role under an
existing lock changes its local value. Include the corresponding lock
flag with `true` to lock the edited value as well. On a theme with no
local choice, a partial edit starts from the bundled defaults. To keep
a locked family while changing its weight across themes, specify the
family and weight together with the lock flag. The size of type is the
person's one [text size](#typography), set with `--text-size`, and no
font carries a size of its own.

Omit unused keys. An empty `typography` object, unknown keys and null
values are refused.

In the response, `typography.interface` and `typography.monospace` each
give the requested `family`, `weight` and `source`. A source of
`locked` takes precedence over `adjustment` and `default`. Each role's
`adjustment` holds the local value or null. Apps check the fonts
available to them. Studio Settings shows the actual fallback.
History records `font_changes` and reports overlapping edits in
`font_conflicts` when reviewing Undo. A role that is null in both
`before` and `after` stayed unchanged. On one side only, null means
inherited for a theme or unlocked for a lock.

### Icons

Use the [Icons panel](../../apps/studio-settings/README.md#icons) to
preview the choices. These commands lock a pair, set a local folder
color underneath it, then return this theme to its defaults.

```sh
crowbar appearance set --icon-treatment duotone --folder-color gold --lock-icons true
crowbar appearance set --input '{"icons":{"folder":"teal"}}'
crowbar appearance set --lock-icons false --reset-icons both
```

The `icons` object accepts `treatment` (`outline`, `solid`, `duotone`),
`folder` (`accent`, `blue`, `teal`, `gold`, `rose`, `violet`, `neutral`),
`lock` (a boolean) and `reset` (`treatment`, `folder` or `both`). Omit
unused keys. Empty objects, unknown fields and null values are refused.

An explicit value takes precedence over a reset in the same request.
A lock applies last. Locking the pair again updates only the fields
edited in that request. Without a lock flag, an edit leaves an existing
lock intact and changes the local choice.

In the response, `icons.treatment` and `icons.folder` each report
`value` and `source` for the displayed setting and `choice` and
`choice_source` for the underlying selection. Studio Mode displays
neutral folders. The two local values in `icons.adjustment` are null
when inherited.

History lists edits in `icon_changes`. Undo lists overlapping edits in
`icon_conflicts`. For a theme, compare each field in `before` and
`after`. A field that is null on both sides stayed unchanged, even if
it has an explicit value. For example, resetting the treatment alone
leaves `folder` null on both sides and keeps the saved folder color.
A field that is null on only one side was inherited on that side.
For a lock, null means unlocked.

The CLI uses compact JSON for history, Restore and Undo when pretty
printing would reach 256 KiB.

### Cursors

Use [Settings](../../apps/studio-settings/README.md#cursors) to preview
the family and size, or set them from the command line.

```sh
crowbar appearance set --cursor-family duotone --cursor-size 48 --lock-cursor-size true
crowbar appearance set --input '{"theme":"light","cursor":{"family":"solid","size":32}}'
crowbar appearance set --lock-cursor-size false
crowbar appearance set --reset-cursor both
```

The first command keeps 48 px across themes. Light uses Solid at
48 px until the third command unlocks the size. It then uses 32 px.
The last command clears Light's two local choices. A reset keeps locks.

| Flag | Field in `cursor` | Values |
| --- | --- | --- |
| `--cursor-family` | `family` | `outline`, `solid`, `duotone` |
| `--cursor-size` | `size` | 20, 24, 32, 40 or 48 logical pixels |
| `--lock-cursor-family` | `lock_family` | `true`, `false` |
| `--lock-cursor-size` | `lock_size` | `true`, `false` |
| `--reset-cursor` | `reset` | `family`, `size`, `both` |

Omit unused fields. An explicit choice takes precedence over a reset.
Each lock applies last. Editing a locked field changes the local choice.
Include its lock flag with `true` to update that lock too. A repeated
lock without an edit keeps the existing value.

`cursor.family` and `cursor.size` report the selected values and sources.
A null field in `cursor.adjustment` inherits the default. The choice
survives an offline save, a desktop without cursor support and an app
using its own pointer. History lists changes under `cursor_changes`.
Undo lists overlapping edits under `cursor_conflicts`. A field that
is null in both `before` and `after` stayed unchanged. On one side only,
null means inherited for a theme or unlocked for a lock.

### Recover a readable desktop

Run `crowbar appearance reset` from a terminal, including a text console
without a running desktop. It takes no arguments. For a machine-readable
receipt use `crowbar appearance reset --json`. On an unlocked desktop
with no protected ask showing, **Super+Ctrl+Shift+R** also restores the
frames and shell immediately.

The new revision uses embedded Nullkeel Dark and Signal Feather. It
restores Crowbar style, Comfortable density and Automatic effects.
It clears style overrides, personal accents, fonts, icons, cursors and
their locks, returns the text size to 13 px, turns off Studio Mode and
pauses automatic appearance changes. It
keeps high contrast and reduced motion. If high contrast is on, its
colors and frame border apply to the embedded desktop too. Personal
themes and their files stay in place. A trial ends and a draft started
before recovery needs review.
Use [history](#history-and-undo) to inspect or restore an earlier choice.
Restoring an appearance leaves automation paused.

Missing or damaged wallpaper pixels can stay in history. Restoring a
change that needs those pixels requires the intact picture. A damaged
active reference or record needs [store repair](../crowbar-theme/README.md#recovery).
A failed app update appears in `applications` and `warnings` alongside
the saved revision.

### Application colors

```sh
crowbar appearance set --theme light --app editor=always-dark
crowbar appearance set --app foot=installed:nord --app ghostty=leave-unchanged
crowbar appearance get --json
crowbar appearance set --app editor=follow-desktop
```

Use one `--app` per program or supply an `apps` object such as
`{"apps":{"editor":"always-light","foot":"personal:harbor"}}` in JSON.
Only named choices change. The supported keys are `editor`, `foot` and
`ghostty`. Choose `follow-desktop`, `always-dark`, `always-light`, or
a specific design from `crowbar theme list` using `installed:ID` (including
built-ins) or `personal:ID`. Both origins remain selectable when a personal
theme shares an ID with an installed one. Terminals also accept `leave-unchanged`.

Each result gives the saved `choice`, resolved `theme_id` (null for
opt-out), and `dark_available` and `light_available` for the desktop
theme. A new selection needs a matching design. If a saved edition
changes or disappears, `available` becomes false and `retained: true`
means the app keeps its saved colors. Choose the theme again to adopt
a new edition. On a desktop without the requested variant the app uses
desktop colors. If a new variant becomes available, repeat the choice
to adopt it. `support` reports how the app receives a palette or why a
file will stay untouched. The separate `applications` report
describes the writes and reloads for one commit.

### Retrying application settings

```sh
crowbar appearance sync
crowbar appearance sync --json
```

Run this after fixing an app configuration or when a reload fails. The
launcher also retries at session start. Both call `appearance::sync_apps`,
which takes no revision argument. It locks the latest choice, repairs
the [managed files](../crowbar-theme/README.md#application-settings) and
releases the lock before asking Ghostty to reload. A fresh account has
revision zero and needs no files. No retry creates a history entry.

The JSON result has `revision`, `foot`, `ghostty`, `gtk3` and `gtk4`.
`theme apply`, `wallpaper set` and `wallpaper next` return the same report
in `applications`. So do `appearance set`, `appearance restore` and `theme undo`
when they update app settings. The `warnings` field lists any problems.

| Status | What to do |
| --- | --- |
| `unchanged` | The files already match. |
| `restart-required` | Reopen running apps to use the new colors. |
| `not-configured` | Ghostty has no configuration. Its palette is ready. |
| `opted-out` | Leave unchanged skipped both writes and reloads. |
| `not-running` | Ghostty can use the colors on its next start. |
| `reload-requested` | The running Ghostty instance accepted the reload request. |
| `personal-config` | Check the personal entry file or GTK settings. CrowbarOS left it alone. |
| `write-failed` | Check the app's settings directory and retry. |
| `reload-failed` | Restart Ghostty or retry with the session bus available. |

### Editable theme drafts

Use [Theme Studio](../../apps/theme-studio/README.md) or `crowbar theme`
to make a private design. Creating, editing and saving a draft leave
the active appearance and its history alone.

```sh
crowbar theme create "Sea Glass" --variant light --accent '#103b64'
crowbar theme drafts --json
crowbar theme edit sea-glass --expected-revision 1 --study muted
crowbar theme save sea-glass --expected-revision 2 --name "Sea Mist"
crowbar theme create "Sea Mist copy" --from sea-mist
```

- `theme create NAME` starts blank, with `--from ID` to duplicate a
  catalog design, with `--image PATH` to study a picture, or with
  [`--import FORMAT SOURCE`](#import-local-colors) for a palette. Use an
  unused name of up to 80 UTF-8 bytes including an ASCII letter or
  digit. No path separators, consecutive periods or control characters.
  A rename keeps the initial ID, so another draft cannot use that ID
  as its name. A new draft starts at revision 1.
- `theme drafts` returns up to 128 summaries in `drafts`. Pass
  `--offset` with a non-null `next_offset` to continue. Each record
  includes the ID, revision, name, variant, study, source accent,
  samples, picture count and selected zero-based index (null when
  empty). It omits personal paths and pixels.
- `theme edit ID` accepts `--name` and at most one picture operation.
  `--image PATH` replaces the selected picture and extracts new colors.
  `--add PATH` keeps the palette and selects the new wallpaper.
  [`--generate`](#generate-a-wallpaper) draws from the draft palette.
  `--select INDEX` and `--remove INDEX` count from zero. Each draft
  holds up to 16 pictures. Use absolute local paths in JSON input.
  Terminal arguments also accept relative paths.
- Both creation and editing take `--variant dark|light|warm-paper`,
  `--study natural|muted|vivid|monochrome` and `--accent '#rrggbb'`.
  A supplied accent wins over extraction. The same sample, study,
  variant and color choices give the same palette offline.
- Both also take [exact role colors](#inspect-and-edit-the-palette). Repeat
  `--color ROLE=#rrggbb` to set several in one revision. The answer
  includes a [`contrast` report](#inspect-and-edit-the-palette) for the
  saved tone.
- `theme save ID` puts an independent copy in the personal catalog.
  The selected wallpaper comes first. The draft stays editable at its
  existing revision. Omit `--name` to use the draft's name. Choose
  another name if it is already in the catalog. Use `theme apply`
  separately to switch the desktop.

Use `--expected-revision` from the draft you reviewed for `edit`, `save`
and [`preview --draft`](#preview-a-saved-draft). A conflict leaves the
newer version untouched. Check `theme drafts` before retrying. These
numbers belong to each draft and are independent of `appearance get`.
A draft recreated under the same ID can start over at revision 1.

#### Import local colors

```sh
crowbar theme create "Night Ferry" --import base16 ./night.yaml --json
crowbar theme drafts --colors night-ferry --json
crowbar theme create "Blue Lagoon" --import base24 ./lagoon.yaml --json
crowbar theme drafts --colors blue-lagoon --json
crowbar theme create "Harbor Light" --import ghostty ./harbor.ghostty --json
crowbar theme drafts --colors harbor-light --json
crowbar theme create "Estuary" --import omarchy ./estuary/colors.toml --json
crowbar theme drafts --colors estuary --json
crowbar theme drafts --wallpapers estuary --json
```

Choose one source. The JSON form takes absolute paths for local files.

- For [Base16](../../docs/appearance/theme-spec.md#base16-import), use
  `{"name":"Night Ferry","import":{"format":"base16","path":"/themes/night.yaml"}}`.
  Supply a single scheme with all sixteen colors. The original scheme
  name stays in the credit when you rename the draft.
- For [Base24](../../docs/appearance/theme-spec.md#base24-import), use
  `{"name":"Blue Lagoon","import":{"format":"base24","path":"/themes/lagoon.yaml"}}`.
  Supply a single YAML file with all 24 colors. Check
  `import.mapping.desktop` and `import.mapping.terminal` for the original
  assignments. The current values appear under `colors.roles` in the
  `--colors` reply. For example, `ansi10` starts with `base14`.
- For [Ghostty](../../docs/appearance/theme-spec.md#ghostty-import), use
  `{"name":"Harbor Light","import":{"format":"ghostty","path":"/themes/harbor.ghostty"}}`.
  Supply one file with `background` and `foreground`. Review the cursor
  and selection in `import.mapping`. Check `import.inferred` for missing
  ANSI slots and `import.skipped` for extended slots and ignored settings.
  The reader never runs commands, follows includes or writes terminal
  configuration.
- For [Omarchy](../../docs/appearance/theme-spec.md#omarchy-import), use
  `{"name":"Estuary","import":{"format":"omarchy","path":"/themes/estuary"}}`.
  Choose the folder or its `colors.toml`. The draft includes private
  copies of compatible pictures. An absent `backgrounds/` folder is fine.

To import an Omarchy theme directly, use the public GitHub repository
linked from the chosen [community theme](https://omarchy.org/themes/)
or its `themes.omarchy.org/themes/` page.

```sh
crowbar theme create "Bebop" --import omarchy https://github.com/dalejandrot/omarchy-bebop-theme --json
crowbar theme preview --draft bebop --expected-revision 1 --json
```

Lever's `theme_create` tool accepts
`{"name":"Bebop","import":{"format":"omarchy","repository":"https://github.com/dalejandrot/omarchy-bebop-theme"}}`.
Use `repository` or `path`, never both. Append `/tree/REF` to select
a branch, tag or commit. Otherwise the reader resolves the default
branch. Check the resolved commit in `import.source`. Only the palette,
optional license and eligible wallpaper files are downloaded. The reader
checks for `light.mode` in the listing and skips scripts and app configs.

The Omarchy reader derives a name from the folder or repository and
fills missing credits from the owner and `LICENSE`. The requested draft
name stays yours. Check `import.mapping` for v4 depth and syntax colors.
Elevated follows the direction from Canvas to Surface. Comment follows
Muted (`dark_foreground`), `orange` supplies Number and a legible `brown`
supplies Punctuation. The first 16 compatible pictures in filename order stay
private. `import.skipped` reports omitted pictures, video wallpapers,
mismatched extensions and ignored executable bits.

Choose only one of `import`, `image` and `from`. No scripts run.
The action saves revision 1. Check `import.source`,
`credits`, `inferred`, `skipped` and `export` in the result. Edits and
both detail queries keep that report. In a detail query look under
`drafts[0].import`. Pages of draft summaries omit it. Picture names
and paths stay private. Imported pictures have no recipe.

Review the design in [Theme Studio](../../apps/theme-studio/README.md#start-a-draft).
To try it, use the returned ID and revision for a
[temporary preview](#preview-a-saved-draft). Even for an install request,
the Agent asks for separate confirmation before [applying](#apply-a-draft).
The `private-pictures` export rule keeps the public credit and omits
imported pictures. Check permission before sharing the palette.

#### Agent artwork

Check Lever's image generation capability before sending anything.
`crowbar theme artwork` shows the Provider or Harness, the exact Model
and, for a Provider, the endpoint. The offer binds the request to those
choices. Add `--json` for the following statuses. The check takes no arguments or `{}`.

| `status` | Next step |
| --- | --- |
| `off` | Enable image generation in Lever Settings or use local **Generate**. |
| `unavailable` | Check the connection and configuration in Lever Settings or use local **Generate**. |
| `ambiguous` | **Automatic** found several choices. Pick a default in Lever Settings. |
| `offered` | Inspect `target` and use the returned `offer` for the chosen destination. |

From the terminal, use the offer to request a 16:9 wallpaper. The action
sends only the prompt and, if expressly chosen, one reference image.
The prompt can take up to 16 KiB of UTF-8. Use an absolute path to a
PNG, JPEG or WebP for the reference. Omit `--reference` to send only text.

```sh
crowbar theme artwork --offer "$offer" --prompt "Sunset over a bay" --reference "$picture"
```

The matching JSON is
`{"generate":{"offer":"…","prompt":"Sunset over a bay","reference":"/path/to/coast.png"}}`.
Ctrl+C cancels an active request. A changed destination requires another
check. Errors, invalid pictures and cancelled requests leave no draft.

In an Agent thread, follow the [wallpaper guide](../../base/desktop/skills/crowbaros/system.md#wallpaper-requests).
Use Lever's `generate_image` tool or the Harness's native generator when
Lever defers to it. Direct generation is for the person. Return one
picture in the asking thread with the same offer in the same turn.

```sh
crowbar theme artwork --offer "$offer" --image "$picture" --json
```

The matching JSON is
`{"returned":{"offer":"…","image":"/path/to/result.png"}}`.
Lever checks the calling process and its writable turn with
`thread-image-status`. The offer binds the thread, turn and resolved
destination without reading thread history. The action rechecks it
before publishing the draft.

Both paths use the [local picture limits](../crowbar-theme/src/images.rs).
Lever also bounds generated images to 20 MiB, 8,192 pixels per side and
33,554,432 pixels in total. A successful result reports `review`, a unique
`id`, a name and revision 1. The private draft appears in `theme drafts`
with `artwork: true`. The summary omits the prompt, paths, pixels and
backend details. The draft stays available offline across restarts.

Review it in [Theme Studio](../../apps/theme-studio/README.md#agent-artwork).
Use the ID for **one** of these decisions, even after the thread ends.

- `crowbar theme artwork --cancel "$id"` or `{"cancel":"…"}` returns
  `discarded`. It ends the caller's matching desktop preview and removes
  this trial. The supplied file and other drafts stay put.
- `crowbar theme artwork --keep "$id"` or `{"keep":"…"}` returns
  `kept` with the same ID and revision 2. The draft becomes an ordinary
  private design. Keep before a CLI edit, catalog save, export or
  [Apply](#apply-a-draft). Imported artwork stays out of portable exports.

Neither choice commits a desktop change. Review the saved draft and
desktop revisions separately if the person wants to apply it.

#### Warmer suggestions

For “Give me three warmer versions of Nord and keep my font”, use
`theme suggest`, which `crowbar describe theme suggest` explains. These
two forms make the same request. Each invocation creates its own set.

```sh
crowbar theme suggest --from nord --json
crowbar theme suggest --input '{"from":"nord"}' --json
```

Omit `--from` or pass `{}` for the saved design. The action reads the
catalog and personal settings locally. It accepts no window, file or
picture input. It starts no trial and leaves appearance history alone.

The reply names the source and tone in `from` and `variant`. It includes
`appearance_revision`, both fonts in `typography`, `locked_accent`,
`wallpaper_pinned`, `studio` and `high_contrast`. Each of the three
`choices` has a draft ID, name, revision and `changes`. Each changed
role maps to two hex colors in source and proposal order. These are
readable colors with the personal accent lock applied, before Studio
Mode or high contrast. Contrast correction can change the visible
accent while preserving the lock. Compare the designs themselves with
[`theme drafts --colors ID`](#inspect-and-edit-the-palette).

Open [Drafts in Theme Studio](../../apps/theme-studio/README.md#compare-warmer-versions)
to explore the set. Each suggestion starts at revision 1 with no pictures.
The draft summary's `suggestion` is the reply's `request` ID. An edit
through `theme edit` or **Keep draft** in Studio saves an independent
draft with the same ID and a new revision. Its summary omits `suggestion`.

To dismiss the remaining temporary drafts, pass the request ID alone
with `crowbar theme suggest --cancel REQUEST` or JSON `{"cancel":"REQUEST"}`.
The reply gives the request ID and `dismissed` count. Saved edits and
personal themes survive. To stop a live trial, use [`theme cancel`](#desktop-previews)
with its own trial ID.

#### Apply a draft

Wait for the person to choose a draft. End any preview, then check
the saved draft revision and the desktop revision from `theme suggest`
or `appearance get`. For example, to apply revision 2 of Sea Glass
after reviewing desktop revision 7, use either form.

```sh
crowbar theme apply --draft sea-glass --expected-revision 2 --expected-appearance 7
crowbar theme apply --input '{"id":"sea-glass","draft":{"expected_revision":2,"expected_appearance":7}}' --json
```

This adds the saved tone as a new personal theme and selects it in
one appearance change. Use an unused theme name. A pin takes priority
over the selected wallpaper. Fonts, icons, cursor, personal locks and
accessibility settings carry over. Choose the tone and wallpaper in
the draft before saving it. Omit `background` and `trial_id`.

If either revision changed, review the current versions before
choosing again. To undo the desktop change, pass the returned
`revision` to [`crowbar theme undo`](#history-and-undo). The new theme
stays in the library. To publish a theme without selecting it, use
`theme save`.

#### Generate a wallpaper

```sh
crowbar theme create "Headland"
crowbar theme edit headland --expected-revision 1 --generate waves --seed 104729 \
  --composition left --contrast low --complexity high
crowbar theme drafts --wallpapers headland --json
crowbar theme edit headland --expected-revision 2 --variant light \
  --generate waves --seed 104729 --replace 0 --recolor
```

Supply a style and an integer seed from 0 through 4294967295.
Choose `gradient`, `geometry`, `contours`, `landscape`, `grain`, `waves` or
`patterns`. Composition takes `left`, `center` or `right` (default).
Contrast and complexity take `low`, `medium` (default) or `high`.

Generation counts as one picture operation. A new wallpaper takes its
colors after any study, tone, sample and color edits in the same command.
It becomes the selected picture. `--replace INDEX` updates a generated
picture in place, keeping omitted settings and captured colors. Add
`--recolor` to take the current colors on replacement. An exact duplicate
of another recipe in the draft is refused.

The JSON edit takes a `generate` object with `generator`, `seed` and
optional `composition`, `contrast`, `complexity` and `replace` fields.
With `replace`, `recolor` is an optional boolean. The wallpaper query
returns a summary and an ordered `wallpapers` array with one
[recipe](../../docs/appearance/theme-spec.md#wallpaper-recipes) per
generated picture and `null` for each import. It checks recipe digests
and the saved manifest without drawing the pictures.

#### Inspect and edit the palette

`theme drafts --colors ID --json` returns that draft's summary with a
`colors` report. It lists the 36 role values, each link state
(`linked`, `custom` or `locked`), the companion tone or null, and the
number of pairs below target. Where correction can help, changed roles
include a proposed `correction`. Compare `failing` and `remaining` before
committing it. The query reads the draft manifest without opening artwork.
Use a page offset only for the ordinary list.

```sh
crowbar theme create "Lagoon" --color 'canvas=#0c161c' --color 'text=#e8f1f2'
crowbar theme edit lagoon --expected-revision 1 --color 'accent=#ffbb44'
crowbar theme edit lagoon --expected-revision 2 --lock-color keyword
crowbar theme edit lagoon --expected-revision 3 --companion
crowbar theme drafts --colors lagoon --json
crowbar theme edit lagoon --expected-revision 4 --unlock-color keyword
crowbar theme edit lagoon --expected-revision 5 --companion
crowbar theme edit lagoon --expected-revision 6 --relink accent
```

An edit accepts one color operation after any image, variant, study
and sample changes and before wallpaper generation. `--accent` chooses
the study sample. `--color ROLE=#rrggbb` sets an exact color in the
current tone. Use the role keys returned by
the report, including `on-accent`, `elevated` and `ansi0` through `ansi15`.
Repeat it for up to all 36 roles, in any order. They are saved as one
revision or not at all. An unknown or repeated role, a bad color or a
locked role refuses the whole edit and names that role. `theme create`
takes the same flag and sets the colors after its source and other choices.
`--lock-color ROLE` holds the current value in every tone. Unlock it
before setting or relinking it. `--relink ROLE` removes that tone's
custom value. `--companion` generates or switches to the linked tone.
Starting from the third tone replaces the pair and retains per-tone
choices. `--correct` applies the proposed correction for the current
tone, keeping locks and every passing pair intact.

The JSON `colors` argument of `theme create` and `theme edit` is a list,
such as `[{"role":"canvas","value":"#0c161c"},{"role":"text","value":"#e8f1f2"}]`.
An edit takes `colors` or `color`. The other operations stay separate, so
the order of a list never matters.

Both actions return the draft summary with a `contrast` report for its
current tone. `pairs` lists each pair below target by its `foreground` and
`background` roles, with the `ratio`, rounded down, and the `minimum`.
`selected` marks a pair measured over a selected row. `failing` counts the
pairs and `remaining` counts those that `correct` would leave.

The JSON `color` argument accepts `{"action":"set","role":"accent","value":"#ffbb44"}`,
`{"action":"lock","role":"accent"}`, the analogous `unlock` and `relink`
actions, or `{"action":"companion"}` and `{"action":"correct"}`.
To save both tones in the catalog, save each under a different name.

### Themes and backgrounds

`appearance set` accepts the three built-in theme and wallpaper choices.
Use the catalog ID and an exact filename from `theme list` to select any
installed or personal design. With `--input`, the catalog commands
require a JSON object. Use `{}` for an empty argument list. Use JSON to
select a background whose filename starts with a hyphen.

```sh
crowbar theme list --json
crowbar theme favorite nord
crowbar theme favorite nord --remove
crowbar theme apply nord long-night.webp
crowbar wallpaper set short-day.webp
crowbar wallpaper next
crowbar theme apply --input '{"id":"tokyo-night","background":"last-local.webp"}' --json
crowbar appearance get --json
```

`theme list` returns `active`, `themes` and `next_offset`. Each page holds
up to 128 entries and stops earlier for long names. If `next_offset` is
an integer, pass it to `crowbar theme list --offset NUMBER`. For example,
an offset of 128 in JSON is `{"offset":128}`. A null offset in the answer
ends the list. Offsets refer to the current catalog. If an entry is
added, renamed or removed while paging, start again at the first page.

Each design includes `favorite` and `recent_rank`. The most recently
saved design ranks 1. Ranks count distinct designs in the last 30
history entries. A null rank means no recent entry was found. A null
favorite means the list could not be read.

`theme favorite ID` stars a choice. Use `--remove` to unstar it. The
Agent sends `{"id":"nord"}` or `{"id":"nord","remove":true}`. The reply
contains `id`, `personal_theme` and `favorite`. These changes leave the
saved appearance and its history alone.

Without a matching preview, `theme apply ID` keeps a pinned picture.
Otherwise it recalls the last listed background for that design or
uses the first one. A design without pictures falls back to built-in
artwork. The saved design matches on ID, origin, name, tone and
underlying colors. A personal copy with the same ID has its own choices.

`wallpaper set BACKGROUND` accepts `{"background":"short-day.webp"}`
for the installed Nord family. `wallpaper next` wraps from the last
background to the first and refuses to replace a pin. Both commands
check the saved design against the catalog. Unknown IDs, paths and names
outside the chosen theme are refused before saving. These commands
preserve Studio Mode, high contrast, reduced motion and any accent
changes saved while the background loads.

In `crowbar_actions::appearance`, `list_themes` reads a catalog page.
`apply_theme_result`, `set_background` and `cycle_background_result`
return the saved selection, revision and any app configuration warning.
The shell's launcher uses the same writes and returns the committed
theme ID and revision. An optional `notice` in that successful reply
names apps that need attention without exposing personal paths.

### Appearance profiles

Give the current desktop a name, then save another combination after
editing Appearance. List and compare work offline and leave the desktop,
history, themes and app files alone.

```sh
crowbar profile save Day
crowbar appearance set --theme warm-paper --style soft
crowbar profile save Reading
crowbar profile list --json
crowbar profile compare Reading Day
crowbar profile compare Day --json
```

Choose up to 128 unique names of 1 to 64 characters. Matching ignores
case. Outer spaces, a leading dash and control characters are refused.
Pass `--expected-revision N` from `profile list` when saving a particular
desktop. Zero denotes the initial defaults. Saving leaves the appearance
revision untouched.

With one name, `profile compare` starts at the current desktop. With two
names it compares the saved combinations on this desktop. Each side
reports its theme, variant, style, effective colors, personal choices and
any missing assets. A changed theme name appears with `renamed_from`.
The preview carries the current revision. A new wallpaper pixel revision
is assigned only on apply.

Stop after comparison to cancel. To apply the reviewed Day profile, pass
the code from its side as `crowbar profile apply Day --review CODE`.
The JSON input is `{"name":"Day","review":"…"}` with the full 64-character
code. A changed desktop, profile, theme or picture requires another
review. Without a code, `crowbar profile apply Day` resolves the current
catalog entry. A missing required asset blocks both forms. An identical
choice keeps the revision. Otherwise the command returns the new
appearance and app integration report. Use `crowbar theme undo N` with
that revision to go back.

Profiles restore only the chosen design and its adjustments. Text size,
Studio Mode, accessibility, locks, app preferences, display settings
and pinned pictures keep their current values. [Studio Settings](../../apps/studio-settings/README.md#appearance-profiles),
the command and Lever all call the [same actions](src/appearance/profiles/).

### Personal pictures

Pin a local image across theme changes. The store keeps bounded pixels
and the background to return to. The original file can move or disappear.

```sh
crowbar wallpaper pin ./portrait.png
crowbar theme apply nord
crowbar appearance get --json
crowbar wallpaper follow
```

The JSON input for `wallpaper pin` takes an absolute path, for example
`{"path":"/tmp/portrait.png"}`. The terminal also accepts a relative
filename. The source path stays out of replies and appearance history.
`wallpaper follow` takes `{}` and restores the current theme's own
picture. A missing or damaged selection leaves the pin intact. An
unverified picture has the same protection as a personal photo.

Explicit wallpaper choices through `wallpaper set BACKGROUND`,
`theme apply ID BACKGROUND` or `appearance set --wallpaper` also release
a pin. Choosing a palette alone, opening a preview without a background
and cycling through pictures cannot do that. The separate
[`appearance pin`](#history-and-undo) command retains a history entry.

### Desktop previews

[LivePreview](src/appearance/trials/live.rs) owns a connected preview
for a Settings or Theme Studio window. Each edit supersedes any work
still pending. A worker checks the picture and sends the resolved
palette and any new pixels to the launcher. A matching digest lets
edits reuse the same pixels as a thumbnail arrives. No source path
travels with them. The window can still edit locally when a preview
ends or the launcher is unavailable. Save and Apply use the ordinary
checked writers and never commit the overlay.

In an unlocked CrowbarOS session, try a theme for up to 30 seconds.
The shell, window frames and participating native apps follow the trial.
Studio Mode stays neutral. A personal photo stays in place unless you
name a background. Foot, Ghostty, GTK and the desktop portal keep their
saved settings. A preview creates no account files or history entries.

```sh
crowbar theme preview nord short-day.webp
crowbar appearance get --json
```

For a catalog theme, the first command prints how to keep or cancel the selection.
Use the same terminal or Agent thread. With JSON, the receipt gives
`trial_id`, `base_revision`, `sequence`, `theme_id`, `background`,
`keeps_photo` and `expires_in_seconds`. The `trial` field in
`appearance get` shows only the caller's current receipt. If the launcher
is busy, reconnecting or unable to identify the caller, the command still
returns the saved choice and omits `trial`. The other fields and
`theme list`'s `active` describe the saved choice.

- `crowbar theme apply nord --trial TRIAL_ID` commits exactly the
  previewed selection, including its picture. Supply the receipt's
  `trial_id` in JSON alongside `id`. A replaced, canceled, expired or
  already used ID fails. A changed design, image, local accent for that
  design or accent lock needs a fresh preview. The same checks apply
  when keeping a wallpaper preview.
- `crowbar theme cancel TRIAL_ID` discards the preview and reports the
  latest saved `revision`. Motion and other edits made during the trial
  survive. Another preview by the same owner replaces the first and
  returns a new ID.
- `crowbar theme apply nord` keeps a matching trial, including the
  chosen background. A different ID or an explicitly different background
  selects a fresh choice. Without a trial ID and with no launcher running,
  Apply can still select a theme locally.

The shell calls `ConnectedTrial::browse_on` with the saved revision,
the design fingerprint and any reviewed image digest. A wallpaper-only
trial must match the saved design. `ConnectedTrial::apply_on` uses a
second connection to keep the choice while its owner remains connected.
`accept_trial` verifies the design and picture when Studio Settings
takes over a switcher preview.

Call `preview_theme`, `current_trial`, `cancel_trial` and `apply_named_theme`
from Rust. An editor can hold the handle from `connected_trial` for up
to two minutes. Dropping the handle dismisses its preview. Locking or
losing the [launcher session](../../base/launcher/README.md#desktop-previews)
also ends it. The launcher serves `.config/crowbaros` under the home
directory recorded for the login account. Changing `HOME` or
`XDG_CONFIG_HOME` to use a different configuration directory keeps
the command local unless you supply `CROWBAR_LAUNCH_SOCKET` explicitly.
Set the variable to an empty string to disable the preview connection.

#### Preview a saved draft

Use the ID and revision from `crowbar theme drafts`. For example, to try
revision 2 of Sea Glass in the light tone, use either command.

```sh
crowbar theme preview --draft sea-glass --expected-revision 2 --variant light
crowbar theme preview --input '{"id":"sea-glass","draft":{"expected_revision":2,"variant":"light"}}' --json
```

Omit `variant` for the draft's saved tone. You can choose `dark`, `light`
or `warm-paper` without editing the draft. The preview uses the selected
picture unless you pinned a personal photo. A background argument is
invalid for a draft.

The owner's receipt includes `draft` with `id`, `revision` and `variant`.
Its `theme_id` identifies a temporary overlay. The same client can
replace the trial or run `crowbar theme cancel TRIAL_ID`. It expires
within 30 seconds. Applying a draft trial is refused, even if a catalog
theme has the same ID. To keep the design, end the trial, save the
desired tone and [apply the draft](#apply-a-draft).

[Theme Studio](../../apps/theme-studio/README.md#compare-drafts) calls
`connect_draft_trial` with the saved summary and tone it displayed.
`DraftConnection::watch` starts staging on a worker and reports the
receipt and the end of the trial. Dropping the watch cancels a pending
or active preview. The launcher checks the reviewed manifest and the
selected artwork before showing it. The connected limit is two minutes.

### Concurrent edits

Catalog changes, Studio Settings, Viewer and `appearance set` share
`appearance.lock` in the person's configuration directory. A writer waits
up to one second for the lock. Image conversion happens outside the lock.
The catalog checks the chosen theme, image location and SHA-256 of the
source bytes again under the lock before publishing the prepared pixels.
Theme Studio stages a new folder privately and refuses a name already in
use. It checks the manifest and every copied image again before moving
the folder into the catalog. Deleting an active personal override stages
the installed design that it will reveal. A cleanup failure after the
switch reports that some personal files remain.

`load_for_edit` returns the active theme and an `AppearanceRevision`.
Keep that revision with the draft. It distinguishes catalog IDs within
the same tone and checks the design's origin, name, tone and unmasked
palette. It also tracks the chosen background and wallpaper header.
`save_checked` applies only edited fields to the latest preferences.
An explicit choice counts even when the category or wallpaper name
matches the saved one, such as choosing Dark while using Tokyo Night.
The [local editor](src/appearance/themes/editor.rs) uses `theme_catalog`
to list designs and `preview_background` to get a bounded thumbnail
with the source digest. `preview_wallpaper` reads the committed image for
a revision or a named built-in wallpaper. Both preview paths run on a
worker and leave the account untouched.

`save_catalog_checked` verifies the design and
picture, merges untouched switches and publishes the draft once. Leave
the background out to keep a personal picture. An explicit background
replaces it. A picture edit within the current design records a wallpaper
change. A replaced source cannot silently stand in for a picture the
person previewed.

Viewer and Files call `set_personal_wallpaper` with normalized pixels.
The command uses `pin_wallpaper` for a local file. Settings stages the
normalized pixels with `PersonalPicture::read` and reviews a return to
theme artwork with `PhotoEdit::follow`. Save checks the displayed
revision and commits the pin or release with the other edits. A
background selected underneath a pin is remembered for that design.
The command `follow_theme_wallpaper` checks the design and picture again. An overlapping edit returns
`AppearanceError::Conflict` with the affected fields and latest revision.
The caller keeps its draft for review.

A save stages and verifies any replacement pixels and the complete record
before publishing the active reference. A pre-publication error keeps the
previous revision active and restores a staged personal folder. A failure
to restore retains the folder privately.

Fulcrum has no window or workspace animations and exposes no reduced-motion
IPC. The `crowbar` command and Studio Settings both use `NoAnimations`, so a
save works identically on the desktop, at a console, and over SSH.

### History and Undo

A restore applies the selected revision's high contrast and reduced
motion settings. Undo checks for overlapping edits before reversing
a change to either switch. Recovery keeps both preferences.

Read the [local history](../crowbar-theme/README.md#local-history) with
`crowbar appearance history`. Changes appear newest first, up to 30 per
page. The unfiltered list shows UTC time, the kind of edit, its changed fields
and a label for edits made in an Agent thread. The action records only
a yes or no for the thread hint. It never saves a thread ID or relies
on the hint for authorization. History labels both `wallpaper set` and
`wallpaper next` as wallpaper edits. It shows the catalog filename when
the saved picture matches that selection. Personal pictures have no
source path in history. Large sets of accent edits can shorten a page.
In JSON, pass `next_before` as `before` to read
the next page, stopping when the cursor is null.

```sh
crowbar appearance history --json
crowbar appearance history --before 37
crowbar appearance pin 28
crowbar appearance pin 28 --remove --expected-revision 36
```

For “Go back to Friday”, look up the day first. The most recent Friday
includes today if it is Friday. You can also give a calendar date,
`today` or `yesterday`. Add a local minute to narrow the search.

```sh
crowbar appearance history --on Friday
crowbar appearance history --on 2026-12-11 --at 14:05 --json
crowbar appearance history --agent --json
```

Filtered results use the current local time zone. Each entry includes
`local_time` with its UTC offset. A minute that occurred twice when the
clocks went back can return both sets of changes. An entry with no usable
time still appears in undated lists.

`lookup.total` counts all retained matches, including older pins.
Use the resolved date in `lookup.on` with the same filters and
`next_before` when paging. Check `lookup.status` before choosing.

| Status | What to do |
| --- | --- |
| `choose` | Show local times, offsets and changes. Ask which revision the person means, even if only one match fits on this page. |
| `single` | Show the matching revision and what it would bring back. Confirm before restoring. |
| `missing` | Explain that history keeps the last 30 changes and pins unless removed. Never substitute a nearby choice. |
| `end` | There are matches, but none older than this cursor. |

Looking up a date leaves the desktop alone. To bring back the selected
appearance, pass its revision and `lookup.current_revision` to
`appearance restore` as `revision` and `expected_revision`. To reverse that
restore, pass the new revision to `theme undo`.

Pin a revision to keep it beyond the latest 30 changes. Removing an
older pin can release the choice and its images immediately. Neither
operation changes the active revision. For either operation, pass the
current revision as `--expected-revision` (or `expected_revision` in JSON)
to refuse a change after another save. If history reports an unreadable
older pin, restore its record from a backup or remove the pin by the
reported revision number. Removing that pin works even if the record
is gone. An unfiltered list can still show other pages. A filtered search
reads every retained record on each page to count matches, so an unreadable
pin prevents that search. You can still undo or restore other changes by
revision number.

Use `crowbar appearance remove 28 --expected-revision 36` to permanently
remove entry 28 while 36 is current. The action refuses a pinned entry
or the current one. Its JSON reply gives `removed_revision` and the
unchanged active `revision`. Later changes keep their own Undo data,
including any pictures they still need. In
[Studio Settings](../../apps/studio-settings/README.md#appearance-history),
the same action follows Delete and confirmation. History comparisons
use `history_scene` for saved colors and asset availability. Its result
contains no image data or paths.

To reverse just one Agent edit, find it with `--agent` and review it
against the desktop revision returned by the lookup. For example, if
the Agent made edit 34 and the desktop is at 36, run
`crowbar theme undo 34 --agent --review --expected-revision 36`.
The Agent filter refuses a personal edit. Review writes nothing. It
shows current and proposed values, including separate changes for locks
and theme adjustments. If the same theme ID has two palettes, the review
names the first differing color and counts the others. A `review`
result can be applied by omitting `--review`.
For `needs-decision`, ask whether to keep or replace the later choices.
Keep `--agent` and both revision numbers when sending the decision.
Cancel by leaving the review without sending a command.

Use `crowbar theme undo` for the last change or name a revision, as in
`crowbar theme undo 34`. Suppose revision 34 changed the theme and Studio
Mode. Revision 35 changed reduced motion and revision 36 changed Studio
Mode again. Undo reports `needs-decision`, lists the theme in `fields`
and Studio Mode in `conflicts`, and leaves revision 36 active. Choose one
of the following after reviewing the later edits.

| Decision | Command |
| --- | --- |
| Undo the theme change and keep the later Studio Mode setting | `crowbar theme undo 34 --overlap keep --expected-revision 36` |
| Undo both changes from revision 34 | `crowbar theme undo 34 --overlap replace --expected-revision 36` |

Both choices preserve the motion preference. A new save after review
invalidates either command. Read history again before deciding.

If you change the theme and keep the same picture, you can still undo
an earlier wallpaper change on its own. When Undo combines a built-in
theme and wallpaper from different edits, `wallpaper next` advances from
the picture on display.

History includes the active design's `accent` and `theme_accent` before
and after each edit. When a save changes an accent, `accent_changes`
lists every adjustment, including edits to inactive designs. Each item
gives the `before` and `after` colors. A `theme` scope names the design
by `theme_id` and `personal_theme`. A `lock` scope applies across themes.
A null color means inherited for a design or unlocked for the lock.

Undo checks each edited design and the lock separately. In a
`needs-decision` result, `accent_changes` lists what can be undone
without disturbing later edits. Each entry in `accent_conflicts` shows
the current color in `before` and what replacing it would restore in
`after`. Choosing `keep` skips those changes. Choosing `replace` includes
them in the applied changes. Empty lists are omitted. Restore brings
back the recorded design's local accent, fonts, icons and cursor along
with the saved locks across themes. Other designs keep their adjustments.

To restore a retained appearance, use a command such as
`crowbar appearance restore 28 --expected-revision 36` while 28 is
retained and 36 is still current. Restore verifies the original pixels
even if their catalog entry has gone away. Missing or damaged pixels
prevent that restore. For a built-in wallpaper, Restore and Undo check
that the shell's installed image can be decoded before saving. Restore
also checks the picture that Undo would bring back.

Restore and Undo return the same saved choice as `appearance get` along
with `source_revision`, `status`, `fields`, `conflicts` and `warnings`.
An `applied` result describes the new revision. Both `unchanged` and
`needs-decision` describe the current revision without adding an entry.
When Restore or Undo changes the theme, accent, Studio Mode or high
contrast, `applications` reports each app's result. `warnings` names apps
that need attention or a restart. A theme change under Studio Mode
leaves a matching Ghostty palette alone. A missing palette is repaired.
The revision stays saved if an app update fails. Fix the app configuration
and run
[`crowbar appearance sync`](#retrying-application-settings) to retry the
latest revision without adding another history entry.

The source and expected revision are positive integers. Omit optional
arguments to use their defaults. An explicit JSON `null` is invalid.

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests that run the `crowbar` command are in [`cli/`](cli/README.md), the
tests that install a vendor app with it among them. The installer's unit
tests are in [`crowbar-vendor-apps`](../crowbar-vendor-apps/README.md).
