# Shared appearance cases

[`identities.rs`](identities.rs) saves each case through the
[revision store](../../../README.md#saved-revisions). The action library,
theme store, launcher service and shell use the same cases. Each has the
same built-in preferences. They vary the catalog entry, the selected
background and the actual source of the displayed wallpaper. The images
share the same dimensions, pixel revision and RGBA values. Only the first
eight bytes of their headers identify the origin.

| Active ID | Theme background | Header | Source | Background marked in the switcher |
| --- | --- | --- | --- | --- |
| `nord` | `signal-feather.png` | `CBWPBG02` | Bundled | Signal Feather |
| `tokyo-night` | `signal-feather.png` | `CBWPBG02` | Bundled | Signal Feather |
| `nord` | `quiet-signal.png` | `CBWPBG02` | Bundled | Quiet Signal |
| `nord` | `quiet-signal.png` | `CBWPBG02` | Bundled, different revision | None |
| `nord` | `quiet-signal.png` | `CBWPPH02` | Personal | None |
| `nord` | `quiet-signal.png` | `CBWPRG01` | Ambiguous | None |
| `nord` | `quiet-signal.png` | No file | Built-in preference | Signal Feather |
| `harbor` | `signal-feather.png` | No file | Built-in preference, custom art has the same name | None |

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
