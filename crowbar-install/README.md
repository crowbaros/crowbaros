# crowbar-install

`crowbar-install` installs a vendor app, one that Void's repositories do not
carry, from its vendor's own release
([ADR 0040](../docs/adr/0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md)).
It runs as the person, asks for no password, and puts nothing outside the
person's home. It works at a console and over SSH, with no desktop running.
It is part of Base, at `/usr/local/bin/crowbar-install`.

```sh
crowbar-install codex              # install the app this recipe names
crowbar-install --list             # each installed app and the version it reports
crowbar-install --update [codex]   # a newer release of each app that does not update itself
crowbar-install --remove codex     # remove the app, and keep its settings and data
```

## What it does

- **Install.** It reads the recipe of that name, finds the release the
  recipe's origin names, and shows the origin, the release, the file it
  takes for this machine, and the SHA-256 that file must have, before it
  downloads anything. It downloads into a staging folder, checks the file,
  and only then unpacks it and puts it in place. A file that does not match
  is refused and deleted, and nothing of it is left. So is a download larger
  than 2 GiB, or a tarball that unpacks to more than 4 GiB. Each install says
  that no signature was checked: this version checks none.
- **Where things go.** Every path comes from `HOME`, never from an XDG
  variable. The app's files go in `~/.local/share/crowbaros/apps/<name>/`, and
  each program the recipe names is linked into `~/.local/bin`. Base puts
  `~/.local/bin` on `PATH` for the desktop's apps and for logins (#462);
  where a shell's `PATH` lacks it, the command says so. A file in
  `~/.local/bin` that is not the app's own link is left alone, and the
  install is refused.
- **No link followed through the home.** Each folder the command writes in
  or removes from, such as `~/.local/bin`, is reached from the home one
  folder at a time, and a folder on the way that is a symbolic link is
  refused: it may lead to storage that is not the app's to change.
- **List.** Each installed app, and the version the app itself prints, from
  the command its recipe names. The command keeps no count of versions,
  since an app that updates itself would make it wrong.
- **Update.** For each installed app that does not update itself, it reads
  the latest release and compares the version number in its tag with the one
  the app reports. Where they differ, the release is installed as above. An
  app that updates itself is left to, and the command says so. An app
  removed, or installed again, by another run while its release was looked
  up is left as it then is.
- **Remove.** The app's folder and its links go. What the app keeps in the
  home of its own, such as `~/.codex`, stays.
- **A name with no recipe.** It says so, and whether Void's repositories
  carry the name, from `xbps-query -R <name>`, so the person uses xbps for
  what Void has.
- **Never as root.** Run as the system's root, it refuses: nothing a vendor
  ships is installed or run as root. Root inside a user namespace of its
  own, as Base's build root runs the tests, is an ordinary account outside
  it, read from `/proc/self/uid_map`, and is not refused.

Only `https` is fetched, at every step of a redirect. The one exception is
the loopback address, `127.0.0.1`, `localhost`, or `[::1]`, over `http`, which
is how the tests serve a stand-in release.

## Recipes

A recipe is a TOML file named for the app, `<name>.toml`. A name is
lowercase letters, digits, `.`, `_`, and `-`. The command looks for it in
the person's `~/.config/crowbaros/recipes/` first, then in CrowbarOS's
`/usr/share/crowbaros/recipes/`, which root owns. A person's recipe takes
the place of a shipped one of the same name, and the command says so. A
key the command does not know, or one a recipe must have and lacks, is
refused, and the message names it.

CrowbarOS ships [`recipes/codex.toml`](recipes/codex.toml). It takes the
package Codex's own installer takes, not the bare program beside it: the
program looks for what it needs, such as its `rg` and its sandbox, around
itself, and without them only `--version` and `--no-daemon` work. The
package unpacks at its root into the app's folder, and `codex` is linked to
its `bin/codex`:

```toml
description = "Codex, OpenAI's coding agent for the terminal"
format = "tarball"
updates_itself = false
version = ["codex", "--version"]

[origin]
github = "openai/codex"

[assets]
x86_64 = "codex-package-x86_64-unknown-linux-musl.tar.gz"
aarch64 = "codex-package-aarch64-unknown-linux-musl.tar.gz"

[checksum]
source = "github-digest"

[links]
codex = "bin/codex"
```

Every key:

