# Cache folders the catalog's apps make — December 26, 2026

After [Google Chrome was removed in the guest](catalog-web-apps-2026-12-26.md#google-chrome),
`~/.cache/google-chrome` stayed and the removal did not name it. The other recipes were
then checked for a folder in `~/.cache` that their program makes and they leave out
([issue #1815](https://github.com/crowbaros/crowbaros/issues/1815)). Four folders were
added to three recipes. None holds anything of the person's.

This adds to what the
[record of the Void apps](catalog-void-apps-2026-12-25.md#what-of-the-persons-is-under-each-path-a-recipe-keeps)
found the day before.

## Added

| Recipe | Release | Folder | What it is | How it is known |
| --- | --- | --- | --- | --- |
| `google-chrome` | `159.0.8154.112` | `~/.cache/google-chrome` | The browser's cache | It was there after the removal in the guest. [Chromium's own guide](https://chromium.googlesource.com/chromium/src/+/main/docs/user_data_dir.md#user-cache-directory) gives this path for a profile in `~/.config/google-chrome` |
| `claude-code` | `2.1.358` | `~/.cache/claude-cli-nodejs` | Logs of its MCP servers | `claude -p` made it in a new home with one MCP server set up, with no network and no sign-in. Claude Desktop's code names the folder too, and Claude Code's recipe says that both use what it keeps |
| `t3-code` | `v0.1.18` | `~/.cache/t3code` | Prepared code of its server | Read in the package: the server is started with a file that makes `compile-cache` there |
| `t3-code` | `v0.1.18` | `~/.cache/t3code-updater` | Updates it downloads | Read in the package: `app-update.yml` names it |

## Looked at and left as they were

| App | Release | What was found |
| --- | --- | --- |
| Obsidian, Slack, Signal | `1.16.2`, `4.53.304`, `8.39.1` | Their own code names no folder in `~/.cache` |
| LibreOffice, Syncthing, Telegram | As in the record of the Void apps | None there. They keep their caches in the folders that the record of the Void apps names |
| Codex, Antigravity CLI | `0.180.0`, `1.6.4` | Neither made one in an empty home, with no network and no sign-in |
| Visual Studio Code | `1.151.1` | `~/.cache/Microsoft/DeveloperTools` and `~/.cache/typescript`, which other programs share |
| Cursor | `3.36.4` | The same two, and `~/.cache/cursor-compile-cache`, which its code calls the command-line tool's |
| Ollama | `v0.40.26` | `~/.cache/ollama`, only from a part that the x86_64 package leaves out |
| Ghostty | `v1.4.0` | Crash reports only, which are off on Linux unless turned on |

## What is not known

- Whether Claude Desktop `20.3155.1` makes `~/.cache/anthropic-msft365-mcp`. Its
  Microsoft 365 connector can write a sign-in there.
- Whether Visual Studio Code makes `~/.cache/copilot-sdk`.
- What Antigravity CLI makes once a person has signed in.
- What the other apps make when they run. Only Claude Code, Codex and Antigravity CLI
  were started for this, and Google Chrome in the guest before it. The rest was read
  in their packages and source.
