# Vendor apps on Base — November 30, 2026

Each of the three recipes Base ships was installed, started, listed, and
removed on Base in the graphical guest, with `crowbar-install`, against its
vendor's real release ([issue #463](https://github.com/crowbaros/crowbaros/issues/463),
[ADR 0040](../adr/0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md)).

## What was seen

| | Codex | Claude Code | T3 Code |
| --- | --- | --- | --- |
| Install, checked against its origin's SHA-256 | Yes, `rust-v0.172.0` | Yes, `2.1.332`, through its own install step | Yes, `v0.1.13` |
| Version, as the app reports it | `codex-cli 0.172.0` | `2.1.332 (Claude Code)` | `0.1.13` |
| Starts | **No**: refused as shown below; starts with `--no-daemon` | Yes, in a new terminal | Yes, from the launcher, in Dark and Light |
| In `--list` | Yes | Yes | Yes |
| `--remove` | Yes, `~/.codex` kept | Yes, `~/.claude` and `~/.claude.json` kept | Yes, the app's own data kept |

In a new terminal, `codex --version` and `claude --version` ran. T3 Code was
in the launcher with its own icon, and gone from it after removal.

## What the image was built from

None of the five pull requests of [#450](https://github.com/crowbaros/crowbaros/issues/450)
was merged. Base was built from a local branch, never pushed: `main` with
three branches merged into it, in this order, with no conflict. Its last
merge was the local commit `07e5ceff`.

| What | Commit |
| --- | --- |
| `main` | `169a5f04154201ccf638affa4e204013e212aa36` |
| #485, `~/.local/bin` on `PATH` at a login (#462) | `252100951196b05e5760c4217635b9d7450cf7ab` |
| #486, the person's launcher entries (#459) | `0a772aaa1cdd745eef2d620f9b83b26f9388387f` |
| #489, `crowbar-install` and Codex (#458), under #494 | `0e559b684d73f16d13411d66779eac9580658a87` |
| #492, a bare binary and an install step (#460), under #494 | `37fc1c6f3ef641c080f03d19e1167e3a94271961` |
| #494, an AppImage in the launcher (#461) | `f2b71c5fef4c7626fed4b04b3db84750cfc3cbce` |

#494's branch holds #489 and #492 under it, so merging it brought both.
`base/void_base.py build --lab-account` built the image, kernel 6.18.65_1.
The guest booted it under UEFI with `virtio-gpu` at 1280×960, from
`lab/void/guest.py`, and was driven with `lab/void/desktop_session.py`: keys
and the pointer through QEMU, the shell's state from its control socket, and
commands over SSH. The desktop booted locked and was unlocked with the
person's password. The bar in the captures shows the guest's clock, in UTC.

## How each command was run

The person is the lab account, `crowbar`, UID 1003. Each install, `--list`,
and `--remove` ran over SSH as `su -l crowbar -c '…'`: a login shell started
fresh as the person, with the environment a login gives and nothing else.
Its `PATH` begins with `/home/crowbar/.local/bin`, which #485 adds.

**Claude Code's install step** installs nothing where `DISABLE_UPDATES` is
set, as it was where #492's own run first tried it: there the step printed
`Updates are disabled by your administrator`. The login shell had no such
variable: `env | grep -c -e DISABLE_UPDATES -e CLAUDE` printed `0` just
before the install. That is the environment a person has.

The version checks and the starts of `codex` and `claude` were typed into a
new terminal, Void's `foot`, opened from the shell's launcher by typing
"terminal" and Enter. T3 Code was started from the launcher.

## Codex

```text
$ crowbar-install codex
Using CrowbarOS's recipe /usr/share/crowbaros/recipes/codex.toml.
Codex, OpenAI's coding agent for the terminal
  Origin:  https://github.com/openai/codex, release rust-v0.172.0
  File:    codex-x86_64-unknown-linux-musl.tar.gz
  SHA-256: a2342a8f7f68f088be30620ccfe9cb84162c93a6b56177855961cda3ed6be392 (GitHub's digest of the file)
Downloading https://github.com/openai/codex/releases/download/rust-v0.172.0/codex-x86_64-unknown-linux-musl.tar.gz
The download matches its SHA-256.
No signature was checked: crowbar-install checks none yet.
Installed codex in ~/.local/share/crowbaros/apps/codex.
Linked ~/.local/bin/codex.
```

The command ended with 0. `~/.local/bin/codex` linked to
`~/.local/share/crowbaros/apps/codex/codex-x86_64-unknown-linux-musl`, and the
app's folder held that program and the install's record.

**Version:** `codex --version` printed `codex-cli 0.172.0`.

**Starting it failed.** `codex` alone, typed in the new terminal, printed this
and ended:

```text
Error: this CLI has no complete local package; install a packaged Codex CLI or use the standalone installer
To work without the background server, rerun the same command with --no-daemon (including resume or fork and its arguments).
```

![codex in a new terminal, refusing to start](assets/vendor-apps-on-base-2026-11-30/08-codex-started-fails.jpg)

`codex --no-daemon` started Codex's own screen, which asks how to sign in.
Nobody signed in, and it was stopped.

![codex --no-daemon at its sign-in screen](assets/vendor-apps-on-base-2026-11-30/09-codex-started-no-daemon.jpg)

`codex --help` and `codex doctor` ran, over SSH in a login shell. The doctor
called the install `consistent`, with the install method `other`. It found no
credentials, as expected with nobody signed in, and warned:

```text
⚠ websocket    Responses WebSocket failed; HTTPS fallback may still work - Check proxy, VPN, firewall, DNS, custom CA, and WebSocket policy support.
```

The recipe takes `codex-x86_64-unknown-linux-musl.tar.gz`, which holds the
one program. The same release also publishes
`codex-package-x86_64-unknown-linux-musl.tar.gz`, about 200 MB against the
other's 125 MB. Whether that package is what Codex's message asks for was not
tried here.

**`--update`** said `codex is up to date: codex-cli 0.172.0`.

**Removal:**

```text
$ crowbar-install --remove codex
Removed the link ~/.local/bin/codex.
Removed ~/.local/share/crowbaros/apps/codex.
codex's own settings and data in your home are kept.
```

The command ended with 0. `~/.codex` stayed, and `codex` was no longer found
on `PATH`.

## Claude Code

```text
$ crowbar-install claude-code
Using CrowbarOS's recipe /usr/share/crowbaros/recipes/claude-code.toml.
Claude Code, Anthropic's coding agent for the terminal
  Origin:  https://downloads.claude.ai/claude-code-releases, release 2.1.332
  File:    2.1.332/linux-x64/claude.zst
  SHA-256: e9f53728e093fb9bea7e9c75094b6cfd7e6a82ee3791efbbf22238d6695f6220 (the field platforms.linux-x64.checksum of the manifest 2.1.332/manifest.zst.json)
  Then:    claude install 2.1.332, the vendor's own install step, which makes ~/.local/bin/claude, ~/.local/share/claude, ~/.local/state/claude, ~/.cache/claude
Downloading https://downloads.claude.ai/claude-code-releases/2.1.332/linux-x64/claude.zst
The download matches its SHA-256.
No signature was checked: the recipe names one, and crowbar-install checks none yet.
Running claude-code's own install step: claude install 2.1.332

Checking installation…
Installing Claude Code native build 2.1.332…
Setting up launcher and shell integration…
✔ Claude Code successfully installed!

  Version: 2.1.332

  Location: ~/.local/bin/claude


  Next: Run claude --help to get started
Installed claude-code in ~/.local/share/crowbaros/apps/claude-code.
```

The command ended with 0. `~/.local/bin/claude` linked to
`~/.local/share/claude/versions/2.1.332`, and the step had made
`~/.local/state/claude`, `~/.cache/claude`, `~/.claude`, and `~/.claude.json`.

**Version:** `claude --version` printed `2.1.332 (Claude Code)`.

**Starting it:** `claude`, typed in the new terminal, started Claude Code's
first screen, which asks for a text style. Nobody signed in.

![claude in a new terminal, at its first screen](assets/vendor-apps-on-base-2026-11-30/07-claude-started.jpg)

Ctrl-C did not leave that screen, and the keys typed next went to it: it moved
on to its choice of how to sign in, and nothing was chosen there. The process
was ended with `SIGTERM` from outside.

**`--update`** said `claude-code updates itself, so it is left to.`

**Removal:**

```text
$ crowbar-install --remove claude-code
Removed ~/.local/bin/claude, which claude-code's install step made.
Removed ~/.local/share/claude, which claude-code's install step made.
Removed ~/.local/state/claude, which claude-code's install step made.
Removed ~/.cache/claude, which claude-code's install step made.
Removed ~/.local/share/crowbaros/apps/claude-code.
claude-code's own settings and data in your home are kept.
```

The command ended with 0. `~/.claude` and `~/.claude.json` stayed, and
`claude` was no longer found on `PATH`.

## T3 Code

T3 Code is the desktop app the `t3-code` recipe installs, shipped by its vendor
as an AppImage.

Before the install, with the desktop Dark, "t3" in the launcher found nothing.
The shell logged `SHELL apps total=14 person=0 icons=6`.

![The launcher in Dark: "t3" finds nothing](assets/vendor-apps-on-base-2026-11-30/01-dark-before-t3-finds-nothing.jpg)

```text
$ crowbar-install t3-code
Using CrowbarOS's recipe /usr/share/crowbaros/recipes/t3-code.toml.
T3 Code, a desktop app for coding agents
  Origin:  https://github.com/pingdotgg/t3code, release v0.1.13
  File:    T3-Code-x86_64.AppImage
  SHA-256: dac1bbe9e93c1a5fb0942332befa998597f6a086232a87766ef5d8235a44f56d (GitHub's digest of the file)
Downloading https://github.com/pingdotgg/t3code/releases/download/v0.1.13/T3-Code-x86_64.AppImage
The download matches its SHA-256.
No signature was checked: crowbar-install checks none yet.
Installed t3-code in ~/.local/share/crowbaros/apps/t3-code.
Wrote its launcher entry ~/.local/share/applications/t3-code.desktop, and 9 icons in ~/.local/share/icons.
```

The command ended with 0. The app's folder held `t3-code.AppImage`, 256 MB,
mode 0755. The entry it wrote:

```ini
[Desktop Entry]
Name=T3 Code (Beta)
Exec=/home/crowbar/.local/share/crowbaros/apps/t3-code/t3-code.AppImage %U
Terminal=false
Type=Application
Icon=t3-code
StartupWMClass=com.t3tools.T3Code
X-AppImage-Version=0.1.13
Comment=T3 Code is an open-source desktop app for coding agents. […]
MimeType=x-scheme-handler/t3code;x-scheme-handler/t3code-dev;
Categories=Development;
TryExec=/home/crowbar/.local/share/crowbaros/apps/t3-code/t3-code.AppImage
```

The icons were `t3-code.png` in `hicolor`'s 16, 22, 24, 32, 48, 64, 128,
256, and 512 pixel folders.

**Version:** `crowbar-install --list` read `0.1.13` from the AppImage, and the
app's own log reports `0.1.13`. Its updater logged
`Update for version 0.1.13 is not available (latest version: 0.1.13, downgrade is disallowed).`

### In the launcher, in Dark and Light

With no restart of the shell, the launcher listed T3 Code with its own icon.
The shell logged `SHELL apps total=15 person=1 icons=7`. Enter started it: a
window of class `com.t3tools.T3Code`, titled `T3 Code (Beta)`, drawn dark. The
app ran from the AppImage mounted with FUSE as the person,
`fuse.t3-code.AppImage` at `/tmp/.mount_t3-cod…`, as a native Wayland
client (`--ozone-platform=wayland`).

| | Dark | Light |
| --- | --- | --- |
| T3 Code in the launcher | ![T3 Code in the launcher in Dark, with its own icon](assets/vendor-apps-on-base-2026-11-30/02-dark-after-t3-code-with-its-icon.jpg) | ![T3 Code in the launcher in Light, with its own icon](assets/vendor-apps-on-base-2026-11-30/04-light-after-t3-code-with-its-icon.jpg) |
| Started from the launcher | ![T3 Code's first window, dark](assets/vendor-apps-on-base-2026-11-30/03-dark-started-from-the-launcher.jpg) | ![T3 Code's first window, light](assets/vendor-apps-on-base-2026-11-30/05-light-started-from-the-launcher.jpg) |

The app was stopped, Light was chosen and saved in Studio Settings, and the
launcher was opened again. It listed T3 Code with the same icon, and Enter
started it again, drawn light.

### What T3 Code wrote for itself

At its first start, T3 Code wrote, as the person:

- `~/.local/bin/t3`, a link to `~/.t3/bin/t3`, a script of its own that runs
  the app's command-line tool from the AppImage;
- `~/.local/share/applications/com.t3tools.T3Code.desktop`, with
  `NoDisplay=true`, so no launcher lists it, and an entry in
  `~/.config/mimeapps.list` for its `t3code:` links;
- `~/.t3` and `~/.config/t3code-v2`, its own data.

After this, the shell counted two of the person's entries (`person=2`), and
listed only `t3-code.desktop`. #494's own run found the same files.

### Removal

```text
$ crowbar-install --remove t3-code
Removed its launcher entry and icons, 10 files.
Removed ~/.local/share/crowbaros/apps/t3-code.
t3-code's own settings and data in your home are kept.
```

The command ended with 0. No `t3-code` icon was left, and nothing was mounted.
Everything T3 Code wrote for itself stayed. `~/.local/bin/t3` stayed on
`PATH`, and run, it said
`T3 Code has moved or been removed. Open the app once to update this command.`

With Light still saved, "t3" in the launcher found nothing again. The shell
logged `SHELL apps total=14 person=1 icons=6`: the one person's entry left is
the app's own, which no launcher lists.

![The launcher in Light after removal: "t3" finds nothing](assets/vendor-apps-on-base-2026-11-30/10-light-after-remove-t3-finds-nothing.jpg)

## `--list`, and the tools in a new terminal

With all three installed, in the new terminal opened from the launcher:

```text
$ codex --version
codex-cli 0.172.0
$ claude --version
2.1.332 (Claude Code)
$ crowbar-install --list
claude-code  2.1.332 (Claude Code)
codex        codex-cli 0.172.0
t3-code      0.1.13
```

![A new terminal running codex --version, claude --version, and crowbar-install --list](assets/vendor-apps-on-base-2026-11-30/06-new-terminal-versions-and-list.jpg)

The same, in a login shell over SSH, then `--update`:

```text
$ crowbar-install --update
claude-code updates itself, so it is left to.
codex is up to date: codex-cli 0.172.0
t3-code updates itself, so it is left to.
```

After Codex and Claude Code were removed, `--list` printed `t3-code  0.1.13`.
After T3 Code was removed, it printed `No vendor apps are installed.` Each
ended with 0. `~/.local/share/crowbaros/apps` then held only `.lock`.

## What failed, what could not be run, and what was done differently

- **Codex did not start as installed**, as [its section](#codex) shows. This
  record does not say which file its recipe should take.
- **The installs, `--list`, `--update`, and `--remove` ran over SSH** in a
  login shell started fresh as the person, not typed into a terminal window.
  The version checks, `--list` once, and the starts of `codex` and `claude`
  were typed into a new terminal in the guest.
- **Nobody signed in** to Codex, Claude Code, or T3 Code. Neither Codex nor
  Claude Code was given work for a Model.
- **Claude Code's first screen did not leave on Ctrl-C** and was ended with
  `SIGTERM`. Keys meant for the terminal moved it one screen on, to the choice
  of how to sign in, where nothing was chosen. `codex --no-daemon` was then
  started in the same terminal and ended the same way. After that, the
  terminal read the next typing as escape codes; which of the two ended
  programs left it so was not found. The capture of `codex` refusing is from a
  second new terminal.
- **`clear` is not in Base.** Typed in the terminal, it printed
  `bash: clear: command not found`, which shows at the top of the capture of
  Claude Code's first screen.
- **No update was installed.** `crowbar-install --update` found Codex
  current, and T3 Code's updater found no newer release.
- **Out of scope:** an aarch64 install, checking a signature, and an app
  updating itself.
- **The desktop check and Base's boot checks were not run.** The image was
  built for this record alone.
- **One run.** Each step was seen in one boot of one image.
