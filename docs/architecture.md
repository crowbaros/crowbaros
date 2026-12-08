# Workspace architecture

CrowbarOS organizes its Rust crates into two Cargo workspaces:

1. **Root workspace** ([`Cargo.toml`](../Cargo.toml)): shared libraries (`libs/`),
   Base services (`base/`), Lever and its client (`lever/`), desktop apps
   (`apps/`), and workspace tooling (`xtask/`).
2. **Compositor workspace** ([`compositor/Cargo.toml`](../compositor/Cargo.toml)):
   Fulcrum (`crowbar-compositor`), its protocol code generator (`fulcrum-codegen`),
   its low-level crates (`fulcrum-sys`, `fulcrum-wire`), and its test probe
   (`crowbar-probe`). Excluded from the root workspace with its own `Cargo.lock`
   and CI workflow per [ADR 0028](adr/0028-the-compositor-is-written-from-the-ground-up.md)
   and [ADR 0031](adr/0031-the-compositor-is-built-in-this-repository-again.md).

## Layer map

### Root workspace layers

```text
  Layer 4 (leaf binaries — no crate may depend on these)
    apps/*                 base/*                  lever/, lever/client
    libs/crowbar-actions/cli (the crowbar command: no UI crates)
      │                      │                       │
      │                      ├──► base/person        │
      │                      │    (helpers and       │
      │                      │    launcher only)     │
      ├──► crowbar-ui        │                       ├──► fulcrum-wire (lever only)
      │       │              │                       │
      ▼       ▼              ▼                       ▼
  Layer 2 (domain — headless, no UI crates)
                           libs/crowbar-vendor-apps (Packages, Lever Settings, the crowbar command)
                             │
                             ▼
    libs/crowbar-theme     libs/crowbar-actions (also ──► fulcrum-wire)
      │                      │
      ▼                      ▼
  Layer 1 (foundation — no UI crates, and no workspace deps but one)
    libs/crowbar-calc      libs/crowbar-fs        libs/crowbar-protocol
                                                    │
                                                    ▼
                                                  libs/crowbar-ipc
```

| Layer | Crates | Allowed dependencies | Forbidden dependencies |
| --- | --- | --- | --- |
| **Foundation** | `crowbar-calc`, `crowbar-fs`, `crowbar-ipc`, `crowbar-protocol` | External crates only (`crowbar-calc` has zero dependencies). `crowbar-protocol`, the desktop's wire contracts, may also use `crowbar-ipc`, the transport they travel over | Any other workspace crate, `crowbar-ipc -> crowbar-protocol`, `fulcrum-*`, GPUI/UI crates |
| **Domain** | `crowbar-theme`, `crowbar-actions`, `crowbar-vendor-apps` | Foundation crates; `crowbar-actions` may also use `crowbar-theme` and `fulcrum-wire` ([ADR 0057](adr/0057-arranging-the-persons-windows-needs-no-share-and-never-moves-the-keyboard-while-they-type.md)); `crowbar-vendor-apps`, the vendor-app installer's engine, may also use `crowbar-actions`, whose vendor-apps port it implements | `crowbar-ui`, GPUI/UI crates, `apps/*`, `base/*`, `lever/*`, `crowbar-compositor`, `fulcrum-sys`; `crowbar-actions -> crowbar-vendor-apps`, so a program that links the actions and installs nothing links no HTTP client and no archive reader |
| **UI toolkit** | `crowbar-ui` | `crowbar-theme`, Foundation crates, `gpui-pre` / `gpui-component` | `crowbar-actions`, `apps/*`, `base/*`, `lever/*`, `compositor/*` |
| **Apps** | `apps/*` (10 workspace crates) | `libs/*` but for the `crowbar` command, GPUI crates | Other `apps/*`, `base/*`, `lever/*`, `compositor/*` |
| **Command** | `crowbar-cli`, the `crowbar` command (`libs/crowbar-actions/cli`) | Foundation and Domain crates: it hands `crowbar-vendor-apps`'s engine to `crowbar-actions`'s dispatch. Its tests alone use `fulcrum-wire`, to stand in for Fulcrum | `crowbar-ui`, GPUI/UI crates, `apps/*`, `base/*`, `lever/*`, `compositor/*`; no crate may depend on it |
| **Base** | `crowbar-helpers`, `crowbar-launcher`, `crowbar-notify`, `crowbar-portal`, and the library `crowbar-person` | Foundation crates. `crowbar-helpers` and `crowbar-launcher` may also use `crowbar-person`, the one library in Base, which holds the person's account and the environment their programs start with, and itself takes Foundation crates only. `crowbar-launcher`, `crowbar-notify`, and `crowbar-portal` may also use `crowbar-theme`, and `crowbar-launcher` uses `crowbar-actions` for power, desktop entries, and applying a theme per [ADR 0049](adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md) and [ADR 0054](adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md) | `crowbar-ui`, GPUI/UI crates, `apps/*`, other `base/*` but for `crowbar-person`, `lever/*`, `compositor/*`; `crowbar-helpers`, which holds the root helper, and `crowbar-person` also take no Domain crate and never `crowbar-protocol`; nothing outside `crowbar-helpers` and `crowbar-launcher` may depend on `crowbar-person` |
| **Lever** | `crowbar-lever`, `crowbar-agent` | Foundation crates; `crowbar-lever` also uses `fulcrum-wire` ([ADR 0047](adr/0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md)). `crowbar-lever`'s tests alone use `crowbar-agent`'s library, to build the terminal client they start against Lever | `crowbar-actions` ([ADR 0049](adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md): discovers actions dynamically via `crowbar describe`), `crowbar-theme`, `crowbar-ui`, GPUI/UI crates, `apps/*`, `base/*`, `crowbar-agent -> crowbar-lever`, `crowbar-lever -> crowbar-agent` outside tests, `crowbar-compositor`, `fulcrum-sys` |
| **Tooling** | `xtask` | Standard library and workspace metadata parsers | No crate may depend on `xtask`, and Base never builds it |