| Key | Must have | What it says |
| --- | --- | --- |
| `description` | yes | One line: what the app is. |
| `format` | yes | `tarball`: a tar archive compressed with gzip, unpacked into the app's folder. `appimage`: an AppImage, kept whole at a fixed path and mounted with FUSE. `binary`: one program, plain or compressed with zstd. |
| `updates_itself` | yes | `true` when the app keeps itself up to date, so `--update` leaves it. |
| `version` | yes | The command that prints the app's version, as a list. Its first word is one of the programs in `links`. |
| `origin.github` | one of these two | The GitHub repository the releases come from, `owner/name`. |
| `origin.url` | | A vendor's own site, for an app not released on GitHub. |
| `origin.tag` | no | One release, by its tag, in place of the latest. |
| `origin.api` | no | Where GitHub's API answers. Only the tests name another. |
| `assets.<arch>` | at least one | The file to take from the release, for `x86_64` or `aarch64`. |
| `checksum.source` | yes | `github-digest`: GitHub's own SHA-256 of the file, which its API gives with each release file. `sums`: a file of checksums in the same release, `<sha256>  <file>` a line, named by `checksum.file`. `manifest`: the field `checksum.field` of the JSON manifest at `checksum.url`. |
| `links.<program>` | for a tarball | A program to link into `~/.local/bin`, and the file in the app's folder it points at. `{arch}` stands for the architecture. |
| `[install]` | no | The vendor's own install step, run after the download is checked: `run`, the program and its arguments, and `creates`, what it makes in the home, so removing the app undoes it. |
| `[desktop]` | no | What the app's launcher entry and icons are made from, for an app with a window. |
| `[signature]` | no | The place for a signature the release carries. It is read, and not checked yet: the install says so. |

### What this version installs

This version installs a tarball from a release on GitHub, checked against
GitHub's digest or a file of checksums. A recipe that asks for the rest, an
AppImage, a bare binary, an origin other than GitHub, a checksum from a
manifest, an install step, or a launcher entry, is refused as not supported
yet, naming the part. A signature it names is not checked, and the install
says so. A shipped recipe exists only for what
this version installs.

## What it keeps

`~/.local/share/crowbaros/apps/<name>/.crowbar-install.json` records the
install: the recipe it came from, the origin, the file and its SHA-256, the
links, and the version command, so the app can be listed and removed with no
recipe at hand. A tarball may not hold that name.

The record is written last, and is the point of no return. Before an
install changes anything outside `~/.local/share/crowbaros/apps`, it writes
a journal there, `.journal-<name>.json`, naming each path from the home it
takes over, such as a link in `~/.local/bin`, and whether anything was
there. Whatever was there is set aside beside it, in the same folder, as
`.<name>.crowbar-install-backup`; the app's old folder waits at
`apps/.backup-<name>`. Then the new folder takes the app's place, the links
are made, and links the release no longer has, still the app's, are set aside. Only then is
the record written, carrying the journal's id; after it, what was set aside
is deleted, and a part that cannot be is said and left to the next run.
If anything fails before the record, everything is put back as it was. A
part that cannot be put back, such as a link in a `~/.local/bin` that is
out of reach, is said plainly, and the journal is kept, so the next run
that takes the lock finishes the job. Until then, that app cannot be
installed, updated, or removed, and the command says why; other apps, and
`--list`, are not held up. The app's own folder is put back last, once
all else is, and nothing else the lock does touches an app whose journal
is kept. A journal only names the places an
install writes, each written plainly and at its own depth, such as
`.local/bin/<name>`; a link it adds is removed again only if it is still
the app's, and a path that is not one of those is never followed.

While it works, the command holds `~/.local/share/crowbaros/apps/.lock`, so
two runs never change the same folder at once; the lock is opened with no
link followed, and never emptied. Each run that takes it, `--list` too,
puts right what a run that was stopped left: its staging folder goes; a
journal whose id the app's record does not carry is undone, as a failure
would be, and one whose id it does is cleaned up; and a folder with no
record and nothing to go back to goes. A name in the apps' folder that is
not an app's, such as `.backup-..`, is said and left for the person to look
at, never followed. A set-aside folder that cannot be removed beside a
whole install is said, and the lock is still taken.

A folder a tarball holds is made with mode 0755, whatever mode the tarball
gives it, so what goes in it can be written and the app can be removed. It
is made one part at a time inside the staging folder, with no link
followed: a tarball that makes a link and then a folder through it is
refused, and nothing outside the app's folder is made or changed. That
holds for a link the tarball points inside the app's folder too: with
`lib -> lib64`, a folder entry `lib/sub/` is refused.

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests serve a stand-in for Codex's release on GitHub on the loopback
address, from a thread of their own, and run the command in a home of their
own with a clean environment. They download nothing from a vendor. They put
a stand-in `xbps-query` first on `PATH`, and point the shipped recipes'
folder elsewhere with `CROWBAR_INSTALL_SHIPPED_RECIPES`, which nothing else
sets.

Base builds it in its Void build root, offline, from `Cargo.lock`. TLS is
rustls, with Mozilla's roots built in, so the build needs no OpenSSL and the
command reads no certificate store.
