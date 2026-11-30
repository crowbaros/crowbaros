# crowbar-install takes a .deb from its vendor's apt repository

**Status:** proposed on November 30, 2026, by Jim Martin. It amends [ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md).

[ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md) let `crowbar-install` take an AppImage, a tarball, or one bare binary, and said that a `.deb` is not taken. Some apps a person wants are published for Linux only as a `.deb` or an `.rpm`. Google Chrome is one, and Void's repositories do not carry it.

These are the facts as seen on November 30, 2026:

- **Google publishes Chrome from an apt repository of its own.** Its index for each architecture, `dists/stable/main/binary-amd64/Packages` and the same for `arm64`, names the stable, beta, and canary packages, each with its version, its file, and the file's SHA-256. The repository's `InRelease` is signed with PGP.
- **Chrome runs on Base from its package's files alone.** On Base built from `main` at `7dff8351`, on real hardware with an RTX 5060, Chrome 158.0.8127.88's `opt/google/chrome`, unpacked from its `.deb` by hand into the person's home, found every library it links, printed its version, and opened a native Wayland window on Fulcrum. Nothing was run as root.
- **A package's scripts set up a system, not an app.** Chrome's `postinst` adds Google's apt source and key, makes `chrome-sandbox` setuid root, and registers Chrome with `update-alternatives`. Its `etc/cron.daily` job adds the apt source again. Without the setuid sandbox, Chrome sandboxes itself with user namespaces.
- **A package's icons may be outside the hicolor theme.** Chrome's are `opt/google/chrome/product_logo_<size>.png`, which its `postinst` installs into the theme.

## The decision

- **`crowbar-install` takes a `.deb` from its vendor's apt repository.** A recipe names the repository, its suite, its component, and the package, with `format = "deb"`. The release is the package's latest version in the index for the machine's Debian architecture, or the one the recipe pins.
- **The download is checked against the SHA-256 the repository's index gives.** As with ADR 0040's other sources, the index is fetched over `https` from the origin the recipe pins, and the repository's signature is not checked yet: each install says so.
- **A `.deb` comes only from an apt repository.** A vendor that publishes a `.deb` keeps an index beside it with its checksum, and a `.deb` from anywhere else would have none to check. A package from a plain address gets its own record when an app someone wants needs it.
- **Only the package's files are unpacked, into the app's folder.** Its `data.tar` is unpacked under the tarball's rules, with no setuid bit kept. Nothing the package puts in `etc/` is kept. None of its scripts run, and a `.deb`'s recipe names no install step. What the package says it depends on is not read.
- **A `.deb` may have a window.** Its recipe's `[desktop]` takes the launcher entry from the package's `usr/share/applications`, made to start the program `version` names in the app's folder, and its icons from the package's hicolor theme, or from the files the recipe names.
- **A `.deb` does not update itself.** Its recipe must set `updates_itself = false`. `crowbar-install --update` reads the index, compares the package's file, SHA-256, and full Debian version (including epoch and revision), installs newer versions and revisions, and leaves a newer installed version alone if the index serves an older one (to intentionally downgrade to an older pinned `origin.tag`, install the app directly).
- **CrowbarOS ships a recipe for Google Chrome**, from Google's stable channel, as it ships the other three. Chrome is downloaded from Google on the person's machine when they install it, as Claude Code is from Anthropic.

## Considered Options

- **Leave `.deb` out, as ADR 0040 did.** Rejected: Chrome, and the other apps published only that way, could not be installed by the way CrowbarOS says is the one way.
- **Build Chrome as an xbps package from void-packages' restricted template.** Void's own way. Rejected: a restricted package is built by each person, needs root to install, and does not follow Chrome's releases until someone rebuilds it.
- **Run the package's scripts.** The app would be set up as its vendor meant. Rejected: they run as root and set up a whole system, which ADR 0040 rules out for a vendor app.
- **A `.deb` from any address, checked by a file of checksums or a manifest.** Rejected for now: no vendor met so far publishes a `.deb` that way.
- **Check the repository's PGP signature now.** The strongest check apt itself makes. Left for later, as ADR 0040 leaves every signature: PGP is next for every source at once.

## Consequences

- A package that needs a library Base lacks installs and fails when it starts. The command does not read `Depends`, so it does not say which.
- An app whose package relies on its scripts, such as one that needs a setuid helper, a system service, or files in `/etc`, may not work as installed. Its recipe is for someone to write, and to test.
- Chrome runs without its setuid sandbox. Its user-namespace sandbox needs the kernel to let an unprivileged account make user namespaces, as Base's does.
- An app installed this way — including a web browser such as Google Chrome — stays at its installed version until someone runs `crowbar-install --update`. Because its vendor updater is not installed and CrowbarOS does not yet run updates on a schedule, security updates wait on that run.
- `crowbar-install` links liblzma to read `data.tar.xz`. backhand already built it in, for an AppImage compressed with xz.