### Compositor workspace layers

| Layer | Crates | Allowed dependencies | Forbidden dependencies |
| --- | --- | --- | --- |
| **C0 — Codegen** | `fulcrum-codegen` | Standard library only | All external and workspace crates |
| **C1 — Low-level** | `fulcrum-sys`, `fulcrum-wire` | `fulcrum-sys`: `rustix`, `libc`; `fulcrum-wire`: `rustix` | Mutual deps between `sys` and `wire`, UI/GPUI crates, root-workspace crates, Smithay-org crates ([ADR 0028](adr/0028-the-compositor-is-written-from-the-ground-up.md)) |
| **C2 — Compositor & Probe** | `crowbar-compositor`, `crowbar-probe` | C1 crates (`fulcrum-sys`, `fulcrum-wire`); `crowbar-compositor` uses `cosmic-text` without `fontconfig` ([ADR 0055](adr/0055-fulcrum-shapes-ask-text-with-cosmic-text-and-root-owned-system-fonts.md)) and `crowbar-probe` in `dev-dependencies` | Smithay-org crates, PNG/image crates ([ADR 0047](adr/0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md)), `fontconfig`/`freetype`, UI/GPUI crates, root-workspace crates |

### Cross-workspace boundary

`fulcrum-wire` is the only crate in `compositor/` imported by the root workspace
(`crowbar-actions` and `crowbar-lever`, and the tests of `crowbar-cli`), so
`fulcrum-wire` remains dependency-minimal (`rustix` only) and `unsafe`-free.

### `unsafe` isolation

- Inside `compositor/`, `unsafe` code is permitted **only** in `fulcrum-sys`
  ([ADR 0028](adr/0028-the-compositor-is-written-from-the-ground-up.md)). Every
  other compositor crate sets `#![forbid(unsafe_code)]`.
- Outside `compositor/`, `unsafe` is quarantined in low-level syscall and FFI
  modules (such as `crowbar-ipc::{peer, secret, frames::connect_sys}`,
  `crowbar-fs::inotify`,
  `crowbar-person::account`, `crowbar-helpers::{crypt, sys}`,
  `crowbar-launcher::sys`, `crowbar-agent::sys`, and `crowbar-lever::sys`).
  `crowbar-protocol` has none and sets `#![forbid(unsafe_code)]`.

## Deterministic guardrails

- **Workspace lints** (`[workspace.lints]` in `Cargo.toml` and
  `compositor/Cargo.toml`, kept identical, and opted into via
  `[lints] workspace = true` by every member): deny `unsafe_code`, so a
  module, a function, or a test that needs it carries
  `#[expect(unsafe_code, reason = "...")]`; deny `unreachable_pub`,
  `unsafe_op_in_unsafe_fn`, `unused_must_use`, `unused_lifetimes`,
  `unused_macro_rules`, `clippy::all`, `clippy::dbg_macro`, `clippy::todo`,
  `clippy::unimplemented`, `clippy::unwrap_used`, `clippy::expect_used`,
  `clippy::allow_attributes`, `clippy::allow_attributes_without_reason`, and a
  targeted subset of Clippy `pedantic` lints. Exceptions require a scoped
  `#[expect(..., reason = "...")]`.
- **Disallowed patterns (`clippy.toml`)**: `allow-unwrap-in-tests` and
  `allow-expect-in-tests` are enabled for tests; `std::process::exit` (return
  `std::process::ExitCode` from `main`), `std::process::abort`,
  `fontdb::Database::load_system_fonts` ([ADR 0055](adr/0055-fulcrum-shapes-ask-text-with-cosmic-text-and-root-owned-system-fonts.md)),
  `std::collections::LinkedList`, and `std::sync::Once` are disallowed, and
  so are the `libc::inotify_*` calls outside `crowbar_fs::inotify`.
