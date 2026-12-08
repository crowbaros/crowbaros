# The `crowbar` command

The `crowbar` command (package `crowbar-cli`), which Base installs at
`/usr/local/bin/crowbar`: the face of CrowbarOS's OS actions at a terminal,
at a console, over SSH, and to Lever's tool server
([ADR 0049](../../../docs/adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)).

It holds no action of its own. [`crowbar-actions`](../README.md) defines every
action, describes it for `crowbar describe`, and dispatches it. This crate
reads the command line (`src/cli_flags.rs`), prints help (`src/cli_help.rs`),
builds the dispatch context, and prints the answer (`src/main.rs`). The
command's conventions, its flags, its exit codes, and how it asks for a
password off the desktop are in [the library's README](../README.md).

It is a crate of its own because its dispatch must be able to install a
vendor app. It links [`crowbar-vendor-apps`](../../crowbar-vendor-apps/README.md)
and hands that engine to the dispatch context as its vendor-apps port, which
the library cannot do without depending on the engine itself.

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
```

The tests run the built `crowbar` against homes, sockets, and a stand-in for
Fulcrum of their own (`tests/suite/cli.rs`, `tests/suite/windows.rs`, and
`tests/suite/vendor_apps_actions.rs`).
