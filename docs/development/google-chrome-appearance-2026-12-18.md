# Google Chrome and the desktop's appearance — December 18, 2026

Google Chrome was started on Base, on real hardware with an RTX 5060, with
throwaway profiles. The desktop's appearance was then changed under it
([issue #1373](https://github.com/crowbaros/crowbaros/issues/1373)). Chrome
reads the portal's `color-scheme` for its own window and for web content, and
follows each change while it runs. CrowbarOS writes no Chrome file and needs
none.

## What the run used

- **Base:** built from `main` at `2b2dd482`. Fulcrum and the launcher had been
  replaced with builds from an unmerged branch. The portal backend, the
  `crowbar` command and the recipes were the image's. Nothing in
  `base/portal/` has changed on `main` since.
- **Google Chrome:** `159.0.8154.112`, installed with
  `crowbar vendor-apps install google-chrome` from the shipped recipe.
- **The portal:** Void's `xdg-desktop-portal` 1.22.1 with Base's backend,
  which serves `org.freedesktop.appearance` `color-scheme` and `contrast`.
- **The display:** one 3840 × 2160 monitor, captured with `grim`.

Each case started Chrome as the person, in the apps' environment, with
`--user-data-dir` set to a new folder under `/tmp`, and with
`--no-first-run --password-store=basic --disable-sync`. A case that tested a
browser setting wrote only that preference into the new profile's
`Default/Preferences` before the first start. The page was a local file. Its
title reported the media queries `prefers-color-scheme`, `prefers-contrast`,
`forced-colors` and `prefers-reduced-motion`, and it updated on each change.
The desktop was changed with `crowbar appearance set`. The result was read
from the window title in the shell's snapshot, and from the luminance of
Chrome's toolbar and page in a capture taken 3 seconds after the portal
reported the new value.

## What was seen

| Profile | Desktop | Chrome's window | Web content |
| --- | --- | --- | --- |
| New, as Chrome makes it (`GTK` theme, `Device` mode) | Dark, then Light, then Dark, live | Dark, light, dark | `dark`, `light`, `dark` |
| New, restarted | Light | Light | `light` |
| `Qt` theme | Dark, then Light, live | Dark, light | `dark`, `light` |
| `Classic` theme, `Device` mode | Dark, then Light, live | Dark, light | `dark`, `light` |
| A custom color, `GTK` or `Classic` | Dark, then Light, live | Dark, light, tinted green | `dark`, `light` |
| `Classic`, `Light` mode | Dark, then Light | Light both times | `light` both times |
| `Classic`, `Dark` mode | Light, then Dark | Dark both times | `dark` both times |
| `GTK`, `Light` or `Dark` mode | Each, then the other | Follows the desktop | Follows the desktop |
| New, with no session bus | Dark, then Light | Light both times | `light` both times |
| New, during a 30-second desktop preview of Nullkeel Light | Dark saved | Dark | `dark` |

Chrome makes a new profile with `extensions.theme.system_theme` set to 1, its
`GTK` theme. With that theme, a `Light` or `Dark` mode saved in the profile
changed nothing. Only `Classic` with an explicit mode kept Chrome on its own
choice. That is the person's opt-out, and it is Chrome's own setting.

Without a session bus Chrome stayed light on a dark desktop, so the portal is
what it follows. Canceling the preview left Chrome dark. The appearance
revision was the same before and after.

### High contrast, motion and accent

- **High contrast:** with `contrast` at 1, pages still matched
  `prefers-contrast: no-preference` and `forced-colors: none`. Chrome's tab
  strip changed slightly and its toolbar did not: on Dark the tab strip went
  from 42 to 37, and on Light from 224 to 231. With no session bus the same
  change left Chrome's pixels as they were. Fulcrum's frame around the window
  changed in both runs.
- **Reduced motion:** the saved switch was on throughout. Pages matched
  `prefers-reduced-motion: no-preference`. The portal has no key for it.
- **Accent:** Chrome's binary names the portal's `accent-color` key. Base's
  backend does not serve it. Chrome's window kept its own gray on a theme with
  a pink accent. Chrome with an accent from the portal was not tested.

### Captures

Each capture is cropped to Chrome's window and Fulcrum's frame.

| Desktop dark | Desktop light, same window | `Classic`, `Light` mode, desktop dark |
| --- | --- | --- |
| ![Chrome draws dark on a dark desktop](assets/google-chrome-appearance-2026-12-18/1-follows-dark.jpg) | ![The same window draws light after Light is saved](assets/google-chrome-appearance-2026-12-18/2-follows-light-live.jpg) | ![Classic with Light mode stays light on a dark desktop](assets/google-chrome-appearance-2026-12-18/3-classic-light-mode-on-dark.jpg) |

| A custom color, desktop dark | No session bus, desktop dark | Dark saved, Light previewed |
| --- | --- | --- |
| ![A custom green color in Device mode draws dark](assets/google-chrome-appearance-2026-12-18/4-classic-color-on-dark.jpg) | ![With no session bus Chrome draws light](assets/google-chrome-appearance-2026-12-18/5-no-session-bus-on-dark.jpg) | ![Chrome keeps the saved dark during a preview](assets/google-chrome-appearance-2026-12-18/6-dark-during-light-preview.jpg) |

## Left untouched

CrowbarOS wrote no file of Chrome's, so there is nothing to turn off or
remove. No case started Chrome with the person's own profile. Chrome writes its crash reports under `~/.config/google-chrome/Crash Reports`
whatever `--user-data-dir` says. Each case ended by signaling the browser, and
each wrote a report there. The run's 19 reports were moved out afterwards, and
the folder's older reports were left in place.

## Not run

- An accent served through the portal, which Base's backend does not offer.
- A theme from the Chrome Web Store. The `Classic` case with a custom color
  stands in for a theme the person chose.
- Chromium, which Base ships. That is
  [issue #937](https://github.com/crowbaros/crowbaros/issues/937).
- The windowed guest. This record is from real hardware only.
