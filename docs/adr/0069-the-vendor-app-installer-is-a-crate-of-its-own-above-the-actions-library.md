# The vendor-app installer is a crate of its own, above the actions library

**Status:** proposed on December 8, 2026. It replaces the part of [ADR 0065](0065-vendor-app-recipes-become-actions-and-may-declare-root-acts-behind-the-ask.md) that says where the installer's code and the `crowbar-install` binary live. The rest of ADR 0065 stands: vendor apps are OS actions, recipes are saved through `vendor-apps save`, and what needs root goes behind one ask.

[ADR 0065](0065-vendor-app-recipes-become-actions-and-may-declare-root-acts-behind-the-ask.md) moved the installer into `libs/crowbar-actions` so that vendor apps could be actions. That put an HTTP client, a SquashFS reader, and three decompressors (`ureq` with `rustls`, `backhand`, `liblzma`, `ruzstd`, `tar`, `flate2`, `sha2`) among the dependencies of every program that calls any action. The shell, Monitor, Studio Settings, and Base's launcher install nothing, yet each depended on all of them, and Base's launcher starts as root. Seventy-two of the actions library's transitive crates were reachable only through the installer.

## The decision

- **`crowbar-actions` keeps what makes a vendor app an action**: the six actions' argument and result types, the recipe model, their entries in `crowbar describe`, and their dispatch arms. It no longer depends on the installer's HTTP and archive crates.
- **The installer is `libs/crowbar-vendor-apps`.** It holds the engine that fetches, checks, unpacks, installs, updates, and removes a vendor app, and the `crowbar-install` binary. It depends on `crowbar-actions`, never the other way.
- **Dispatch reaches the installer through a port.** `DispatchContext` carries a vendor-apps port beside its Fulcrum and windows ports. A program that can install supplies the installer's implementation.
- **The `crowbar` command is `libs/crowbar-actions/cli`**, a binary crate that depends on both and wires the port, since its dispatch must be able to install.
- **Packages and Lever Settings depend on the installer directly**, because they install in their own process, as before.
- **The boundary is checked.** `cargo-deny` allows `ureq`, `backhand`, `liblzma`, and `ruzstd` in `crowbar-vendor-apps` alone, and `crowbar-vendor-apps` in the `crowbar` command, Packages, and Lever Settings alone. `xtask` refuses a dependency on it from `crowbar-actions`, Base, or Lever, and fails when any other crate resolves one of those four crates by any chain of dependencies.
- **Nothing a person sees changes**: the same two commands at the same paths, the same actions, messages, and files. Shipped recipes stay in `libs/crowbar-actions/recipes/`, where the recipe model is.

## Considered Options

- **Leave it as ADR 0065 has it.** Rejected: the linker drops the installer from a program that never calls it, so the binaries were not the problem. What a program is allowed to link, what an advisory against one of those crates reaches, and what a change to the installer rebuilds were, and no check could hold the launcher or the shell clear of an HTTP client while they shared a crate with one.
- **A Cargo feature on `crowbar-actions`.** Rejected: Base builds every binary in one Cargo run, so a feature one program turns on is on for all of them.
- **The installer below `crowbar-actions`.** Rejected: dispatch would still depend on it, and so would every program that links the actions library.
- **Packages and Lever Settings run `crowbar vendor-apps` as a child, as Lever does.** Not taken here: it would change how progress streams and whom the root helper sees as the caller. It can follow in a record of its own.

## Consequences

- The workspace gains two crates, and some of the recipe model's items become public so the installer can use them.
- Packages and Lever Settings still link the installer, because they call it.
- A new action that needs a heavy dependency has a pattern to follow: the action's definition in `crowbar-actions`, its engine in a crate above, a port between them.
