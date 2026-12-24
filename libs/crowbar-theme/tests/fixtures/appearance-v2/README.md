# Appearance saved by version 2

Version 2 of the saved appearance wrote every file here. The upgrade tests in
[`upgrade.rs`](../../upgrade.rs) and the library tests in
[`library.rs`](../../library.rs) read them, so the reader of the older format
is held to what it really wrote. Nothing writes this format anymore. Do not edit
the files: a record's name is the SHA-256 of its bytes.

Each folder except `catalog` is one `appearance/` folder. Its `shown.json` is
not part of the format. It holds what version 2 displayed for that record. Only
`folder` is the person's own choice where Studio Mode drew neutral folders.

| Folder | What the person had chosen |
| --- | --- |
| `plain` | Nord with a bundled picture, motion on and larger text |
| `locks` | An accent, fonts, icons and a cursor locked across themes, over different choices for Tokyo Night |
| `adjustments` | Choices for Nord and Nullkeel Light alone, beside two locks |
| `studio` | Studio Mode over Nullkeel Light |
| `high-contrast-dark`, `high-contrast-light`, `high-contrast-studio` | The high contrast switch over Nord, Warm Paper, and Warm Paper with Studio Mode |
| `apps-palettes` | A palette of its own for Editor, Foot and Ghostty |
| `apps-unchanged` | Foot and Ghostty left as they are |
| `glass`, `classic` | The styles that no longer exist, with fine-tuning |
| `paper` | Warm Paper, after Nullkeel Paper and Nord, each with its own background |
| `pins` | Pinned and removed history, with a picture for each change |
| `reset` | A recovery made by an Agent |

`catalog` is a whole `crowbaros/` folder. It has an installed release with a
Warm Paper variant and a selected second edition, a personal theme and a copy of
Nord in the older tone names, and the separate list of favorites.
