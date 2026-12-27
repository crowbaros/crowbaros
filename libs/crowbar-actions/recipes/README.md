# Vendor apps and recipes (`crowbar vendor-apps`)

`crowbar vendor-apps` installs a vendor app from its vendor's own release and
not from Void's packages. It also installs a website as an app
([below](#a-web-app)), and an app from Void's packages with the setup that makes
it ready to use ([below](#a-void-app)).
The engine lives in [`libs/crowbar-vendor-apps`](../../crowbar-vendor-apps/README.md),
and the actions' arguments, answers, and recipe model in
[`libs/crowbar-actions`](../README.md). They are exposed as OS
actions through `crowbar vendor-apps ...` (so Lever generates tools for it from
`crowbar describe` with no per-action code, and Software lists and installs
vendor apps beside Void's packages). `crowbar vendor-apps` is the one command
that installs a vendor app at a terminal or over SSH, for the person and the
Agent alike.

What a recipe does as the person runs as the person and puts nothing outside
the person's home. A recipe that CrowbarOS ships can have root put an app's files
in a folder under `/opt` ([below](#an-app-with-system-files)). When a recipe declares a `[root]` section (Void system
packages or explicit root commands), the root acts still needed go through
Base's root helper behind **one** Fulcrum ask. It comes once the release is
downloaded and checked and before anything is put in place, so on a `no`, as
after a download that fails, nothing runs and nothing changes. Void packages
already installed are left out, and where nothing is left there is no ask.

```sh
crowbar vendor-apps list                     # all known recipes, install state, and versions
crowbar vendor-apps show codex [--release]   # inspect a recipe, its origin, and any [root] acts, and look up its latest release
crowbar vendor-apps install claude-code      # carry out a recipe (runs what [root] still needs behind one ask)
crowbar vendor-apps update [codex]           # update installed apps that do not update themselves
crowbar vendor-apps check [codex]            # say which of them have a newer release, installing nothing
crowbar vendor-apps remove codex [--trash]   # remove the app, and with --trash move what it keeps to the Trash
crowbar vendor-apps save --json --input -    # validate and write a custom recipe to ~/.config/crowbaros/recipes/
crowbar vendor-apps add-website calendar.google.com   # install any website as an app
crowbar vendor-apps next tailscale --begin   # begin the step an install leaves to you, such as signing in, for the address it goes on at
crowbar vendor-apps discard localsend        # move a custom recipe of an app that is not installed to the Trash, with its icon
```

## What it does

- **Install.** It reads the recipe of that name, finds the release the
  recipe's origin names, and shows the origin, the release, the file it
  takes for this machine, and the checksum that file must have, a SHA-256,
  or a SHA-512 where that is what the origin publishes, before it
  downloads anything. It downloads to `apps/.download-<name>-<process id>`,
  checks the file, has root do what `[root]` still needs, and only then unpacks
  the file and puts the app in place. A file that does not match
  is refused and deleted, and nothing of it is left. So is a download larger
  than 8 GiB, or a tarball that unpacks to more than 16 GiB. A download that
  brings less than 64 KiB in a minute is given up, as is one not done in 24
  hours. The file of a run that was stopped goes when the next one takes the
  lock. With `--revision`, the SHA-256 of the recipe as it was read, an install
  is refused when the recipe has changed since. Each install says that no signature was checked: this version checks
  none. A recipe with an install step of the vendor's hands over to it once
  the file is checked ([below](#the-vendors-install-step)).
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
- **An app with a window.** An AppImage, or a Debian package or a tarball
  whose recipe has a `[desktop]`, gets a launcher entry in the home and icons
  when available. The shell lists the app through the launcher
  service's `launcher_entries` request (#459). When the installer adds,
  removes or restores an entry, it runs `update-desktop-database` in
  `~/.local/share/applications`. This includes a step that names the entry
  or its folder in `install.creates`.
  This keeps the links GTK apps can open through GIO in step with the
  entries there. The installer never edits `mimeapps.list` or changes
  the person's chosen defaults. For a file type with no chosen default,
  [Open With](../README.md#open-with) can fall back to the first app in
  the refreshed cache. For example, installing Zed can make it the app
  that opens `.rs` files. If the cache cannot be refreshed, the command
  says how to try again and the install or removal goes on. See
  [An AppImage](#an-appimage), [A Debian package](#a-debian-package) and
  [A tarball](#a-tarball).
- **List.** Every recipe, CrowbarOS's and the person's own, with the app's
  name, group and maker, whether it is installed, and for an installed app
  the version the app itself
  prints, from the command its recipe names: the first line with a version
  number in it, on its output or else on its errors, without a `Warning: `
  before it. An AppImage's is the
  `X-AppImage-Version` its launcher entry gives, read from the AppImage as it
  is now. For a DwarFS terminal the install record gives the release tag.
- **Update.** For each installed app that does not update itself, it reads
  the latest release and compares the version number in its tag with the one
  the app reports. Where they differ, the release is installed as above. An
  app that updates itself is left to, and the command says so. An app
  removed, or installed again, by another run while its release was looked
  up is left as it then is. An app that was running, and still runs the
  version before, is said to. A recipe of the person's own is used only as it
  was when the app was installed with it: once its file is another one, down to a
  comment, or takes the place of the shipped one, the app is left as it is and
  the command says so. The app is left too when the recipe is the same and its
  release has the file, or the file of its checksum, in another place than the one
  installed had: another host, another folder, or another name for the app's file.
  Only a name that holds the release's version may change, and only in its numbers:
  the version, and any other number in it, such as a build number. So
  `tool-1.6.4-4620` may become `tool-1.7.0-99`, and `tool1-1.6.4` may become
  `tool2-1.7.0`. The version is the dotted number in the release's tag, such as
  `1.6.4` in `v1.6.4-beta.2`. A tag with none, such as `r5`, tells no version, so no
  name may change. A place under the address the recipe names, or on a host that
  `origin.redirects` names, was named before and is used. Installing it again uses
  the recipe and the release as they are, with no removal first. The install record's
  `revision` is the SHA-256 of the recipe's text, and `taken_from` and `release` say
  where the files came from.
- **Check.** The same lookup and comparison as Update, for each installed
  app that does not update itself, with nothing downloaded beyond the
  release's metadata and published checksums and nothing installed. It says
  whether a newer release is available, the app is up to date, or the lookup
  failed, and names the app's own processes running now where a release is
  available. Base's [update check](../../../base/README.md#the-update-check)
  runs it every 6 hours, and an icon in the bar says when something waits.
- **Remove.** The app's folder and its links go, with what its vendor's
  install step made, and its launcher entry and icons. A recipe's
  `remove.before` runs first, as the person (after any `[[root.remove]]`
  acts), such as Codex's
  `codex app-server daemon stop`, which stops the background server Codex
  runs from its own copy of itself in `~/.codex`. A step that fails, or does
  not end within 30 seconds, is said, and the app is removed all the same.
  What the app keeps in the home of its own, such as `~/.codex/sessions`,
  `~/.claude.json` or `~/.t3/userdata`, stays. Then the
  command names each process still running whose program is in the app's
  folder or in a path `remove.keeps` lists, with `kill` and the process ids
  to stop them, and each of those paths with its size, what they can hold,
  from `remove.holds`, and one `rm -r` that deletes them, but for those another
  installed app uses too, which it says. When this app's recipe or another
  installed app's cannot be read, or a record names a path that no recipe may,
  nobody can say which of those paths are the app's alone. Then there is no
  `rm -r`, only a process that runs from the app's folder is named, and
  `kept_error` in `--json` gives the reason. Where such a path is itself a
  link, what it points at is not the app's, and nothing that runs from there is
  named. Nor is what runs from a path another installed app uses too. It stops
  and deletes none of them itself, and `--json` gives them as `still_running`,
  `kept` and `holds`. A folder `remove.work` lists
  stays too. Where it holds anything, the command says that the person's own
  work can be in it, and gives no command to delete it. `--json` gives it as
  `work`.
  With `--trash`, what the app keeps goes to the Trash once everything else is
  gone. See [Moving what an app keeps to the Trash](#moving-what-an-app-keeps-to-the-trash).
  The Void packages installed for the app go too, where
  [nothing else needs them](#packages-installed-for-an-app).
  So do the files an app writes for itself as it runs. T3 Code, when it
  first starts, registers itself for its `t3code:` links: it writes
  `~/.local/share/applications/com.t3tools.T3Code.desktop`, an entry with
  `NoDisplay=true` that no launcher lists, its icon in
  `~/.local/share/icons`, and `~/.config/mimeapps.list`. The command leaves
  those files in place. The shared cache still lists the entry T3 Code
  wrote for itself.
- **A name with no recipe.** It says so. For a package of a [Void app](#a-void-app)
  it names that app's recipe, as `telegram` for `telegram-desktop`. For any other
  name it says whether Void's repositories carry it, from `xbps-query -R <name>`,
  so the person uses xbps for what Void has.
- **Never as root.** Run as the system's root, it refuses: nothing a vendor
  ships runs as root. Only the [listed files](#an-app-with-system-files) of an app
  whose recipe CrowbarOS ships are root's, and the root helper puts them in place
  behind an ask. Root inside a user namespace of its
  own, as Base's build root runs the tests, is an ordinary account outside
  it, read from `/proc/self/uid_map`, and is not refused.

Only `https` is fetched, at every step of a redirect. The one exception is
the loopback address, `127.0.0.1`, `localhost`, or `[::1]`, over `http`, which
is how the tests serve a stand-in release.

A redirect stays on the host it came from, or leads to a host the recipe
names in `origin.redirects`. Any other is refused, and that host is never
asked. The rule holds at each step, for a release's metadata, its checksums
and its file alike. A recipe of the person's own is held to more, since they
decide by the places its page names: each file is asked for under the place named
for it alone, so a redirect to another folder of the same host is refused too. On a
site that is the folder the recipe puts the file in, for a repository the
repository, and for a file that a release or a manifest names elsewhere its very
address. The place ends at a `/`: `/app%2Fother` is not under `/app`. For a site
that moves its files on its own host, name that host in `origin.redirects`, and the
page says that the files may come from anywhere on it. An `https` address that
spells out its own port, `:443`, is on the same host as one that does not. With
`origin.github`, GitHub's own file hosts,
`release-assets.githubusercontent.com` and `objects.githubusercontent.com`,
need no entry. What comes from a named host still has to match the checksum
the release publishes.

## Recipes

A recipe is a TOML file named for the app, `<name>.toml`. A name is
lowercase letters, digits, `.`, `_`, and `-`. The command looks for it in
the person's `~/.config/crowbaros/recipes/` first, then in CrowbarOS's
`/usr/share/crowbaros/recipes/`, which root owns. A person's recipe takes
the place of a shipped one of the same name, and the command says so. A
recipe is a plain file, or a link to one, of up to 128 KiB. A key the command does not know, or one a recipe must have and lacks, is
refused, and the message names it.

The app's launcher entry has the recipe's name too, `<name>.desktop`, whatever
its maker calls it. Some programs look for their own entry by the maker's name:
a browser does to make itself the default, or to tell whether it is. So give the
recipe that name where a recipe can have it: `brave-browser`, not `brave`. A name
with a capital, such as `com.anthropic.Claude`, it cannot have.

[`recipes/codex.toml`](codex.toml) takes the
package Codex's own installer takes, from its release on GitHub, not the
bare program beside it: the program looks for what it needs, such as its
`rg` and its sandbox, around itself, and without them only `--version` and
`--no-daemon` work. The package unpacks at its root into the app's folder,
and `codex` is linked to its `bin/codex`:

```toml
description = "OpenAI's coding agent for the terminal"
format = "tarball"
updates_itself = false
version = ["codex", "--version"]

[app]
name = "Codex"
group = "develop"
maker = "OpenAI"
words = ["ai", "chatgpt", "programming"]
homepage = "https://github.com/openai/codex"

[origin]
github = "openai/codex"

[assets]
x86_64 = "codex-package-x86_64-unknown-linux-musl.tar.gz"
aarch64 = "codex-package-aarch64-unknown-linux-musl.tar.gz"

[checksum]
source = "github-digest"

[links]
codex = "bin/codex"

[remove]
before = ["codex", "app-server", "daemon", "stop"]
keeps = [".codex/config.toml", ".codex/auth.json", ".codex/sessions"]
work = [".codex/worktrees", ".codex/generated_images"]
holds = "settings, sign-in and past sessions"
```

The recipe itself names more of what Codex keeps in `~/.codex`. The examples
after this one leave out their `[app]` table and all of `[remove]` but
`before`. See [What people see](#what-people-see) and
[The person's own work](#the-persons-own-work).

[`recipes/claude-code.toml`](claude-code.toml) takes one program,
compressed with zstd, from Anthropic's own site, checks it against a field
of the manifest beside it, and hands over to the program's own install
step, which places it and from then on updates it:

```toml
description = "Anthropic's coding agent for the terminal"
format = "binary"
updates_itself = true
version = ["claude", "--version"]

[origin]
url = "https://downloads.claude.ai/claude-code-releases"
latest = "latest"

[assets]
x86_64 = "{version}/linux-x64/claude.zst"
aarch64 = "{version}/linux-arm64/claude.zst"
x86_64-musl = "{version}/linux-x64-musl/claude.zst"
aarch64-musl = "{version}/linux-arm64-musl/claude.zst"

[checksum]
source = "manifest"
file = "{version}/manifest.zst.json"

[checksum.field]
x86_64 = "platforms.linux-x64.checksum"
aarch64 = "platforms.linux-arm64.checksum"
x86_64-musl = "platforms.linux-x64-musl.checksum"
aarch64-musl = "platforms.linux-arm64-musl.checksum"

[install]
run = ["claude", "install", "{version}"]
creates = [".local/bin/claude", ".local/share/claude", ".local/state/claude", ".cache/claude"]

[signature]
pgp = "{version}/manifest.zst.json.sig"
```

**Base never bundles Claude Code.** Its licence does not let an OS pass it
on.
CrowbarOS ships only this recipe, and the recipe downloads Claude Code from
Anthropic, on the person's machine, when the person runs
`crowbar vendor-apps install claude-code`.

[`recipes/t3-code.toml`](t3-code.toml) takes an AppImage from a
release on GitHub and puts it in the launcher; see
[An AppImage](#an-appimage).
[`recipes/google-chrome.toml`](google-chrome.toml) takes a Debian
package from Google's apt repository; see
[A Debian package](#a-debian-package).
[`recipes/antigravity-cli.toml`](antigravity-cli.toml) takes the
Antigravity CLI, `agy`, from the tarball Google's release manifest names;
see [Release manifests](#release-manifests).

[`recipes/cursor.toml`](cursor.toml) takes the stable editor from Cursor's
apt repository on x86-64 and ARM64. Run `crowbar vendor-apps install cursor`,
then open a project with `cursor .`. The launcher uses the name in
`cursor.desktop`, which is **Grok Build** in Cursor 3.34.14.
Removing the editor leaves `~/.config/Cursor` and all of `~/.cursor` in place.

[`recipes/brave-browser.toml`](brave-browser.toml),
[`recipes/microsoft-edge.toml`](microsoft-edge.toml),
[`recipes/vscode.toml`](vscode.toml),
[`recipes/claude-desktop.toml`](claude-desktop.toml) and
[`recipes/chatgpt.toml`](chatgpt.toml) take a Debian package from their maker's
apt repository, for x86-64, and for ARM64 except Edge.
[`recipes/zen.toml`](zen.toml) and [`recipes/obsidian.toml`](obsidian.toml)
take an AppImage from their maker's release on GitHub, for both. See
[Browsers, editors and assistants](#browsers-editors-and-assistants).

[`recipes/spotify.toml`](spotify.toml) and [`recipes/slack.toml`](slack.toml)
take a Debian package for x86-64, the only architecture either vendor's
index lists; see [Spotify and Slack](#spotify-and-slack).
[`recipes/zed.toml`](zed.toml) and [`recipes/ollama.toml`](ollama.toml) take
a tarball for x86-64 and ARM64; see [A tarball](#a-tarball).

Every key of a download's recipe. [A web app's](#a-web-app) and
[a Void app's](#a-void-app) are others:

| Key | Must have | What it says |
| --- | --- | --- |
| `description` | yes | One line that says what the app is, without its name: `Google's web browser`. 1 to 80 characters. |
| `[app]` | shipped: yes, your own: no | What people see of the app: `name`, `group`, `maker`, `about`, `notes`, `words`, `homepage` and `plate`. See [What people see](#what-people-see). |
| `format` | yes | `tarball`: a tar archive compressed with gzip, or with zstd where the file's name ends in `.zst`, unpacked into the app's folder. `appimage`: an AppImage, kept whole at a fixed path and mounted with FUSE. `binary`: one program, plain or compressed with zstd, kept in the app's folder under the file's name without `.zst`: `claude.zst` becomes `claude`. A file whose name ends in `.zst` is decompressed by the command itself. `deb`: a Debian package from an apt repository, whose files, and none of its scripts, are unpacked into the app's folder. |
| `updates_itself` | yes | `true` when the app keeps itself up to date, so `update` leaves it. |
| `version` | but for an AppImage | The command that prints the app's version, as a list. Its first word is one of the programs in `links`, or a program the install step makes in `~/.local/bin`. In a recipe of the person's own exactly one of `--version`, `-V`, `-v`, `-version` and `version` follows it. An AppImage's recipe names none. Its launcher entry or the recorded release tag gives its version. |
| `version_env` | no | Environment variables for that command, as a table, for an app that would otherwise report something other than the program installed: `{ OLLAMA_HOST = "127.0.0.1:1" }`. At most 16, each name up to 64 bytes and each value up to 1024. |
| `origin.github` | one of these four | The GitHub repository the releases come from, `owner/name`. |
| `origin.url` | | A vendor's own site, for an app not released on GitHub. The release's files are paths under it. It is written as its server is asked for it, up to 300 characters, with no `%`, no `.` or `..` part and no port that its scheme has anyway, and so are the other addresses here and the paths under them. Neither it nor `origin.apt`, `origin.manifests` or `origin.api` may be on `github.com` or `githubusercontent.com`, where a file under a project's name can be from anybody's fork. |
| `origin.latest` | with `origin.url` | The file on the site, a path under `origin.url`, that holds the latest version and nothing else. What it holds must be a version, `2.1.30` or `2.1.30-beta.1`; anything else, such as a page from a site that is down, is refused. |
| `origin.apt` | | A vendor's apt repository, for a Debian package, and only for one. |
| `origin.manifests` | | A vendor's folder of release manifests, one JSON file for each machine, which `assets` names. See [Release manifests](#release-manifests). |
| `origin.suite`, `origin.component`, `origin.package` | with `origin.apt` | The repository's suite, such as `stable`, its component, such as `main`, and the package to take from it. |
| `origin.packages` | in place of `origin.package`, only with `[system]` | The packages to take, for an app that comes in several. |
| `origin.tag` | no | One release, by its tag, in place of the latest. On a vendor's site, its version. In an apt repository, the package's version without its epoch or Debian revision. Not for release manifests, which name only the latest. |
| `origin.redirects` | no | The other hosts the origin may redirect to, as a list, each spelled out as `host` or `host:port`, with no wildcard. A redirect to any other host is refused. In a recipe of the person's own, its own host is named here too where a redirect leaves the folder. |
| `origin.api` | no | Where GitHub's API answers. Only the tests name another. A recipe that does is shown as coming from there, not from GitHub. |
| `assets.<machine>` | at least one | The file to take from the release, for `x86_64` or `aarch64`, or for either with musl's libc, `x86_64-musl` or `aarch64-musl`. A machine with musl takes the `-musl` file where the recipe names one, and its architecture's otherwise. On a vendor's site it is a path under `origin.url`. In an apt repository it is the machine's Debian architecture, such as `amd64`, and the index names the file. For release manifests it is the machine's manifest, a path under `origin.manifests`, and the manifest names the file. |
| `checksum.source` | yes | `github-digest`: GitHub's own SHA-256 of the file, which its API gives with each release file. `sums`: a file of checksums in the same release, `<sha256>  <file>` a line, named by `checksum.file`. `manifest`: the field `checksum.field` of the JSON manifest `checksum.file` in the same release. `apt`: the SHA-256 the apt repository's index gives the package, for a package from `origin.apt`, and only for one. `manifests`: the SHA-512, or the SHA-256, the machine's release manifest gives the file, for a file from `origin.manifests`, and only for one. |
| `checksum.field` | for `manifest` | Where the SHA-256 is in the manifest, as keys joined by `.`: one for every machine, or a table with one for each machine `assets` names. |
| `links.<program>` | without `[install]`, but for an AppImage | A program to link into `~/.local/bin`, and the file in the app's folder it points at. `{arch}` stands for the architecture. An AppImage's recipe links none: it starts from its launcher entry. `~/.local/bin` comes first in `PATH`, so a recipe of the person's own may take no name here, or in `install.creates`, that a program in `/usr/bin` or `/usr/local/bin` has when it is installed, and never one that people give a password to, such as `sudo` or `ssh`. Nor may it have a launcher entry under the name of one the system has, whether the app's own, a website's, or one named in `install.creates`. |
| `[install]` | no, and never for a `.deb` | The vendor's own install step, run after the download is checked: `run`, the program in the app's folder and its arguments, and `creates`, what the step makes, as paths from the home, so removing the app undoes it. Each path is under `.local` or `.cache`, and none is a folder other apps share, such as `.local/bin` or `.cache` itself. An AppImage's recipe names none. |
| `[desktop]` | no | For a DwarFS terminal AppImage, `desktop.terminal` gives the display name. For other apps the release supplies the launcher entry. An AppImage recipe can supply a square PNG with `desktop.icon_file`. `desktop.entry`: the launcher entry to take, at an AppImage's top or in a package's `usr/share/applications`, such as `t3code.desktop`, which it needs only when there is more than one. For a `.deb` that keeps its entry elsewhere, and always for a tarball, its path in the app's folder: `usr/share/spotify/spotify.desktop`. `desktop.icons`: for a tarball, or a `.deb` whose icons are not in the hicolor theme, where each size is in the app's folder, with `{size}` for the edge: `opt/google/chrome/product_logo_{size}.png`. `desktop.app_id`: the Wayland application ID of the app's windows, written as the entry's `StartupWMClass`, for an app whose own entry does not name it or names another, at most 255 characters. |
| `[start]` | no, and only for an AppImage or a `.deb` with `[desktop]` | A program Base ships in `/usr/local/lib/crowbaros/start` that starts the app. `start.with` gives its name there. The app's folder gets a script, `crowbar-start`, which gives that program the path of the kept AppImage or the program `version` names, then the arguments. On a Base without it, the script starts the app's own program, and refuses the actions below and any start by a thread, whose windows would open in the person's app. The launcher entry and any link to the program run the script. `[[start.actions]]` adds actions to the launcher entry, each with an `id`, the `name` the launcher shows and the one `argument` it passes, such as `--sign-in`. |
| `[remove]` | no | What removing the app does besides deleting what was installed. `remove.before`: a command run as the person before the app's files are removed, and after any `[[root.remove]]` acts, its first word one of the programs in `links` or one `install.creates` makes in `.local/bin`. `remove.keeps`: what the app keeps of its own, as paths from the home, each a dot folder or file of the home or a path under one, written as `install.creates` is, never a folder other apps share, and never one that holds the person's keys or shell settings, such as `.ssh`, `.gnupg`, `.local/share/keyrings`, or `.bashrc`. Removing the app leaves them and says how large each is and how to delete it. `remove.work`: where the person's own work can be, written the same way. See [below](#the-persons-own-work). `remove.holds`: one line of up to 180 characters that names all of the person's that is in them, such as `settings, sign-in and unsent messages`. See [below](#what-of-the-persons-is-in-keeps). Removing the app says it before how to delete them. It is only for a recipe with `keeps`, and a shipped recipe with `keeps` has it. |
| `[root]` | no | Void packages the app needs and, in a shipped recipe, commands to run as root. See [below](#optional-root-section-behind-one-ask). |
| `[system]` | shipped: no, your own: never | The app's files that root puts in a folder under `/opt`. See [below](#an-app-with-system-files). |
| `[signature]` | no | The place for a signature the release carries. It is read, and not checked yet: the install says so. |

`{version}` stands for the release's version, its tag on GitHub, in the
paths under a vendor's site, in `checksum.file`, and in `install.run`.
In asset names, `{version-no-v}` drops one leading `v` from the tag.
A tag is up to 128 plain letters, digits and `._+-/@`. A release whose tag is
anything else is refused, since the tag is shown to the person. `origin.tag` may
not have a `/`.

### What people see

`description` and the `[app]` table are for people. They are plain text on one
line, with no space at either end and no character that is drawn as nothing or
as another space. `app.about` alone may have several lines.

Every script is taken, with its accents and its emoji. The characters refused
include the ones that only change how a neighbour is drawn: the variation
selector after an emoji, U+FE0F, and the joiners U+200C and U+200D. Two names
that differ by one of those look the same. Write such a name without it.

| Key | Must have | What it says |
| --- | --- | --- |
| `app.name` | in `[app]` | The app's name as people know it, up to 40 characters: `Google Chrome`. With no `[app]`, the name is the recipe's file name, each word capitalised: `my-tool` is **My Tool**. |
| `app.group` | shipped | `browsers`, `chat`, `work`, `develop`, `create` or `services`. |
| `app.maker` | shipped, for a download. No other has one | Who publishes the release, up to 40 characters: `Google`. For Ghostty it is `pkgforge`, which builds the package. |
| `app.about` | no | More than the description says, up to 600 characters, with no space or blank line at either end. A blank line starts a paragraph. A single line break reads as a space. |
| `app.notes` | no | What to know before installing it, such as what does not work: up to 3 lines of up to 160 characters. |
| `app.words` | no | Up to 12 lowercase words that find the app besides its name, each 2 to 24 characters. |
| `app.homepage` | no | The app's own page, an `https` address. |
| `app.thread` | never by hand | The thread that saved the recipe. `vendor-apps save` writes it for a thread's call, in place of any the recipe named, and takes it out for the person's. Software leads back to the thread with it. It is no proof of who wrote the file. |
| `app.plate` | no | `true` when the icon is a dark mark that a dark theme would hide, so it is shown on a light plate. |

**The icon is a file, not a key**: `<name>.svg`, or else `<name>.png`, beside the
recipe. An SVG is at most 256 KiB, and a PNG at most 1 MiB and 1024 pixels on a side.
A link is not followed. A [Void app](#a-void-app) with neither has the icon that Base
has of its first package. In Software, an installed app shows the icon its launcher
entry names, and this one stands in while that loads or where it can't be drawn. Where
the recipe is the person's own, this one comes first and the entry's stands in. Each
shipped icon has its source and licence in [`ICONS.md`](ICONS.md), and so does each
shipped app that has none.

### The person's own work

**`remove.keeps` names only what the app keeps of its own, and never a folder
where the person's work can be.** Once the app is removed, the person is told
how to delete those paths, and what runs from them is listed as the app's own.

The person's work is what they, or an agent working for them, made with the
app: a git worktree, a project, a picture. Many coding agents keep worktrees in
the same folder as their settings. Name such a folder in `remove.work`, and in
`remove.keeps` name the app's own paths beside it, not the folder around both.
Removing the app then says that the work stays, and so does `show` of an app that is
installed, for each folder with something in it. A recipe where a path of
`keeps` is, holds, or is in a path of `work` is refused.

Where an app cannot do without some of its own files beside the person's work, name
the whole folder in `work`. LibreOffice does not know its folder again without its
settings. At its next start it would then write its own first files over the person's
macros and AutoText.

While the app has a recipe that can be read, that recipe says what `keeps`,
`work` and `holds` are, also for an app installed before it changed. One of the
person's own does so only while it is the one the app was installed with. Once it
is another, the record says all of `[remove]` until the app is installed again. A recipe
that names nothing says that the app keeps nothing, so nothing of it is offered
for deletion, while the step before removal that the install's record has still
runs. Otherwise the record says what the app keeps only where there is no recipe. A recipe
that is there and cannot be read may say otherwise than the record, so then
nothing of the app goes to the Trash, no command to delete it is given and
no Void package goes. Removing the app without `--trash` still works, from the
record. The same holds while another app that was cut short in an install cannot
be put back: what it keeps is not known.

| Recipe | `remove.work` | What is there |
| --- | --- | --- |
| `antigravity-cli` | `~/.gemini/antigravity-cli/brain`, `~/.gemini/antigravity-cli/scratch` | The plans, notes and pictures made in each conversation, and what older versions made when started outside a folder the person trusts |
| `blender` | `~/.config/blender` | The startup scene, templates, scripts and add-ons beside the settings for each version |
| `chatgpt` | `~/.codex/worktrees`, `~/.codex/generated_images`, `~/.codex/visualizations`, `~/.codex-workspaces`, `~/.config/Codex/artifact-sessions` | Git worktrees, images and charts it made, and the documents its agent has open |
| `claude-code` | `~/.claude/worktrees` | Git worktrees, when the home is itself a repository |
| `claude-desktop` | In `~/.config/Claude`: `scratch-workspaces`, `local-agent-mode-sessions`, `cowork-user-files`, `cowork-managed`, `saved-changes`, `glacier` | Folders of sessions with no project, what longer tasks made, and changes to a project it holds back |
| `codex` | `~/.codex/worktrees`, `~/.codex/generated_images` | Git worktrees from `codex --worktree`, and images Codex drew |
| `cursor` | `~/.cursor/worktrees`, `~/.cursor/projects` | Git worktrees of its agents, and the canvases they made, in a folder for each workspace beside records of its chats |
| `gimp` | In `~/.config/GIMP/3.2`: `backups`, and each folder for what is drawn, saved or added, such as `brushes`, `filters`, `palettes`, `scripts`, `plug-ins` and `extensions` | Pictures that were open when it crashed, and the person's own brushes, presets, scripts and extensions. The folder has GIMP's version in its name, so a new one needs a new recipe |
| `kdenlive` | In `~/.local/share/kdenlive`: `library`, `titles`, `.backup`, `luts`, `lumas` | Clips and sequences put in its Library, title templates, a copy of each project with its subtitles, and the color tables and wipes that projects use from where they are |
| `libreoffice` | `~/.config/libreoffice/4/user` | Backup copies of documents, templates, macros, AutoText, dictionaries, databases and gallery pictures, beside its settings |
| `t3-code` | `~/.t3/worktrees`, `~/.t3/scratch`, `~/.t3/projects` | Git worktrees, the folders of threads with no project, and projects made in the app |
| `vscode` | `~/.copilot/chats` | A folder for each agent chat with no project |

Look in `~/.cache` as well as beside the settings. A browser built on Chromium
keeps its cache there, under the name its profile has in `~/.config`. Name only
the app's own folder: `~/.cache/typescript` and `~/.cache/Microsoft/DeveloperTools`
belong to every program that uses them. The
[record of the cache folders](../../../docs/development/catalog-caches-2026-12-26.md)
says which apps were checked and how.

An app may have a new folder in its next version, so list what is known to be
the app's and leave out what is not known. A path left out stays, and nothing
is said of it.

### What of the person's is in `keeps`

Some of what a person made, chose or would miss cannot be parted from the app's own
files: text an editor holds that was never saved to a file, or the notes and mail in a
browser's profile. Some of it is more the app's than theirs alone, such as the skills
written for an agent, or a key put in its settings. `remove.holds` names all of it:
people see that line before they choose the Trash.

Look into each path of `keeps`, and into each folder below it, in the program's source or
its package. What is there is one of two:

- The app's own: caches, logs, state, and what it can get again by itself. Say nothing
  of it.
- Something of the person's. Name it in a word they know. One word may cover several
  paths, such as "what you wrote for it", but only where it is true of each. Keys and
  sign-ins count too.

A shipped recipe also says this of each path in
[`kept_paths.toml`](../tests/kept_paths.toml): the words of `holds` that name what is
there, or `the app's own`. A test compares the two, so a path that nobody looked into
fails it.

### Moving what an app keeps to the Trash

`vendor-apps remove --trash` takes exactly the paths of `remove.keeps` that pass
the recipe's check, and none that is, holds or is in a path of `remove.work` or
one that another installed app uses.
It goes by these rules:

- It is refused while a process of the person's has its program in the app's
  folder or in one of those paths, or a file open there: "Close Google Chrome
  first, so nothing writes to its folder." It looks before any ask, and again
  before anything in the home goes. An app with a `remove.before` step is looked
  at only after that step, which may be what stops it.
- Another app uses what its recipe or its install record names in
  `remove.keeps` or `remove.work`, and what its install step made. A path both
  use stays, and the command names the other app. `show` lists such apps for each
  path, as `used_by`.
- What cannot be read is not taken to be empty. The removal is refused, before
  any ask, when the app's own recipe or another installed app's recipe or record
  cannot be read, or when a record names a path that no recipe may. The message
  names the file. `show` gives the same reason as `trash_error`.
- A folder on the way to a path that is a symbolic link refuses the whole
  removal before it begins. So does a Trash that is a link, that is no folder,
  or that is, holds or is in one of the paths, wherever `XDG_DATA_HOME` puts it.
  No recipe may name the Trash. A path that is a link itself goes as a link, and
  what it points at stays.
- The paths go last, all or none. Where one cannot be moved, those moved before
  it come back, the app is gone, and the command says that its settings and data
  are where they were.

### The vendor's install step

Some vendors' programs place themselves where their own updater expects.
After the download is checked, the command runs the program `install.run`
names, from the app's staging folder, as the person, with no input, and
shows what it prints. Before anything is downloaded, it shows the step and
what the step makes.

- The step runs without `XDG_DATA_HOME`, `XDG_CONFIG_HOME`,
  `XDG_CACHE_HOME`, and `XDG_STATE_HOME`, so that it makes its files under
  the home, where the recipe lists them. A program that reads those
  variables would put its files elsewhere.
- What `creates` lists must not be there before the step runs: a
  `~/.local/bin/claude` from an install by other means is left as it is,
  and the install is refused. What the step of an install before made, as
  the app's record lists it, is the app's own.
- The step must end, within ten minutes, with success, and must make the
  program `version` names in `~/.local/bin` where the recipe does not link
  it. That program must then report the release just checked: a step can
  end well and install nothing, as one with its updates turned off does.
  Otherwise the app is not installed, and the paths `creates` lists are
  put back as they were: each is taken into the install's journal, and
  what an install before had there set aside, before the step runs, so
  even what the step overwrote comes back. What it made that `creates`
  does not list, such as the app's settings, stays.
- The step runs in a process group of its own. At its time limit, or when
  the command is stopped with Ctrl-C, a hang-up, or `SIGTERM`, the step
  and every process it started are stopped. The step dies with
  the command however that ends, even by `SIGKILL`. Every process it
  starts carries `CROWBAR_INSTALL_STEP`, set to the install's journal id,
  and the journal also keeps its process group and when its leader
  started; the next run stops any such process still running before it
  puts back what the step made. So does this run, when the step fails, runs
  out of time, or ends well before a check after it fails: whatever the step
  left running, even in a session of its own, is stopped first. A process
  that will not stop within ten seconds, the step itself at its time limit
  too, is named, nothing is put back yet, and the journal is kept for the
  next run: the command never waits on it without end. A hang-up, Ctrl-C, or
  `SIGTERM` that the command was started to ignore, as `nohup` makes a
  hang-up, stays ignored while the step runs.
- A run that is stopped while its step runs, or after it and before the
  record, is put right by the next run, from the journal: what the step
  made goes, and what was there before comes back.
- Each path in `creates` is written one way: parts joined by single `/`,
  none `.` or `..`, and no `/` at either end, so `.local//bin` or
  `.cache/.` cannot stand for a folder other apps share. The same rule is
  kept when a record's paths are removed, so a record changed by hand
  cannot reach further, and no folder on the way that is a symbolic link is
  followed.
- Installed again with a recipe that no longer lists a path, the command
  removes what the step of the install before made there.
- A program compressed with zstd that decompresses to more than 16 GiB is
  refused, and nothing of it is kept.
- A bare program its step has placed is not kept twice: the app's folder
  holds only the record, as the vendor's own installer deletes its
  download.
- Claude Code's step is given the version, so it installs the program that
  was checked and fetches no other.

### What this version installs

This version installs a tarball, a bare binary, or an AppImage, from a
release on GitHub or on a vendor's own site, checked against GitHub's
digest, a file of checksums, or a field of a JSON manifest, or from a
vendor's release manifests, checked against the SHA-512 or SHA-256 the
manifest gives, and hands over to a vendor's install step. It installs a Debian package from a vendor's
apt repository, checked against the repository's index. A recipe that asks for a launcher entry for a
bare binary is refused as not supported yet. A signature it
names is not checked, and the install says so. A shipped recipe exists only
for what this version installs.

## A web app

A web app is a website that opens in a window of its own. Its recipe has a
`description`, an `[app]` table and its address, and no other key:

```toml
description = "Voice, video and text communities"

[app]
name = "Discord"
group = "chat"
notes = ["Apps can't share your screen on CrowbarOS yet, so you can't share it in a call."]
words = ["voice", "communities", "servers", "gaming"]
homepage = "https://discord.com/"

[web]
address = "https://discord.com/app"
```

- **The address** starts with `https://` and is ASCII, at most 1,024 bytes,
  written as a browser writes it. It holds no space, control character or any of
  `` " ` $ \ < > | ^ { } ``, no user name and no `%` that begins no percent code.
  So nothing in it but `%` needs an escape in a launcher entry. One that a browser
  would change, such as `https://example.org` with no `/` after it, is refused,
  and the refusal gives it as the browser writes it. `app.homepage` keeps the same
  rule.
- **Installing it** writes `~/.local/share/applications/<name>.desktop` and one
  icon, and the record that lets it be removed. The entry runs
  `crowbar web-app "<address>"`, which opens the default browser when that is
  built on Chromium, and else Chromium. That is decided each time it opens.
- **The icon** of a recipe that CrowbarOS ships is the one its website has
  ([how](#what-is-read-from-a-website)). The file beside the recipe, which shows the
  app until then, stands in where the website cannot be read or gives none. The file
  beside a recipe of the person's own comes first, and the website is read only where
  there is none. A file with `app.plate` is put on its light plate, since the launcher
  and the dock have none.
- **Updates.** There is nothing to update. `update` and `check` pass it over, and
  say so of one they are given by name.
- **Removing it** takes the entry, the icon and the record, and a recipe of the
  person's own with its icon, which holds nothing else. The browser keeps the
  site's data and sign-in, and the command says so.
- **A recipe that changes** changes nothing that is installed. The app is shown
  at the address it opens until it is installed again. Where a download's recipe
  becomes a website's, or the other way round, the app is shown and removed as
  what is installed, and its recipe stays.

### Adding any website

`vendor-apps add-website <address>` does the same for a website with no recipe.
What the person types is made into an address as a browser would make it:
`https://` is added, an international host is written in ASCII, and what an
address cannot hold is percent-encoded. `http://` is refused.

The recipe is saved among the person's own, named for the host:
`website-calendar.google.com`, and `website-calendar.google.com-2` for a second
page there. Where any file that an app of that name would write or remove is there
already, or the system has a launcher entry of that name, the next number is taken. A person's launcher entry takes the place of
the system's of the same name, and `website-` keeps an address such as
`https://chromium/` from taking the place of an installed app. The description is `Website at calendar.google.com`,
since the name can be the site's own words. A host too long for it loses its
beginning, never its end, which says whose it is.
The recipe is written with the app's files, once nothing can stop the install, so
a failure, or a stop partway, leaves none.

Two addresses with the same host and path are one website, whatever their query
or fragment: a browser gives their windows the same app ID, so the dock could not
tell them apart. The second is refused, and the refusal names the app that has it.

### What is read from a website

With `--name` and `--icon`, nothing. Software reads the page for its form, and what
the form showed is added without reading it again. Otherwise its page, once:

- **Where from.** `https` alone, at most 5 redirects, no cookie kept, no script
  run. Each request goes only to a host whose every address is on the public
  internet. One on a private network, on this machine or in the same IPv6 network
  as this machine is not read. Its app takes its name from the address.
- **What.** Only an answer whose type is HTML is read as a page.
- **How much.** 512 KiB of the page, 256 KiB of its manifest, 1 MiB for each icon
  and at most 6 icons, within 45 seconds.
- **The name** is the first of these with 1 to 40 characters and none that is
  drawn as nothing: the manifest's `short_name` and `name`, `application-name`,
  `apple-mobile-web-app-title`, `og:site_name` and the shortest part of the title.
  Else it comes from the host: `calendar.google.com` is Google Calendar.
- **The icon** is the largest one the manifest or the page names, one made to be
  cut to a shape last, then `/favicon.ico`. A PNG or an ICO is told by its bytes,
  and nothing else is drawn. A site's SVG is passed over, since one of a hundred
  bytes can take minutes to draw, and only drawing it would tell. A site that has
  one nearly always has a PNG or an ICO too. With none that can be
  used, the entry names `applications-internet`, and CrowbarOS draws its symbol
  for a website. What is kept is a PNG drawn here, 256 pixels a side.
- **An icon given with `--icon`**, or beside a recipe, may be an SVG. Its drawing
  has no limit of time, so give none that you do not trust. One that breaks the
  drawing is refused.
- **A page that is not its own.** A website often leads to a sign-in page, or to
  another owner's site. Nothing is taken from such a page. A page is its own when
  it is on the same host, or one of the two hosts is below the other, as
  `www.example.org` is below `example.org`. Two hosts below a third can have two
  owners, as those below `github.io` have.

## A Void app

Many well-known apps are in Void's packages, and the catalog takes them from there
where Void keeps them current. Some are not ready to use once XBPS has installed
them: Tailscale's service is off, and nobody is signed in. The recipe of a Void app
names its packages and what else has to be done, and one yes covers it all:

```toml
description = "Reach your own machines from anywhere"

[app]
name = "Tailscale"
group = "services"
plate = true

[void]
packages = ["tailscale"]
services = ["tailscaled"]
stays = "This machine's sign-in and your permission to manage Tailscale stay, in /var/lib/tailscale."

[[void.setup]]
argv = ["/usr/bin/tailscale", "set", "--operator={person}"]

[next]
label = "Sign in"
says = "One step left. Sign in to add this machine to your network."
done = ["tailscale", "status"]
done_says = ["Tailscale is stopped.", "Machine is not yet approved by tailnet admin."]
run = ["tailscale", "up"]
link = "https://login.tailscale.com/"
```

| Key | Must have | What it says |
| --- | --- | --- |
| `void.packages` | yes | 1 to 16 Void packages. The first is the app itself: the app is installed when that one is. None is a package with no file of its own, which only needs others, such as Void's `docker`: whether a package is there is told by the list XBPS keeps of its files. |
| `void.entry` | no | The ID of the launcher entry its packages bring, such as `firefox.desktop`. Left out for a tool or a service with no window. |
| `void.services` | no | Up to 4 runit services from `/etc/sv` to turn on, none that [Base keeps up](../../../base/helpers/README.md#the-services-base-keeps-up). |
| `void.stays` | no | One sentence, up to 120 characters: what a removal leaves on the machine outside the home. `show` and the removal's answer give it. |
| `[[void.setup]]` | no | Up to 4 root commands, `argv` and `cwd` as in [`[[root.install]]`](#optional-root-section-behind-one-ask), run once the services are on. Running one again must do no harm. `{person}` stands for the person's login name. |
| `[[void.undo]]` | no | The same, run first when the app is removed. A command that fails stops the removal, so name only one that works whatever state the app is in. |
| `[remove]` | no | `keeps`, `holds` and `work`, as for a download. |

**Installing it** sends one list of acts to the root helper: `software install` of
the packages that are missing, `services enable` of each service that is off, and
the setup commands. What is done already is left out, so installing it again does
the rest of a setup that stopped partway, and asks for nothing when nothing is
left. An app that someone installed by hand, or whose service was turned off or does
not run, counts as installed with its setup unfinished: `list` and `show` say
`setup_unfinished` and `setup.unfinished`. Whether a service runs is read from
[Base's report](../README.md#services), once that is newer than the last setup. Where XBPS does not know a package, the
install ends before the ask. It also does while the system waits to go back to a
snapshot, [which would undo it](../../../base/helpers/README.md), even where only the
setup commands are left.

**Removing it** sends one list too: the commands of `void.undo` where the setup
commands ran, `services disable`, and `software remove`. A service goes off when
installing this app turned it on and no other installed Void app names it, or when it
goes with one of the packages. One that stays on because another app names it is then
that app's to turn off, when it goes. The app's own package goes, those of the others that
need it, and those [installed for it](#packages-installed-for-an-app). So LibreOffice goes
whole where someone had its Writer before. What was there before and does not need the app's
own package stays. When a package that is not the recipe's needs one that has to go, when
another app does, or when one is part of CrowbarOS, the removal is refused before any
ask, and `setup.needed_by` in `show` says why. Who else needs a package or a service is
read from the recipes CrowbarOS ships, whatever the person has under the same name.
Where one of those cannot be read and may be a Void app's, nothing is removed.
When the removal fails partway, the error says that the app is still installed, and
which of its services are off by then.
`apps/.set-up.json` keeps what an
install did, by app:

```json
{"tailscale": {"services": ["tailscaled"], "commands_ran": true}}
```

It is written as the root helper begins and settled when it ends, as
`.packages.json` is. In between, and after a setup that failed, it also says
`unfinished`, and an install then sends the setup commands again, and `services enable`
of each service that is not known to run. Where it cannot be read, the setup commands count as not run and
a service that does not go with a package stays on.

**It updates with the system.** `update` and `check` pass a Void app over, and say so
of one they are given by name.

**A recipe of the person's own under the same name** changes nothing that is installed.
The Void app is shown and removed as what it is, and that recipe can be installed once it
is gone, or discarded before. In the same way an app that was downloaded stays a download
when its recipe becomes a Void app's. What a Void app is comes from CrowbarOS's recipe
alone: where CrowbarOS has none of the name any more, what is left are packages like any
others.

**What runs of it** is each process whose program is in one of its packages. While one
runs, what the app keeps in the home does not go to the Trash. A removal names what
still runs of the packages that went, and nothing of those that stay.

### The apps from Void

[Firefox](firefox.toml), [Vivaldi](vivaldi.toml), [Signal](signal.toml),
[Telegram](telegram.toml), [GIMP](gimp.toml), [Kdenlive](kdenlive.toml) and
[Syncthing](syncthing.toml) are one package each, with nothing to set up. A recipe
names the packages that are the app, and leaves what they need to XBPS.

- **[Blender](blender.toml)** uses Void's package and launcher entry.
  Its `blender %f` runs [Base's wrapper](../../../base/desktop/blender-wrapper)
  for both app starts and files opened with the default app. It gives Blender
  `ORIGINAL_XDG_CURRENT_DESKTOP=CrowbarOS` so Fulcrum draws the frame.
  Blender 5.0 otherwise sees GNOME in `XDG_CURRENT_DESKTOP` and draws too
  early on Wayland. Void ships the source of the Cycles kernels for graphics
  cards without the compiled kernels. The app's page says that rendering on
  a graphics card requires extra tools.
- **LibreOffice** is a package for each of its programs. Void's `libreoffice` package
  has no file and only needs the others. The [recipe](libreoffice.toml) names them
  instead. `libreoffice-gnome` is what draws its windows on Wayland. The three
  fonts are as wide as those of Word and Excel, so that a document keeps its pages.
  Whoever has Void's `libreoffice`, or a part the recipe leaves out, such as
  `libreoffice-xtensions` or a language's `libreoffice-i18n` package, removes that
  first: the refusal names it.
  The Liberation fonts stay after a removal: Base's `foot` needs a font of their kind,
  and XBPS then counts it as needing each one there is.
- **Docker**'s `docker` package has no file either, so the [recipe](docker.toml) names
  the engine, `moby`, the command, and `tini`, which `docker run --init` starts.
  Someone who installed `docker` by hand has the app too, and can remove it once that
  package is removed. Installing it adds nobody to the `docker` group.
  Whoever is in it can do anything on the machine without being asked, so that stays
  the person's own step. `~/.docker` can hold their keys, so the recipe does not
  name it.
- **Syncthing** has no service in Void, so it does not start with the machine. Its entry
  starts it with no window, and a second entry, Syncthing Web UI, opens its page in the
  browser.
- **Telegram** also trails its maker's version. Its maker's release for
  Linux is a `.tar.xz` alone, which [a tarball](#a-tarball) of a recipe cannot be.
- **Tailscale** has no `[[void.undo]]`. By its source, once someone has signed in, the
  person's permission to manage it stays in `/var/lib/tailscale` beside the sign-in,
  and `void.stays` says so. The command that takes it back, `tailscale set --operator=`,
  needs the service to run. With the service stopped or off it fails, and that would
  stop the removal. That failure was
  [tried](../../../docs/development/catalog-web-apps-2026-12-26.md#tailscales-permission).
- **Firefox and Vivaldi** have no `[start]`, which is for a download, so a thread that
  starts one opens the person's own profile.
- **A Void package can have another app's name.** Void's `notion` is a window manager.
  The catalog's Notion is the website, and no recipe names that package.

See the [record of the Void apps](../../../docs/development/catalog-void-apps-2026-12-25.md)
for the install, update and removal checks and the
[Blender check](../../../docs/development/catalog-blender-2026-12-27.md) for
what Cycles can use. The [project check](../../../docs/development/catalog-blender-files-2026-12-27.md)
covers opening a scene from Files and a file link.

### The step after the install

`[next]` is for a Void app or a download without [system files](#an-app-with-system-files),
and all its keys but `done_says` are needed:

| Key | What it says |
| --- | --- |
| `next.label` | What its button says, up to 24 characters. |
| `next.says` | One line, up to 120 characters: what is left, and why. |
| `next.done` | A command that exits 0 once the step is done. Its first word is a program of the app: one in `/usr/bin` for a Void app, one of `links` for a download. |
| `next.done_says` | Up to 4 lines of up to 120 characters that `done` prints, each on a line of its own, when the step is done and it fails for another reason. A Tailscale that is signed in and turned off prints `Tailscale is stopped.`, and must not be asked to sign in, which would turn it on. |
| `next.run` | A command that begins the step and prints the address to open. |
| `next.link` | What that address begins with: a site's `https` address up to a `/`. |

`show` gives `label` and `says` and runs nothing. An install ends by running `done`, and
gives them too when the step is left. `vendor-apps next <name>` runs
`done`, for up to 5 seconds, as the person. With `--begin`, and the step not done, it
runs `run` too and reads up to 64 KiB of what it says, for up to 20 seconds. The first
address that begins with `link` and goes on after it, wherever it stands in the text, is
the answer, once it passes the [rule for a web app's address](#a-web-app). One that an
error is about is none: one with a colon after it, or from a program that fails within
half a second of printing it. The program is then ended. The command opens nothing: that
is its caller's to do.

A setup can stop holding. Signing out of Tailscale also takes back the person's
permission to manage it, so `tailscale up` is refused. When `run` ends by itself with no
address, the setup of a Void app therefore counts as unfinished, the error says to
install it again, and that repeats the setup. The error also has what the program said,
up to 1,000 characters of it. A step that turns out to be done ends that.

### Only a recipe that CrowbarOS ships

`[void]` and `[next]` in a recipe of the person's own are refused when it is read, as
[a root command is](#optional-root-section-behind-one-ask). Void's packages need no
recipe of the person's own: `crowbar vendor-apps install` installs an app of the
catalog, `crowbar software install` any other package, and
[`crowbar services enable`](../README.md#services) turns a service on. A next step runs a
program outside the thread that wrote the recipe.

## An AppImage

[Ghostty](ghostty.toml) comes from the community project
[pkgforge-dev/ghostty-appimage](https://github.com/pkgforge-dev/ghostty-appimage).
Run `crowbar vendor-apps install ghostty` to install it and `crowbar vendor-apps update`
to check for new releases. Its DwarFS image has no usable version in the
launcher entry. For `desktop.terminal = "Ghostty"`, the installer checks
the type 2 AppImage header and DwarFS marker, records the release tag, and
creates a terminal launcher. The optional `desktop.app_id` supplies the
launcher’s `StartupWMClass` so the dock can match open windows to the
launcher. Ghostty uses `com.mitchellh.ghostty`. The installer never mounts
or executes the image during installation. This option requires
`updates_itself = false` and excludes `desktop.entry`.

Ghostty's recipe supplies [its icon](ghostty.png) with
`icon_file = "ghostty.png"` under `[desktop]`. The PNG comes from
[Ghostty 1.4.0](https://github.com/ghostty-org/ghostty/blob/v1.4.0/images/gnome/256.png)
under [Ghostty's MIT license](ghostty.LICENSE).

Any AppImage recipe can name a PNG beside the recipe. Use a filename
without a directory. The installer checks for a regular file up to 1 MiB
and a square PNG header up to 1024 pixels per side. This icon takes
precedence over the image's icons. Removing the app removes the installed
copy and leaves the recipe's file in place.

For a SquashFS AppImage, the installer reads the launcher and, by default,
the icons from the image. T3 Code's recipe illustrates this path.

```toml
description = "Desktop app for coding agents"
format = "appimage"
updates_itself = true

[origin]
github = "pingdotgg/t3code"

[assets]
x86_64 = "T3-Code-x86_64.AppImage"
aarch64 = "T3-Code-arm64.AppImage"

[checksum]
source = "github-digest"

[desktop]
entry = "t3code.desktop"
```

- **The file.** Once it matches its SHA-256, the AppImage is kept whole and
  runnable at `~/.local/share/crowbaros/apps/<name>/<name>.AppImage`. The
  name has no version, and the person can write the folder, so an app that
  updates itself, as T3 Code does, replaces that file in place and the
  launcher entry still finds it. `update` leaves such an app to itself.
- **The launcher entry** is the AppImage's own, at the top of its squashfs.
  Every `Exec` line starts the kept AppImage with the arguments the vendor
  gave, and `TryExec` names it, added where the vendor wrote none, so a
  launcher passes over the entry if the file is gone. With `[start]`, every
  `Exec` and `TryExec` names the `crowbar-start` script beside the AppImage.
  A quoted program with
  text straight after its closing quote, as in `"AppRun"--foo`, is
  refused, since that text would join the AppImage's path. `Icon` names the
  icons below; with none taken, the vendor's `Icon` is kept.
  `DBusActivatable` is dropped, so the entry starts the app by its `Exec`
  line alone. It is written to `~/.local/share/applications/<name>.desktop`.
- **The icons** are the AppImage's own, for the icon its entry names: each
  size in its `usr/share/icons/hicolor`, PNG or, in `scalable`, SVG. With
  none there, the icon at its top or its `.DirIcon` is taken at its own
  size. They are written to
  `~/.local/share/icons/hicolor/<size>/apps/<name>.<png|svg>`, where the
  launcher service looks for the icon an entry names (#459). A PNG of a
  size hicolor has no folder for (16, 22, 24, 32, 36, 48, 64, 72, 96, 128,
  192, 256, 512, and 1024 have one) goes at the top instead, as
  `~/.local/share/icons/<name>.png`, the largest such one if there are
  several.
- **Named for the app.** The entry and icons are named for the recipe, not
  as the vendor names them, so two apps' files never meet. A file already at
  one of those paths that is not this app's is left as it is, and the
  install is refused before anything is put in place. One of the app's own
  is the app's only while it is a file: a link or a folder put in its place
  since refuses the install too, and `remove` leaves it.
- **A path the entry cannot hold.** `Exec` names the AppImage or script by its full
  path. A path with a space or another character the Desktop Entry
  Specification reserves is put in double quotes. A path that would need an
  escape inside them, `"`, `` ` ``, `$`, or `\`, or that holds `%`, which
  `Exec` reads as a field code, or a control character such as a newline, is
  refused before anything is fetched or written: launchers read those in
  different ways, and a wrong reading starts something other than the app.
- **Nothing runs.** The command reads the entry and icons out of the
  AppImage's squashfs itself, in this process, past the runtime's ELF
  header, as the AppImage runtime finds it. It never runs the AppImage, nor
  `--appimage-extract`, so nothing the vendor wrote runs before the person
  starts the app. It needs no FUSE to install, so it works at a console and
  over SSH, and in Base's build root. Only type 2 AppImages, with a squashfs
  compressed with gzip, xz, or zstd, are read.
- **Starting it** needs FUSE: the AppImage's runtime mounts its squashfs with
  the setuid `fusermount` that Base's `fuse` package installs, as the person,
  with no password. No root is asked at any step.

## Release manifests

Some vendors publish no release page of files. Each machine instead has a
small JSON file, a release manifest, that names the latest release:

```json
{
  "version": "1.5.25",
  "url": "https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.25-4542227695927296/linux-x64/cli_linux_x64.tar.gz",
  "sha512": "b14aeb6b…"
}
```

`origin.manifests` names the folder that holds them, and `assets` names
each machine's manifest in it. The file's address comes from the manifest,
not from the recipe, because it holds a build number the version does not
give. [`recipes/antigravity-cli.toml`](antigravity-cli.toml):

```toml
description = "Google's coding agent for the terminal"
format = "tarball"
updates_itself = true
version = ["agy", "--version"]

[origin]
manifests = "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests"

[assets]
x86_64 = "linux_amd64.json"
aarch64 = "linux_arm64.json"
x86_64-musl = "linux_amd64_musl.json"
aarch64-musl = "linux_arm64_musl.json"

[checksum]
source = "manifests"

[links]
agy = "antigravity"
```

- **The manifest.** It is fetched only from beneath `origin.manifests`:
  a redirect that leaves the folder is refused. It must be a JSON object
  with `version`, `url`, and `sha512` or `sha256`, each a string; any other
  keys are not read. The version must be one as `origin.latest` holds it,
  such as `1.5.25`.
- **The file.** `url` must be an `https` address with no query, fragment or
  `..` part, whose last part is a plain file name: that name is the file's,
  as the install shows it and its record keeps it. It may be on another
  host than the manifest, as Google's is.
- **The checksum.** It comes from the same manifest, so
  `checksum.source = "manifests"`, and a file from release manifests is
  checked against nothing else. Where a manifest gives a `sha512`, the
  download is checked against that; where it gives only a `sha256`, against
  that. The install shows which.
- **Only the latest.** A manifest names one release, so a recipe with
  `origin.manifests` names no `origin.tag`.

The command does not run the Antigravity CLI's own `agy install`. All it
does is add `~/.local/bin` to `PATH` in the shell's profiles, and Base puts
it on `PATH` already. `agy` updates itself in place, in the app's folder.

## A tarball

A tarball is a tar archive compressed with gzip, or with zstd where the
file's name ends in `.zst`. Both are held to the same limits: 16 GiB unpacked
and 65,536 entries. A zstd file may be made of several frames, which are read
as one. A frame that asks for a window over 128 MiB is refused before it is
decoded, and so is anything after a frame that is not another. Skippable frames
are passed over, up to 16 MiB of them.

[Zed](zed.toml)'s tarball holds the whole app in one folder, `zed.app/`, with
its launcher entry and icons. The recipe says where they are:

```toml
[links]
zed = "zed.app/bin/zed"

[desktop]
entry = "zed.app/share/applications/dev.zed.Zed.desktop"
icons = "zed.app/share/icons/hicolor/{size}x{size}/apps/zed.png"
app_id = "dev.zed.Zed"
```

The entry is rewritten as [a package's](#a-debian-package) is, and starts the
program `version` names, so that program must be one in `links`. The entry is
kept as `zed.desktop`, not under the vendor's file name, which is how Zed's
own entry matches its windows. `app_id` gives that name back. Zed updates
itself in place, in `zed.app/` in the app's folder.

[Ollama](ollama.toml)'s is compressed with zstd. It is a download of about
1.8 GB and takes about 2.8 GB unpacked, most of it libraries for GPUs. The
recipe installs the program alone, and starts no server. `ollama serve`
starts one. Removing Ollama leaves its models in `~/.ollama`.
`ollama --version` gives the version of the server that answers it first, which
can be another copy or an older one still running. `version_env` points it at
an address where none answers, so it gives the installed program's own.

## A Debian package

Google Chrome's recipe:

```toml
description = "Google's web browser"
format = "deb"
updates_itself = false
version = ["google-chrome", "--version"]

[origin]
apt = "https://dl.google.com/linux/chrome/deb"
suite = "stable"
component = "main"
package = "google-chrome-stable"

[assets]
x86_64 = "amd64"
aarch64 = "arm64"

[checksum]
source = "apt"

[links]
google-chrome = "opt/google/chrome/google-chrome"

[desktop]
entry = "google-chrome.desktop"
icons = "opt/google/chrome/product_logo_{size}.png"

[signature]
pgp = "dists/stable/InRelease"
```

- **The release.** The command reads the repository's plain uncompressed
  index for this machine's Debian architecture,
  `<apt>/dists/<suite>/<component>/binary-<arch>/Packages`, following
  redirects only within the pinned origin and repository path, or to a host
  `origin.redirects` names. The
  package's entry gives its version, its file under the repository, and the
  file's SHA-256. Where the index lists more than one version, the latest
  in Debian's order is taken, or the one `origin.tag` names (matching
  either the full Debian version or its upstream version). A file that
  would leave the repository, or a version that is not one, is refused.
  The repository's signature, `InRelease`, is not checked yet.
- **The files.** Only the package's `data.tar`, compressed with xz, gzip,
  or zstd, or not, is unpacked into the app's folder, under the tarball's
  rules below, so its tree stands there as it would at `/`: Chrome is at
  `opt/google/chrome/` in the app's folder. Nothing the package puts in
  `etc/` is kept: Chrome's is a daily job that adds Google's repository to
  apt. Absolute symlinks inside the package (such as
  `usr/bin/google-chrome-stable`) are left inert in the app's folder and
  never followed during unpacking or launcher extraction.
- **No script runs.** The package's `control.tar` is passed over, and with
  it the scripts dpkg would run as root. Chrome's would add its apt source,
  make `chrome-sandbox` setuid, and register it with `update-alternatives`.
  No file keeps a setuid bit, so Chrome sandboxes itself with user
  namespaces, which Base's kernel gives every account. What a package
  needs from the system, its `Depends`, is not read: the libraries Chrome
  links are all in Base.
- **The launcher entry** is the package's own, from its
  `usr/share/applications` or the path `desktop.entry` gives, rewritten as an AppImage's is: every `Exec`
  line starts the program `version` names, by its path in the app's
  folder, and `TryExec` names it. With `[start]`, both name the
  `crowbar-start` script instead. Chrome's package has a second entry,
  `com.google.Chrome.desktop`, which no launcher lists, so the recipe
  names the one to take.
- **The icons** are the package's own, for the icon its entry names: each
  size in its `usr/share/icons/hicolor`, PNG or, in `scalable`, SVG. With
  none there (or when `Icon=` is absent or a file path), each size
  `desktop.icons` names, as Chrome keeps its icons beside its program.
  If neither supplies an icon, the command looks for a square PNG by the
  entry's icon name in `usr/share/pixmaps`, where Cursor keeps its icon. An
  `Icon` that is a full path, as Slack's is, is read at that path in the app's
  folder, as a square PNG or an SVG.
  The command writes the icons where it writes an AppImage's icons.
- **Updates.** A package placed this way does not update itself
  (`updates_itself = false`): no apt runs. `update` reads the index,
  checks the package's file, SHA-256, and full Debian version (so Debian
  revision and epoch bumps install even when the app's `--version` output
  is unchanged), and leaves a newer installed version alone if the index
  serves an older one.

### Spotify and Slack

[Spotify](spotify.toml)'s package keeps its launcher entry and icons beside
its program, in `usr/share/spotify`, for its own script to copy to the
system's folders. The recipe names both. The program links the Ayatana
indicator libraries, which Base does not hold, so `[root]` names Void's
`libayatana-appindicator` and `libayatana-indicator`. Installing it raises one
ask for those that are missing, and an update raises none while they are
installed. Removing Spotify removes those that its install added, unless
something else needs them.

[Slack](slack.toml)'s repository is on packagecloud.io, which redirects every
request to the host that keeps its files, on `cloudfront.net`. The recipe
names that host in `origin.redirects`. Should packagecloud.io move its files,
the install is refused, and names the new host, until the recipe does too.

### Browsers, editors and assistants

- **Brave and Edge** are laid out as Chrome is. Their `[start]` names
  `chromium-based`, which gives a thread a profile of its own. It fits any
  browser built on Chromium that takes `--user-data-dir`. A thread cannot name
  the person's profile of a browser that Base's
  [`thread-profile.sh`](../../../base/desktop/thread-profile.sh) lists, so add
  a new one there.
- **Visual Studio Code**'s entry gives its windows' application ID as
  `com.microsoft.VSCode`, and they have `code`, so the recipe's `app_id` says
  so. Its second entry, for `vscode:` links, is not taken, since a recipe takes
  one. The app's note says that such links don't work.
- **Claude Desktop and ChatGPT** share a folder with a coding agent for the
  terminal, `~/.claude` and `~/.codex`. So does VS Code, with `~/.copilot`.
  Their recipes do not name that folder in `keeps`, since deleting it would take
  the other app's settings and sign-in too, and `holds` says that it stays.
  ChatGPT keeps its own sign-in there. The recipes of Codex and Claude Code do
  name what is in it, and `holds` says that the desktop app uses it too.
- **Zen** names [`zen`](../../../base/desktop/zen-start) in `[start]`. It gives
  the AppImage the thread's profile with `--profile`, so further links reach
  that thread's running Zen. It passes the person's arguments through unchanged.
- **Zen and Obsidian** give a version in the AppImage's launcher entry. Obsidian
  also brings its own interface up to date as it runs, in `~/.config/obsidian`.
  Its entry, as its maker wrote it, starts it with `--no-sandbox`.

What each did on CrowbarOS is in the
[record of December 25, 2026](../../../docs/development/catalog-vendor-apps-2026-12-25.md).

## What it keeps

`~/.local/share/crowbaros/apps/<name>/.crowbar-install.json` records the
install: the recipe it came from, the origin, the file and its SHA-256 and
SHA-512, the
links, what the vendor's install step made, the version command, the Void
packages the app needs, and the recipe's `[remove]`, so the app can be listed and removed with no recipe at
hand. For an AppImage it
also records the file and either the launcher entry's name or the release tag, and for a
`.deb` the installed Debian version. For an AppImage, and for a `.deb` or a
tarball with `[desktop]`, it records each launcher file it wrote, relative to
the home.
Removing the app removes only those, and only inside
`~/.local/share/applications` and `~/.local/share/icons`. A tarball may not
hold that name. A [Void app](#a-void-app) has no folder and no such record: XBPS says
whether it is installed.

The record is written last, and is the point of no return. Before an
install changes anything outside `~/.local/share/crowbaros/apps`, it writes
a journal there, `.journal-<name>.json`, naming each path from the home it
takes over, such as a link in `~/.local/bin`, a path a vendor's install
step makes, or a launcher's entry or icon, and whether anything was there.
Whatever was there is set aside beside it, in the same folder, as
`.<name>.crowbar-install-backup`; the app's old folder waits at
`apps/.backup-<name>`. Then the new folder takes the app's place, the links
and the launcher's files are made, and links still the app's and launcher
files the release no longer has are set aside. Only then is
the record written, carrying the journal's id; after it, what was set aside
is deleted, and a part that cannot be is said and left to the next run.
If anything fails before the record, everything is put back as it was. A
part that cannot be put back, such as a link in a `~/.local/bin` that is
out of reach, is said plainly, and the journal is kept, so the next run
that takes the lock finishes the job. Until then, that app cannot be
installed, updated, or removed, and the command says why; other apps, and
`list`, are not held up. The app's own folder is put back last, once
all else is, and nothing else the lock does touches an app whose journal
is kept. A journal only names the places an
install writes, each written plainly and at its own depth, such as
`.local/bin/<name>`; a link it adds is removed again only if it is still
the app's, and a path that is not one of those is never followed. At a
link's place it takes only a link, and at a launcher's only a file: a
folder, or anything else, put there since is said and left, and nothing
there is ever removed with what it holds.

While it puts an app in place or removes one, the command holds
`~/.local/share/crowbaros/apps/.lock`, so
two runs never change the same folder at once. It does not hold it during a
download or an ask. `list` and `show` take the lock only when it is free and
otherwise read what is there, so they never wait for an install; the lock is opened with no
link followed, and never emptied. Each run that takes it, `list` too,
puts right what a run that was stopped left: its staging folder and its download
go; a
journal whose id the app's record does not carry is undone, as a failure
would be, and one whose id it does is cleaned up; and a folder with no
record and nothing to go back to goes. A name in the apps' folder that is
not an app's, such as `.backup-..`, is said and left for the person to look
at, never followed. A set-aside folder that cannot be removed beside a
whole install is said, and the lock is still taken.

A folder a tarball holds is made with mode 0755, whatever mode the tarball
gives it, so what goes in it can be written and the app can be removed.
Every entry (folder, file, or link) walks its parent folders one part at a
time inside the staging folder, with no link followed: a tarball that makes
a link and then an entry through it is refused, and nothing outside the
app's folder or in an excluded path is made or changed. That holds for a
link the tarball points inside the app's folder too: with `lib -> lib64`, an
entry `lib/sub` is refused.

## Optional `[root]` section (behind one ask)

A recipe may declare an optional `[root]` section when the vendor app needs
Void system packages or explicit system-level setup. A recipe of the person's
own may name only `packages`. One that names a root command is refused when it
is read: by `show`, `save`, `install` and `update`, while `list` gives a warning
and goes on. An app installed from such a recipe before is still shown, from
its record, and can be removed. This is a rule of the installer, not a wall:
any program of the person's can send the root helper an ask of its own, and
`CROWBAR_INSTALL_SHIPPED_RECIPES`, which the tests set, makes the folder it
names count as the one CrowbarOS ships.

An argument or a `cwd` that holds a control character, or one that is drawn as
nothing or as another space, is refused when the recipe is read.

```toml
[root]
packages = ["libfoo", "libbar"]

[[root.install]]
argv = ["/usr/bin/install", "-d", "/etc/example"]
cwd = "/"

[[root.remove]]
argv = ["/bin/rmdir", "/etc/example"]
cwd = "/"
```

- `packages`: up to 64 valid Void XBPS package names, sent as one
  `software install` root act. Before each install and update the command asks
  XBPS which are installed (`xbps-query -l`) and leaves those out. Where XBPS
  cannot say, all are asked for.
- `[[root.install]]`: explicit root commands (`argv` with absolute executable
  path, optional `cwd` defaulting to `"/"`). `{version}` is expanded to the
  release tag. Nothing tells whether one has been met, so each runs again on
  every update.
- `[[root.remove]]`: explicit root commands expanded at install time and saved
  in the app's `.crowbar-install.json` record so `vendor-apps remove` can undo
  them cleanly even if the recipe changes later.
- Total root acts in one batch (`packages` if non-empty + `install` commands,
  or `remove` commands and the packages that go) are capped at 32, matching
  `crowbar-root-helper`, and at fewer beside [system files](#an-app-with-system-files).
- **Single ask, nothing on `no`:** Before raising the ask, CrowbarOS checks
  the release, asset, and local install conflicts (`link_is_free`,
  `step::check_free`), downloads the file and holds it to its checksum. Only
  then are the root acts still needed sent in **one**
  `RootRequest::Act` / `RootRequest::Batch` to Base's root helper (carrying
  `CROWBAR_THREAD_ID` when invoked from Lever). If the person answers `no`, or
  the caller goes before an answer, nothing runs, and nothing in home changes.
  Where no root act is needed, there is no ask. When the app cannot be put in
  place after a yes, the packages stay and the message names them.

### Packages installed for an app

`apps/.packages.json` keeps which Void packages were installed for which app:

```json
{"spotify": ["libayatana-appindicator", "libayatana-indicator"]}
```

The packages an app needs and XBPS does not have at the yes are written there
then, as the root act that installs them begins and before the job says that it
has begun, so a run that is cut short after it forgets none. An update of
everything writes each app's as the step for its packages begins. A no, a cancel
or an update cut short before that step leaves nothing there, so a package the
person installs later is theirs, and so is one they install while the ask waits.
Once the act is over, however it ended, only those that are installed stay in it.
After `software remove`, those that went leave every app's line, so one that the
person installs again is theirs. So is one that an app brought and the person then
installs by name with `software install`, as `nss` or as `nss-3.1_1`: it leaves
every app's line too. A package removed with XBPS itself leaves the lines at the
next of these acts, and one installed again before that still counts as the app's.

Removing the app removes the packages in its line, in the same ask as its
`[[root.remove]]` commands, but for each one that

- `/usr/share/crowbaros/base-packages` lists, which the image build writes from
  `base/config.json`,
- another installed app names, in its recipe, its record or its own line, or an
  install or update under way needs, which then has that package in its line, or
- an installed package that stays needs, by `xbps-query -X`.

The root helper marks what an install adds as chosen, so a package that stays for
the last reason is not cleaned up later. What the removed packages alone needed is, by
the next [update of everything](../README.md#updating-everything), which takes no
package that is in a line here or claimed as below.

Where any of that cannot be read, or the app's own recipe cannot, no package goes.
Nor does one while an app that was cut short in an install cannot be put back. An
app that is in place, and has only old files that cannot be deleted, holds nothing back.
A package that was there before the app is in no line, so it stays, but for one of a
[Void app](#a-void-app) that needs the app's own package. `show` gives
`missing_packages`, what an install adds, `removes_packages`, what a removal takes,
and `removes_packages_error`, why that is not known. With `release` true it also gives
`missing_packages_bytes`, the room those an install adds take.

When `.packages.json` is broken or a link, it is left as it is. An install that adds
packages still goes on. It says before the ask that they stay when the app is
removed, and why.

An ask can wait for minutes, so an install, an update and a removal each claim
the packages they need or take, in `apps/.claim-<name>-<process id>`, which they
hold locked until they are over. An install or update that needs a package which
a removal takes is refused before it changes anything, and names the app being
removed. A removal leaves what an install under way needs. When that install is of
the app being removed, the removal names the packages that stay for it, and if it
then fails or is refused, they leave the app's line. Called off or killed, it leaves
them there, and they count as the app's when it is installed again. An update under
way needs nothing for an app that is gone, or whose packages a removal is about to
take. It skips that app, even when its own yes comes first, and writes no line for
one that is gone. The kernel lets go of the lock with the process, so a claim whose
process has ended counts for nothing. The root helper may still be removing packages for a removal
that was cut short. An app installed in that moment is told, once it is in place,
which of its packages are not installed.

## An app with system files

A few apps check that only root can change their files, and refuse to work from
a home. A recipe with `[system]` has root put them in a folder of its own. Only a
recipe CrowbarOS ships may have it. One of the person's own is refused when it is
read, so by `show`, `save` and `install`. The root helper does not rely on that:
it takes only the files of a release that a rule CrowbarOS ships lists
([system files](../../../base/helpers/README.md#system-files)).

```toml
[origin]
apt = "https://downloads.1password.com/linux/debian/amd64"
suite = "stable"
component = "main"
packages = ["1password", "1password-cli"]

[links]
1password = "1password"
op = "op"

[system]
files = "1password"
from = "opt/1Password"
leave = ["after-install.sh", "after-remove.sh"]

[system.also]
op = "usr/bin/op"
```

- `files`: the rule, by its name, which is the recipe's.
- `from`: the folder in the packages whose files go to the folder the rule
  names. `leave` names what is left out of it, and `also` adds files from
  elsewhere in the packages: the path each gets, and the one it has.
- `links` are paths in the folder the rule names.
- It is for a `.deb`, with no `origin.tag`, `[start]`, `remove.before` or
  [`[next]`](#the-step-after-the-install), and for no [Void app](#a-void-app).
- `[root]` beside it has at most 6 acts, its Void packages counting as one, for an
  install and for a removal. One ask then has room for all of them and every file.

**The release** is the one the rule lists, with each package's path in the
repository and its SHA-256. The repository's index is not read, since it can name
only a newer one. An update comes when CrowbarOS lists another release, or when
root's folder holds another, as after a snapshot is restored. An update of
everything leaves such an app to an update of its own, and says so. When root has
none of its files in place, neither `check` nor `update` looks at the app unless it
is named, and then they say to install it again.

**The order.** The packages are downloaded and checked, and unpacked as the
person in `apps/.unpacked-<name>-<process id>`. What is there must be the rule's
list, or nothing is asked for. Then one ask covers the Void packages, any
`[[root.install]]` command and the files. A no leaves nothing. After a yes the
root helper copies the files, and the installer puts the rest in the home: the
record, the launcher entry and icons, and the links. The app's folder there holds
a link to each program in root's folder, and `~/.local/bin` links to that.

**What is there** only the root helper says. `show` asks it, and gives the answer
in `system`, with the folder, the release, how many files, and the programs that
run in a group of their own. Where it does not answer, `system.error` says so,
and neither an update nor a removal goes on. `list` and `show` count the app as
installed only while root's folder is there. When it is gone and the home still
has the app's record, `installed` is false and `installed_path` names the app's
folder in the home. The app can then be installed again, or removed, which it can
be without a recipe too.

**Removing** the app has root take its folder away first. When a restored
snapshot brings the folder back and the home has no record of the app, `remove`
takes the folder alone, whatever the recipe says today. It tells what the app
keeps in the home, and `--trash` moves that to the Trash, as for any other app.

### Listing a new release

[`recipes/1password.toml`](1password.toml) is the one recipe with `[system]`. Its
rule is [`system-files/1password.json`](../system-files/1password.json), which
Base ships as `/usr/share/crowbaros/system-files/1password.json`.
[`system_files.py`](../../../.github/workflows/system_files.py) writes it. Nobody
gets a new release of the app before somebody has run the script and the change
is merged. No job runs it.

```sh
python3 .github/workflows/system_files.py 1password            # say what is new
python3 .github/workflows/system_files.py 1password --write    # and write the rule
```

It reads the maker's repository and checks the signature on its index,
`InRelease`, with the maker's key, whose fingerprint is in the script. The index
has to be of the suite the recipe names, since the key can sign others, and not
past the date the maker gives it, if there is one. The script says of what day it is.
The index gives the SHA-256 of the packages. The script says which version of each package the
maker has and which one the rule lists, and refuses a release in which any of them
is older. It then lists the files as the recipe takes them, and says what changed since the
release in the rule: files that came, went or have other permissions, and
which of the maker's own scripts and of the other text left out are not the same.
It also names each path outside the recipe's `from` that came, went or has another
mode. Root puts nothing there, but a new program or service can mean that the app
needs more than the recipe gives it. It names them and shows nothing of them. A release
that lacks the launcher entry, or in which a program of `links` or `special` is missing or
cannot be run, is refused. When nothing is new, it checks the rule
that is there against the same packages.

Before you commit the new rule:

1. Read the scripts it names, with `--packages FOLDER` to keep the packages. The
   maker's `postinst` sets up groups and permissions, which here only the rule's
   `special` and the recipe do. A new program that needs a group goes in
   `special`, and one that CrowbarOS does not offer goes in `leave`.
2. Install the release over the one before in a guest, with the app open. Open
   it, connect it to Chromium and remove it.

### 1Password

[1Password](1password.toml) comes in two packages, the app and its command line,
`op`. Both are in `/opt/1Password`, since each checks that only root can change it.
The [record of December 25, 2026](../../../docs/development/1password-2026-12-25.md)
says what was seen without an account, and the
[record of December 27, 2026](../../../docs/development/1password-2026-12-27.md) what a
person saw with one.

- **In the home** the app writes `~/.config/1Password`, `~/.config/op` and
  `~/.1password`, and has no folder in `~/.cache`. By the tables in the
  program, the first holds its settings, the accounts with a copy of their items, and
  drafts of items that were not saved. In the folder of each browser it knows, there or not, it writes a
  small file that names its browser helper, such as
  `~/.config/chromium/NativeMessagingHosts/com.1password.1password.json`. A removal
  leaves all of them. It names the first three, and the page tells of the others. They
  are not in `keeps`, since one is in the folder that Google Chrome keeps, and a path
  that two apps keep moves to the Trash with neither.
- **The browser link** needs a browser whose program and folder are root's. So no
  browser that a recipe puts in the home has it, whatever 1Password's own list of
  allowed browsers says. Chromium and Void's Firefox have it. Void's Vivaldi has it
  once root puts the line `vivaldi-bin` in `/etc/1password/custom_allowed_browsers`,
  which CrowbarOS does not.
- **Unlocking, `op` and SSH keys** each can have the person's identity checked on
  [Fulcrum's card](../../../base/README.md#identity-checks), once they are turned
  on in 1Password's settings. For `op` 1Password also asks in a window of its own, and
  while it was unlocked, **Authorize** there was enough. No thread can press it
  ([apps only the person uses](../../../compositor/README.md#apps-only-the-person-uses)).
  That window named the caller only as an unknown application.
- **How long a yes lasts, and for whom,** is 1Password's own rule. It says that one to
  `op` covers a [terminal session](https://www.1password.dev/cli/app-integration-security/)
  until `op` goes unused for 10 minutes, for 12 hours at most, and that one to an SSH key
  covers [the app that asked](https://www.1password.dev/ssh/agent/security/) for 8 hours.
  A thread has no terminal. There a yes to `op` went by the session of the process that
  asked, so Lever gives each harness and each run of a project action
  [one of its own](../../../docs/architecture.md#which-thread-is-asking). OpenCode keeps one
  session for the commands of a thread, and a yes served its later ones. For an SSH key
  1Password asked about each signature a thread made.
- **Its settings** cannot be turned on from outside. Writing the
  settings into 1Password's file does not turn them on: it resets what lacks its own
  mark. It answers its own `op` alone, by that program's group.
- **Start at login**, which is on in its settings, does nothing: CrowbarOS starts no
  app when the person signs in. Until somebody opens 1Password, its browser link, `op`
  and its SSH agent have nothing to reach.
- **An update** with the app open ends it at once. `op` leaves a program in the
  background, `op daemon`, that does not end with it. The installer says that such a
  part runs its old version until a restart, as for each app with system files.
- **Auto-lock** does not work. 1Password hears of the lock screen and of an idle
  person from desktops it knows, and its settings say that this is none.
- **Left out** are its MCP server with the program and group that belong to it,
  its polkit policy, its AppArmor profile, and the scripts that would add an apt
  source and make `chrome-sandbox` setuid.

## Creating recipes with `vendor-apps save`

A person or Lever can create or update a recipe in
`~/.config/crowbaros/recipes/<name>.toml` through `crowbar vendor-apps save`:

- Accepts either a structured `recipe` object (described in full in
  `crowbar describe vendor-apps save`) or raw `toml` text, plus
  `check_release` (default `false`). Saving creates or updates the person's
  recipe file at `~/.config/crowbaros/recipes/<name>.toml`.
- Takes the `[app]` table in either form. It writes no icon: put one beside the
  recipe by hand.
- Always validates every key, origin URL (HTTPS for real hosts; loopback HTTP
  allowed only for local test fixtures), format rule, path rule, and `[root]`
  bound before writing atomically with no symlink following.
- With `check_release: true`, queries the upstream origin, resolves this
  machine's asset, and checks the checksum source before writing the file, so
  Lever can verify a new recipe works before running `vendor-apps install`.
- Always refuses a command or launcher entry under a name this system has, and a
  recipe for another kind of app than is installed under its name, as
  `vendor-apps install` does.

## Build and test

From `libs/crowbar-vendor-apps/` for the engine, from
`libs/crowbar-actions/cli/` for the `crowbar` command and the tests that
install with it, and from `libs/crowbar-actions/` for the recipe model:

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
```

The command's tests serve stand-ins for the releases of Codex, T3 Code, Zed
and Ollama on GitHub, Claude Code's site, and the apt repositories of Google,
Cursor, Spotify and Slack.
They serve them on the loopback address and run `crowbar vendor-apps`
in a home of their own with a clean environment
([`cli/README.md`](../cli/README.md)). They download nothing from a vendor.
They put a stand-in `xbps-query` first on `PATH`, and point the shipped
recipes' folder elsewhere with `CROWBAR_INSTALL_SHIPPED_RECIPES`, which
nothing else sets.
The AppImages they install are small ones the tests build: 64 bytes of ELF
header with the AppImage's mark, then a squashfs written with
[backhand](https://crates.io/crates/backhand), the same crate the command
reads it with. The Debian packages are ones the tests build too: an ar
archive around a `data.tar.xz`, with scripts that would leave a mark if
they ran. So no test needs `mksquashfs`, FUSE, `dpkg`, or a download, in
CI or in Base's build root.

Base builds it in its Void build root, offline, from `Cargo.lock`. TLS is
rustls, with Mozilla's roots built in, so the build needs no OpenSSL and the
command reads no certificate store. zstd is decoded by `ruzstd`, written in
Rust, so the image needs no `zstd` command. xz, which a Debian package's
`data.tar` and some AppImages use, is decoded by liblzma, built from its own
source into the program, so the image needs no `xz` command either.
