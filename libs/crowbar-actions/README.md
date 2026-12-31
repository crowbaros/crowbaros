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
     - [`appearance undo`](#undo) (`mutates: true`, `needs_root: false`)
     - [`appearance reset`](#recover-a-readable-desktop) (`mutates: true`, `needs_root: false`)
     - [`theme list`](#themes-and-backgrounds) and [`theme show`](#read-a-theme)
       (`mutates: false`, `needs_root: false`) read the library and one theme
       with its colors.
     - [`theme favorite`](#themes-and-backgrounds) (`mutates: true`,
       `needs_root: false`) adds or removes a favorite.
     - [`theme create` and `theme edit`](#make-and-edit-themes),
       [`theme reset`, `theme delete` and `theme restore`](#reset-delete-and-restore)
       (`mutates: true`, `needs_root: false`) change the library.
     - [`theme artwork`](#agent-artwork) (`mutates: true`, `needs_root: false`)
       checks Lever and saves a generated picture as a new theme.
     - [`theme preview` and `theme cancel`](#desktop-previews)
       (`mutates: true`, `needs_root: false`) start and end a desktop trial.
     - `theme apply`, `wallpaper set` and `wallpaper next`
       (`mutates: true`, `needs_root: false`) apply a theme or choose a
       wallpaper.
     - [`wallpaper list`](#wallpapers) (`mutates: false`,
       `needs_root: false`), `wallpaper add`, `wallpaper remove` and
       `wallpaper adjust` (`mutates: true`, `needs_root: false`) name every
       wallpaper, keep the person's own and say how the desktop shows them.
     - [`wallpaper pin` and `wallpaper follow`](#personal-pictures)
       (`mutates: true`, `needs_root: false`) pin a local image across
       themes or return to the theme's own wallpaper.
     - `wallpaper set`, `wallpaper adjust`, `wallpaper pin` and
       `wallpaper follow` also do this for the [lock screen](#lock-screen).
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
   - [Remote access](../../lever/remote/README.md) needs no root. The
     person alone can use `remote status`, `remote enable`, `remote disable`,
     `remote pair`, `remote devices`, `remote revoke` and `remote name`.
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
     - `power lock` (`mutates: true`, `needs_root: false`) — [locks the
       desktop](#locking-the-desktop) now, for the person alone. No action
       unlocks it.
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
       snapshot and stays as it is on a restore. Until the restart the root
       helper [refuses to change software](../../base/helpers/README.md) for
       every caller, a vendor app's Void packages, services and system files
       included. A vendor app with only commands left to run as root is refused
       by `crowbar vendor-apps` itself, before the ask. What changes only the home goes on.
   - Software actions (see [Software](#software) below):
     - `software search` (`mutates: false`, `needs_root: false`) — searches
       Void's repositories for packages matching a name or description as the
       person with no root and no ask (`crowbar software search <query> [--limit <1..500>]`),
       returning each match's version, description, and installed version if
       installed, with the name and icon of the app in it. An app's name finds
       its package too.
     - `software show` (`mutates: false`, `needs_root: false`) — shows one Void
       package's repository version, description, installed and download sizes,
       license, homepage, repository, architecture, and whether and what
       version is installed, with the apps in it, as the person with no root
       and no ask (`crowbar software show <package>`).
     - `software install` (`mutates: true`, `needs_root: true`) — installs one
       or more Void packages through Base's root helper behind Fulcrum's ask
       (`crowbar software install <pkg>...`), marks them as chosen, so that no
       clean-up takes them for unused. An install
       [changes no package that is there](#an-install-only-adds). It streams
       XBPS output directly from the root helper to stdout/stderr in human mode
       or returns a typed JSON result in `--json` mode.
     - `software remove` (`mutates: true`, `needs_root: true`) — removes the
       named Void packages and no other (`xbps-remove -y`) through Base's
       root helper behind Fulcrum's ask (`crowbar software remove <pkg>...`).
       XBPS refuses one that another installed package needs. What only the
       removed ones needed stays until an [update of
       everything](#updating-everything) cleans it up.
     - `software update` (`mutates: true`, `needs_root: true`) — syncs
       repositories and applies all pending system package updates, XBPS's
       own first (`xbps-install -Suy xbps`, then `xbps-install -Suy`), through
       Base's root helper behind Fulcrum's ask. XBPS installs no other update
       while it has one itself. With `xbps` on hold only the second command
       runs, and it changes nothing while XBPS has an update.
     - `software check` (`mutates: false`, `needs_root: false`) — lists the
       Void packages and vendor apps an update of everything would change,
       installing nothing (`crowbar software check`).
     - `software update-everything` (`mutates: true`, `needs_root: false`) —
       brings Void packages and vendor apps up to date after a snapshot,
       behind one ask (`crowbar software update-everything
       [--without-snapshot] [--background]`), and names the apps it leaves to
       `vendor-apps update`. See
       [Updating everything](#updating-everything).
     - `software progress` (`mutates: false`, `needs_root: false`) — where the
       current or last of those is, and how it went (`crowbar software
       progress [--wait <seconds>]`).
   - Vendor app actions (see [Vendor apps](#vendor-apps) below):
     - `vendor-apps list` (`mutates: false`, `needs_root: false`) — lists
       every known vendor-app recipe (shipped in `/usr/share/crowbaros/recipes`
       and the person's own in `~/.config/crowbaros/recipes`, plus any
       installed app whose recipe is missing or refused), with its name for people, group,
       maker, launcher entry, installed status and reported version
       (`crowbar vendor-apps list`). The JSON answer leaves out what
       an app has none of, what is false and where a shipped recipe's file is, all of
       which `vendor-apps show` gives. For sixty apps, none of them installed, it is under
       24,000 bytes, which every harness gives its Model whole when an action
       succeeds. A test holds it there.
     - `vendor-apps show` (`mutates: false`, `needs_root: false`) — shows one
       vendor app's recipe details, what people are told about it, TOML source,
       installed version, its own processes running now, any `[root]` acts,
       what its recipe says removing it leaves in the home, with sizes for an
       installed app, and which Void
       packages an install adds or a removal takes (`crowbar vendor-apps show
       <name> [--release]`). For a [Void app](recipes/README.md#a-void-app) `setup` has
       its services, those that are off or do not run, those a removal turns off, whether the
       setup is unfinished, what needs the app and what a removal leaves on the machine. `next` is the step an install leaves to the person. `trash_error` and `removes_packages_error` say why
       it is not known what may go, and `trash_waits_for` names what has to be
       closed before its data can go to the Trash. `system` says which
       [files root puts in place](recipes/README.md#an-app-with-system-files), for
       an app that has any. With `release` it also looks up the latest release
       and its size, which reads the network. `held` says why no update takes an app
       that has a recipe of the person's own until it is installed again, and
       `commands_added` which commands an install adds. An installed
       app whose recipe is refused, or is for another kind of app than is
       installed, is shown as what is installed, with
       `source` `refused` and the reason in `recipe_error`.
     - `vendor-apps save` (`mutates: true`, `needs_root: false`) — validates
       and atomically writes a person's recipe to
       `~/.config/crowbaros/recipes/<name>.toml` from a typed `recipe` object
       or raw `toml`, with optional `check_release = true` to verify the live
       upstream release, asset, and checksum before saving.
     - `vendor-apps discard` (`mutates: true`, `needs_root: false`) — moves
       a person's own recipe and its icon to the Trash, for an app that is not installed
       (`crowbar vendor-apps discard <name>`).
     - `vendor-apps add-website` (`mutates: true`, `needs_root: false`) — installs
       a website that has no recipe as a [web app](recipes/README.md#a-web-app)
       (`crowbar vendor-apps add-website <address> [--name <name>] [--icon
       <path>]`), with the name and icon it gives itself unless told others, and
       saves its recipe among the person's own.
     - `vendor-apps install` (`mutates: true`, `needs_root: false`) — carries
       out a recipe as the person (`crowbar vendor-apps install <name>
       [--revision <sha256>]`). It downloads and checks the release first. If
       the recipe declares `[root]` acts, it then sends
       those still needed to Base's root helper behind one Fulcrum ask
       before modifying anything in home, and runs nothing on a
       `no`. With `revision`, a recipe that changed since the caller read it is
       refused. So is one for another kind of app than is installed under
       its name, until that is removed. With `release`, the `id` that `show` gave with the latest release, so is
       any other release, file or place, before anything of it is asked for. A
       program that shows the person where an app comes from passes both. For a Void app it has root install the packages, turn on the services
       and run the setup commands behind one ask, or what is left of that. `next`
       in the answer is the step left to the person.
     - `vendor-apps next` (`mutates: true`, `needs_root: false`) — says whether
       [that step](recipes/README.md#the-step-after-the-install) is done, and with
       `begin` begins it and answers with the address it goes on at
       (`crowbar vendor-apps next <name> [--begin]`).
     - `vendor-apps remove` (`mutates: true`, `needs_root: false`) — removes
       an installed vendor app's files, links, install-step paths, and launcher
       entries while keeping its own settings/data, or moving them to the Trash
       with `trash` (`crowbar vendor-apps remove <name> [--trash]`). Recorded
       `root_remove` commands and the removal of the Void packages
       [installed for it alone](recipes/README.md#packages-installed-for-an-app)
       go behind one Fulcrum ask first, and nothing is removed on a `no`. A Void app's
       services are turned off and its packages removed in the same way.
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
     - `services enable` and `services disable` (`mutates: true`,
       `needs_root: true`) — turn a service in `/etc/sv` on, now and each time
       the machine starts, or off, in the same way
       (`crowbar services <enable|disable> <name>`). Turning off a service Base
       keeps up is refused before any ask.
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
       For a child’s workspace, the JSON forms of these three actions also
       accept an [expected owner and visit](#windows-and-workspaces).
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
     `appearance_undo`, `appearance_reset`,
     `theme_list`, `theme_show`, `theme_create`, `theme_edit`, `theme_apply`,
     `theme_validate`, `theme_marketplace`,
     `theme_download`, `theme_install`,
     `wallpaper_set`, `wallpaper_next`, `wallpaper_pin`, `wallpaper_follow`,
     `wallpaper_list`, `wallpaper_add`, `wallpaper_remove`, `wallpaper_adjust`,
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
     `software_update`, `software_check`, `software_update_everything`,
     `software_progress`, `windows_list`, `workspaces_show`, `windows_move`,
     `windows_focus`, `windows_close`, `windows_minimize`,
     `windows_unminimize`, `services_list`, `services_show`,
     `services_start`, `services_stop`, `services_restart`, `services_enable`,
     `services_disable`, `vendor_apps_list`,
     `vendor_apps_show`, `vendor_apps_save`, `vendor_apps_discard`, `vendor_apps_add_website`, `vendor_apps_next`, `vendor_apps_install`,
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
   `InputWatcher`, `LauncherEntriesWatcher`, `PowerWatcher`, and `FileWatcher`
   for one file such as XBPS's package database)
   with automatic ancestor directory promotion (for fresh accounts whose config
   folder does not exist yet) and a fixed 60 ms coalescing window from the first
   event. Appearance uses the [theme store's watcher](../crowbar-theme/README.md#change-notifications)
   and shares [snapshot delivery](../crowbar-fs/src/dir_watcher/snapshot.rs)
   with the other settings. A published revision is visible even while the
   writer still holds the lock. The catalog watcher also reports a
   replacement store whose revision numbers start over. Studio Settings
   verifies changed choices in the background before showing them.
   Idle windows do no polling.

## Settings a sandbox hides

A harness can run its terminal commands in a sandbox that covers
`~/.config`. Antigravity does. The person's settings then look like those of
a new account, which has none. `crowbar` tells the two apart and refuses any
action that would read or write the hidden settings. Nothing is read or
changed. The error is `unavailable` (exit `4`) and names the tool to use:

```json
{"error":{"kind":"unavailable","message":"This command cannot see the person's settings here, so use the Crowbar tool theme_list instead."}}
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
  `~/.config/crowbaros/themes`, or the file a link in the settings
  folder leads to.
- A sandbox that also hides `/proc` leaves nothing to tell a cover by, so
  hidden settings look like a new account's.
- Where a sandbox hides `~/.config` but mounts `~/.config/crowbaros` back,
  `appearance set` also reports the GTK and foot files it writes beside it.
  Those reach only the sandbox.

These actions keep settings: all of `appearance`, `wallpaper`,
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
its thread is deleted. For a delegated experiment, Lever sets `delegated`
on `create`. The copy keeps this with its owner and `list` shows it.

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

For a delegate's copy, the person must answer Fulcrum's ask even after
the assignment ends. An allowance, YOLO mode and a terminal password
cannot answer it. The person's own `crowbar system-copy apply` checks
the copy, digest and selection again after the yes. A delegate can ask
only through its live assignment. An unreadable copy record stops the act.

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
that act and asks for nothing. Lever does this and sends the act itself.
An ordinary ask that outlives the turn or a restart of Lever stays the same
act. A second send of an act that was applied is a `conflict` and changes
nothing. Lever withdraws an experiment's ask when the turn ends or Lever
restarts. It checks the record of an application that may have begun.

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
records, capture names, logs and the times this command prints keep their
fixed forms.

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

### Locking the desktop

`crowbar power lock` locks the desktop, as **Lock** in the bar and the launcher
does, and returns `{"locked": true}` once the session is locked. It takes no
arguments. Locking a locked desktop changes nothing. Locking ends a recording,
which is saved, and clears the clipboard history. With no desktop to lock it
fails with `unavailable`. **Lock Now** in [Studio
Settings](../../apps/studio-settings/README.md#the-lock-screen) calls the same
function, `power::lock_with`.

The request is `lock` on the settings bridge above. The bridge has no `unlock`,
and neither has this library: only the person's password on the lock screen
unlocks the desktop.

Locking is the person's alone. The catalog names `power lock` in `person_only`,
so Lever makes no tool of it, and the shell refuses it to an Agent's thread, to
Lever, to a program that a bus started and to a caller it cannot identify, with
`unavailable`.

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

A program that only has to know whether the network can be used asks
`has_a_way_out`, which asks the kernel for a route and sends nothing, and
follows it with `WayOutWatcher`. A gateway that leads nowhere counts as a way
out.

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
disk or a missing service is `unavailable`. The catalog names these six in
`person_only`, so Lever makes no tools of them. The recorder refuses every one
from a thread as `permission-denied`. It refuses a program that the session bus
started the same way, in a terminal the portal opened for the person too, since
the bus does not say who asked for it.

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
output streams back as it comes. `services enable` and `services disable` go the
same way. The first links `/var/service/<name>` to `/etc/sv/<name>` and starts the
service, and the second stops it and removes the link. A package that brings a service
leaves it off, so this is how one is kept on. These five take a service name of 1 to 64
letters, digits, dots, hyphens, underscores, or `@`, starting with any of them
but a dot or a hyphen; a name that is not enabled is `invalid-input` at the
root helper, before any ask. `services list` and `services show` compare names
and run nothing, so they take every service Base reports: any name of 1 to 255
bytes with no `/` or control character, not starting with a dot. Monitor lists
one whose name the five refuse, with no button. It turns none on or off.

Base keeps the desktop's services and what they stand on up
(`crowbar_ipc::root_helper::KEPT_UP_SERVICES`, listed in
[the root helper's README](../../base/helpers/README.md#the-services-base-keeps-up)).
Each may be started, and `services stop`, `services restart` and
`services disable` refuse it.
The library refuses that `permission-denied`, with what the service is,
before it connects, and the root helper refuses it again on its own, which
covers Lever's calls straight to the root helper. `services list` marks each in
`kept_up`. The stop, restart and disable summaries flag this restriction. Each
service action's full description in `crowbar describe` names the services.

## Diagnostics

`diagnostics core` ([`src/diagnostics.rs`](src/diagnostics.rs)) sends
`{"name": "<core>"}` to Base's root helper. A core holds what its program
held: a core of the shell, Fulcrum, the unlock helper, or the root helper may
hold the person's password, and one of Lever, a harness, or the keyring's daemon values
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

### Updating everything

`software update-everything` ([`src/software/updates/`](src/software/updates/mod.rs))
is one act for the person's button and the Agent:

1. **Look.** Void's index, read in memory with `xbps-install -Mun` as the
   person, and each vendor's latest release, side by side, four vendors at a
   time, so one that does not answer holds up little else. No ask. What it finds
   goes into `ready.json`. While XBPS
   itself has an update, that command lists little else, so the rest is asked
   for in a temporary folder under `/var/tmp` whose package database says what
   the system's own will say once XBPS is updated.
2. **Check.** Whether a snapshot can be made and there is room for the update.
   If not, nothing is asked and nothing changes. The room needed is every
   archive to download, every new installed size, since the snapshot keeps the
   old files, twice each app's download, and 512 MiB.
3. **Ask.** One [root act](../../base/helpers/README.md#a-whole-update). The
   root helper takes the snapshot, updates Void's packages and installs what
   the apps need. Meanwhile, once the snapshot is made, the apps' files are
   downloaded and checked. An app whose packages failed is no longer waited for.
4. **Apps.** Each app's release goes in place, as the person. An app whose
   download or packages failed is left as it was and named in `failed`. An app
   whose files root puts in place, or whose recipe runs a command as root, is left
   to `vendor-apps update`, since the one ask is for packages alone. It is in
   `alone`, with why as its `message`, and has not failed. One that no
   update takes, since it waits to be installed again or its recipe is gone or
   cannot be used, is named with the kind `held`.
5. **Clean up.** Once Void's packages are updated and the apps are in place, the
   root helper removes [old kernels, unused packages and
   downloads](../../base/helpers/README.md#what-an-update-cleans-up). It
   does not read the person's home. So this side looks up which of the
   packages XBPS calls unneeded an installed app uses, and which were
   [installed for one](recipes/README.md#packages-installed-for-an-app) or are
   needed by an install under way, before the ask and again
   now that the new releases are there, and has those kept. An app with no usable
   recipe uses what its install record names and its files hold. An AppImage that
   cannot be looked into counts as using every package that a file can name, unless
   CrowbarOS ships the recipe it was installed with. If any of that cannot
   be read, every such package stays. `cleaned` in the result says what went, how
   much it held and what could not be removed, also why when no clean-up ran.

When only vendor apps have updates and none needs a Void package, there is no
ask and no snapshot: an app is in the home, which no snapshot holds.

| How it ends | `outcome` | Exit |
| --- | --- | --- |
| It ran to its end, even if a part failed | `updated` | 0 |
| Nothing waited but what is in `alone` | `nothing_to_do` | 0 |
| The person said no | `refused` | 5 |
| It was called off, or its starter went, before the yes | none: `state` is `cancelled` | 5 |
| Nobody answered a thread's ask within 150 s of its start, or the look took that long. The error says which | none: `state` is `cancelled` | 4 |
| No snapshot could be made | `no_snapshot`, with `reason` and, for a full disk, `free` and `needed` | 4 |
| The system goes back to a snapshot at the next restart, with `--without-snapshot` too, or the person chose that while the ask waited | `no_snapshot`, with `reason` `restore_pending` | 4 |
| Another job runs | its file is not touched | 3 |
| Void was not reached and no app has an update, or the root helper went away | `failed` | 4 |

A failed app does not make the command fail: an error would drop the rest of
the answer. A caller that wants all or nothing reads `failed`. Its `kind` says
what was not updated: an `app`, one that is `held` since no update
takes it, the `system`'s packages, or, as `unchecked_void`
and `unchecked_vendors`, a side that could not be looked up. A
restart that a result offers and nobody answered is kept in the next job's
`update.restart`, so it is in the next result too, and is still on offer when that
update is called off or cut short (`Job::restart_on_offer`). When
the root helper gives the turn before a clean-up, the update adds its own
reasons there, so one cut short after that offers its restart too. An app that was removed or
installed again meanwhile is left as it is and named nowhere. `updated` is the
difference of what is installed before and after, never the plan.

Each app has a `label` to show people: its title, with its recipe's file name
after it unless CrowbarOS ships the recipe, since a recipe can give any title. An
app with no usable recipe is titled by that file name alone, with the name itself
after it only where another app has the same title.
`now` and `reopen` name apps the same way. The ask shows the recipe's file name,
which is what the root helper is given.

`--background`, on the desktop alone, answers as soon as the update has begun. For a
thread, the update runs in a process of its own and the call answers at the yes.
Before that a Stop, or 150 s in all, calls it off and takes the ask back.

`ready.json`, beside the job's files, keeps what waits: the last look, by a check
or an update, less what an update brought up to date. A side or an app that a look
did not reach keeps what it had. A look that began before an update ended
says nothing of what the update left, so it is dropped. A time in the file that
is yet to come, from a clock that was wrong, counts as none. `complete_at` is
when the last look began that both Void and the vendors answered, from which
Base's [update check](../../base/README.md#the-update-check) counts its 6 hours.
A job whose install stopped since the system has to be updated first knows more
than the last look, and notes that in `behind_since`. Until a look at Void that
began later, `ReadyUpdates` is old and never up to date.
`UpdatesWatcher` follows how many updates wait. An app that is updated alone is one
of them, in `apps` with why as its `message`
(`VendorAppCheckItem::is_updated_alone`). `held` has the apps that no update
takes: until the person installs one again, or gives it a recipe that can be
used. Each has the reason as its `message`. They count as no update.

Two parties take out what no longer waits. An update of everything, and Software
or a `vendor-apps` command when it updates or removes one app, take out what they
changed as they end, and `settled_at` then drops a look that was under way. A
command writes nothing where no list is kept. For every other program,
`InstalledWatcher` hears when an update may have been made, and
`updates::leave_what_waits`, which Base's update check calls, takes out each
package that is no longer at its `from`, and each app installed again or removed
since the look or whose own recipe was saved since. An app in `held` stays when
its recipe is saved, since only the next look tells whether an update takes it.
For an app that Software updates, either may come first, so the app's old version
is kept with it in `failed`.

An app that is updated by itself also leaves `failed` or `alone` in the last
result and is named in `updated` there, so an outcome of `nothing_to_do` becomes
`updated`, and `finished_at` the time of the app's update. Where a later look
found updates that still wait, they come first: a `nothing_to_do` result that
names no restart and no other failure stays one, without the app, whether the app
had failed or was left out, so Updates shows what waits. One that still names
something becomes `updated` and keeps its time. An app that is removed leaves them
too. Software does that when its job ends, `vendor-apps update` after each app,
whatever becomes of the next one, and `vendor-apps remove` at its end. If another
job keeps a command from doing so, it says that the result may still name the app,
and the app's next update takes it out. An update of everything under way names
what its own look found.

### Jobs

[`src/job/`](src/job/mod.rs) runs a change in a process that outlives what began
it. Its folder is `~/.local/state/crowbaros/software/`, for the person alone. It
stays there whatever `XDG_STATE_HOME` says, because programs with different
environments meet in it: a terminal's, a thread's, an app's and Base's services'.
A program finds it with `Jobs::for_user`, or with `Jobs::of` when it knows the
home.

| File | What it holds |
| --- | --- |
| `lock` | Held by the running job for its whole life, with the job's ID in it. One job of any kind runs at a time |
| `update.json`, `update.log` | The current or last update of everything, and up to 1 MiB of its raw output |
| `app.json`, `app.log` | The same for one app or package, so that installing one does not take the place of the update's result |
| `seen.json` | The ID of the last job of each kind whose result the person has put away. `Jobs::seen` notes it under `seen.lock`, a lock of its own, and `Jobs::read` applies it |

- Only the holder of the lock writes a job's file, a whole new one each time, so a
  reader never finds half of one. A change of state is written at once, and progress at
  most once a second. The answer of the command that ran the job comes from
  its memory and not from the file.
- A result the person puts away stays away, whatever runs then or is written of
  that job later: no job holds `seen.lock` or writes `seen`. An open window hears of
  it from its `JobWatcher`.
- When the yes, the snapshot's label or the result cannot be written, as on a
  full disk, the job empties its own log to make room and tries once more. What a
  clean-up removed, and what it could not, is then said in the log again. If
  that fails too, the log and the error output say so, and a later reader finds the
  job cut short.
- A lock that is a link or no regular file is never opened: the error names it
  and says to move it elsewhere. Anything else odd in a file's place counts as no
  file and the next job replaces it, except a folder, which is named in the same
  way. Reads are bounded.
- A file with no result whose job does not hold the lock was cut short. If
  `can_stop` is still true it had changed nothing, and its state is
  `cancelled`. Otherwise it is `interrupted`, and `update.snapshot` names the
  way back when there is one. When its `clean_up` step had begun, everything
  before it was done (`Job::ended_cleaning_up`).
- `Jobs::cancel` ends a job while `can_stop` is true. It opens the process
  first and then checks that this very job holds the lock, so it never signals
  another process. When the job had noted the person's yes in the same moment, it
  says that the job had begun, with its snapshot: the root helper finishes the
  step under way and starts no other.
- A yes can come so late that the job ends before it notes it. `updates::cancel`,
  which Software uses, and a thread's call that runs out of time then look for a
  snapshot made since the update began. If there is one, they say that the
  update had begun, and its state becomes `interrupted`. For an update without
  a snapshot nothing is looked for, and a job that ends another way in that
  moment, as with Ctrl+C, has nobody to look: both read `cancelled`, though the
  first step is still finished.
- The job and its starter speak over two pipes. The job says
  `{"begun":"<id>"}` or why not, then `{"running":true}`. The starter writes
  `go` to let it go on alone. An input that closes before that calls the job
  off while it can still stop.
- A job never takes a password at the terminal it was started from.

One app or package is installed, updated or removed as a job by
`crowbar_actions::software::app_job::start`, which takes a `JobRequest` and
answers the job's ID. It starts `crowbar software job`, which is no action: it
reads the request as the first line of its input, before `go`, and refuses
anyone but a starter. A program follows it with `JobWatcher` for `JobKind::App`.
The steps of each request, in order:

| Request | Steps | It can be stopped until |
| --- | --- | --- |
| `Install`, `Update` of a vendor app | `look`, `download`, `ask`, `install` | the yes, or `install` when nothing needs one |
| `Install` of a Void app | `look`, `ask`, `download`, `install`, `set_up` | the yes |
| `InstallPackages` | `look`, `ask`, `download`, `install` | the yes |
| `AddWebsite` | `look`, `install` | `install` |
| `Remove`, `RemovePackages` | `ask`, `remove` | the yes, or `remove` when nothing needs one |

An `AddWebsite` holds the name and the PNG that the person was shown. Without a PNG
the app has the symbol for websites. The job asks the site for nothing, and its file
leaves the picture out.

`app_job::cancel` calls one off. When the person's yes came in the same moment, it
says that the job had begun and names the Void packages that the root helper still
installs or removes. For an app, `app.packages` in the job's file has them from
before the ask, unless the first act is a command of its recipe: the root helper
then takes no package. `app.noted` has those of them that were
[noted for the app](recipes/README.md#packages-installed-for-an-app) by then. An
app's packages are noted before its job says that it has begun, so one that is newly
noted tells of a yes that the job had no time to write. Nothing tells of such a yes
where no package is newly noted, as with packages installed or removed by name, an
app's removal, and an install that adds none, whose packages an earlier one had
noted or whose note cannot be read. The job then reads `cancelled`, though the first step is still finished.

A step with nothing to do is `skipped`. `AppResult` says whether it is `done`,
was `refused` at the ask or `failed`, with the error. After an install, `next` is the
step left to the person, where the recipe has one. When it ends, the list of
[updates that wait](#updating-everything) drops what it brought up to date or
removed, and an app the last update of everything failed to update leaves that
update's failures.

### An install only adds

Void's packages are updated together, never one alone, so an install of a
package or an app adds packages and changes none that is installed. XBPS alone
would update a library for the package that needs a newer one, and leave what
else uses that library behind.

Before anybody is asked, `software::plan_install` has XBPS say what the install
would change. Every install, `software install` among them, goes by Void's list
of packages as it is now, read in memory. A repository that does not answer is
left out. If that leaves XBPS unable to find the package or a dependency,
the list on disk can supply what is missing. XBPS checks that the plan on
disk includes the versions the missing dependencies need. A conflict from
a repository that did answer stands even if the list on disk would allow the
install. An app from its maker that needs a package is looked at before its
download. The install stops as a `conflict` when a package that is there would
get another version, since the system has to be updated first, or would make way
for a new one. It stops the same way when XBPS finds that what is installed does not
go with the new packages, or conflicts with one of them. One function,
`refusal_of_an_install` in `crowbar-ipc`, gives the words for the look before the
ask and for the root helper: what to do, and after it what XBPS printed. A
conflict with old versions alone of an installed package (`lib<2.0_1`) waits for an
update. A package in the way is named for removal. When only the version the
install would bring conflicts, the refusal names the package already there and
leaves it alone. An install that needs an update tells Software to check again,
whether the install began at a terminal or ran as a job. A package that XBPS
holds back stays as it is. While the system waits to go back to a snapshot,
an install that would stop here gives that as
the reason: the restart comes before an update.

The act then loads the list too (`sync`), so no file is asked for that Void has
replaced since. The answer to an ask can take a while, so the root helper [looks
again](../../base/helpers/README.md#what-an-install-changes) as it carries the
act out.

### Searching and showing packages

`software search` and `software show` ([`src/software/`](src/software/mod.rs))
spawn `/usr/bin/xbps-query` (`CROWBAR_XBPS_QUERY` for tests) as a child process
of the caller as the person, with no root and no ask:

- Both check `xbps-query -L` first and switch to `-MRs` / `-MR` (in-memory
  repository sync) when any configured repository lacks a local index (`-1`).
  Both pass `--` before the query or package operand so a leading hyphen never
  parses as an option.
- When XBPS cannot open a repository or a local repository has no index,
  both keep what the others returned. The command says that a repository did
  not answer and includes `"incomplete": true` in JSON. An empty search then
  means no match in the repositories that answered. If only the local package
  database knows the package, `software show` gives the installed version.
  Otherwise a lookup that cannot establish absence reports unavailable.
  Both report `unavailable` (exit `4`) if no repositories are configured,
  the query fails or XBPS reports another error.
- `software search` returns `{"query", "packages", "total", "truncated"}`,
  joining `-Rs` / `-MRs` matches with `xbps-query -l` so older installed
  versions still report `installed: true` and `installed_version` (only
  XBPS's `installed` / `ii` state counts as installed, never `half-removed`,
  `unpacked`, `broken`, or `not-installed`). Through `crowbar` and `--json` /
  Lever, `limit` accepts `1..=500`. Without one, the answer has the first 200
  matches, or as many of them as fit in 45,000 bytes of JSON. Software passes
  `limit: None` in-process to browse all matches. Queries over 256 characters, queries
  containing control characters, or `limit: 0` fail `invalid-input` (exit `2`)
  before invoking `xbps-query`; a search with no matches succeeds with
  `packages: []` and `total: 0`.
- Both take the names, lines, categories and icon paths of the apps in a
  package from [the file Base ships](../../docs/development/void-apps.md#in-base).
  `app` is the one the package is known by, and `other_apps` are the rest, by
  name in `software search` and in full in `software show`. Each is left out
  where there is none. An app can be a small part of its package, as in
  `nvidia`, and packages can share an app's name, so whoever shows `app` gives
  the package's name and description with it. A collection such as `puzzles`,
  which is named for none of its apps, has only `other_apps`. A package with an
  app whose name holds the query is a match as well. When XBPS did not find such
  a package itself, it is asked once more, for every package. The package of the
  very name asked for comes first, then one with an app of that very name, then
  those found by an app's name, so that a limit keeps them.
- The JSON of `software search` has no white space. Most broad queries then
  take 30 to 43 KB for 200 matches. Where nearly every match has an app,
  45,000 bytes hold about 120. A harness cuts the middle out of a result of
  about 53 KB. The 500 largest matches take 205 KB, below Lever's limit of
  256 KiB.
- `software show` queries the repository record (`-R` / `-MR`) and looks up
  the canonical `pkgname` in the local database (`xbps-query -- <pkgname>`),
  falling back to the local database alone if a package is only installed
  locally (`state: installed`). Invalid package selectors (verified locally;
  versions may include `~`) and packages missing from a complete lookup fail
  `invalid-input` (exit `2`). When a repository did not answer and XBPS found
  no package, or the `xbps-query` binary is missing, the command reports
  `unavailable` (exit `4`). Spawn I/O failures report `io-error` (exit `1`),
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
Version 9 adds `arrange_agent_workspace`. With `expected` in the JSON
input, `windows focus`, `windows move` and `workspaces show` use this
request and refuse an older version. Give the owner and numbered workspace
from `desktop_context`, including `visiting` only during a visit. For
example, `windows focus` with
`{"window":"0x2","expected":{"thread":"two","workspace":4}}` visits
the window only if it is still in thread two’s Agent workspace, the person
is on workspace 4 and no visit has started. `windows move` also takes
`"workspace":4` and restores the window there, ending any visit in the same
request. `workspaces show` with
`{"workspace":4,"expected":{"thread":"two","workspace":4,"visiting":"two"}}`
returns from thread two’s workspace even after its last window closes.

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
`src/vendor_apps/`: the ten actions' arguments and answers, the recipe model
and its checks (`recipe/`), the catalog (`catalog/`), and `VendorAppsPort`, the
port the actions are carried out through. `catalog::read` gives every app the
recipes describe and whether it is installed. It reads files alone, runs nothing
and asks no network, so a program that links no installer can use it. With the
`icons` feature, `CatalogApp::draw_icon` draws the app's icon: the file beside its
recipe, or else the one Base has of a Void app's own package. The engine that
finds a release, downloads and checks it, unpacks it, and keeps its record is
[`crowbar-vendor-apps`](../crowbar-vendor-apps/README.md), which depends on
this crate and implements the port. This crate does not depend on the engine,
so a program that links the actions and installs nothing links no HTTP client
and no archive reader. Base installs the recipes and their icons in
[`recipes/`](recipes/) to `/usr/share/crowbaros/recipes/`, and the
[lists of system files](recipes/README.md#listing-a-new-release) in
[`system-files/`](system-files/) to `/usr/share/crowbaros/system-files/`. See
[`recipes/README.md`](recipes/README.md) for the complete recipe key reference,
format/origin/checksum rules, `[root]` schema, and crash-recovery guarantees.

- **Dispatch reaches the engine through a port.** `DispatchContext` carries
  `vendor_apps: &dyn VendorAppsPort` for the ten `vendor-apps` arms.
  The command supplies `crowbar_vendor_apps::Engine` here and in the
  separate `theme_packages` port for reading theme archives and downloads.
- **`crowbar vendor-apps` is the one command at a terminal.** The person
  installs, lists, updates, and removes a vendor app at a terminal or over
  SSH with `crowbar vendor-apps install <name>`, `list`, `update [<name>...]`,
  `check [<name>...]`, and `remove <name>`, the same actions the Agent calls, and Base's boot check
  and the lab's checks install with them too. Run as the system's root, each
  refuses: it asks for what an app needs root for. Off the desktop, a
  recipe's root acts take the person's password at the terminal.
- **Creating recipes from Lever or the CLI.** `vendor-apps save` publishes the
  complete recipe schema through `crowbar describe` so Lever and any Model can
  author and validate a new recipe (`recipe` object or raw `toml`, with
  optional `check_release: true` to verify the live release, asset, and
  checksum before saving) into `~/.config/crowbaros/recipes/<name>.toml` without
  guessing paths or TOML keys.
- **Root acts behind one ask.** What a recipe does as the person runs as the
  person with no root and no ask. Of the downloads CrowbarOS ships a recipe for,
  only Spotify's needs root. Installing, setting up or removing a
  [Void app](recipes/README.md#a-void-app) needs root too. A download's recipe
  may declare an optional `[root]` table (`packages = [...]` for Void XBPS
  prerequisites and, in a shipped recipe alone, `[[root.install]]` /
  `[[root.remove]]` explicit `argv` + `cwd` commands, never shell strings).
  `Found::allowed` refuses a root command in a recipe of the person's own.
  Once the release is downloaded and checked, and before changing anything in home,
  `vendor-apps install` and `vendor-apps update` leave out
  the Void packages XBPS has installed, and send the rest of the ordered list of
  root acts to Base's root helper behind one Fulcrum ask
  (`RootRequest::Act` for one act, `RootRequest::Batch` for several). With
  nothing left to send there is no ask. On a `no`
  nothing runs, nothing is put in place and the download is deleted. Expanded `root.remove` commands are
  recorded in `.crowbar-install.json` and run behind one ask before removal.
- **Software parity.** Software (`apps/software`) lists and inspects vendor
  apps in its own process through `crowbar_vendor_apps`, with the answers' types
  from `crowbar_actions::vendor_apps`. It installs, updates and removes them as
  jobs. `vendor_apps::catalog::CatalogWatcher` tells it of a recipe saved, and of
  an app installed, set up or removed elsewhere.

- **Web apps.** `apps::check_address` says which address may be written to a
  launcher entry, by the parser that reads what a person types, and `apps::site`
  what a Chromium browser puts of it in the app ID of the window. `apps::matches_app_id` compares two of those by their sites, so
  a web app's window belongs to its entry in any browser and profile, and
  `apps::web_app_host` names the site where only the window is known. An entry with
  no icon of its own names `apps::WEBSITE_ICON`, for which the shell and Studio
  Settings draw their symbol for a website. The entry
  runs `crowbar web-app <address>`, a plain command like `crowbar quote` and no
  action, which becomes the browser through `apps::open_web_app`.
  `apps::web_app_browser` names that browser for Software. Five browsers
  built on Chromium are known by the program and launcher entry they share a name
  with: Chromium, Google Chrome, Brave, Microsoft Edge and Vivaldi. An unknown one
  as the default means Chromium. For a thread Vivaldi is left out: only the other
  four have a start script that gives a thread a profile of its own, and a test
  holds that list to
  [`thread-profile.sh`](../../base/desktop/thread-profile.sh). Its control group
  says which thread it is, and the browser is started with that thread's ID. A
  program that the session bus started, or whose thread cannot be told, opens
  none.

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
The desktop stays as it is.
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

[Undo](#undo) reverses that choice and keeps the release.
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
Inspect again to see the current and previous selections. Your desktop
stays unchanged, and so do your [edits](#make-and-edit-themes) of the theme.
A separate `crowbar theme apply harbor` uses the selected release. If the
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
even if the update removed a picture or variant. Your edits of a variant
that an update dropped stay in the library as a theme of your own. They
return over the original when a rollback or the next update brings it back.
Older editions stay on disk.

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
nothing. For a theme of the library, use its ID and the version from
`theme show`.

```sh
crowbar theme export --theme headland --expected-version "$version" \
  --author "Tide Studio" --license CC-BY-4.0 --to "Headland" --json
```

Use a public name and credit without paths, addresses, `:`, `@` or `~`.
Export trims spaces around a new credit. Keep an existing v1 author
exactly as written.

Check the public name, attribution, included files, license notices
and reasons for each exclusion. A theme of the library exports its
colors as one variant, `dark` or `light`. Its wallpapers stay private.
Each variant lists the original selection, the remaining wallpaper order
and the new default. A null default means the canvas color. Verify
permission to distribute the design and each included image. To proceed,
copy the 64 lowercase hex digits from `review` into `review_code` and
repeat the command.

```sh
crowbar theme export --theme headland --expected-version "$version" \
  --author "Tide Studio" --license CC-BY-4.0 \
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
| Theme of the library | `theme`, `expected_version`, `author`, `license` | None |
| V2 family | `bundle` | `parents` and `include` default to empty arrays |
| V1 theme | `bundle`, `author`, `license` | None |

Use `CC-BY-4.0` or `CC0-1.0` for work you can license. V2 bundles keep
their own terms. Omit unused fields. Explicit nulls, mixing the three
forms and unknown fields are errors. See `crowbar describe theme export`
for both schemas.

## The saved desktop

The [theme store](../crowbar-theme/README.md#saved-revisions) keeps one
record of the desktop in `$XDG_CONFIG_HOME/crowbaros/appearance/active.json`
(default `~/.config/crowbaros/appearance/active.json`). Until the first
save, `appearance get` returns the embedded defaults as revision zero and
creates no files. A damaged record blocks ordinary reads and saves until
a [reset](#recover-a-readable-desktop). Programs drawing the desktop then
show Nullkeel Dark.

`appearance get` reads the record. `appearance set`, `appearance undo`,
`appearance reset`, `theme apply`, `wallpaper set`, `wallpaper next`,
`wallpaper adjust`, `wallpaper pin` and `wallpaper follow` return the
revision each saved, or the current one if the desktop already matched. They add `applications`,
the [result for each app](#retrying-application-settings), and `warnings`
if an app's files could not be updated. When a change reaches the
[lock screen](#lock-screen), `lock_screen_change` says in a sentence what it
did there. It is absent if the lock screen looks and acts as before.

| Field | Meaning |
| --- | --- |
| `revision` | Number of the saved desktop, starting at 1. Zero means unsaved defaults. |
| `theme_id`, `theme_name`, `appearance` | The applied theme and its tone, `dark` or `light`. |
| `theme_changed` | The theme was edited or updated since it was applied. Apply it again to see the changes. |
| `accent` | The accent on screen. |
| `contrast_adjusted` | A readability repair changes the colors on screen. The theme keeps its own. |
| `background`, `background_revision` | Filename chosen in the theme and the pixel revision saved with it. Either can be null. |
| `selected_background` | Filename on screen, or null when another picture covers it. |
| `wallpaper` | Built-in picture that is drawn when `wallpaper_origin` is `built-in`. |
| `wallpaper_origin`, `wallpaper_revision` | [Pixel origin](../crowbar-theme/tests/fixtures/saved-appearance/README.md) and revision. The origin is `built-in` with a null revision, or `bundled`, `personal` or `ambiguous` with a pixel revision. `plain` is a [solid color or gradient](#wallpapers), which has no pixels. |
| `custom_wallpaper` | Whether separate pixels are saved, including bundled artwork. |
| `wallpaper_pinned` | The wallpaper stays when the theme changes. |
| `wallpaper_choice` | What `wallpaper set` takes to show this wallpaper again, unless its picture or theme was removed since. Null for pixels without a file. |
| `wallpaper_adjustments` | [`fit`, `dim` and `tint`](#wallpapers). |
| `lock_screen` | The [lock screen](#lock-screen) reports `layout`, `card_timeout`, `card_reveal`, `clock_dim`, `hide_clock` and `follows_desktop`. While it follows the desktop, `wallpaper`, `wallpaper_origin`, `wallpaper_revision`, `wallpaper_choice` and `wallpaper_adjustments` describe the desktop wallpaper. |
| `visuals` | [Style, density and overrides](#desktop-style-and-density). |
| `typography`, `text_size` | [Fonts](#typography) and the [size of body text](#text-size) in pixels. |
| `icons`, `cursor` | [Icon treatment, folder color and app icons](#icons), and [cursor family and size](#cursors). |
| `reduced_motion` | Prefer less motion. |
| `apps` | How Foot and Ghostty take a new palette, one of `new-window`, `reload`, `not-configured`, `personal-config` or `unavailable`. |
| `can_undo` | Whether [Undo](#undo) has a desktop to return to. |
| `changed_by_agent` | Whether an Agent thread made the last change. |
| `automation_paused` | Whether recovery has paused automatic appearance changes. |

While the caller has a [desktop preview](#desktop-previews), a `trial`
field describes it. The other fields keep describing the saved desktop.

### Change settings together

`appearance set` changes any of these settings in one revision and leaves
the rest alone. One [Undo](#undo) takes all of them back.

```sh
crowbar appearance set --theme nord --style sharp --text-size 14
crowbar appearance set --input '{"theme":"nord","visuals":{"style":"sharp"},"text_size":14}'
```

`--theme` takes an ID from [`theme list`](#themes-and-backgrounds) and
`--wallpaper` what [`wallpaper set`](#wallpapers) takes, where a filename
is a background of that theme, or of the applied one. A pinned
wallpaper stays unless you name another. Every other setting holds for
every theme. Colors belong to a theme. To change an accent,
[edit the theme](#make-and-edit-themes) and apply it. For high contrast,
apply `high-contrast-dark` or `high-contrast-light`.

For a change based on a reviewed desktop, pass its `revision` as
`--expected-revision`. A fresh account uses zero. The action refuses a
stale number, a number by itself, an empty object, an unknown field and
an explicit `null`.

A design with unreadable ink gets a local repair on screen. The original
colors stay in the store.

### Undo

```sh
crowbar appearance undo
crowbar appearance undo --expected-revision 42 --json
```

Undo returns to the desktop before the last change, whoever made it, as a
new revision. A second Undo brings the change back. A change that left the
desktop as it was does not use up the Undo, and neither does an edit of a
theme that was never applied. Pass the revision a change returned as
`expected_revision` to refuse if anything else was saved since.

Undo restores how the desktop looked, even if the theme was edited or
deleted since. It never changes the library. If the picture it would bring
back is missing or damaged, it refuses and the desktop stays.

### Desktop style and density

Choose the shape and spacing independently of the theme. A style
change keeps individual overrides. Use `inherit` to return a control
to the selected style or density.

```sh
crowbar appearance set --style sharp --density compact --bar-and-dock large
crowbar appearance set --input '{"visuals":{"frame_border":"thin","corners":"square"}}'
crowbar appearance set --bar-and-dock inherit
```

| Flag | Key in `visuals` | Values |
| --- | --- | --- |
| `--style` | `style` | `crowbar`, `sharp`, `soft`, `minimal` |
| `--density` | `density` | `compact`, `comfortable`, `spacious` |
| `--bar-and-dock` | `bar_and_dock` | `inherit`, `small`, `medium`, `large` |
| `--frame-border` | `frame_border` | `inherit`, `none`, `thin`, `bold` |
| `--corners` | `corners` | `inherit`, `square`, `rounded`, `soft` |

Density sets the bar and the dock together with the space around things.
`--bar-and-dock` sets those two apart from it. The shadow belongs to the
style.

### Text size

```sh
crowbar appearance set --text-size 16
crowbar appearance set --input '{"text_size":13}'
```

`--text-size` takes 11, 12, 13, 14, 15, 16, 18 or 20: the size of body
text in pixels. Every other text size keeps its proportion to it. Any
other number is refused. A theme or a wallpaper never moves it, and it is
separate from each display's scale. Saving it also rewrites foot's
generated settings, so the next terminal window opens at the matching
size, and a linked Ghostty's, which reloads at once.

### Typography

Any installed font can be the interface or the monospace font. Name it as
[`fonts list`](#fonts) does.

```sh
crowbar appearance set --interface-font "Source Sans 3"
crowbar appearance set --monospace-font "JetBrainsMono Nerd Font"
crowbar appearance set --input '{"typography":{"monospace":"IBM Plex Mono"}}'
```

A font that is not installed is refused, and so is a name that is not a
plain font name. `Manrope` and `IBM Plex Mono` bring back the fonts of
CrowbarOS. No font carries a size or a weight of its own: one
[text size](#text-size) sizes both.

In the response, `typography.interface` and `typography.monospace` are the
chosen names. A chosen font that was removed since is still named there,
and the desktop shows its own font until it is back.

### Icons

```sh
crowbar appearance set --icon-treatment duotone --folder-color gold
crowbar appearance set --input '{"icons":{"folder":"teal"}}'
```

The `icons` object accepts `treatment` (`outline`, `solid`, `duotone`),
`folder` (`accent`, `blue`, `teal`, `gold`, `rose`, `violet`,
`neutral`) and `apps`. The first two are for the icons CrowbarOS draws.
`apps`, or `--app-icons`, is for the apps it does not make: `own` for each
app's own icon, or the ID of an installed [icon pack](#icon-packs).

### Cursors

```sh
crowbar appearance set --cursor-family duotone --cursor-size 48
crowbar appearance set --input '{"cursor":{"size":32}}'
```

The `cursor` object accepts `family` (`outline`, `solid`, `duotone`) and
`size` (20, 24, 32, 40 or 48 logical pixels). The choice survives a
desktop without cursor support and an app using its own pointer.

### Recover a readable desktop

Run `crowbar appearance reset` from a terminal, including a text console
without a running desktop. It takes no arguments. For a machine-readable
receipt use `crowbar appearance reset --json`. On an unlocked desktop
with no protected ask showing, **Super+Ctrl+Shift+R** also restores the
frames and shell immediately.

The new revision uses embedded Nullkeel Dark, Signal Feather and the
default style, density, fonts, icons, cursor and text size. The [lock
screen](#lock-screen) is centered and follows the desktop. Reset keeps reduced motion,
ends any trial and pauses automatic appearance changes. The library and
its files stay in place.

Reset also works when the saved record is damaged or comes from a newer
version. [Undo](#undo) then has nothing to return to, and the unreadable
record is [set aside](../crowbar-theme/README.md#recovery). Otherwise Undo
brings the earlier desktop back.

### Retrying application settings

```sh
crowbar appearance sync
crowbar appearance sync --json
```

Run this after fixing an app configuration or when a reload fails. The
launcher also retries at session start. Both call `appearance::sync_apps`,
which takes no revision argument. It locks the saved desktop, repairs
the [managed files](../crowbar-theme/README.md#application-settings) and
releases the lock before asking Ghostty to reload. A fresh account has
revision zero and needs no files. A retry saves no revision.

The JSON result has `revision`, `foot`, `ghostty`, `gtk3` and `gtk4`.
Every change to the desktop returns the same report in `applications`.
A failed update for one app leaves the desktop saved and the other updates
can finish.

| Status | What to do |
| --- | --- |
| `unchanged` | The files already match. |
| `restart-required` | Reopen running apps to see the change. |
| `not-configured` | Ghostty has no configuration. Its palette is ready. |
| `not-running` | Ghostty can use the colors on its next start. |
| `reload-requested` | The running Ghostty instance accepted the reload request. |
| `personal-config` | Check the personal entry file or GTK settings. CrowbarOS left it alone. |
| `write-failed` | Check the app's settings directory and retry. |
| `reload-failed` | Restart Ghostty or retry with the session bus available. |

### Fonts

```sh
crowbar fonts list
crowbar fonts install jetbrains-mono
crowbar fonts add ~/Downloads/Mine.ttf
crowbar fonts remove jetbrains-mono
```

`fonts list` gives the installed interface and monospace fonts and, under
`available`, the ones CrowbarOS knows how to install, with the license,
source and size of each. A font is chosen by its family name.
`appearance set` also takes the name people know a listed font by, so
`Cascadia Mono Nerd Font` finds the family `CaskaydiaMono Nerd Font`. `source` says whether a font is `bundled`, from
the `system`, from a `pack` or `added` by the person.

`fonts install` downloads one release of a fixed version from its
publisher. The address, size and SHA-256 digest ship with CrowbarOS. A
download that differs is refused before anything is unpacked, and only the
font files and their license are kept, in a folder of their own under
`~/.local/share/fonts`. Nothing else is run or written, and nothing needs
root. A font that is already there is left alone and downloads nothing. A
failed, cancelled or offline install leaves nothing behind.

`fonts add` copies the person's own TTF, OTF, TTC or OTC files, all or none.
Files that hold no font are left out and named under `refused`, and files that
cannot be read under `unread`. `fonts remove` takes away a font of an install
and moves added files to the Trash. A name stands for what the list shows under
it: an added font first, and else an install. The reply names every font that
was in the files. An added file that was changed since stays and is named under
`kept`. It never touches the system's fonts.

Each folder CrowbarOS makes, for a font, for added files or for an icon pack,
holds `crowbaros-receipt.json`, which gives the size and SHA-256 digest of every
file it put there. A pack counts as installed when the receipt and the files
agree. Removing takes away the files that are still as the receipt says, and
the folder once it is empty. A file that was changed or that somebody else put there
stays. An install refuses a place that holds anything else, before it
downloads, and says what to move. Files are prepared in
`~/.local/share/crowbaros/packs`, outside every font folder, so Fontconfig never
sees half a font. What an interrupted install left there goes with the next
one, if it holds a receipt.

### Icon packs

```sh
crowbar icon-packs list
crowbar icon-packs install papirus
crowbar appearance set --app-icons crowbaros-papirus
crowbar icon-packs remove papirus
```

`icon-packs list` gives the installed icon themes that have app icons and
the packs that can be installed. `icon-packs install` works like
`fonts install` and keeps the app icons alone, under
`~/.local/share/icons`. The launcher, dock and window switcher look in the
chosen pack first and at the app's own icon second. Apps CrowbarOS makes
keep [their own style](#icons).

### Themes and backgrounds

A theme is one design in one tone. The library lists each once by its ID,
whether CrowbarOS ships it, the person installed it or they made it.

```sh
crowbar theme list --json
crowbar theme favorite nord
crowbar theme favorite nord --remove
crowbar theme apply nord long-night.webp
crowbar wallpaper set short-day.webp
crowbar wallpaper next
crowbar theme apply --input '{"id":"tokyo-night","background":"last-local.webp"}' --json
```

`theme list` returns `active`, the saved desktop, with `themes` and
`next_offset`. Each page holds up to 128 themes and stops earlier for long
names. If `next_offset` is an integer, pass it to
`crowbar theme list --offset NUMBER`, or `{"offset":128}` in JSON. A null
offset ends the list. If a theme is added, renamed or removed while
paging, start again at the first page.

| Field of a theme | Meaning |
| --- | --- |
| `id`, `name`, `appearance` | The ID every other command takes, the name people see and the tone, `dark` or `light` |
| `origin` | `shipped`, `installed` or `personal` |
| `modified` | The person edited this shipped or installed theme |
| `hidden` | Deleted. Listed only with `--hidden` or `{"hidden":true}` |
| `favorite` | Null if the library's marks could not be read |
| `recent_rank` | 1 for the theme applied last, or null |
| `backgrounds` | Filenames in order. The first is the default |
| `version` | Sixteen hexadecimal digits that change with every edit |

`theme favorite ID` stars a theme. Use `--remove` to unstar it. The
Agent sends `{"id":"nord"}` or `{"id":"nord","remove":true}`. The reply
contains `id` and `favorite`. The desktop stays as it is.

`theme apply ID` puts a theme on the desktop as it is now. It keeps a
pinned wallpaper and a solid or gradient one. Otherwise it recalls the last background chosen for that
theme or uses the first one. A theme without pictures falls back to
built-in artwork. The desktop holds a copy, so later edits of the theme
show only when you apply it again.

`wallpaper set BACKGROUND` chooses a background of the applied theme.
`wallpaper next` wraps from the last one to the first and refuses to
replace a pinned wallpaper. Paths and names outside the theme are refused.
Use JSON for a filename that starts with a hyphen.

### Wallpapers

Any wallpaper goes with any theme, and the [lock screen](#lock-screen) can
have one of its own. Studio Settings’ [Wallpapers page](../../apps/studio-settings/README.md#wallpapers)
and these commands share one [list](src/appearance/wallpapers.rs).

```sh
crowbar wallpaper list
crowbar wallpaper set nord/long-night.webp
crowbar wallpaper set @gradient
crowbar wallpaper add ./coast.jpg
crowbar wallpaper adjust --fit fit --dim 20 --tint on --keep on
crowbar wallpaper remove @added/coast.jpg
```

`wallpaper list` returns the wallpaper `shown` on the desktop and the one on
the `lock_screen`, null if it is not in the list, and all `wallpapers`, each with its ID as `wallpaper` and the `themes`
that have it. Two themes with
the same file give one entry. An ID has one of these forms.

| ID | Wallpaper |
| --- | --- |
| `@solid`, `@gradient` | One or two colors of the theme, drawn for each display |
| `THEME/FILE` | A background of any theme in the library |
| `@added/FILE` | A picture in the person's `Pictures/Wallpapers` folder |
| `@generated/FILE` | A picture in `Generated` inside that folder |

`wallpaper set` with an ID shows that wallpaper and leaves the theme alone.
It stays until another theme is applied. A solid color or gradient holds
across themes and takes the colors of each.

`wallpaper adjust` changes any of four choices, one or more at a time.
They hold for every wallpaper and one [Undo](#undo) takes them back.

| Choice | Values |
| --- | --- |
| `fit` | `fill` (default) covers the display and crops the rest. `fit` shows the whole picture and `center` shows it at its own size, both on the theme's canvas. A picture of more than about four megapixels is saved smaller, so `center` draws it at its own size but softer. |
| `dim` | How much darker, 0 (default) to 80 percent |
| `tint` | `on` draws a picture toward the theme's colors. It has no effect on a solid color or gradient. |
| `keep` | `on` keeps this wallpaper when the theme changes. A solid color or gradient keeps the colors it has now. |

`wallpaper add PATH` copies a picture to `Pictures/Wallpapers` and answers
with its ID. The original stays as it is, a picture that is already there is
not copied twice and the desktop does not change. A new picture never takes
the ID of one that the desktop, the lock screen or Undo still shows, even after that one was
removed. A long filename is cut so that it and its number fit. `--generated` files it with the pictures a Model made. `wallpaper remove` moves an `@added` or
`@generated` picture to the Trash and refuses every other ID. The desktop
and the lock screen go on showing a removed picture until another is chosen.

Every PNG, JPEG, WebP, GIF, BMP and TIFF file the person puts in the folder by
hand is listed too, whatever their number. Hidden files, links and names with
`..` or a backslash are not, and no command takes them. Adding a link copies
the picture it points to. The folder itself may be a link to another disk.

### Lock screen

The lock screen shows the desktop's wallpaper with the same fit, dim and
tint until the person gives it its own. Its own wallpaper stays when the
theme or the desktop changes, and a solid color or gradient keeps the colors
it was chosen in. None of these commands changes the desktop.

```sh
crowbar appearance set --lock-layout split
crowbar appearance set --lock-card-timeout 30s --lock-card-reveal both --lock-hide-clock true
crowbar wallpaper set nord/long-night.webp --lock
crowbar wallpaper pin ./portrait.png --lock
crowbar wallpaper adjust --lock --dim 20
crowbar wallpaper follow --lock
```

| Command | On the lock screen |
| --- | --- |
| `wallpaper set`, `wallpaper pin` | Show this wallpaper there. The lock screen's fit, dim and tint stay. |
| `wallpaper adjust` | Set `fit`, `dim` or `tint`. `--keep on` keeps what is on show there when the desktop changes. `--keep off` is refused, because `wallpaper follow` does that. |
| `wallpaper follow` | Show the desktop's wallpaper again, now and after each change. |

A lock screen that follows the desktop first gets a copy of the desktop's
wallpaper with its fit, dim and tint, so only what the command names looks
different. In JSON, pass `"target":"lock"`, for example
`{"background":"@solid","target":"lock"}`. `wallpaper next` changes the
desktop alone, and a lock screen that follows it.

`appearance set` takes the same choices together with those of the desktop,
as one revision and one [Undo](#undo).

| Flag | JSON key | Values |
| --- | --- | --- |
| `--lock-layout` | `lock_layout` | `centered` (default), `left`, `split`, `minimal` |
| `--lock-card-timeout` | `lock_card_timeout` | Start with the card hidden and hide it again after `10s`, `30s` (default) or `1m` of inactivity. Choose `never` to keep it visible. |
| `--lock-card-reveal` | `lock_card_reveal` | `keyboard`, `mouse` (movement or a click) or `both` (default). Enter always brings back the card. The key that reveals it neither types nor submits a password. |
| `--lock-hide-clock` | `lock_hide_clock` | `true` hides the clock and date with the card. `false` (default) keeps them visible. |
| `--lock-clock-dim` | `lock_clock_dim` | 0 (normal brightness, the default) to 50 percent, independently of the wallpaper. |
| `--lock-wallpaper` | `lock_wallpaper` | What `wallpaper set` takes, where a filename is a background of the theme in the same change or of the applied one. `@desktop` follows the desktop. |
| `--lock-fit`, `--lock-dim`, `--lock-tint` | `fit`, `dim` and `tint` in `lock_adjustments` | As for `wallpaper adjust`. They are refused beside `@desktop`. |

### Personal pictures

Viewer, Files and `wallpaper pin` put a picture on the desktop without
adding it to the folder. The store keeps bounded pixels and the background
to return to. The original file can move or disappear.

```sh
crowbar wallpaper pin ./portrait.png
crowbar theme apply nord
crowbar wallpaper follow
```

The JSON input for `wallpaper pin` takes an absolute path, for example
`{"path":"/tmp/portrait.png"}`. The terminal also accepts a relative
filename. The source path stays out of replies and the saved record.
The picture is kept across themes, as with `wallpaper adjust --keep on`.
`wallpaper follow` with `{}` restores the applied theme's own picture on the
desktop, also after a color, a gradient or a picture of another theme. For the
lock screen it takes a [`target`](#lock-screen). A missing or damaged picture leaves the pinned one intact. An
unverified picture has the same protection as a personal photo.

Naming a background with `wallpaper set BACKGROUND`,
`theme apply ID BACKGROUND` or `appearance set --wallpaper` also releases
a pinned wallpaper. Choosing a theme alone and opening a preview without a
background keep it.

### Small pictures

[`appearance::thumbnails`](src/appearance/thumbnails.rs) gives a gallery a
small picture of any wallpaper file: one a theme lists, a personal image or
the saved desktop's pixels. It knows nothing of GPUI.

```rust
let (queue, mut arrivals) = paths.thumbnails().queue(|picture| {
    let picture = picture.ok()?;
    crowbar_ui::render_wallpaper(picture.width, picture.height, picture.rgba)
});
queue.show(missing_on_screen.chain(missing_just_below));
while let Some((request, image)) = arrivals.next().await { /* keep it and redraw */ }
```

- `ThemeStore::resolve_background_path` finds the file of a theme's
  wallpaper, and `AppearanceRevision::wallpaper_file` that of the saved
  desktop. Find them on a worker.
- `ThumbnailSize::for_width` picks between two sizes from the card's width in
  physical pixels: `Standard` covers 384 × 216 and `Dense` covers 768 × 432.
  A picture keeps its shape, so crop it to the card. A small source never
  grows, and no edge exceeds twice the card's width.
- `queue.show` takes the pictures the view still lacks, the most urgent
  first. It replaces the list before it: what scrolled away is dropped
  unless a worker already began it, and then its result is dropped.
- The first argument of the closure is an error for a file that is no picture,
  and for the pixels of a saved wallpaper that are not as they were saved.
  Remember that too, or the view asks again. After the library changes, forget
  the view's pictures and call `queue.restart`.
- `Thumbnails::get` does the same for one picture on the calling worker.

A queue uses up to eight threads and leaves a core free. All queues of a
program share 256 MiB for decoded pixels and 128 MiB for the files they
came from. The [decoder's limits](../crowbar-theme/src/images.rs) are those of
the desktop: 64 MiB and 40 megapixels.

Pictures are kept in `$XDG_CACHE_HOME/crowbaros/thumbnails`, or
`~/.cache/crowbaros/thumbnails`, with mode 0700 and files of mode 0600. The
folder holds up to 128 MiB. A new picture pushes out those used longest ago.
Deleting the folder is safe. Paths built with `in_dir` keep nothing until
`with_cache_dir` names a folder.

The name of an entry is a SHA-256 over the source's path, inode, length and
change time, with the size asked for, so finding one opens the source and
reads none of it. The change time cannot be set by a program, which catches a
file replaced by another of the same length and date. A picture changed within
the last 20 ms is not kept, because a second change could carry the same time.

An entry is a checksum and a PNG. It is read back only if the checksum matches
its name and content and the header fits the size asked for. Anything else is
made again. Programs share the folder without a lock, since an entry appears
whole by a rename. A folder that cannot be written costs only the time to make
the picture again.

To measure every shipped wallpaper, made and then kept:

```sh
cargo test --release -p crowbar-actions --lib -- --ignored --nocapture measure_every
```

## Make and edit themes

Every theme is edited the same way and in its place, including the ones
CrowbarOS ships. [Theme Studio](../../apps/theme-studio/README.md) and
these commands call the same [library](src/appearance/library/mod.rs).
Nothing here changes the desktop, even for the theme in use, until
[`theme apply`](#themes-and-backgrounds).

```sh
crowbar theme create "Sea Glass" --appearance light --accent '#103b64'
crowbar theme show sea-glass --json
crowbar theme edit sea-glass --expected-version "$version" --study muted
crowbar theme create "Sea Glass copy" --from sea-glass
crowbar theme create "Sea Glass Night" --counterpart sea-glass
```

- `theme create NAME` starts blank or from one source: `--from ID` for a
  copy, `--counterpart ID` for the same hues in the opposite tone,
  `--image PATH` for a picture, or
  [`--import FORMAT SOURCE`](#import-local-colors) for a palette. Use a
  name of up to 80 UTF-8 bytes including an ASCII letter or digit that no
  theme has, even a deleted one. No path separators, consecutive periods
  or control characters. The ID comes from the name and never changes.
- `theme edit ID` accepts `--name` and at most one picture operation.
  `--image PATH` replaces the first wallpaper and samples it for a new
  accent. `--add PATH` keeps the palette and puts the new wallpaper first.
  `--select INDEX` puts a wallpaper first and `--remove INDEX` drops one.
  Indices count from zero. A theme holds up to 16 pictures. Use absolute
  paths in JSON input. Terminal arguments also accept relative paths.
- Both take `--appearance dark|light`,
  `--study natural|muted|vivid|monochrome` and `--accent '#rrggbb'`. A
  study or accent, even the one the theme has, or the other tone derives a
  new palette and [replaces every color](#colors-that-stay). A supplied
  accent wins over a picture's. The same choices give the same palette
  offline.
- Both also take [exact role colors](#inspect-and-edit-the-palette).
  Repeat `--color ROLE=#rrggbb` to set several at once.

Each answer is a receipt of the theme as it was saved.

| Field | Meaning |
| --- | --- |
| `id`, `name`, `appearance`, `backgrounds` | As in [`theme list`](#themes-and-backgrounds) |
| `version` | Pass it as `expected_version` to change the theme again |
| `contrast` | The [pairs of colors below target](#inspect-and-edit-the-palette) |
| `import` | The [import report](#import-local-colors), only from `theme create` |

Every change to an existing theme takes `--expected-version`, the version
you read. If the theme changed since, the action refuses and leaves the
newer one. Read it again with `theme show` before choosing.

### Read a theme

`theme show ID --json` returns the theme's entry from `theme list` with
its `author`, `credits` (or null), `roles` and `contrast`. It
reads a deleted theme too and opens no pictures.

### Inspect and edit the palette

`roles` holds the 36 role values. Each has its `value`, a `link` and a
`correction` where correcting would change it. A `custom` color is one the
theme sets against its source. A `linked` one follows its source or, for a
role without one, belongs to the palette.

```sh
crowbar theme create "Lagoon" --color 'canvas=#0c161c' --color 'text=#e8f1f2'
crowbar theme edit lagoon --expected-version "$version" --color 'accent=#ffbb44'
crowbar theme edit lagoon --expected-version "$version" --color 'focus=#ffffff'
crowbar theme edit lagoon --expected-version "$version" --relink focus
crowbar theme edit lagoon --expected-version "$version" --correct
```

An edit accepts one color operation. It applies after any image, tone,
study and accent change.
`--color ROLE=#rrggbb` sets an exact color. Use the role keys of the
report, including `on-accent`, `elevated` and `ansi0` through `ansi15`.
Repeat it for up to all 36 roles, in any order. They are saved together
or not at all. An unknown or repeated role or a bad color refuses the
whole edit and names that role. `--relink ROLE` lets a custom color follow
its source again and refuses a role that has none. `--correct` repairs every
pair below target and changes only the colors it has to. A surface that no
text could be read on keeps its hue and gets darker in a dark theme or
lighter in a light one.

#### Colors that stay

| Role | Source |
| --- | --- |
| `on-accent`, `focus`, `hover`, `pressed`, `ansi6`, `ansi14` | `accent` |
| `keyword`, `selection` | `focus` |
| `comment`, `punctuation`, `ansi8` | `muted` |
| `string`, `ansi2`, `ansi10` | `success` |
| `number`, `ansi3`, `ansi11` | `warning` |
| `ansi1`, `ansi9` | `danger` |
| `ansi7`, `ansi15` | `text` |

The other 15 roles, such as `canvas`, `text`, `accent` and `danger`, have
no source. A new study, accent or tone replaces the whole palette, custom
colors included, so that everything in it fits and can be read. Colors given
in the same edit apply last and always hold. To keep a palette and change its
accent, set the role with `--color accent=#rrggbb` instead of `--accent`.

A study without an accent grows from the accent the theme has now. Going
from `muted` back to `natural` keeps the softer accent unless you also pass
the original one.

The JSON `colors` argument of `theme create` and `theme edit` is a list,
such as `[{"role":"canvas","value":"#0c161c"},{"role":"text","value":"#e8f1f2"}]`.
The `color` argument of an edit is one operation:
`{"action":"set","role":"accent","value":"#ffbb44"}`,
`{"action":"relink","role":"focus"}` or `{"action":"correct"}`.
An edit takes `colors` or `color`.

In `contrast`, `pairs` lists each pair below target by its `foreground`
and `background` roles, with the `ratio`, rounded down, and the `minimum`.
`selected` marks a pair measured over a selected row. `failing` counts the
pairs and `remaining` those that `correct` would leave, which is none.

A saved theme holds only its colors. One that equals its source, such as
an `ansi1` with the same color as `danger`, reads as linked when the theme
is opened again.

### Import local colors

```sh
crowbar theme create "Night Ferry" --import base16 ./night.yaml --json
crowbar theme create "Blue Lagoon" --import base24 ./lagoon.yaml --json
crowbar theme create "Harbor Light" --import ghostty ./harbor.ghostty --json
crowbar theme create "Estuary" --import omarchy ./estuary/colors.toml --json
```

Choose one source. The JSON form takes absolute paths for local files.
No scripts run. The answer has an `import` report with `source`,
`credits`, `inferred`, `skipped`, `export` and, for some formats, a
`mapping` of the desktop and terminal colors. Only this answer has it.
The theme itself keeps the credits. The `private-pictures` export rule
says that imported pictures never leave with the theme. Check permission
before sharing the palette.

- For [Base16](../../docs/appearance/theme-spec.md#base16-import), use
  `{"name":"Night Ferry","import":{"format":"base16","path":"/themes/night.yaml"}}`.
  Supply a single scheme with all sixteen colors. The original scheme
  name stays in the credit when you rename the theme.
- For [Base24](../../docs/appearance/theme-spec.md#base24-import), use
  `{"name":"Blue Lagoon","import":{"format":"base24","path":"/themes/lagoon.yaml"}}`.
  Supply a single YAML file with all 24 colors. Check
  `import.mapping.desktop` and `import.mapping.terminal` for the original
  assignments. For example, `ansi10` starts with `base14`.
- For [Ghostty](../../docs/appearance/theme-spec.md#ghostty-import), use
  `{"name":"Harbor Light","import":{"format":"ghostty","path":"/themes/harbor.ghostty"}}`.
  Supply one file with `background` and `foreground`. Review the cursor
  and selection in `import.mapping`. Check `import.inferred` for missing
  ANSI slots and `import.skipped` for extended slots and ignored settings.
  The reader never runs commands, follows includes or writes terminal
  configuration.
- For [Omarchy](../../docs/appearance/theme-spec.md#omarchy-import), use
  `{"name":"Estuary","import":{"format":"omarchy","path":"/themes/estuary"}}`.
  Choose the folder or its `colors.toml`. The theme includes private
  copies of compatible pictures. An absent `backgrounds/` folder is fine.

To import an Omarchy theme from the network, give its page on
[themes.omarchy.org](https://themes.omarchy.org), its slug or name there or a
public GitHub repository.

```sh
crowbar theme marketplace coffee --appearance light
crowbar theme create "Coffee Day" --import omarchy coffee-day --json
crowbar theme create "Coffee Day" --import omarchy https://themes.omarchy.org/themes/coffee-day --json
crowbar theme create "Bebop" --import omarchy https://github.com/dalejandrot/omarchy-bebop-theme --json
crowbar theme preview bebop --json
```

Lever's `theme_create` tool accepts
`{"name":"Coffee Day","import":{"format":"omarchy","address":"coffee-day"}}`.
Use `address` or `path`, never both. On the command line a file or folder of
that name comes before a slug, and `./NAME` always means a folder. A slug comes
before a name. If several marketplace themes share the name, the error gives
their slugs.

A marketplace theme is read at the commit the marketplace has validated by then,
not the one of an older list. For a
repository, append `/tree/REF` to select a branch, tag or commit. Otherwise the
reader resolves the default branch. Check the resolved commit in
`import.source`. Only the palette, optional license and eligible wallpaper files
are downloaded. The reader checks for `light.mode` in the listing and skips
scripts and app configs.

If the wallpapers take more than 25 MB together, only the colors are saved and
`import.wallpapers_left` gives their `count` and `bytes`. Add
`--all-wallpapers`, or `"all_wallpapers": true` beside `address`, to bring them
whatever they weigh. Theme Studio also offers to download them when it opens the
theme.

An unknown slug or name, a name that several themes share, a theme that is not
on GitHub and a malformed address are `invalid-input`. If the marketplace or
GitHub cannot be reached, has a problem, has moved or sends something that
cannot be used, the error is `unavailable` and says which. A name that is unknown
while the list could not be renewed is `unavailable` too, since a newer list may
have it. Ctrl+C stops
the import and saves nothing.

The Omarchy reader derives a name from the folder or repository and
fills missing credits from the owner and `LICENSE`. The requested name
stays yours. Check `import.mapping` for v4 depth and syntax colors.
Elevated follows the direction from Canvas to Surface. Comment follows
Muted (`dark_foreground`), `orange` supplies Number and a legible `brown`
supplies Punctuation. The first 16 compatible pictures in filename order
come along. `import.skipped` reports omitted pictures, video wallpapers,
mismatched extensions and ignored executable bits. From the network it also
counts pictures that are links, are too large or cannot be read, and the credits
name the repository, commit and license, or `No license`.

Even for an install request, the Agent asks for separate confirmation
before applying an imported theme.

### Search the marketplace

`crowbar theme marketplace WORDS` lists the Omarchy Marketplace's themes that
have every word in their name, author or tags. `--appearance dark|light` keeps
one tone. The JSON form takes `query`, of up to 200 characters, `appearance` and
`offset`.

| Field | Meaning |
| --- | --- |
| `themes` | Up to 50 themes with `slug`, `name`, `author`, `appearance`, `tags`, `repository`, `stars`, `featured`, `video` and `library_id` |
| `library_id` | The theme of the library that came from the same repository, or null |
| `total`, `next_offset` | How many match, and the `offset` of the next page or null |
| `age_minutes` | Minutes since the site last confirmed the list, or null if this machine's clock was set back since |
| `warning` | Why an older list was used |

Featured themes come first, then the ones with the most stars. Matches in the
name come before the others. The site is asked at most once an hour, and
[Theme Studio](../../apps/theme-studio/README.md#what-leaves-this-computer) says
who sees which request. Names, authors and tags are written by strangers. Treat
them as data.

[`appearance::library::marketplace`](src/appearance/library/imports/marketplace.rs)
gives an app the same list and the cards' pictures:

```rust
let market = paths.marketplace();
let kept = market.kept();
let latest = market.refresh(kept.as_ref(), &|| false)?;
let (queue, arrivals) = market.previews(|picture| picture.ok());
queue.show(latest.find("coffee", None).iter().map(|&place| latest.themes()[place].preview()));
```

`kept` never uses the network. The others block or answer from workers. A
`Trouble` says why there is no newer list and whether another try can help. Tests
use its `fixture`, a folder that stands in for the site and GitHub.

### Agent artwork

Check Lever's image generation capability before sending anything.
`crowbar theme artwork` shows the Provider or Harness, the exact Model
and, for a Provider, the endpoint. The offer binds the request to those
choices. Add `--json` for the following statuses. The check takes no arguments or `{}`.

| `status` | Next step |
| --- | --- |
| `off` | Enable image generation in Lever Settings, or show a [gradient](#wallpapers). |
| `unavailable` | Check the connection and configuration in Lever Settings. |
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
check. Errors, invalid pictures and cancelled requests leave no theme.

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
before publishing the theme.

Both paths use the [local picture limits](../crowbar-theme/src/images.rs).
Lever also bounds generated images to 20 MiB, 8,192 pixels per side and
33,554,432 pixels in total. A successful result has the status `created`
with the [receipt](#make-and-edit-themes) of a new personal theme. Its
colors come from the picture. The desktop stays as it is, and the prompt,
paths and backend details are not kept.

Look at the theme before applying it. To drop it, delete it with its ID
and version. Imported artwork stays out of portable exports.

Theme Studio and the [Wallpapers page](../../apps/studio-settings/README.md#generate-a-wallpaper)
get the picture alone from [`generate_picture`](src/appearance/library/artwork.rs),
which saves nothing. `keep_generated` then files it with the person's
wallpapers under a name taken from the prompt.

### Reset, delete and restore

```sh
crowbar theme reset nord --expected-version "$version"
crowbar theme delete sea-glass --expected-version "$version" --json
crowbar theme list --hidden
crowbar theme restore nord
```

`theme reset` discards the person's edits of a shipped or installed
theme and the wallpapers they added, and returns the original's entry.

`theme delete` removes a personal theme for good. A shipped or installed
one is hidden until `theme restore`, and its edits are discarded. The
reply has the `id`, whether it is `hidden`, and `desktop_theme`. If the
desktop shows the deleted theme it moves to Nullkeel in the same tone, or
to another theme of that tone if Nullkeel is deleted too, and
`desktop_theme` names it. The reply then has the
[`applications`](#retrying-application-settings) report, with `warnings` if
an app's settings could not be updated. Otherwise `desktop_theme` is null.

[Undo](#undo) brings back the desktop and never a theme or its edits, so
the Agent asks before resetting or deleting one.

### Desktop previews

[LivePreview](src/appearance/trials/live.rs) owns a connected preview
for a Theme Studio window. Each edit supersedes any work
still pending. A worker checks the picture and sends the resolved
palette and any new pixels to the launcher. A matching digest lets
edits of the colors reuse the same pixels. No source path
travels with them. The window can still edit locally when a preview
ends or the launcher is unavailable. Save and Apply use the ordinary
checked writers and never commit the overlay.

In an unlocked CrowbarOS session, try a theme for up to 30 seconds.
The shell, window frames and participating native apps follow the trial
with the saved fonts, style, icons, cursor and text size. A pinned wallpaper
stays in place unless you name a background. Foot, Ghostty, GTK and the
desktop portal keep their saved settings. A preview saves nothing.

```sh
crowbar theme preview nord short-day.webp
crowbar appearance get --json
```

The first command prints how to keep or cancel the selection.
Use the same terminal or Agent thread. With JSON, the receipt gives
`trial_id`, `base_revision`, `sequence`, `theme_id`, `background`,
`keeps_photo` and `expires_in_seconds`. The `trial` field in
`appearance get` shows only the caller's current receipt. If the launcher
is busy, reconnecting or unable to identify the caller, the command still
returns the saved choice and omits `trial`.

- `crowbar theme apply nord --trial TRIAL_ID` commits exactly the
  previewed selection, including its picture. Supply the receipt's
  `trial_id` in JSON alongside `id`. A replaced, canceled, expired or
  already used ID fails. A theme edited since needs a fresh preview.
- `crowbar theme cancel TRIAL_ID` discards the preview and reports the
  latest saved `revision`. Another preview by the same owner replaces the
  first and returns a new ID.
- `crowbar theme apply nord` keeps a matching trial, including the
  chosen background. A different ID or an explicitly different background
  selects a fresh choice. Without a trial ID and with no launcher running,
  Apply can still select a theme locally.

A preview ends early when the saved theme or wallpaper changes or the
appearance is reset. A change to another setting, such as text size, shows
in the preview and survives it.

The shell calls `ConnectedTrial::browse_on` with the saved revision,
the design fingerprint and any reviewed image digest.
`ConnectedTrial::apply_on` uses a second connection to keep the choice
while its owner remains connected.

Call `preview_theme`, `current_trial`, `cancel_trial` and `apply_named_theme`
from Rust. An editor can hold the handle from `connected_trial` for up
to two minutes. Dropping the handle dismisses its preview. Locking or
losing the [launcher session](../../base/launcher/README.md#desktop-previews)
also ends it. The launcher serves `.config/crowbaros` under the home
directory recorded for the login account. Changing `HOME` or
`XDG_CONFIG_HOME` to use a different configuration directory keeps
the command local unless you supply `CROWBAR_LAUNCH_SOCKET` explicitly.
Set the variable to an empty string to disable the preview connection.

### Concurrent edits

Every writer takes `appearance.lock` in the person's configuration
directory and waits up to one second for it. Images are converted outside
the lock. Under it, the writer checks the chosen theme, image location and
SHA-256 of the source bytes again before publishing the prepared pixels.

[`apply`](src/appearance/change.rs) takes an `AppearanceChange` with a
theme, a wallpaper, preferences, the lock screen's wallpaper or any of them,
and merges it with the latest desktop in one revision. Two programs that change different
settings both succeed. `expected_revision` refuses a change to a desktop
the person has not seen. `undo` takes one too.

`load_for_edit` returns the active theme and an `AppearanceRevision`.
`preview_background` gets a bounded thumbnail of a theme's background with
its digest. Both run on a worker and leave the account untouched.

Viewer and Files call `set_personal_wallpaper` with normalized pixels and
the revision they showed. `crowbar wallpaper pin` reads a file once with
`PersonalPicture::read` and passes it to `apply`. A newer wallpaper or
theme is a conflict. A change to another setting is not. Viewer calls
`set_personal_lock_wallpaper` and `follow_desktop_wallpaper` the same way for
the lock screen, where only a newer wallpaper of the lock screen is a conflict.

These checks run under the lock and cover what changed while the pixels were
prepared. Viewer and Files start with `load_wallpaper_for_edit`, which is
stricter: any change of the appearance since the control was drawn is a
conflict, a change to another setting too.

A [`WorkingTheme`](src/appearance/library/mod.rs) is a theme open for
editing, in memory. `open_theme` reads one, `save_theme` writes it and
returns it as saved, and `save_and_apply` also puts it on the desktop in
one step for the person. If the theme was saved elsewhere since it was
opened, saving is a conflict and the open copy keeps the edits. If saving
succeeds and the desktop refuses, the theme stays saved and the error says
why. `returned_to` goes back to an earlier copy and keeps the version saved
last and the names its pictures got, so an editor can undo past a save. A
wallpaper nobody chose is not chosen by going back to it, unless a save in
between gave the desktop another one.
`restudy`, `set_tone`, `choose_accent` and `use_picture_colors` replace the
palette as `--study`, `--appearance`, `--accent` and `--image` do.

`open_theme` selects the wallpaper the desktop has with the theme, or its
first, and `follow_wallpaper` keeps an open one in step. If the desktop has
another wallpaper that applying the theme leaves alone, such as a gradient,
none is selected and `leaves_wallpaper` is true until the person selects one. `save_and_apply`
shows the selected one, and a save puts it first if it is another one than
the desktop has. So a wallpaper the person picked in Settings stays, and does
not reorder the theme. An editor calls `follow_wallpaper` on the earlier
copies it keeps too, so that undoing another edit does not bring back a
wallpaper the desktop merely had before. A pinned wallpaper always stays.
`add_pictures` adds wallpapers that arrive after the theme, such as the ones an
import left on GitHub. Nobody chose them, so what is selected stays. Only a
theme without any then selects its first, and none if `leaves_wallpaper` holds.
`OnDesktop::shows` is the one test of whether a theme is applied: true exactly
when `save_and_apply` would change nothing, down to the pixels of the
wallpaper and the one remembered under a pinned one. [The store](../crowbar-theme/README.md#the-theme-library)
describes the files.

A save stages and verifies any new pixels and the complete record before
one rename publishes it. An error before that leaves the previous desktop
in effect.

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests that run the `crowbar` command are in [`cli/`](cli/README.md), the
tests that install a vendor app with it among them. The installer's unit
tests are in [`crowbar-vendor-apps`](../crowbar-vendor-apps/README.md).
