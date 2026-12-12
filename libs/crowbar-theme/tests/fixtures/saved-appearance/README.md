# What each reader makes of a saved appearance

## Catalog identity and wallpaper source

[`identities.rs`](identities.rs) pairs the same schema-1 preferences with
different `current-theme.json` snapshots and `wallpaper.rgba` headers.
The action library's `appearance::load_identity`, the store's
`ThemeStore::load_identity`, the launcher service and the shell run the same
cases. The files with pixels have identical dimensions, revisions and RGBA
bytes. Only the header's first eight bytes identify their origin.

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

The active ID and the theme's own background come from `load_active`, with
its existing preference for a newer `appearance.json`. The wallpaper is a
separate choice. Viewer marks a personal picture and catalog apply marks a
bundled background. Catalog apply records the pixel revision in
`current-theme.json` as `background_revision`. A theme-only switch can keep
the displayed pixels. The switcher marks a bundled background only when
its saved revision matches the header. A missing or malformed revision
leaves the background unmarked. With no pixel file, the switcher checks
which entries resolve to the shell's own artwork. A custom image with a
built-in filename gets no mark when Viewer restores the built-in wallpaper.
Base installs the shared wallpaper files in the shell's asset folder.
The store also recognizes older installations with a copy in each built-in
theme's `backgrounds/` folder. The test reproduces that layout with a
personal override of the same theme ID and filename.

An earlier writer could have put either source in an unmarked file.
The readers leave those pixels in place for the person to keep across
themes or replace by following the theme. Neither the header nor a matching
name gives permission to export an image.

All four readers agree on the identity in every row above. They still have
different jobs. The action library checks the preferences strictly. The store
can fall back when it cannot read them. The shell gets the active catalog
entry with its path removed and the wallpaper header through the launcher.
It checks the header against the pixels for the same revision before
displaying them. A missing origin in a launcher reply means ambiguous.
The launcher's account boundary also requires the person to own the file.
Both it and the store reject links and retry an open that raced a replacement.
The existing `appearance get` response reports the family (`dark` for every
row) and whether a pixel file exists (`custom_wallpaper`). That flag is true
for all three origins.

## Schema-1 preferences

[`readers.json`](readers.json) records what each reader makes of
`$XDG_CONFIG_HOME/crowbaros/appearance.json` alone. Each reader runs the
whole table, so a change to how the file is read shows up as a changed row.

A row has the input's name in `input`, the file's text in `file` (`null` for
no file), and `padded_to` where the text is followed by spaces up to that many
bytes. The other fields are the readers:

| Field | Reader | What its text says |
| --- | --- | --- |
| `write_path` | The actions library's `appearance::load_preferences`, which every save reads first, and the `crowbar` command and Studio Settings with it | `saved:` and the four settings, `nothing saved; shown:` and what `appearance get` answers, or `refused,` with the error's kind and its text |
| `theme_store` | The theme store's `ThemeStore`, which the portal, the launcher service, and every app's theme read through | `active:` is what `load_active` gives with no `current-theme.json` beside the file. `kept:` is what the file holds after a theme with no backgrounds is applied over it |
| `shell_through_launcher` | The shell, on Base, where the launcher service reads the file and replies with its JSON | `saved:` and the four settings, or `nothing read; at start:` and what the shell shows when its first read gives nothing |

The tests are `the_write_path_reads_a_saved_appearance_as_the_readers_table_says`
in `libs/crowbar-actions`, `the_theme_store_reads_a_saved_appearance_as_the_readers_table_says`
in this crate, and `the_shell_reads_the_launchers_reply_as_the_readers_table_says`
in `apps/shell`.
The shell's launcher test gives the reply the launcher service gives for the
file: its JSON, a refusal for text that is not JSON or a file over 64 KiB, and
no preferences for no file.

The readers do not agree on every row. The table records what each does. It
does not say which is right.
