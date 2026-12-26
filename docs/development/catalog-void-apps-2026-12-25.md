# Nine apps from Void for the catalog — December 25, 2026

Firefox, Vivaldi, Signal, Telegram, LibreOffice, GIMP, Kdenlive, Syncthing and
Docker were each installed from Void's packages, opened, updated and removed on
CrowbarOS in the graphical guest
([issue #1824](https://github.com/crowbaros/crowbaros/issues/1824)). All nine
worked and joined the catalog. Blender did not open, and
[is left out](#why-blender-is-left-out). Tailscale joined before them, and is in the
[record of the makers' apps](catalog-makers-apps-2026-12-25.md).

In order: Firefox, Vivaldi, Telegram, LibreOffice, GIMP and Kdenlive.

![The first screen of six of the apps](assets/catalog-void-apps-2026-12-25/first-screens.jpg)

## What was seen

| App | Void's version | Its maker's latest that day | Window's app ID |
| --- | --- | --- | --- |
| Firefox | `162.0.2_1` | 162.0.2 | `firefox` |
| Vivaldi | `8.3.4191.52+1_1` | 8.3.4191.64 | `vivaldi-stable` |
| Signal | `8.39.1_1` | 8.39.3 | `signal` |
| Telegram | `7.0.4_5` | 7.5.4 | `org.telegram.desktop` |
| LibreOffice | `26.8.3.1_2` | 26.8.4 | `libreoffice-startcenter` |
| GIMP | `3.2.8_3` | 3.2.8 | `gimp` |
| Kdenlive | `26.12.0_1` | 26.12 | `org.kde.kdenlive` |
| Syncthing | `2.2.0_1` | 2.2.0 | None: it has no window |
| Docker | `29.10.2_1` | 29.10.2 | None |

- **Install.** Each took one yes, and none was left with a setup to finish.
  Docker's ask listed its packages and the service it turns on. For the others
  it listed packages alone.
- **Open.** Each app with a window was started from its launcher entry, drew its
  first screen on Wayland, and was in the dock with its own icon. Signal and
  Telegram were taken as far as linking a phone and signing in. Nobody signed in
  to anything. Writer, Calc, Impress, Draw, Math and Base each opened from their
  own entries. Syncthing started with no window, and Syncthing Web UI then opened
  its page in the browser. Docker ran `hello-world`, and `busybox` with `--init`.
- **Update.** Void had no newer version of any that day. The same packages with a
  higher revision stood in for an update, one for each app: for LibreOffice its
  `libreoffice-common`, for Docker its `moby`. One yes updated all nine, and each
  app with a window opened again.
- **Remove.** Each took one yes. The app's own packages and its launcher entry
  were gone, and Docker's service was off. What each recipe lists of the app's
  own stayed and was named, with its size. The packages that only the removed
  app needed stay until the next update of everything, by design.
- **Icons.** Discover and the Command Launcher showed each app with the icon Base
  has of its package, before and after the install. Docker has none and is shown
  with the symbol of an app.
- **Notion.** The Command Launcher offered only the website. Software listed it
  under Apps, and Void's package below, under Other Void packages, as "Tabbed,
  tiling window manager".

![Discover with the new apps](assets/catalog-void-apps-2026-12-25/discover.jpg)

## Why Blender is left out

Void's Blender, `5.0.0_2`, drew no window. It ended with the Wayland error "a buffer
was committed before a configure was acknowledged", each time it was started.

CrowbarOS gives its desktop as `CrowbarOS:GNOME`. Where Blender finds `GNOME`
there, it draws its frame with `libdecor`, and on that path it draws into the
window before the compositor has said that it may. The protocol forbids that, and
Fulcrum ends the connection. Blender's source for 5.0.0 shows the same order, so
the cause is not the guest's graphics.

Both ways round that path opened it: `blender --no-window-frame`, and the variable
`ORIGINAL_XDG_CURRENT_DESKTOP=CrowbarOS`, which Blender reads first. A recipe can
give neither, since the launcher entry is Void's.

Blender 5.0 was also a year old, with 5.3 the latest, and Void builds it without
the parts that let its Cycles renderer use a graphics card. Blender's own release
is a `.tar.xz`, which a recipe cannot take.

## Why Telegram is there although Void is behind

Void's Telegram, `7.0.4`, is about five months behind its maker's `7.5.4`. Its maker's
release for Linux is a `.tar.xz` alone, which a recipe cannot take, so Void's package is
the one the catalog can have. It opened and asked for a sign-in.

## What does not work

Each of these but the last four is on the app's page. So is that LibreOffice comes in
English alone, and that Docker's service runs as root, forwards traffic between networks
and adds rules to the firewall.

- **Sharing the screen in a call.** CrowbarOS has no portal for it yet:
  `org.freedesktop.portal.Desktop` lists no `ScreenCast` interface in the guest.
  On a test page, Firefox asked, and the page got `NotAllowedError`. Vivaldi
  shared a tab, and its Window pane did not open. Signal's own window was made to call
  `getDisplayMedia` before any sign-in. It got `AbortError`, and Signal logged "No such
  interface org.freedesktop.portal.ScreenCast". Telegram was not tried. Its program
  names the same interface. No call was made in either.
- **Docker without root.** The person is not in the `docker` group, so `docker ps`
  was refused, and `sudo docker` is the way. Whoever is in that group can do
  anything on the machine without being asked. The recipe adds nobody to it, and
  the app's page says what joining it means.
- **`docker compose` and `docker buildx`.** They are separate Void packages.
  `docker build` worked without them.
- **Syncthing starting by itself.** It runs from when it is opened, and Void has no
  service for it. After a removal its processes still ran, and were named. Shut Down
  under Actions on its web page ended them, and its page in Software now says so.
- **Telegram's banner.** It says that it works in screen reader mode, because
  CrowbarOS turns on the accessibility of every Qt app.
- **Removing the Liberation fonts.** They stay after LibreOffice is removed, since
  XBPS counts them among the fonts that `foot` needs. The recipe came to say so
  after this run.
- **LibreOffice installed by hand.** Void's `libreoffice` brings parts the recipe does
  not name. The refusal named `libreoffice`, `libreoffice-postgresql` and
  `libreoffice-xtensions`. Once those were removed, one yes removed LibreOffice with the
  eight packages of its own that were there before. With Writer alone there, the app
  could be removed, or installed whole and then removed.
- **Docker installed by hand.** With Void's `docker` package there, the app cannot be
  removed until that package is. The refusal says that `docker` needs it.

## What each app keeps

- Firefox's profile is in `~/.config/mozilla`, not in `~/.mozilla`. The recipe
  names both.
- Vivaldi downloaded a media library to `~/.local/lib/vivaldi`.
- Docker's images, containers and volumes stay in `/var/lib/docker`. While it was
  installed it turned on IP forwarding and added its own firewall rules.
- `~/.local/share/kdenlive` holds the person's work beside the app's own files. Its
  source for 26.12.0 puts the clips of its Library in `library`, reads title templates
  from `titles`, and keeps a copy of each project in `.backup`. Its downloads of color
  tables and wipes land in `luts` and `lumas`, where people put their own too. The recipe
  names those five as the person's work and the app's own paths one by one. With a clip in
  `library` and an effect saved, a removal to the Trash took the effect, left the clip
  and said that the person's work can be there.
- GIMP keeps the pictures that were open when it crashed in `~/.config/GIMP/3.2/backups`,
  and offers them at its next start. No crash was tried. The recipe names that folder as
  the person's work, with each folder for brushes, presets, scripts and the like.
- LibreOffice keeps a copy of each document as it was before the last save in
  `~/.config/libreoffice/4/user/backup`, with nothing turned on for it.
- Not known: what Signal and Telegram write once a person has signed in.

### What a removal to the Trash took

Each app was given something of the person's, then removed with `--trash`.

| App | What was made | What happened to it |
| --- | --- | --- |
| LibreOffice | A changed document, a template, and a line in the macro module | The document's backup copy, the template and the macro stayed. Nothing went. The folder was named before and after. |
| GIMP | A brush, saved by GIMP | It stayed, and its folder was named. The settings and caches went. |
| Vivaldi | A note | It went with the profile. The removal says that notes are there. |

LibreOffice, installed again, had the template and the macro. With its settings file
moved away it wrote its first macro module over the changed one, so its folder stays
whole.

### What of the person's is under each path a recipe keeps

This covers every recipe of the catalog that keeps something, those of the
[other](catalog-vendor-apps-2026-12-25.md) [two records](catalog-makers-apps-2026-12-25.md)
too. Each path was looked into by itself, and each folder below it, in the program's
source, its package or its maker's own page. For Spotify and Slack the package says
little, and nobody signed in to them. The makers' programs were read as they were that
day, so a later version can keep more.
"Spared" is in the recipe's `work`, and stays. "Told" is in its `holds`, which people see
before they choose the Trash. What is in no row is the app's own: caches, logs, state and
what it gets again by itself.
[`kept_paths.toml`](../../libs/crowbar-actions/tests/kept_paths.toml) says it path by path,
and a test compares it with the recipes. [The recipe guide](../../libs/crowbar-actions/recipes/README.md#the-persons-own-work)
has the folders spared.

Kdenlive's color tables and wipes, `luts` and `lumas`, are spared because a project names
each by its place on the disk. Codex's keys are named and not spared: the sign-in goes
with the same yes, and both can be put back from the Trash.

| App | Kept paths | What of the person's is there | Spared or told |
| --- | --- | --- | --- |
| Antigravity CLI | 15 in `~/.gemini/antigravity-cli` | Settings, sign-in, conversations, past prompts, plugins, skills. Plans, notes and pictures beside them | Told. Those beside them spared |
| Brave | `~/.config/BraveSoftware`, `~/.cache/BraveSoftware` | Settings, open tabs, bookmarks, history, passwords, cards, addresses, extensions and website data. The keys of Brave Wallet, Rewards, playlists, AI chats and memories | Told |
| ChatGPT | 10 in `~/.config/Codex`, 2 in `~/.cache` | Settings, tools it downloaded, and what its browser saved: bookmarks, history, passwords, addresses, website data. Worktrees, images and open documents beside them | Told. Those beside them spared |
| Claude Code | `~/.claude.json`, 30 in `~/.claude` | Settings, sign-in, plugins, memories, sessions, plans, attachments, earlier versions of files. Instructions, rules, output styles, agents, skills, commands, workflows and themes. Worktrees beside them | Told, those in the second sentence as what the person wrote for it. Worktrees spared |
| Claude Desktop | 29 in `~/.config/Claude` | Settings, sign-ins, extensions, sessions, data of websites in its preview. What longer tasks made beside them | Told. What tasks made spared |
| Codex | 38 in `~/.codex` | Settings, keys in `.env` and `secrets`, sign-in, plugins, memories, sessions, attachments, and the ChatGPT app's automations. Instructions, agents, skills, prompts, rules and themes. Worktrees and images beside them | Told, those in the second sentence as what the person wrote for it. Those beside them spared |
| Cursor | `~/.config/Cursor`, 17 in `~/.cursor` | Settings, extensions, plugins, sign-in, chats, plans, earlier versions of files, unsaved text, website data. Rules, skills, commands, agents, hooks and snippets. Worktrees and canvases beside them | Told, those in the second sentence as what the person wrote for it. Those beside them spared |
| Firefox | `~/.config/mozilla`, `~/.mozilla`, `~/.cache/mozilla` | Settings, open tabs, bookmarks, history, passwords, cards, addresses, extensions and website data. Tab notes, AI chats and memories | Told |
| GIMP | 28 in `~/.config/GIMP/3.2`, `~/.cache/gimp` | Settings, shortcuts, saved colors, units, tags, sizes saved as templates, and the custom gradient. Brushes, presets, scripts, plug-ins, extensions, modules and pictures from a crash beside them | Told. Those beside them spared |
| Google Chrome | `~/.config/google-chrome`, the Agent's profile | Settings, open tabs, bookmarks, history, passwords, cards, addresses, extensions and website data. The Agent's sign-ins | Told |
| Kdenlive | `~/.config/kdenliverc`, `~/.cache/kdenlive`, 18 more in `~/.local/share` | Settings, shortcuts, effects, layouts, clip jobs, presets for projects, renders, proxies and slideshows, what the person downloaded, and object masks in the cache. Library, titles, project copies, color tables and wipes beside them | Told. Those beside them spared |
| LibreOffice | None | Backup copies, templates, macros, AutoText, dictionaries, databases, gallery | The whole folder spared |
| Microsoft Edge | `~/.config/microsoft-edge`, 2 in `~/.cache` | Settings, open tabs, bookmarks, history, passwords, cards, addresses, extensions and website data. Workspaces and collections | Told |
| Obsidian | `~/.config/obsidian` | Settings, sign-in, data of websites in its web viewer, earlier versions of notes, and notes in the sandbox vault, which Obsidian itself empties when it is opened again. Other vaults are elsewhere | Told |
| Ollama | `~/.ollama` | Settings, models the person made, skills, the sign-in key, past prompts | Told |
| Signal | `~/.config/Signal` | Settings, messages and the files in them | Told |
| Slack | `~/.config/Slack` | None known beside settings and the sign-in | Told |
| Spotify | `~/.config/spotify`, `~/.cache/spotify` | None known beside settings, the sign-in and saved music | Told |
| Syncthing | `~/.local/state/syncthing` | Settings, a changed look of its web page among them, and this machine's key. The synced folders are elsewhere | Told |
| T3 Code | `~/.config/t3code-v2`, 7 in `~/.t3` | Settings, sign-in, themes, workflows, data of websites in its preview, and threads with their pictures, recordings and other files. Worktrees and projects beside them | Told. Those beside them spared |
| Telegram | `~/.local/share/TelegramDesktop` | Settings, sign-in, messages not sent yet, saved pictures and videos. Data of the websites it opens in itself, such as mini apps and payment pages, on a machine that has WebKitGTK, which its package does not bring | Told |
| Visual Studio Code | `~/.config/Code`, `~/.vscode-shared`, 3 in `~/.vscode` | Settings, extensions, plugins, sign-in, snippets, chats, memories, earlier versions of files, unsaved text, website data. Prompts, instructions and agents for every project, in `User/prompts` of `~/.config/Code` | Told |
| Vivaldi | `~/.config/vivaldi`, `~/.cache/vivaldi`, `~/.local/lib/vivaldi` | Settings, open tabs, bookmarks, history, passwords, cards, addresses, extensions and website data. Notes, mail, calendars, contacts, feeds, workspaces | Told |
| Zed | `~/.config/zed`, `~/.local/share/zed`, `~/.cache/zed` | Settings, snippets, themes, instructions, prompts, extensions, threads, unsaved text | Told |
| Zen | `~/.config/zen`, `~/.zen`, `~/.cache/zen` | Settings, open tabs, bookmarks, history, passwords, cards, addresses, extensions and website data. Spaces, boosts, mods | Told |

## What was not tried

- Anything behind a sign-in, and a real call.
- ARM64.
- A machine with a graphics card. The guest draws in software.
- A thread that starts Firefox or Vivaldi. Nothing keeps it from the person's
  profile.

The guest ran CrowbarOS built from `main` at `c5e166cd4` with these recipes, at
1600×1000 in Nullkeel Dark. LibreOffice installed by hand and what a removal takes of
Kdenlive were tried in a second guest. The three removals to the Trash, Signal's screen
sharing and Syncthing's Shut Down were tried in a third. After that the recipes came to
spare the extensions and modules put in GIMP and Kdenlive's color tables and wipes, and
to name more of what goes. This was read from the programs and not tried again.
