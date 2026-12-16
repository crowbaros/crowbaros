# Editor

Editor opens one tab per path passed to `crowbaros-editor`. With no paths it
opens an empty document. Files and other desktop clients can use `xdg-open`
for plain text, Markdown, and JSON. Editor reads UTF-8 regular files up to
32 MiB. A dot beside a tab name marks unsaved edits.

| Keys | Action |
| --- | --- |
| Ctrl+N, Ctrl+O | Create a tab, or choose a document in Files |
| Ctrl+S, Ctrl+Shift+S | Save, or choose a folder and file name for Save as |
| Ctrl+Tab, Ctrl+Shift+Tab | Switch to the next or previous tab |
| Ctrl+W, Ctrl+Q | Close a tab or quit, with confirmation for each unsaved document |
| Ctrl+Z, Ctrl+Shift+Z | Undo or redo |
| Ctrl+X, Ctrl+C, Ctrl+V | Cut, copy, or paste through the desktop clipboard |
| Ctrl+F | Find text, then Enter or Shift+Enter to move between matches |
| Ctrl+H | Type the search text, press Enter, type its replacement, then press Enter to replace the next match |
| Ctrl+G | Go to a line by its one-based number |
| Ctrl+Shift+P | Switch between the buffer and Markdown preview |
| Alt+L, Alt+Z | Toggle line numbers or soft wrap |
| Esc | Cancel a prompt |
| Ctrl+Enter | Confirm discarding edits in Editor or replacing an existing name in Files |

Files asks before replacing an existing name. Editor resolves paths on
open and inspects the destination returned by Save as. It writes a
temporary file in the same folder, syncs it and rechecks the destination
before renaming the file and syncing the folder. A detected change leaves
the draft open. New names use an atomic no-replace rename. For an existing
file, the last check and rename are separate operations.

Opening, inspecting and writing files run off the UI thread. Edits made
during a write remain unsaved. The buffer and syntax colors follow the
active CrowbarOS theme.

## Text size and weight

In Studio Settings, open [Appearance → Customize → Typography](../studio-settings/README.md#typography).
The interface font controls tabs and tools. Use the monospace font to
change the document text. Save the choices to see them in the open
editor. The file stays the same.

| Small, Regular | Large, Bold |
| --- | --- |
| ![Small document text beneath a large toolbar](docs/assets/code-small.webp) | ![The same toolbar with larger, bold document text](docs/assets/code-large.webp) |

## Build and run on Void

From this directory, with the GPUI build dependencies used by Base installed:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --locked
../../target/release/crowbaros-editor README.md Cargo.toml
```

From the repository root, run `lab/void/desktop_check.py --only editor`
to [review seven captures](../../lab/void/README.md#review-an-editor-change)
of a Markdown edit, a cancelled close, preview, Save and reopen.

The full `lab/void/desktop_check.py` builds Editor in Base’s
Void build root, boots the image, and exercises file association, keyboard
editing, saving, and closing on Fulcrum. The run directory contains the Dark
and Light captures, `desktop.log`, and `results.json`.
