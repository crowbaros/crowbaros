# Google Chrome on Base — November 30, 2026

Google Chrome was installed from Google's own apt repository with
`crowbar-install`, started, listed, and checked for updates, on Base on real
hardware with an RTX 5060 driving the display
([issue #500](https://github.com/crowbaros/crowbaros/issues/500),
[ADR 0042](../adr/0042-crowbar-install-takes-a-deb-from-its-vendors-apt-repository.md)).

## What the run used

- **Base:** built from `main` at `7dff8351`, written to the machine's USB
  disk, and booted to the desktop, signed in as the person.
- **crowbar-install:** built in Base's Void build root from the branch's
  commit `ba75e621`, copied into the person's home, and run from there as
  the person. The image's own `/usr/local/bin/crowbar-install` was not
  changed.
- **The recipe:** the branch's `recipes/google-chrome.toml`, put in the
  person's `~/.config/crowbaros/recipes`, since the image does not ship it
  yet.

## What was seen

| | Google Chrome |
| --- | --- |
| Install, checked against the index's SHA-256 | Yes, `158.0.8127.88`, in about 6 seconds |
| Version, as the app reports it | `Google Chrome 158.0.8127.88` |
| `--list` | Yes, beside Codex, Claude Code, and T3 Code, installed before |
| `--update` | `google-chrome is up to date` |
| In the launcher | Yes, with Chrome's own icon, and it starts from there, as the person saw at the screen |
| Starts | Yes, a native Wayland window, `google-chrome`, on Fulcrum |
| Sandbox | Its renderers run in a user namespace and a PID namespace of their own, apart from the browser's |
| `--remove` | Not run on this machine; the tests run it |

### The install

```text
$ ~/crowbar-install-deb google-chrome
Using your recipe ~/.config/crowbaros/recipes/google-chrome.toml.
Google Chrome, Google's web browser
  Origin:  https://dl.google.com/linux/chrome/deb, stable/main, package google-chrome-stable, release 158.0.8127.88
  File:    google-chrome-stable_158.0.8127.88-1_amd64.deb
  SHA-256: a656b2db00a8cb7f13a1d754f6aad91f84014906452c6dfb7f3ead93035da03b (the SHA256 the repository's index gives the package)
Downloading https://dl.google.com/linux/chrome/deb/pool/main/g/google-chrome-stable/google-chrome-stable_158.0.8127.88-1_amd64.deb
The download matches its SHA-256.
No signature was checked: the recipe names one, and crowbar-install checks none yet.
Installed google-chrome in ~/.local/share/crowbaros/apps/google-chrome.
Linked ~/.local/bin/google-chrome.
Wrote its launcher entry ~/.local/share/applications/google-chrome.desktop, and 7 icons in ~/.local/share/icons.
```

The app's folder held `opt/` and `usr/`, and no `etc/`. No file in it had
a setuid bit. The seven icons were Chrome's `product_logo_<size>.png`, in
hicolor's folders for 16, 24, 32, 48, 64, 128, and 256.

### The launcher entry

The entry is the package's `google-chrome.desktop`, with each `Exec` line
starting the program in the app's folder:

```text
Name=Google Chrome
Exec=~/.local/share/crowbaros/apps/google-chrome/opt/google/chrome/google-chrome %U
Icon=google-chrome
TryExec=~/.local/share/crowbaros/apps/google-chrome/opt/google/chrome/google-chrome
Name=New Window
Exec=~/.local/share/crowbaros/apps/google-chrome/opt/google/chrome/google-chrome
Name=New Incognito Window
Exec=~/.local/share/crowbaros/apps/google-chrome/opt/google/chrome/google-chrome --incognito
```

`~` stands here for the person's home, which the entry names in full.

### List and update

```text
$ ~/crowbar-install-deb --list
claude-code    2.1.332 (Claude Code)
codex          codex-cli 0.172.0
google-chrome  Google Chrome 158.0.8127.88
t3-code        0.1.13
$ ~/crowbar-install-deb --update
claude-code updates itself, so it is left to.
codex is up to date: codex-cli 0.172.0
google-chrome is up to date: Google Chrome 158.0.8127.88
t3-code updates itself, so it is left to.
```

### Started

Chrome was started as the person, in the desktop's environment, by the
program its entry names, with `--no-first-run https://example.org`. The
compositor's log counted frames from a window named `google-chrome`, the
name of its launcher entry. Chrome's log named no sandbox error. The
browser's and two renderers' namespaces were:

```text
browser   user:[4026531837]
renderer  user:[4026532806] pid:[4026532749]
renderer  user:[4026532806] pid:[4026532807]
```

The browser is in the system's user namespace, and each renderer in one of
Chrome's own, which is how Chrome sandboxes itself without its setuid
helper. Base gives each account user namespaces:
`user.max_user_namespaces` was 59697.

## Before the change

Earlier the same day, on the same image, the files of the same package,
unpacked by hand, were run from the person's home: every library `chrome`
and `chrome_crashpad_handler` link was found, `google-chrome --version`
printed `Google Chrome 158.0.8127.88`, and a `google-chrome` window opened.
That copy was deleted before `crowbar-install` ran.

## Not run

- `--remove` on this machine. The tests remove the app and check that its
  files, link, entry, and icons go and its profile stays.
- An update from one real version to the next. Google's index held one
  stable version. The tests update from a stand-in index.
- `aarch64`. The recipe names `arm64`, which Google's repository has; no
  arm64 machine ran it.
