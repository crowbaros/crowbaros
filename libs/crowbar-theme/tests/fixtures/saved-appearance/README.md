# Shared appearance cases

[`identities.rs`](identities.rs) saves each case through the
[revision store](../../../README.md#saved-revisions). The action library,
theme store, launcher service and shell use the same cases. Each has the
default preferences. They vary the theme, its background and the actual source
of the displayed wallpaper. A case takes two changes to reach, except where the
second would change nothing. The images
share the same dimensions, pixel revision and RGBA values. Only the first
eight bytes of their headers identify the origin.

| Active ID | Theme background | Header | Source | Background marked in the switcher |
| --- | --- | --- | --- | --- |
| `nord` | `signal-feather.png` | `CBWPBG02` | Bundled | Signal Feather |
| `tokyo-night` | `signal-feather.png` | `CBWPBG02` | Bundled | Signal Feather |
| `nord` | `quiet-signal.png` | `CBWPBG02` | Bundled | Quiet Signal |
| `nord` | `signal-feather.png` | `CBWPBG02` | Bundled with the theme before it | None |
| `nord` | `quiet-signal.png` | `CBWPPH02` | Personal | None |
| `nord` | `quiet-signal.png` | `CBWPRG01` | Ambiguous | None |
| `nord` | `quiet-signal.png` | No file | Built-in wallpaper | Quiet Signal |
| `harbor` | `signal-feather.png` | No file | Built-in wallpaper, custom art has the same name | None |

The saved record separates the selected background from the picture
on screen. A bundled picture gets a mark only while its revision matches
the selected design's `background_revision`. Personal and unidentified
pictures keep their own origin, even if their pixels match a bundle.
With no separate pixels, the switcher checks which entries resolve to
the shell's own artwork. A custom image with a built-in filename gets
no mark when Viewer restores the built-in wallpaper.

The launcher sends the identity and bounded pixels without a personal
path. The shell checks that the received picture still matches the
expected revision. In `appearance get`, `custom_wallpaper` reports whether
the record refers to stored pixels of any of the three origins.
`wallpaper_origin` distinguishes them and reports `built-in` when there
is no pixel file. The action compares `wallpaper_revision` with
`background_revision` for bundled pixels and reports the switcher's mark
in `selected_background`.

`normalized_choice` compares saved choices and decoded pixels across
independent accounts while excluding paths and random picture revisions.
`normalize_revision` checks the returned revision against the saved
header before replacing it with a fixed value for comparison.

## One account through the desktop

Run the [foundation journey](../../../../../docs/appearance/roadmap.md#1-foundation)
from the repository root on a Linux development host with the
[interface build dependencies](../../../../../.github/workflows/ci.yml).
Use a normal user account and run Python 3 without `-O`.

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
python3 libs/crowbar-theme/tests/fixtures/saved-appearance/journey.py
```

[The driver](journey.py) gets the programs and test executables from
Cargo's JSON output. The Interface job runs it when a participating
package or one of its inputs changes and on the weekly run. It passes
`--interface-packages` to reuse the same Cargo features as the app tests.
The command-line checks use Theme Studio's headless build.

The driver starts the participants in a private directory
with a temporary home and sockets. The clients use the normal read-only
system catalog and a private personal catalog. Five test functions marked
`appearance_journey_*` need this driver. Ordinary Settings tests also
exercise the selection, failed save, motion, Studio Mode and stale draft
without the driver.

1. Theme Studio extracts Harbor from a generated image and saves it
   with a second image. A file size limit on one command interrupts the
   first save during staging. History stays empty. The launcher and shell
   read the defaults.
2. Studio Settings chooses Classic, Compact density and large dock
   icons, Minimal effects and the second picture. It locks large Inter
   across themes and gives Harbor semibold JetBrains Mono. A writer
   holding the lock prevents Save. The draft survives. After retry,
   the person changes only reduced motion and turns Studio Mode on and
   off. Before each Save, check that the shell has the complete draft
   and its pixels while the command still reads the saved revision.
   At each revision, compare Settings, the shell's transferred
   pixels, the frame command sent to a test peer, a newly opened Viewer,
   the terminal query and the generated Foot and Ghostty background colors.
3. Preview Light in Settings and leave Appearance. Check that Harbor
   returns while Settings keeps the draft. Preview Light from the command
   line and verify the command's trial ID. Cancel and check the
   returned revision. Repeat with a connected editor killed during Preview.
   Both previews use the interface lock with Light's default monospace.
   Both paths must keep the style choices and restore Harbor before expiry.
   Check the desktop revision, saved history, file contents, permissions
   and modification times.
4. Refuse a missing design. Apply Nord from the command line while
   Settings has a different draft. Saving the stale draft must fail.
   Discover the actions with `crowbar describe` and use the Agent's
   `--json --input -` convention to read Nord and undo its revision.
5. Remove a managed palette to simulate incomplete application updates.
   Restart the launcher and shell peers. Check the repaired palette,
   Harbor's second picture and the motion choice. Enable high contrast.
   Repeat both previews. Verify that the frame, palette and apps follow
   the light and dark high contrast choices. Stop both peers and run
   recovery from the terminal. Verify both access preferences survive
   while the original style, density, overrides and bundled fonts return.

The check uses GPUI test windows, the launcher's request handlers and
a synthetic Agent thread hint. A live conversation, a real Fulcrum
frame, physical shortcuts, screen lock, terminal rendering and visual
continuity across outputs still need separate observation. Run the
[graphical lab](../../../../../lab/void/README.md) only when requested.
