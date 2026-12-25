# Seven vendor apps for the catalog — December 25, 2026

Brave, Microsoft Edge, Zen, Obsidian, Visual Studio Code, Claude Desktop and
ChatGPT were each installed from their maker's own release, opened, updated and
removed on CrowbarOS in the graphical guest
([issue #1824](https://github.com/crowbaros/crowbaros/issues/1824)). All seven
opened and joined the catalog.

In order: Brave, Edge, Zen, Obsidian, VS Code, Claude Desktop and ChatGPT.

![The first screen of each of the seven apps](assets/catalog-vendor-apps-2026-12-25/first-screens.jpg)

## What was seen

| App | Release | From | Window's app ID | Update |
| --- | --- | --- | --- | --- |
| Brave | `1.101.68` | Brave's apt repository | `brave-browser` | Staged |
| Microsoft Edge | `159.0.4402.72-1` | Microsoft's apt repository | `microsoft-edge` | Staged |
| Zen | `1.28b` | GitHub, `zen-browser/desktop` | `zen` | From `1.27.1b` |
| Obsidian | `v1.16.2` | GitHub, `obsidianmd/obsidian-releases` | `md.obsidian.Obsidian` | From `v1.15.1` |
| Visual Studio Code | `1.151.1-1797643246` | Microsoft's apt repository | `code` | Staged |
| Claude Desktop | `20.3155.1` | Anthropic's apt repository | `com.anthropic.Claude` | Staged |
| ChatGPT | `26.1218.51550` | OpenAI's apt repository | `chatgpt` | Staged |

- **Install.** Each file matched the SHA-256 its maker publishes, in the
  repository's index or as GitHub's digest. None raised an ask. No signature
  was checked.
- **Open.** Each was started from its launcher entry, with nothing of it in the
  home before, and drew its first screen as a Wayland window. The dock showed
  each with its own icon. Brave, Edge and Zen showed their welcome, Obsidian
  made a vault and opened a note, and VS Code reached its Welcome page. Claude
  Desktop and ChatGPT were taken as far as their sign-in. Nobody signed in to
  anything.
- **Update.** Zen and Obsidian went from an earlier release to the latest. For
  the other five, the installed release was the latest, and its record was
  edited to say an older one. `check` then found the release, and `update`
  installed it. Brave, Edge, VS Code and Claude Desktop were running meanwhile.
- **Remove.** The app's folder, its link in `~/.local/bin`, its launcher entry
  and its icons were gone each time. What each recipe lists of the app's own
  stayed and was named, with its size. `~/.codex`, which ChatGPT made, and
  `~/.copilot`, which VS Code made, stayed too, and neither was named. Their
  recipes and Claude Desktop's now say that such a folder stays, since a coding
  agent for the terminal uses it too.

## What does not work

Each of these is on the app's page.

- **Sharing a window or the whole screen in a call.** CrowbarOS offers no
  screen-sharing portal yet. A test page asked Brave, Edge, Google Chrome and
  Zen to share. In Edge the Window and Entire Screen panes did not open, and
  sharing a tab worked. Brave and Chrome showed the same dialog. Zen offers no
  tab: it asked, and the page got `NotAllowedError`. Google Chrome's recipe now
  says this too.
- **`vscode:` links.** No app opens them, so a website's button that opens VS
  Code does nothing.
- **Cowork in Claude Desktop.** Anthropic's
  [requirements](https://code.claude.com/docs/en/desktop-linux) are QEMU, UEFI
  firmware, `virtiofsd` and access to `/dev/kvm`. The guest had none of the
  programs, and the person was not in the `kvm` group. Cowork itself was not
  tried, since it needs an account.
- **Opening Claude Desktop again after closing its window.** The app goes on
  running with no window. The next start showed none and ended that copy, and
  the start after it opened a window. This was seen every time it was tried. In
  a trace, the app made a new window and ended before it drew one. Whether the
  app or Fulcrum is at fault is not known.
- **ChatGPT using other apps.** OpenAI's
  [page for Linux](https://learn.chatgpt.com/docs/linux/linux-app) says that
  this is not there yet, and calls the app a preview.

![Edge's dialog, with a tab to share](assets/catalog-vendor-apps-2026-12-25/share-a-tab.jpg)

## What the run changed

- VS Code's windows were not in the dock at first. Its entry names
  `com.microsoft.VSCode`, and its windows have `code`. The recipe now gives
  `code`, and a second install showed it in the dock.
- Brave could not make itself the default browser. Its recipe was named `brave`,
  and so was its launcher entry, while its program looks for
  `brave-browser.desktop`. The button on its welcome page did nothing, and with
  that entry chosen as the default its Settings still offered "Make default".
  The recipe is now `brave-browser`. The same button then made it the default, a
  link opened with `xdg-open` came up in it, and its Settings said "Brave is
  your default browser".
- Zen keeps its profile in `~/.config/zen`, not in `~/.zen` where earlier
  versions had it. The recipe names both.
- A thread that started Brave got the person's profile. Brave's and Edge's
  recipes now name a start program. With it, in the guest, each of two threads
  had a profile of its own in either browser, beside the person's open one, also
  for a link opened with `xdg-open` while that browser was the default. A thread
  that named the person's profile was refused. The threads were stood in for by
  setting `CROWBAR_THREAD_ID`. Edge still writes a thread's crash reports to
  `~/.config/microsoft-edge`. Zen has no start program, so nothing keeps a
  thread that starts it from the person's profile. That was not tried.

## Default browser and links

- Edge, started with `--make-default-browser`, and Zen, with
  `--setDefaultBrowser`, each made their own launcher entry the default.
- ChatGPT made itself the app for `codex:` links when it first started.
- Obsidian and Claude Desktop could not do that for `obsidian:` and `claude:`
  links. They look for `md.obsidian.Obsidian.desktop` and
  `com.anthropic.Claude.desktop`, and a recipe's name has no capitals. Such a
  link opened with `xdg-open` still reached each app. `gio open` found no app
  for it.

## What each app keeps

The folders come from the home after the run and from the apps' own programs:
VS Code, Claude Desktop, ChatGPT and Obsidian carry readable JavaScript.
[The recipe guide](../../libs/crowbar-actions/recipes/README.md#the-persons-own-work)
lists where a person's own work can be.

- Obsidian's notes are in a vault, a folder the person chooses. Quick start
  made `~/Obsidian Vault`. Removing the app leaves it and does not mention it.
- ChatGPT downloaded 1.5 GB of tools to `~/.cache/codex-runtimes` when it first
  started, before any sign-in.
- Claude Desktop's longer tasks put their files in `~/Claude`, and ChatGPT makes
  its projects in `~/Documents/ChatGPT`. VS Code makes an agent's git worktree
  in a folder beside the repository. This is from their programs, not seen.
- Not known: what else Claude Desktop and ChatGPT write once a person has
  signed in. A path the recipe does not know is left where it is and not named.

## What was not tried

- Anything behind a sign-in, and a real call.
- ARM64. The recipes name the ARM64 file for all but Edge, whose repository
  lists none.
- A machine with a graphics card. The guest draws in software.

The guest ran CrowbarOS built from `main` at `4e216f7c7` with these recipes, on
kernel 6.18.71, at 1280×960 in Nullkeel Dark.
