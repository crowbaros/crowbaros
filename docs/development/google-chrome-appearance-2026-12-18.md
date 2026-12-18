# Google Chrome and the desktop's appearance — December 18, 2026

Google Chrome was started on Base, on real hardware with an RTX 5060, with
throwaway profiles. The desktop's appearance was then changed under it
([issue #1373](https://github.com/crowbaros/crowbaros/issues/1373)). Chrome
reads the portal's `color-scheme` over the session bus for its own window and
for web content, and follows each change while it runs. CrowbarOS writes no
Chrome file and needs none.

## What the run used

- **Base:** built from `main` at `2b2dd482`. Fulcrum and the launcher service
  had been replaced with builds from an unmerged branch. The portal backend,
  the `crowbar` command and the recipes were the image's. Nothing in
  `base/portal/` changed on `main` between `2b2dd482` and `54f31b4f`, the
  commit this record was written on.
- **Google Chrome:** `159.0.8154.112`, installed with
  `crowbar vendor-apps install google-chrome` from the shipped recipe.
- **The portal:** Void's `xdg-desktop-portal` 1.22.1 with Base's backend,
  which serves `org.freedesktop.appearance` `color-scheme` and `contrast`.
- **The display:** one 3840 × 2160 monitor, captured with `grim`.

Each case started Chrome as the person, in the apps' environment, with
`--user-data-dir` set to a new folder under `/tmp`, and with
`--no-first-run --password-store=basic --disable-sync`. A case that tested a
browser setting wrote only the preferences it tested into the new profile's
`Default/Preferences` before the first start:

| Setting | Preference |
| --- | --- |
| Theme: `Classic`, `GTK`, `Qt` | `extensions.theme.system_theme`: 0, 1, 2 |
| Mode: `Light`, `Dark` | `browser.theme.color_scheme2`: 1, 2 |
| Custom color | `browser.theme.user_color2`: `0xFF2E7D32` as a signed 32-bit integer |

No setting was chosen in Chrome's settings page.

The test page was a local file whose title reported the media queries
`prefers-color-scheme`, `prefers-contrast`, `forced-colors` and
`prefers-reduced-motion`, and updated on each change. The desktop was changed
with `crowbar appearance set`. The preview was made with
`crowbar theme preview` and ended with `crowbar theme cancel`. The result was
read from the window title in the shell's snapshot, and from pixels in
Chrome's tab strip, its toolbar and the page in a capture taken 3 seconds
after the portal reported the new value.

## What was seen

| Profile | Desktop | Chrome's window | Web content |
| --- | --- | --- | --- |
| New, as Chrome makes it (`GTK` theme, `Device` mode) | Dark, then Light, then Dark, live | Dark, light, dark | `dark`, `light`, `dark` |
| New, first started with Light already saved | Light | Light | `light` |
| `Qt` theme | Dark, then Light, live | Dark, then light | `dark`, then `light` |
| `Classic` theme, `Device` mode | Dark, then Light, live | Dark, then light | `dark`, then `light` |
| A custom color, `GTK` or `Classic`, `Device` mode | Dark, then Light, live | Dark, then light, tinted green with `Classic` | `dark`, then `light` |
| `GTK`, `Light` or `Dark` mode | Dark, then Light, live, and the reverse | Follows the desktop | Follows the desktop |
| `Classic`, `Light` mode | Dark, then Light, live | Light both times | `light` both times |
| `Classic`, `Dark` mode | Light, then Dark, live | Dark both times | `dark` both times |
| A theme extension, `GTK` or `Classic` | Dark, then Light, live, then started again | The theme's red frame and toolbar throughout | `dark`, then `light`, then `light` |
| New, with no session bus | Dark, then Light | Light both times | `light` both times |
| New, during a 30-second desktop preview of Nullkeel Light | Dark saved | Dark | `dark` |

Chrome makes a new profile with `extensions.theme.system_theme` set to 1, its
`GTK` theme. Explicit modes were tried with the `GTK` and `Classic` themes.
With `GTK`, a `Light` or `Dark` mode changed nothing. With `Classic`, the mode
kept Chrome's window and web content on Chrome's own choice. That is the
person's opt-out, and it is Chrome's own setting.

The theme extension was unpacked with only a `theme` section in its manifest
and loaded through Chrome's DevTools `Extensions.loadUnpacked`. Chrome showed
"Installed theme", saved it as the profile's theme and kept it after a
restart. Web content still followed the desktop under it.

Without a session bus Chrome stayed light on a dark desktop. For a dark
desktop Base also sets GTK 3's dark preference in `settings.ini`, and Chrome
did not take dark from it. With no session bus, Chrome falls back to light.

Canceling the preview left Chrome dark. The
[saved revision](../../libs/crowbar-theme/README.md#saved-revisions) was the
same before and after, so the preview saved nothing.

### High contrast, motion and accent

- **High contrast:** with `contrast` at 1, pages still matched
  `prefers-contrast: no-preference` and `forced-colors: none`. Chrome's
  toolbar kept its color. Its tab strip moved a few steps: from 42 to 37 on
  Dark and from 224 to 231 on Light, in 8-bit values at one point. With no
  session bus the same change left Chrome's pixels as they were. Fulcrum's
  frame around the window changed in both runs.
- **Reduced motion:** the saved switch was on throughout. Pages matched
  `prefers-reduced-motion: no-preference`. Base's backend does not serve the
  portal's `reduced-motion` key, so this does not show whether Chrome reads it.
- **Accent:** Chrome's binary names the portal's `accent-color` key. Base's
  backend does not serve it. Chrome's window kept its own gray on a theme with
  a pink accent.

### Captures

Each capture is cropped to Chrome's window and Fulcrum's frame.

| Desktop dark | Desktop light, same window | `Classic`, `Light` mode, desktop dark |
| --- | --- | --- |
| ![Chrome draws dark on a dark desktop](assets/google-chrome-appearance-2026-12-18/1-follows-dark.jpg) | ![The same window draws light after Light is saved](assets/google-chrome-appearance-2026-12-18/2-follows-light-live.jpg) | ![Classic with Light mode stays light on a dark desktop](assets/google-chrome-appearance-2026-12-18/3-classic-light-mode-on-dark.jpg) |

| `Classic` with a custom color, desktop dark | No session bus, desktop dark | Dark saved, Light previewed |
| --- | --- | --- |
| ![A custom green color in Device mode draws dark](assets/google-chrome-appearance-2026-12-18/4-classic-color-on-dark.jpg) | ![With no session bus Chrome draws light](assets/google-chrome-appearance-2026-12-18/5-no-session-bus-on-dark.jpg) | ![Chrome keeps the saved dark during a preview](assets/google-chrome-appearance-2026-12-18/6-dark-during-light-preview.jpg) |

| A theme extension, desktop dark | The same profile started again, desktop light |
| --- | --- |
| ![The red theme over a dark page](assets/google-chrome-appearance-2026-12-18/7-extension-theme-on-dark.jpg) | ![The red theme kept over a light page](assets/google-chrome-appearance-2026-12-18/8-extension-theme-light-restart.jpg) |

## Left untouched

CrowbarOS wrote no file of Chrome's, so there is nothing to turn off or
remove. It starts no reload, so no reload can fail. No case started Chrome
with the person's own profile.

Chrome keeps its crash reports under its configuration folder,
`~/.config/google-chrome/Crash Reports`, whatever `--user-data-dir` says.
Each case before the theme extension cases ended by signaling the browser, and
each wrote a report there. Those 19 reports, found by their creation times
and by the throwaway profile each names, were deleted. The folder's 8 older
reports were left as they were. The theme extension cases set
`CHROME_CONFIG_HOME` to a folder under `/tmp`, and wrote no report into the
person's home.

## Not run

- An accent or reduced motion served through the portal. Base's backend
  offers neither key.
- A theme installed from the Chrome Web Store itself.
- Chrome's settings page. Each setting was written into a new profile.
- Chromium, which Base ships. That is
  [issue #937](https://github.com/crowbaros/crowbaros/issues/937).
- The windowed guest. This record is from real hardware only.
