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
   - Snapshot actions:
     - `snapshots list` (`mutates: false`, `needs_root: true`) — lists read-only
       Btrfs system snapshots and any pending rollback through Base's root
       helper (`/run/crowbar-root-helper/socket`, or
       `CROWBAR_ROOT_HELPER_SOCKET` for tests) with no password and no ask.
   - When Lever turns an action into an MCP tool on its `crowbar` tool server,
     the tool name is `<thing>_<act>` with hyphens normalized to underscores
     (for example `appearance_get`, `appearance_set`, `snapshots_list`; OpenCode
     prefixes the server name as `crowbar_appearance_get`,
     `crowbar_appearance_set`, and `crowbar_snapshots_list`).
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
   (`DirFileWatcher` and `AppearanceWatcher`) with automatic ancestor directory
   promotion (for fresh accounts whose config folder does not exist yet) and a
   fixed 60 ms coalescing window from the first event (so paired atomic renames
   such as `appearance.json` + `current-theme.json` trigger one reload).
   Programs do not need to be told by the caller, and idle windows do no
   polling.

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
