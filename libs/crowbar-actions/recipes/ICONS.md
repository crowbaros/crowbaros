# The catalog's icons

Each icon is `<name>.svg` or `<name>.png` beside the recipe `<name>.toml`, and
Base ships it with the recipe. The names and logos are the trademarks of their
owners. They are here to identify each app. They do not say that its owner has
anything to do with CrowbarOS, or approves of it.

An icon goes in only with a row below: where it comes from, at one commit, and
the licence of that source, which lets this repository pass the file on. That
licence gives no right to the trademark.

A maker's own rules on its logo are a separate matter. The second table lists
the apps whose makers' published rules were read and ask for permission or set
terms. Their icons are left out. The published rules of
[Figma](https://www.figma.com/using-the-figma-brand/) and
[Linear](https://linear.app/brand) allow their logos to name them truthfully and
unchanged, as they do here. The rules of Anthropic and OpenAI cover
`claude-code.svg` and `codex.svg` too, which were here before those rules were
read. The rules of the other makers in the first table were not checked.

Each file is kept byte for byte as its source has it. The licences
are in [`icons.LICENSE`](icons.LICENSE) and
[`ghostty.LICENSE`](ghostty.LICENSE).

## Icons

| Icon | Source | Commit | Source's licence |
| --- | --- | --- | --- |
| `antigravity-cli.svg` | [lobehub/lobe-icons](https://github.com/lobehub/lobe-icons), `packages/static-svg/icons/antigravity-color.svg` | `c71762f85b4eb965f369de91a1063cd5cebbd623` | MIT |
| `claude-code.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/claude-ai.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `codex.svg` | [lobehub/lobe-icons](https://github.com/lobehub/lobe-icons), `packages/static-svg/icons/codex-color.svg` | `c71762f85b4eb965f369de91a1063cd5cebbd623` | MIT |
| `cursor.svg` | [simple-icons/simple-icons](https://github.com/simple-icons/simple-icons), `icons/cursor.svg` | `8bfa5320cbdd23ae5160ec5bb74e8464d1f48480` | CC0-1.0 |
| `figma.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/figma.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `ghostty.png` | [ghostty-org/ghostty](https://github.com/ghostty-org/ghostty), `images/gnome/256.png` | tag `v1.4.0` | MIT |
| `google-chrome.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/google-chrome.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `linear.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/linear.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `obsidian.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/obsidian.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `ollama.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/ollama.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `slack.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/slack.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `spotify.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/spotify.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `tailscale.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/tailscale.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |
| `zed.svg` | [simple-icons/simple-icons](https://github.com/simple-icons/simple-icons), `icons/zedindustries.svg` | `8bfa5320cbdd23ae5160ec5bb74e8464d1f48480` | CC0-1.0 |
| `zen.svg` | [homarr-labs/dashboard-icons](https://github.com/homarr-labs/dashboard-icons), `svg/zen-browser-dark.svg` | `a3b1928ca23eb004d33577c7473474aeb0d58bef` | Apache-2.0 |

The dashboard-icons file `svg/codex.svg` is the logo of another program named
Codex, so OpenAI's comes from lobe-icons.

`ghostty.png` is also the launcher icon that Ghostty's recipe names in
`desktop.icon_file`.

## Apps whose icon is from Void

An app in Void's packages with no icon here is shown with the one Base has of
its package, in [`/usr/share/crowbaros/void-apps`](../../../docs/development/void-apps.md#in-base).
`SOURCES.tsv` there names where each one is from and its licence. The rules of
these apps' makers on their logos were not checked.

| App | Package |
| --- | --- |
| `firefox` | `firefox` |
| `gimp` | `gimp` |
| `kdenlive` | `kdenlive` |
| `libreoffice` | `libreoffice-common` |
| `signal` | `Signal-Desktop` |
| `syncthing` | `syncthing` |
| `telegram` | `telegram-desktop` |
| `vivaldi` | `vivaldi`, drawn by Void's `papirus-icon-theme` |

## Apps with no icon here

Once installed, each of these but Docker has its own icon: an app brings it, and
a web app's is read from its website on the person's machine. Docker has no
window, so it keeps the symbol of an app.

| App | Why |
| --- | --- |
| `1password` | [1Password's terms](https://1password.com/legal/terms-of-service) give no licence to use its trademarks. |
| `brave-browser` | [Brave's terms](https://brave.com/terms-of-use/) allow no use of its logos without its written consent. |
| `chatgpt` | [OpenAI's brand rules](https://openai.com/brand/) allow its logos only on its own terms or with its permission. |
| `claude-desktop` | [Anthropic's trademark rules](https://www.anthropic.com/legal/trademark-guidelines) allow its logos only in material it approves beforehand. |
| `discord` | [Discord's brand rules](https://discord.com/branding) ask for permission beyond the uses they list, which are for Discord's own users and servers. |
| `docker` | [Docker's trademark guidelines](https://www.docker.com/legal/trademark-guidelines/) allow its logos only after it authorizes the use. |
| `microsoft-edge` | [Microsoft's trademark rules](https://www.microsoft.com/en-us/legal/intellectualproperty/trademarks) allow no product icon without a licence. |
| `microsoft-teams` | [Microsoft's trademark rules](https://www.microsoft.com/en-us/legal/intellectualproperty/trademarks), as for Edge. |
| `notion` | [Notion's trademark rules](https://notion.notion.site/Notion-Trademark-Usage-Guidelines-9826313c686a4f6e9d8a48347162714b) allow only the uses its brand guidelines or an agreement approve. |
| `t3-code` | [Its policy](https://github.com/pingdotgg/t3code/blob/0f4bd85402e3c7c91b45c5aaa47c8795f889b53c/TRADEMARK.md) keeps its icons out of its MIT licence. |
| `todoist` | [Todoist's terms](https://www.todoist.com/terms) allow no use of its graphics without its authorization. |
| `vscode` | [Microsoft's rules for this icon](https://code.visualstudio.com/brand) do not allow it beside the app's name. |
| `whatsapp` | [WhatsApp's brand rules](https://www.meta.com/brand/resources/whatsapp/whatsapp-brand/) allow only the files on its own site, on its terms. |
| `zoom` | [Zoom's terms](https://www.zoom.com/en/trust/terms/) give no right to use its logos. |