- **Formatting**: a single [`rustfmt.toml`](../rustfmt.toml) at the repository
  root governs both workspaces (note: if `compositor/` is ever split out via
  `git subtree split` per [ADR 0031](adr/0031-the-compositor-is-built-in-this-repository-again.md),
  restore a local `rustfmt.toml` at that point).
- **Dependency bans, licenses, and advisories**: [`deny.toml`](../deny.toml) and
  [`compositor/deny.toml`](../compositor/deny.toml) enforce `cargo deny check`.
- **Unused dependencies**: `cargo machete` runs on both workspaces.
- **One pin for each outside crate**: a crate from outside that two members
  of a workspace use is named once, in that workspace's
  `[workspace.dependencies]`, with its version and the features every user
  needs, and each member takes it with `workspace = true` and adds only the
  features it alone needs. `cargo test --locked -p xtask` fails when a member
  gives such a crate a version of its own, or when two members each declare
  the same outside crate.
- **Layering & hygiene tests**: `cargo test --locked -p xtask` validates every
  layer boundary, acyclicity, `[lints] workspace = true` opt-in, identical
  `[workspace.lints]` in both workspaces, a single `rustfmt.toml`, and
  `gpui-pre` feature hygiene directly against `cargo metadata`. `xtask` owns
  the layering policy: which workspace crate may depend on which is decided
  by its edge rules and nowhere else. `deny.toml` restricts only crates from
  outside the workspace (`gpui-pre`, and the vendor-app installer's HTTP and
  archive crates `ureq`, `backhand`, `liblzma`, `ruzstd`, which only
  `crowbar-vendor-apps` may use, with the `crowbar` command's tests, which
  pack the releases they install from, naming three of them), and each of
  those `wrappers` lists must
  name exactly the root workspace crates that depend on that crate, or the
  test fails. Only the programs that install may depend on
  `crowbar-vendor-apps`: the `crowbar` command, Packages, and Lever Settings.
  The test refuses that dependency from every other app, from
  `crowbar-actions`, Base, and Lever, so the shell, the launcher, the root
  helper, and Lever cannot link the installer
  ([ADR 0069](adr/0069-the-vendor-app-installer-is-a-crate-of-its-own-above-the-actions-library.md)).
  The installer is a library alone: `crowbar vendor-apps` is the one command
  that installs a vendor app at a terminal
  ([ADR 0070](adr/0070-the-crowbar-command-is-the-one-way-to-install-a-vendor-app-from-a-terminal.md)).
  Over Cargo's resolved graph, the test also fails when any other workspace
  crate reaches one of the installer's four crates by any chain of
  dependencies. It also holds
  `crowbar-helpers`, which contains the root helper,
  and the two libraries it links (`crowbar-person`, `crowbar-ipc`) to a fixed
  list of dependencies, so the root helper links `crowbar-ipc`'s transport
  and its own contract and none of the desktop's contracts in
  `crowbar-protocol`; and it pins every crate Cargo resolves into
  `crowbar-helpers` when the whole workspace is built, so a feature another
  crate turns on cannot add code to the root helper unseen. It follows
  packages by their IDs, so a crate that only another version of one of
  the helper's dependencies links is not counted. Inside every
  crate of both workspaces, it reads the source outside tests and fails when
  the modules directly inside the crate root, or inside any module at any
  depth, depend on each other in a cycle, printed as `a -> b -> a`. No
  module is excused: `MODULE_KNOTS` in `xtask`, the list of exceptions, is
  empty. In Fulcrum, what each part keeps is defined in `model/`, below the
  one `State` that holds it all, and a part that keeps its own state
  (the lock, the asks, the Shares, the Agent's ops, the thread sockets,
  the trees, virtual input, the window actions) keeps its fields private
  and is reached through its methods. A struct that several modules of one
  directory extend with `impl` blocks, as Fulcrum's `State` and Lever's
  `Service` are, hides a dependency no path shows: a call from one
  module's block to a method another module defines. The test finds every
  such struct in both workspaces by itself and follows those calls too.
  A call or a field is seen on `self` in the struct's own blocks and on
  any name written with the struct's type: a parameter of a function, of
  another type's method, or of a closure, a `let` written with the type,
  and a `let` that gives one of these another name. A call spelled
  `Type::method(…)` counts wherever it is written. The modules on a cycle
  of such calls would be listed in `xtask/src/struct_knots.rs`; that list
  is empty, and no module may join one. In both programs the parts call
  one way: a part does its own work and returns what should happen next,
  and a step above the parts acts on it. For `State`, `Service`, and the
  shell's `AgentController` the test also lists, in
  `xtask/src/field_users.rs`, the modules that name each field, and no
  module may start naming one. Both lists are printed from the code
  (`cargo run -p xtask -- knots`, `-- fields`, and `-- shared` for the
  structs found) and may only shrink. The
  same test holds every crate of both workspaces to no `unsafe` code outside
  tests, except in the files `UNSAFE_FILES` names with the reason each must:
  the compiler refuses `unsafe` code that no `expect` declares, and this
  register is the one place that shows every file that declares it.
  A file is test code when the module that declares it is under
  `#[cfg(test)]`, whatever it is called, and every source check decides it
  that way. A runtime path under `/run/crowbar` or an environment name that
  starts `CROWBAR_` is spelled in one crate, and the `crowbar` command names
  the installer's archive crates for its tests alone. And it holds
  each file the person's settings are kept in (`appearance.json`,
  `current-theme.json`, `wallpaper.rgba`, `input.json`, `power.json`,
  `drawer.json`, `lever.json`, `dock.json`, `files.json`) to one crate that
  names it: any other crate that spells the name outside tests, as a whole
  part of any path, fails the test. The person's settings folder
  (`.config/crowbaros`, named by `crowbar-fs`), the system's themes folder
  and the shell's assets folder (named by `crowbar-theme`), and the shipped
  recipes' folder (named by `crowbar-actions`) are held the same way, and so
  are words that carry a meaning between programs: the words the root
  helper reports a no at Fulcrum's ask with, which only `crowbar-ipc`
  writes and reads, and the prefix of the names a harness calls the Agent's
  tools by, which only `crowbar-protocol` writes. The place of OpenCode's
  program and the environment names `OPENCODE_CONFIG_DIR` and
  `CLAUDE_CONFIG_DIR`, matched as whole words, are named by
  `crowbar-protocol` alone. Code can have an owner too:
  `ServerMessage::Reply(`, which tells one of Lever's replies from its
  events, is written outside tests only in `crowbar-protocol` and in
  Lever, and is looked for among the code's tokens, so a comment or a
  string that holds it is not it. Every client of Lever's socket reads a
  reply through the one reader `crowbar-protocol` gives and says what it
  does with the events it meets on the way. Lever's own suite fails when one harness adapter names
  another's module, and when a request its wire defines has no handler.
