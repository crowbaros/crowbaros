# Six apps from their makers, and Tailscale — December 25, 2026

Slack, Spotify, Zed, Cursor and Ollama were each installed from their maker's own
release, opened, updated and removed on CrowbarOS in the graphical guest, and so was
Tailscale from Void's package
([issue #1824](https://github.com/crowbaros/crowbaros/issues/1824)). They were in the
catalog already. [Ghostty did not open](#why-ghostty-did-not-open) in the guest, which
has no graphics card. It stays in the catalog, and its page now says what it needs.

In order: Slack, Zed and Cursor, which its maker now calls Grok Build.

![The first screen of Slack, Zed and Cursor](assets/catalog-makers-apps-2026-12-25/first-screens.jpg)

## What was seen

| App | Release | From | Window's app ID | Update |
| --- | --- | --- | --- | --- |
| Slack | `4.53.304` | Slack's apt repository | `slack` | Staged |
| Spotify | `1.3.4.258` | Spotify's apt repository | `spotify` | Staged |
| Zed | `v1.33.0` | GitHub, `zed-industries/zed` | `dev.zed.Zed` | By itself, from `v1.32.0` |
| Cursor | `3.36.4` | Cursor's apt repository | `cursor` | Staged |
| Ghostty | `v1.4.0` | GitHub, `pkgforge-dev/ghostty-appimage` | None: it did not open | Staged |
| Ollama | `v0.40.26` | GitHub, `ollama/ollama` | None: it has no window | Staged |
| Tailscale | `1.106.4_1` | Void | None | Staged |

- **Install.** Each maker's file matched the SHA-256 published for it. Spotify raised
  one ask, for its two Void packages, and Tailscale one, for its package, its service and
  its setup. The others raised none.
- **Open.** Slack, Spotify and Cursor were taken as far as their sign-in, and Zed to its
  first page, over which it warns that the guest has no graphics card. The dock showed
  each with its own icon. Ollama served and answered with its version. Tailscale's
  service ran, and its next step gave the address of its sign-in page. Nobody signed in
  to anything.
- **Update.** Zed `v1.32.0` was put in the place of the one installed, and updated itself
  within three minutes of being opened. For the others the installed release was the
  latest. What CrowbarOS had noted of it was edited to say an older one, and for Ollama a
  stand-in for the program said an older version too. `update` then installed the real
  release, and each that has a window, but for Ghostty, opened again. For Tailscale the
  same package with a higher revision came with an update of the system, and its service
  ran on.
- **Remove.** Each app's folder, link and launcher entry were gone. What its recipe lists
  of the app's own stayed and was named, with its size. Cursor's removal said that the
  person's work can be in `~/.cursor/projects`. Tailscale's service went off and its
  package went. Its sign-in stays in `/var/lib/tailscale`, and the removal said so.

Cursor's package gives its launcher entry the name Grok Build, and its first screen says
so too. So the launcher and the dock show it as Grok Build, while the catalog and its page
in Software say Cursor. The page has a note of it, and a search for `grok` finds it. Its
program, its folders and its repository are still named for Cursor.

## Why Ghostty did not open

Ghostty 1.4.0 asks for OpenGL 4.3. Its AppImage brings its own Mesa, whose drivers are
for graphics cards. Without one it draws with `softpipe`, which stops at OpenGL 3.3, and
Ghostty opened no window and said "failed to create EGL context".

To see whether anything else stood in the way, the Mesa of CrowbarOS, which draws in
software at OpenGL 4.6, was put in the place of the AppImage's in an unpacked copy.
Ghostty then opened its window, ran a shell and took what was typed. So the missing
OpenGL was the only cause seen. The app as people install it has not been opened on
CrowbarOS in this record.

## What does not work

- **Sharing the screen in a Slack call.** CrowbarOS has no portal for it yet. Slack's
  sign-in page was made to call `getDisplayMedia`, in a data folder of its own. It got
  `AbortError`, and Slack logged "No such interface org.freedesktop.portal.ScreenCast".
  Slack's page in Software says this in the same words as those of the other apps. No
  call was made.
- **Ollama starting by itself.** Its page says how to start it.

## What was not tried

- Anything behind a sign-in.
- Ghostty on a machine with a graphics card.
- A real update of Slack, Spotify, Cursor, Ghostty, Ollama or Tailscale from one release
  to the next.
- ARM64.

The guest ran CrowbarOS built from `main` at `c5e166cd4` with the Void apps of
[the other record](catalog-void-apps-2026-12-25.md), at 1600×1000 in Nullkeel Dark.
