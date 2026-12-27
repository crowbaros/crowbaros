# crowbar-vendor-apps

The vendor-app installer engine.
It installs a vendor app from its vendor's own release and not from Void's
packages. It runs as the person and never as root.

[`crowbar-actions`](../crowbar-actions/README.md) holds what makes a vendor
app an action: the ten `vendor-apps` actions' arguments and answers, the
recipe model, and the port, `VendorAppsPort`, that dispatch calls. This crate
carries the actions out. It depends on `crowbar-actions`, and
`crowbar-actions` does not depend on it, so the HTTP client and the archive
readers here are linked only by the programs that install.
[`recipes/README.md`](../crowbar-actions/recipes/README.md) has every recipe
key, the format, origin, and checksum rules, and what happens to an install
that is stopped partway.

The command also supplies `Engine` for the separate
[`ThemePackagesPort`](../crowbar-actions/src/appearance/install/mod.rs).
It reads one pinned GitHub archive over HTTPS or passes bounded tar
entries to the [theme installer](../crowbar-actions/README.md#install-a-theme).
The theme action owns the digest, accepted paths, validation and
publication. Theme packages supply no vendor recipe or program to run.

## What is here

| Module | What it does |
| --- | --- |
| `origin/` | Finds the release to take: on GitHub, on a vendor's own site, in a vendor's apt repository, or from a vendor's release manifests |
| `fetch.rs`, `digest.rs` | Downloads over HTTPS with `ureq`, follows a redirect only on the same host or to one the recipe names, gives up on a transfer that brings less than 64 KiB in a minute, takes the SHA-256 and SHA-512 of what it downloads, and holds them beside the checksum a file must have |
| `theme.rs` | Reads one tar or tar.gz stream for the theme action with the [package limits](../../docs/appearance/theme-spec.md#installable-packages) |
| `checksum/` | Finds the checksum the release publishes and compares it |
| `format/` | Makes the app's folder from the download: a tarball, one bare program, a Debian package's files, or an AppImage kept whole. `unpacked.rs` finds the launcher entry and icons of an unpacked app, and `zstd.rs` is the one zstd reader, which reads every frame of a file and bounds the memory one may take |
| `step.rs`, `exec.rs` | Runs a recipe's install step as a process group of its own, and stops what it leaves running; runs the version command and the step before removal with a time limit |
| `sys.rs` | The crate's only `unsafe` code: the hook that ties a step's life to the command's, and the handlers of the signals that stop the command while a step runs |
| `journal/`, `store.rs` | The record of each install in the person's home, the lock, and putting right an install that was stopped partway |
| `launcher.rs`, `desktop_entry.rs` | The app's launcher entry and icons |
| `website/` | Reads a website's page for the name and icon of its app, only from the public internet: `net.rs` makes one request, `page.rs` reads the tags of the page and its manifest, and `icon.rs` draws what it finds into a PNG of our own |
| `leftovers.rs` | What an app leaves of its own once removed: the processes still running from its folder or from what it keeps, those with a file open there, and the size of what it keeps |
| `trash.rs` | Moves what a removed app keeps to the person's Trash, all of it or none |
| `beneath.rs` | File operations that never follow a link out of the folder they are given |
| `version.rs`, `machine.rs`, `void.rs` | What version an app reports, which libc the machine has, and whether Void carries a name |
| `install/` | Install, list, show, save, discard, next, update, check, and remove, built from the rest, `installed.rs`, whether an app is installed and as which kind, whatever its recipe is for now, and why no update takes it, `names.rs`, which name an app may take, `web.rs`, a web app put in place and a website added, `void_app.rs`, a Void app installed, set up and removed, `next_step.rs`, the step an install leaves to the person, `packages.rs`, the Void packages installed for each app and which of them go with it, `claims.rs`, the packages that an install or a removal under way needs or takes, `keeps.rs`, which of an app's own paths another app uses too, `system.rs`, an app whose files root puts in place, and `planned.rs`, the updates of an update of everything |

## Who calls it

- The `crowbar` command ([`crowbar-actions/cli`](../crowbar-actions/cli/README.md))
  hands `Engine`, this crate's implementation of `VendorAppsPort`, to
  dispatch, so `crowbar vendor-apps ...` and Lever's tools reach it. It is
  how a person installs a vendor app at a terminal or over SSH, and how
  Base's boot check and the lab's checks do.
- Lever Settings (`apps/lever-settings`) installs in its own process.
- Software (`apps/software`) reads through `catalog`, which runs nothing and is
  followed with `watch_catalog`, through `list` for the versions, `size` and
  `Engine::show`. `in_use` tells it what an app that is to be removed waits for,
  over and over, and starts and measures nothing. `packages_in_use` tells it which Void packages the installed
  apps need. It installs, updates and removes through jobs that the `crowbar`
  command carries out.
- `look_up_site` is for Software's form, which shows a website before it is added:
  first its address as the browser will open it, or which app has it already, and
  then its name and icon, or why it could not be read. It asks the site for nothing
  more once nobody waits for the answer. `website_address` tells whether a text is
  an address at all. `website_icon` draws the file a person chose as the icon. It
  starts `crowbar vendor-apps draw-icon` for that, which is no action: it reads the
  file's path from its input, limits itself to 20 seconds of processor time and
  1 GiB of memory, and ends early once nobody waits for the picture.
  `JobRequest::AddWebsite` then adds the website as the form showed it, with that
  picture or with none, and reads its site no second time.
- Base's [update check](../../base/README.md#the-update-check) runs the
  `crowbar` command's `software check`, and does not link this crate.

Every install and update goes the same way: look up the release and what could
stop it, fetch the file and hold it to its checksum, have root do what is still
needed, and put the app in place under the lock, where the file is checked
again. What a function reports on the way, raw output, the step that begins and
the bytes that came, goes to its caller as `crowbar_actions::job::Progress`.

`VendorAppsPort::plan_updates` is for an [update of everything](../crowbar-actions/README.md#updating-everything),
which asks once for all apps. It looks up every installed app, four at a time as
`check` does, and checks that
its newer release can go in place, and gives each one's missing Void packages
to the caller instead of sending an ask of its own. The caller has those
installed, has each app's noted as its step begins and all settled once that act is over, then has
each release fetched, checked against its published checksum, and put in place, where it is checked again. A
download the caller gives up ends at once, even while the vendor says nothing.
An app whose recipe has a `[[root.install]]` command or `[system]` is not
planned: its command, or its files, need an ask that shows them.

`PlannedUpdates::uses` says which of the packages an update could remove an
installed app uses, so that they stay: those its recipe or its record names, and
those whose programs or libraries are named in a file of the app's folder, in what
its install step made or inside its AppImage. So do those noted as installed for an
app and those an install, an update or a removal under way has claimed. It holds the
lock meanwhile, so an app that was cut short in an install is put back first.
An AppImage in DwarFS cannot be read. For a recipe CrowbarOS ships, the packages it
names are the answer. For a person's own, every package stays whose programs or
libraries a file could name. That leaves out an old kernel's, which stays only if it is
named itself. An app that cannot be put back yet, or whose record, recipe or files cannot
be read, is an error, as are a note and a claim that cannot, and the caller then keeps
every package.

The crate is a library alone: it has no program of its own.

The shell, Monitor, Studio Settings, Base's launcher, the root helper, and
Lever do not depend on this crate. `xtask` refuses a dependency on it from
`crowbar-actions`, Base, or Lever, and `deny.toml` allows `ureq`, `backhand`,
`liblzma`, and `ruzstd` here alone ([the architecture](../../docs/architecture.md)).

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
```

The launcher tests need `update-desktop-database` from `desktop-file-utils`
and `gio` from GLib. They open a link with a stand-in app in a temporary
home with its own settings and launcher entries.
The tests that install from a stand-in for
each origin run the `crowbar` command, and are kept with it in
[`crowbar-actions/cli/tests/suite`](../crowbar-actions/cli/README.md).

### The `test-support` feature

The feature is off by default, and Base builds every program without it. With
it, every program that links this crate ends at once, as a kill would, at the
point the environment variable `CROWBAR_INSTALL_TEST_STOP_AT` names. There is
one point, `before-record`, just before an install's record is written. A
build without the feature never reads that variable.

Five of the `crowbar` command's tests use it to prove that the next run puts
right an install that died there. The command has a feature of the same name
that turns this one on, off by default too, and those tests are compiled only
with it, which `--all-features` turns on. No crate's manifest may turn either
on by default.