- **Acts go through actions**: the parity test in `crowbar-actions` scans the
  sources of every app in the workspace and of Base's launcher for a setting
  written or a system command run where an OS action exists. Each exception
  is named in the test, and a stale one fails it.
- **One owner for each shared contract**: the desktop's wire contracts are
  `crowbar-protocol`, where Lever's protocol is `crowbar_protocol::lever`,
  with the names of the Agent's tools in `crowbar_protocol::lever::tools`,
  the launcher's requests, replies, sockets, and limits are
  `crowbar_protocol::launcher`, the notification link is
  `crowbar_protocol::notifications`, and the catalog `crowbar describe`
  prints is `crowbar_protocol::describe`; the root helper's contract,
  with each named act's request and result, is `crowbar_ipc::root_helper`;
  Base's service report is `crowbar_protocol::service_report`; the settings
  bridge's six requests and their replies are
  `crowbar_protocol::settings_bridge`, which the clients in
  `crowbar_actions::{displays, fulcrum}` build from and the shell checks
  against; the saved appearance, with its strict and its lenient reading,
  is `crowbar_theme::preferences`; and a client's session on Fulcrum's
  Wayland wire is `fulcrum_wire::client`, which Lever, the actions library,
  the probe, and Fulcrum's nested backend all sit on. A test over every
  action holds its input schema in the catalog to the type that decodes its
  arguments. What crosses between the two Cargo
  workspaces cannot share code, so each such channel is a directory of
  fixtures under `compositor/tests/fixtures/` that both ends are tested
  against: the settings bridge, the root helper's ask channel, the unlock
  authority's channel, the shell's control channel, the names of the shell's
  layers and the two app IDs Fulcrum treats apart, the limits on the text of a
  node in a window's tree, the request Ctrl+Alt+Del sends the root helper, the frame format,
  and the control group file that names a thread. CI's classifier names
  the crates that read each directory, so a change to a fixture runs both
  ends' tests. A base unit test holds the person's user ID, every
  socket path, and the snapshot helper's mount point to one value across
  `base/image.py`, the service scripts, and the Rust defaults. Another
  holds every program Cargo builds in either workspace to be one Base
  installs (`PROGRAMS` or `LAB_PROGRAMS` in `base/image.py`) or a tool the
  test names with its reason, so a program that exists only for tests is
  an example of its crate, built by `cargo test` and by nothing that
  builds the product.
