# A recipe installs a vendor app from its vendor's own release

**Status:** accepted on November 29, 2026, by Jim Martin. Proposed on November 29 by Jim Martin. [ADR 0042](0042-crowbar-install-takes-a-deb-from-its-vendors-apt-repository.md) amends this record: `crowbar-install` takes a `.deb` from its vendor's apt repository. [ADR 0065](0065-vendor-app-recipes-become-actions-and-may-declare-root-acts-behind-the-ask.md) amends this record: vendor apps become OS actions in `libs/crowbar-actions` (with `crowbar-install` as a thin CLI face), `vendor-apps save` validates and writes recipes, and a recipe may declare `[root]` acts run behind one Fulcrum ask through Base's root helper. [ADR 0068](0068-a-recipe-may-take-a-release-from-its-vendors-release-manifests-checked-by-their-sha-512.md) amends this record: a recipe may take a release from its vendor's release manifests, checked by the SHA-512 or SHA-256 they give.

Void's repositories do not carry everything a person wants. They lack the harnesses Lever is built to drive, such as Codex and Claude Code, and desktop apps that vendors ship only from their own sites. The [vision](../VISION.md) says the Agent can install software, and that each person grows CrowbarOS with the Agent's help or by hand. Until now CrowbarOS had one channel for software, xbps, and no way to install the rest that worked the same twice.

These are the facts as seen on November 29, 2026:

- **Vendors publish in three shapes.** Some ship an AppImage. Codex ships a tarball, with a file of checksums and a sigstore signature. Claude Code ships one bare binary, with its SHA-256 in a JSON manifest and a PGP signature for that manifest.
- **A vendor's desktop app runs on Fulcrum as shipped.** On Base built from `main` at `b1bd4a74`, in the graphical guest, an Electron app started from its AppImage as a native Wayland client, with no flags and no package added.
- **An app's own updater expects the vendor's layout.** That app replaces its AppImage file in place. Unpacked, it says it cannot update. Claude Code's installer verifies the binary and then runs the binary's own install step, which places it under the person's home, and it updates itself from there. Codex placed from its tarball has no way to update itself.
- **Base can already mount an AppImage.** `fuse` is in the image as a dependency of `grub`, and the mount needs `fusermount` to be setuid.
- **The shell cannot read the person's home.** It runs as its own account ([ADR 0032](0032-fulcrum-serves-the-shell-and-the-persons-apps.md)), so today it does not list a launcher entry kept there. The launcher service runs as the person, and already answers the shell's request for the saved appearance.
- **Claude Code's licence does not let an OS pass it on**, as [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) records. A person who installs it themselves needs no agreement.

## The decision

- **CrowbarOS has two channels for software.** xbps installs what Void carries. A vendor app comes from its vendor's own release, downloaded on the person's machine when they install it. CrowbarOS hosts no vendor's files.
- **A recipe describes one vendor app.** It is a TOML file that names the origin its releases come from, which file to take, where the checksum is, what to start, and how the app is updated. CrowbarOS ships a few, owned by root, in `/usr/share/crowbaros/recipes/`. A person or the Agent writes one for any other app. Those live in `~/.config/crowbaros/recipes/` until the Agent's home exists, and then move there. A person's recipe wins over a shipped one of the same name, and the command says so.
- **`crowbar-install` is the one way to install a vendor app.** It is a program of its own, written in Rust, in this repository. It installs, lists, updates, and removes. The person runs it at a terminal, and it works with Lever stopped, at a console, and over SSH. Lever's tool for every harness and the Packages app call it later, so the Agent and the person install the same way. Asked for a name with no recipe, it says whether Void carries it.
- **It takes an AppImage, a tarball, or one bare binary.** An AppImage is mounted with FUSE and runs as shipped, at a fixed path with no version in its name. Base names `fuse` in its package list. A tarball is unpacked. A bare binary may be plain or compressed with zstd. A `.deb` is not taken.
- **A recipe may hand over to the vendor's own install step.** After the download is checked, the command runs the step the recipe names, and the vendor's program places itself where its updater expects. The recipe lists what that step creates, so removing the app can undo it.
- **Everything a vendor app installs lives in the person's home.** Its files go under `~/.local/share/crowbaros/apps/`. A tool with no window is linked into `~/.local/bin`. An app with a window gets a launcher entry in `~/.local/share/applications` and icons in `~/.local/share/icons`, taken from the app's own release where it carries them.
- **Installing a vendor app needs no root.** `crowbar-install` asks for no password and raises no ask, and nothing a vendor ships is installed or run as root.
- **The launcher service hands the shell the person's launcher entries and icons**, as it hands it the saved appearance. The shell keeps its own account and never reads the person's home. The shell's launcher draws the icon an entry names.
- **A recipe pins the origin, and the download is checked against the checksum that origin publishes.** For a release on GitHub that is GitHub's own digest of the file. Otherwise it is a file of checksums or a named field in a JSON manifest. At a first install the command shows the origin and the hash. A recipe has a place for a signature from the start. The first version checks no signature and says so at each install. PGP follows, then sigstore.
- **An app with its own updater updates itself.** The recipe says which apps do. `crowbar-install` updates the rest, and reads an app's version from the app.
- **Removing an app deletes its files, its entry, and its link.** The app's own settings and sign-ins stay unless the person asks for those to go too.
- **Installing a harness puts it on `PATH` and does no more.** Lever offers it for threads when its adapter exists.

