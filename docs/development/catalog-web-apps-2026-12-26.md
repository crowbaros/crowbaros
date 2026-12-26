# The catalog's eight web apps, and Google Chrome removed — December 26, 2026

Discord, Zoom, WhatsApp, Microsoft Teams, Notion, Linear, Figma and Todoist were
each installed from the catalog, opened and removed on CrowbarOS in the graphical
guest ([issue #1815](https://github.com/crowbaros/crowbaros/issues/1815)). All
eight opened in a window of their own and drew their first screen. Google Chrome
was installed, opened and removed in the same guest, since
[its own record](google-chrome-on-base-2026-11-30.md) does not cover the removal.
What was tried with [Tailscale's permission](#tailscales-permission) is here too.
Nobody signed in to anything.

## The web apps

Each app's window ID begins with `chrome-` and ends with `-Default`. The table
has what is between.

| App | Address it opens | Where that led | Window ID, middle part | First screen |
| --- | --- | --- | --- | --- |
| Discord | `https://discord.com/app` | `discord.com/login` | `discord.com__app` | Log in, by password or QR code |
| Zoom | `https://app.zoom.us/wc/home` | `app.zoom.us/wc/` | `app.zoom.us__wc_home` | Sign In, Sign Up and Join Meeting |
| WhatsApp | `https://web.whatsapp.com/` | The same page | `web.whatsapp.com__` | The QR code that links a phone |
| Microsoft Teams | `https://teams.microsoft.com/` | `login.microsoftonline.com` | `teams.microsoft.com__` | Microsoft's sign-in |
| Notion | `https://app.notion.com/` | `app.notion.com/login` | `app.notion.com__` | Log in |
| Linear | `https://linear.app/login` | The same page | `linear.app__login` | Log in |
| Figma | `https://www.figma.com/files` | `www.figma.com/login` | `www.figma.com__files` | Sign in |
| Todoist | `https://app.todoist.com/app` | `app.todoist.com/auth/login` | `app.todoist.com__app` | Log in |

- **Browser.** Chromium `159.0.8154.58_1` from Void, which was the default.
- **Install.** None raised an ask. Each got a launcher entry and an icon. Linear's
  and Figma's icons came with the recipe, and the other six were read from the
  website.
- **Open.** Each was started from the Command Launcher with no browser window open.
  The window kept its ID when the page led elsewhere, so the dock showed each with
  its own icon. All eight then opened again beside an open Chromium window, each
  with its own place in the dock.
- **In Google Chrome.** Its terms were not accepted, so it was opened first with
  `--no-first-run`. With that Chrome open and the default browser, all eight opened
  in it, with the same window IDs and dock icons. With no Chrome open, the ones that
  were tried [did not](#what-does-not-work).
- **Remove.** None raised an ask. The launcher entry, the icon and the record were
  gone, and a list of the files in those folders, without `mimeapps.list` and lock
  files, was the same as before the first install. Each removal said that the browser
  keeps the site's data and sign-in, and Chromium's profile still held a database of
  each site but Discord. For Discord and Todoist, the launcher was looked at again and
  offered to install them.

## Google Chrome

| | Google Chrome `159.0.8154.112` |
| --- | --- |
| Install | The file matched the SHA-256 in Google's index. No signature was checked. No ask was raised |
| First start, from the launcher | Google's terms, in a window with no app ID, with Cancel and Accept. They were not accepted |
| Started with `--no-first-run https://example.org` | The page, in a window with the ID `google-chrome`, and Chrome's icon in the dock |
| As the default browser | `crowbar default-apps set browser google-chrome.desktop` made it so |
| Remove | `~/.local/share/crowbaros/apps/google-chrome`, `~/.local/bin/google-chrome`, the launcher entry and the icons were gone. The launcher offered to install it |
| What stayed | `~/.config/google-chrome`, named with its size and what it can hold. `~/.cache/google-chrome` stayed too, and was not named |
| Default browser afterward | Chromium again. Discord, which had opened in Chrome while that was the default, opened in Chromium |

## What does not work

- **Sharing a window or the whole screen in a call.** CrowbarOS has no portal for
  it yet. A test page of its own, opened as a web app in Chromium, asked to share.
  The Window and Entire Screen panes did not open. A tab of an open browser window
  could be shared. With no such tab the list was empty, and closing the dialog gave
  the page `NotAllowedError`. The pages of Discord, Zoom and Microsoft Teams in
  Software say that the screen can't be shared, and not that a tab can. No call was
  made in any of them.
- **A web app in a Google Chrome that was never set up.** With Chrome as the
  default browser, not open and its terms not accepted, seven of the web apps showed
  Google's terms and no window of their own. Todoist was not tried that way.
  Starting Chrome with `--no-first-run` once did not change that for the next start.
- **Finding Zoom in the launcher with Enter alone.** A search for `zoom` puts
  Display Scale first and Zoom second.

## Tailscale's permission

Tailscale's setup runs `tailscale set --operator=<person>` as root, so the person can
manage it without root. Whether a removal could take that back with
`tailscale set --operator=` was tried on Void's `1.106.4_1`, always signed out.

| State | `tailscale set --operator=` as root |
| --- | --- |
| Service running | Worked, and `tailscale set` as the person was then refused |
| Run a second time, with nothing to clear | Worked |
| At once after the service was started, six times, with nothing to clear | Worked each time |
| While `tailscale up` waited for a sign-in | Worked |
| Service stopped with `sv stop` | Failed after 2 seconds: "Failed to connect to local Tailscale daemon" |
| Service turned off with `crowbar services disable` | Failed the same way |

With that command as `[[void.undo]]` in the guest's recipe and the service stopped,
the removal ended with that error and Tailscale was still installed. A second removal
went through without the command. So the recipe names no such command, and
[the recipe guide](../../libs/crowbar-actions/recipes/README.md#the-apps-from-void)
says why.

Before a sign-in the permission was gone as soon as the service stopped. After a
removal with the recipe as it ships, the package installed by itself did not give it
back. The same happened when the machine restarted between the install and the
sign-in: Sign in was refused, Tailscale's page in Software said that it isn't fully
set up, and after the setup was repeated, with one yes, Sign in gave the address.
Tailscale's source for 1.106.4 saves its settings once someone has signed in, so from
then on the permission stays in `/var/lib/tailscale`. That was read and not tried.

## What was not tried

- Anything behind a sign-in, a real call, and a notification from any of the
  websites. Zoom asked to show them as it opened.
- Brave, Microsoft Edge and Vivaldi as the browser of a web app, and a web app
  installed while one of them or Google Chrome is the default.
- Google Chrome after its terms are accepted, and an update of it.
- ARM64, and a machine with a graphics card. The guest draws in software.

The guest ran CrowbarOS built from `main` at `4e869617b7`, on kernel 6.18.71, at
1600×1000 in Nullkeel Dark.
