# Editor

Editor opens one tab per path passed to `crowbaros-editor`. With no paths it
opens an empty document. Files and other desktop clients can use `xdg-open`
for plain text, Markdown, and JSON. Editor reads UTF-8 regular files up to
32 MiB. A dot beside a tab name marks unsaved edits.

Use **Ask Agent** to quote selected text, including unsaved edits.
With no selection or in Markdown preview, Editor offers the saved file's
path. Check **To** in the [quote window](../shell/README.md#ask-agent)
before staging. Editor keeps the selection and leaves the file alone.

Right-click the document for Cut, Copy, Paste, Select All and **Ask Agent**.
A right-click inside the selection keeps it. Anywhere else, it moves the
caret there first. In a prose document, spelling suggestions come above
these. In Markdown preview the menu has **Edit** and **Ask Agent**. Ask Agent
only opens the quote window, and Escape closes the menu with nothing sent.

| Keys | Action |
| --- | --- |
| Ctrl+N, Ctrl+O | Create a tab, or choose a document in Files |
| Ctrl+S, Ctrl+Shift+S | Save, or choose a folder and file name for Save as |
| Ctrl+Tab, Ctrl+Shift+Tab | Switch to the next or previous tab |
| Ctrl+W, Ctrl+Q | Close a tab or quit, with confirmation for each unsaved document |
| Ctrl+Z, Ctrl+Shift+Z | Undo or redo |
| Shift+F10 or Menu | Open the menu at the caret, or in the middle of a preview |
| ↑, ↓ | Move through the menu |
| Enter or Space | Choose the marked item |
| Esc or Tab | Close the menu |
| Ctrl+X, Ctrl+C, Ctrl+V | Cut, copy, or paste through the desktop clipboard |
| Ctrl+F | Find text, then Enter or Shift+Enter to move between matches |
| Ctrl+H | Type the search text, press Enter, type its replacement, then press Enter to replace the next match |
| Ctrl+G | Go to a line by its one-based number |
| Ctrl+Shift+A | Ask Agent about a selection or file |
| Ctrl+Shift+P | Switch between the buffer and Markdown preview |
| Alt+L, Alt+Z | Toggle line numbers or soft wrap |
| Esc | Cancel a prompt |
| Tab or Shift+Tab, then Enter or Space | Choose Cancel or Discard when closing an unsaved document. Cancel starts focused. |
| Ctrl+Enter | Confirm discarding edits in Editor or replacing an existing name in Files |

Files asks before replacing an existing name. Editor resolves paths on
open and inspects the destination returned by Save as. It writes a
temporary file in the same folder, syncs it and rechecks the destination
before renaming the file and syncing the folder. A detected change leaves
the draft open. New names use an atomic no-replace rename. For an existing
file, the last check and rename are separate operations.

Opening, inspecting and writing files run off the UI thread. Edits made
during a write remain unsaved. The buffer and syntax colors follow the
desktop by default. In [Studio Settings → Apps](../studio-settings/README.md#application-colors)
choose a dark or light variant or a specific theme for Editor. Open
windows update together. In [Theme Studio](../theme-studio/README.md#edit-colors),
choose Keyword for keywords, functions, titles, properties and types.
String covers literals, Number includes booleans and constants, and
Comment includes documentation. Punctuation colors brackets, separators
and operators that the language identifies. The readable mapping checks
syntax on the canvas and the active line. High contrast takes precedence.

## Spelling

Editor checks US English offline in untitled documents and `.txt` files.
It checks Markdown prose in `.md` and `.markdown` files and in documents
named `README`, `CHANGELOG`, `CONTRIBUTING`, `AUTHORS`, `NEWS` or `LICENSE`.
Case does not matter. Save as applies the rules for the new name.
Code, configuration, unknown file types, find and replace fields and
read-only preview stay out. Link text is checked, link destinations and
code blocks are skipped.

Right-click a marked word or press **Shift+F10** or **Menu** at the word.
Choose a suggestion to replace that occurrence. **Ctrl+Z** undoes the
correction. **Ignore** lasts until you close the tab. **Add to Dictionary**
makes a word available in other writing fields too. Open the menu on a
learned word for **Remove from Dictionary**. Use **Studio Settings →
Input → Check spelling as I type** to turn checking off or back on.

A word you add in the Agent drawer becomes a suggestion in open documents.
Removing it here updates the drawer too. If a word fails to save, retry in
the menu or press Escape to keep editing. A missing or damaged dictionary
leaves typing and saving available. The Input page reports the problem.
After repair, the next edit retries checking.

Checks run in the background, starting with visible prose. They never
change the file or hold up Save. Each batch reads at most 256 lines or
64 KiB. On an unusually long physical line, Editor checks complete words
in the first 64 KiB and continues at the next line. Markup beyond the
limit can affect how later lines are understood.

## Text size and weight

One text size scales the tabs, the tools and the document text together.
Set it in Quick Settings, or in Studio Settings under
[Appearance → Customize → Typography](../studio-settings/README.md#typography).
Family and weight are still chosen for each font there: the interface font
draws tabs and tools, and the monospace font draws the document. The open
editor follows each change. The file stays the same.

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
Run `lab/void/interaction_timing.py` to [measure input response and scroll
smoothness](../../lab/void/README.md#measure-interaction-performance).

The full `lab/void/desktop_check.py` builds Editor in Base’s
Void build root, boots the image, and exercises file association, keyboard
editing, saving, and closing on Fulcrum. The run directory contains the Dark
and Light captures, `desktop.log`, and `results.json`.