## Considered Options

- **A signed xbps repository of our own, holding vendor apps as packages.** xbps would own every file, removal and updates would be its own, and Packages would list vendor apps with no further work. Rejected: it needs a build, a signing key, and hosting, with a rebuild at each vendor's release. We would pass on vendors' binaries, which Claude Code's licence does not allow. A person or the Agent could not add an app we had not packaged. CrowbarOS will need a repository for its own updates when it becomes installable, and this is looked at again then.
- **Flatpak.** A large catalog, with updates. Rejected for now: it brings a second runtime onto every machine, and the harnesses and the desktop app this began with are published by their vendors directly. It gets its own record when an app someone wants needs it.
- **Nix beside xbps.** It carries most vendor apps. Rejected: a second package system and its store on every machine.
- **The Agent works each install out with shell commands.** Nothing to build. Rejected: the person has no way to do it by hand, and no two installs are alike.
- **Unpacking an AppImage at install.** Base would not need FUSE, and every app would run the same way. Rejected: the app's own updater stops working.
- **A hash pinned for each version in the recipe**, as Base pins OpenCode. The strongest check. Rejected: every release of every app would wait on a change to its recipe.
- **A vendor app's files under `/opt`, owned by root.** Rejected: no app could update itself, and a vendor's files would be installed as root.
- **Launcher entries written as root, for every account.** The shell lists those today with no change. Rejected: each install of an app with a window would need the person's password, and the Agent could not install one until the root helper exists.
- **The shell runs as the person and reads the home itself.** Rejected: ADR 0032's reason stands. The user ID is what keeps an app off the shell's socket and its control channel, and it matters more now that the Agent and vendor apps run as the person.
- **One command over xbps and vendor apps.** One name for the person to learn. Not yet: an xbps install is an act as root, and the root helper that carries one out for the Agent is not built.

## Consequences

- A vendor app is a program we did not write, running as the person and changing on its maker's schedule. A vendor that changes how it publishes breaks its recipe until someone follows.
- The checksum proves the download is whole and came from the pinned origin. It does not prove the vendor's account was not taken over. Until signatures are checked, nothing does.
- An Agent in a thread with full access can write a recipe and install a vendor app, with no ask. It could already download and run any program as the person.
- A launcher entry in the person's home takes the place of a system entry of the same name, as on any desktop. A program running as the person can so change what the launcher shows.
- The launcher service gains a second thing it reads from the home for the shell. Each further thing the shell needs from there goes the same way.
- A recipe's install step runs a vendor's program at install, as the person.
- `crowbar-install` keeps no count of versions, because an app that updates itself would make it wrong.
- Base keeps `fusermount` setuid.
- Installed vendor apps do not follow the person to their other machines. Recipes will, once they are in the Agent's home. Installing across the fleet is not decided here.
