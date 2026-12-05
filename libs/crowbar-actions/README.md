# `crowbar-actions` and the `crowbar` command

The library of CrowbarOS OS actions and the `crowbar` command that exposes them
at a terminal, at a console, over SSH, and to Lever's tool server
([ADR 0049](../../docs/adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)).

## Decisions settled by the first slice (#552)

Future slices (the remaining Studio Settings pages, apps/windows/workspaces,
`crowbar-install`, `crowbar-snapshots`, services, and system acts) follow these
conventions:

1. **Crate location and packaging.** The library and CLI live together in
   `libs/crowbar-actions/`:
   - Library target: `crowbar_actions`, linked directly by CrowbarOS apps
     (such as `apps/studio-settings`).
   - Binary target: `crowbar`, installed by Base at `/usr/local/bin/crowbar`.
   - Zero heavyweight CLI dependencies: arguments and JSON schemas are defined
     in plain Rust alongside each action's typed structs.
2. **Action names.** Every action has a two-word lowercase name:
   `<thing> <act>` (kebab-case words).
   - Appearance actions:
     - `appearance get` (`mutates: false`, `needs_root: false`)
     - `appearance set` (`mutates: true`, `needs_root: false`)
   - App actions:
     - `apps list` (`mutates: false`, `needs_root: false`) — lists startable
       desktop applications from `~/.local/share/applications` and
       `$XDG_DATA_DIRS` (defaulting to `/usr/local/share:/usr/share`), with
       each app's ID, localized name,
       description, and declared `MimeType` entries, using the same XDG
       precedence, masking, visibility, locale, and `TryExec` rules as the
       shell's launcher.
     - `apps start` (`mutates: true`, `needs_root: false`) — starts an app by
       its desktop entry ID (optionally with `files` or a `link`) through
       Base's launcher service (`$CROWBAR_LAUNCH_SOCKET`, otherwise
       `$XDG_RUNTIME_DIR/crowbar-launcher/socket` or
       `/run/user/<euid>/crowbar-launcher/socket`), so apps started from a
       thread's tool call run as the person's app outside that thread's
       control group.
   - Input actions:
     - `input get` (`mutates: false`, `needs_root: false`) — reads keyboard
       layout, key repeat rate/delay, pointer speed, and natural scrolling live
       from Fulcrum's settings bridge (`CROWBAR_DISPLAY_SOCKET`) when available,
       or from `$XDG_CONFIG_HOME/crowbaros/input.json`.
     - `input set` (`mutates: true`, `needs_root: false`) — validates inputs
       strictly against Fulcrum's bounds, applies live via Fulcrum's settings
       bridge when configured, and saves `input.json` atomically under
       `input.lock`.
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
   - Software actions:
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
   - When Lever turns an action into an MCP tool on its `crowbar` tool server,
     the tool name is `<thing>_<act>` with hyphens normalized to underscores
     (for example `appearance_get`, `appearance_set`, `apps_list`, `apps_start`,
     `input_get`, `input_set`, `power_get`, `power_set`, `power_restart`,
     `power_off`, `power_sleep`, `snapshots_list`, `snapshots_create`,
     `snapshots_restore`, `software_install`, `software_remove`,
     `software_update`; OpenCode prefixes
     the server name as `crowbar_appearance_get`, `crowbar_apps_start`,
     `crowbar_software_install`, and so on).
3. **Description format (`crowbar describe`).** `crowbar describe` prints a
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

   - `input_schema` and `output_schema` are standard JSON Schema objects so
     Lever hands `input_schema` directly to MCP `tools/list` without per-action
     code.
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
4. **Thread identity contract for Lever and the root helper ([ADR 0050](../../docs/adr/0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md), [ADR 0054](../../docs/adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md)).**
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
     program (desktop app, terminal, console, or SSH).
5. **How a program with a setting on screen learns that it changed.**
   `crowbar_actions::watch` provides an event-driven Linux `inotify` watcher
   (`DirFileWatcher`, `AppearanceWatcher`, `InputWatcher`, and `PowerWatcher`)
   with automatic ancestor directory promotion (for fresh accounts whose config
   folder does not exist yet) and a fixed 60 ms coalescing window from the first
   event (so paired atomic renames such as `appearance.json` +
   `current-theme.json` trigger one reload). Programs do not need to be told by
   the caller, and idle windows do no polling.

## Input and power files and Fulcrum's settings bridge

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

## Parity test (extending for new pages and apps)

[`tests/parity.rs`](tests/parity.rs) enforces [ADR 0049](../../docs/adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)
across Studio Settings (`apps/studio-settings`), Software (`apps/software`),
Monitor (`apps/monitor`), and the shell (`apps/shell`): no covered surface may
write a setting file or run a system command with code of its own where an
action exists.

One table — `COVERED_SURFACES` in [`tests/parity.rs`](tests/parity.rs) — lists
every covered page or app and the actions that own it. `every_action_id_is_covered_by_a_parity_rule`
fails if any variant in `ActionId::ALL` has no entry in `COVERED_SURFACES`.

When a later slice moves another page or app onto `crowbar-actions` (displays,
default apps, sound, network, Bluetooth, apps, windows/workspaces, services,
or software):

1. Add the new `ActionId` variants to `src/describe.rs`, `src/dispatch.rs`, and
   `src/main.rs`.
2. Append one `ParityRule` entry to `COVERED_SURFACES` in `tests/parity.rs`:
   - `surface`: the page or app name;
   - `actions`: the new `ActionId` slice;
   - `required_calls`: the production source file(s) and `crowbar_actions::...`
     call/watcher token(s) that must remain present;
   - `forbidden_writes`: `(scan_paths, forbidden_tokens)` pairs naming the
     setting filenames, lockfiles, bridge op names, or external commands that
     must not appear in production Rust code (`#[cfg(test)]` modules and
     comments are stripped automatically);
   - `forbidden_files`: any deleted legacy module paths that must not return.
3. Run `cargo test --locked --test parity` in `libs/crowbar-actions/`.

## Appearance files and reduced motion

`appearance get` and `appearance set` read and write the person's existing
appearance files under `$XDG_CONFIG_HOME/crowbaros` (or `~/.config/crowbaros`):

- `appearance.json`: strict schema-1 JSON (`schema_version`, `theme`,
  `wallpaper`, `studio`, `reduced_motion`), written under `appearance.lock`
  with a mode-`0600` temp file and atomic rename.
- `current-theme.json`, `foot/theme.ini` (and `foot/foot.ini` if absent), and
  `gtk-3.0/colors.css` / `gtk-4.0/colors.css` (and `gtk.css` if absent), synced
  through `crowbar-theme`'s `ThemeStore`. A `reduced_motion`-only change skips
  rewriting `crowbar-theme` files when `current-theme.json` already exists, a
  `studio`-only change preserves an active custom theme, and setting `theme` or
  a built-in `wallpaper` syncs to the selected built-in theme.
- `wallpaper.raw`: removed only when a built-in `wallpaper` is explicitly set;
  preserved when only `theme`, `studio`, or `reduced_motion` changes.

Fulcrum has no window or workspace animations and exposes no reduced-motion
IPC. The `crowbar` command uses `NoAnimations` so it works identically on the
desktop, at a console, and over SSH; Studio Settings passes its `Session`
adapter so legacy non-CrowbarOS development sessions keep working while Base
uses `NoAnimations`.

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```
