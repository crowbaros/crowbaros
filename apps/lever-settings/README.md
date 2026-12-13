# Lever Settings

Lever Settings (`crowbaros-lever-settings`, `app_id = "com.crowbaros.LeverSettings"`)
is the Rust/GPUI window where the person sets up Lever's harness instances, new
threads, and the Agent's surface.

## Build and run on Void

Use the dependencies and compositor command in the
[Void development guide](../../docs/development/local-vms.md). Lever Settings
builds with the shell's copy of GPUI, `gpui-pre` 0.3.15 with our patches
([patches](../../third_party/gpui/patches/README.md)), and needs Rust 1.100. From this
directory:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --release --locked --all-features
../../target/release/crowbaros-lever-settings --version
```

You can also open directly on a specific page:

```sh
crowbaros-lever-settings --page harnesses   # or threads, general
crowbaros-lever-settings crowbar-lever-settings://harnesses
```

For design work without a live Lever service, build with `--features gallery`:

```sh
cargo run --locked --features gallery -- --gallery harnesses
```

Its scenes are `harnesses`, `sensitive-set`, `sensitive-locked`, `add-step-1`,
`add-step-2`, `add-step-3`, `threads`, `threads-titles`, `general`, `stopped`,
and, for installing Claude Code, `install-confirm`, `installing`,
`install-failed`, and `installed`.

## Pages and live sync

Lever Settings runs as the person's account, opens centred on the display the
pointer is on (Fulcrum places `com.crowbaros.LeverSettings` centred), and talks
directly to Lever over the person socket (`$XDG_RUNTIME_DIR/crowbar-lever/person`).

- **Harnesses**: lists each harness instance (icon, name, version, state,
  switch), inspects the chosen instance (state, name and accent colour, program
  path, config folder, launch arguments, plain and sensitive environment
  variables, and Models: hide, star, order, add; OpenCode also has the free
  hosted Models switch), adds a harness in three steps (kind, identity,
  settings), removes added instances after confirmation, resets built-in
  instances after confirmation, runs **Check again**, and launches per-instance
  **Sign in** through Base's launcher service (`com.crowbaros.AgentSignIn.desktop` ->
  `crowbar-agent login`). Environment variables marked **Sensitive** use a
  masked password field (`Role::PasswordInput`), save their values to the
  keyring through Lever (never `lever.json`), display only **Set in keyring**,
  **Not set**, or **Locked** (never the value), and delete their keyring entry
  when removed or when their instance is removed or reset.
  **Allow delegation** lets other threads give tasks to this instance
  when it is enabled. Switch it off to keep the instance for ordinary
  threads. A saved restriction follows the instance ID across removal.
- **Antigravity** starts off. Settings and the drawer show the same
  multicolour mark. With two Antigravity instances, a dot shows each
  one's accent. Choose different accents to tell them apart.
  If Lever finds `agy` on its `PATH`, switch the instance on. Otherwise
  choose **Install** to get Google's CLI or enter the path to an existing
  copy. If the CLI is already in `~/.local/bin` and the instance's `PATH`
  leaves that folder out, set
  **Program path** to `~/.local/bin/agy`. A successful install selects
  `~/.local/bin/agy` for that instance and switches it on. Choose **Sign in**
  to open the CLI's login in a terminal. **Installed** reports that Lever found
  the CLI. Choose **Refresh** under Models to check access. If the CLI
  asks for authentication, sign in to this instance and refresh again.
  You can [retry a failed message in the same thread](../../docs/development/antigravity-sign-in-2026-12-12.md).
  The **Config folder** hint warns that separate folders can share a sign-in. Check the
  account in Antigravity before sending work to another instance. See the
  [install checks](../../docs/development/antigravity-install-2026-12-12.md)
  and [signed-in checks](../../docs/development/antigravity-authenticated-2026-12-12.md).
- **Codex** starts off. Choose its installed program or install it, then
  use **Sign in** to open Codex's login. Choose separate config folders
  for personal and work accounts. Each is that instance's `CODEX_HOME`.
  A new thread follows the instance and project settings, including Full
  access if configured, unless you pick a Codex mode.
- **Install** is available when Lever cannot find a harness at its recipe's
  path (`~/.local/bin/claude`, `~/.local/bin/codex` or `~/.local/bin/agy`)
  or under Antigravity's default program name, `agy`. Custom paths stay
  untouched. Lever Settings asks the `vendor-apps show` action for the
  download source and shows it before you confirm. If the recipe changes,
  you need to review it again. Settings runs the `vendor-apps install`
  action as the person on a separate thread and shows the latest line of
  output. A failure says what went wrong and switches nothing on.
  A successful install switches the instance on if its settings still
  match the ones you confirmed. Edits and a switch off during the download
  take precedence. Lever checks the harnesses again, so an installed,
  enabled harness offers Sign in. Closing the window during an install
  asks first, since it stops the install. Lever Settings has no install code
  of its own. An install made at a terminal shows at Lever's next look and
  switches nothing on.
- **Threads**: sets the default harness instance, Model, effort, and mode that a
  new thread starts on. Under **Delegation**, choose **Whenever useful**
  (the default), **Ask before delegating**, or **Only when I ask**.
  The harness's own permission checks still apply. These choices appear
  in [reviewer discovery](../../lever/README.md#review-targets). Giving a
  [review](../../lever/README.md#review) directly from the terminal counts
  as asking. Under **Titles**, choose which harness and
  Model write a thread's title. Use the thread's own harness or one
  instance for every thread.
- **Project limits** under **Threads → Delegation** lets you restrict a
  folder and its subfolders. Choose **Manage**, enter the full path and
  choose **Limit folder**. Delegation there starts off for every harness.
  Switch on the instances you want. All enclosing limits and each
  harness's **Allow delegation** switch still apply. Choose **Remove**
  and confirm to lift a limit. If a folder is unavailable, restore it or
  remove its limit before delegating. A removed instance must be chosen
  again if you add it back.
- **General**: switches the Agent's surface between docked drawer and popped-out
  window, adjusts drawer width (`~/.config/crowbaros/drawer.json`, live-synced
  with the shell without restarting either), and shows Lever's version and
  settings file path. Lever Settings reads that file and never writes it: it
  asks Base's launcher service, the file's one writer, to save the place
  (`save_drawer_place` on the person's launcher socket), as the shell does on
  its own socket. When the launcher cannot be reached or refuses, the window
  says so and keeps showing the place that is saved.

Changes made in the window show in Lever's settings file right away, and changes
made to the file or via `crowbar-agent` show in the open window through Lever's
`watch` stream without restarting either. When Lever is stopped, the window says
so and changes nothing. `Escape` or the close button closes the window, and the
window exposes an AccessKit tree (`Role`, labels, toggled/selected state) to
Fulcrum.
