# Files

Files (`crowbaros-files`) is the default file manager in CrowbarOS.
It reads folders on demand and follows the desktop theme while open.

Choose **Ask Agent** from a file or folder's context menu or press
Ctrl+Shift+A. Check the selected paths and choose a project, draft or
thread in the [quote window](../shell/README.md#ask-agent). With nothing
selected the shortcut uses the current folder. In the
[folder's own menu](#features) it always asks about that folder. Files
supplies paths only.
This action is unavailable in Trash and when picking files for another app.

Choose **Send to device…** from a normal selection or press Ctrl+Shift+S to
open Transfer with the selected file and folder paths. The action is hidden in
Trash and picker mode.

## Open With

**Open** starts the default app for a file's type. To use another app this
time, choose **Open With…** from the file's context menu. The list starts
with the default app, marked **Default**, and then has the other installed
apps that take the type, by name. An app that takes plain text is there for
source code too. No app is marked when the type has no default, or when the
default is an app that does not open files. Choosing an app leaves the default
as it was. **Change default apps…** opens
[Default Apps](../studio-settings/README.md#default-apps) in Studio Settings.

With several files selected, the list has only the apps that take all of
them and marks a default they share. The files open together, up to 64 at
once. An app that takes one file at a time starts once for each.

**Other apps…** lists the other installed apps that open files, for a file
with an unusual type. An app that opens no file, such as Calculator, or only
links is not listed. When no installed app takes the type, Files says so and
offers the same way on. If an app does not start, the footer names it and gives the reason.
Up, Down and Tab move through the list and Enter opens. Escape or **Back**
goes back one step.

**Open With…** is not offered for folders, for a selection that includes one,
in Trash or when picking files for another app.

## Picking files

The desktop portal opens Files in picker mode for requests such as Attach
in the Agent drawer and Choose image in Studio Settings. The picker stays
above the requesting Wayland window and closes if that window goes away.
Space previews a selection. Escape from the browser, Cancel and closing
the window leave the caller's selection empty. Browsing in the picker
leaves saved preferences alone. Archives are selected as files.

**Open** a file with Enter, a double-click or the action button. Ctrl+click
and Shift+click select several when the caller allows it. In that case,
Ctrl+A selects all the listed files or folders the caller accepts.
Ctrl+Enter confirms the selection. Ctrl+L accepts a local path.
Press Ctrl+3 for the thumbnail grid and Ctrl+2 to return to the list.

![Choosing Caldera in the Files grid on One Light](docs/assets/open.webp)

**Save** in a folder with the name at the bottom of the window. Type over
the selected part of the name to keep its extension. Tab moves between
the name and the browser. Choosing a file or entering its path with Ctrl+L
fills in the name. Editing the name cancels any pending location lookup.
Press Enter in the name field or click Save. For an
existing file, review the name and choose Replace or press Ctrl+Enter.
Escape backs out of that review. Files checks the destination again and
asks for a fresh choice if it changed. It returns the full path it checked,
with the containing folder resolved. The calling app writes the file.

![Reviewing an existing filename with Replace and Go back](docs/assets/replace.webp)

In a small Save window, the current folder and Up button stay above the
browser. The name, Cancel and Save stay together below it. Use Ctrl+L
to go to another folder. When [Theme Studio](../theme-studio/README.md#export-a-theme)
asks for an export destination, enter an unused folder name. **Save**
returns the choice for review. Even if you choose **Replace** for an
existing file, Studio refuses the name and leaves that file alone.

## Features

- **Three views**: Finder-style Miller columns (`Ctrl+1`), a detail list with
  item counts, sizes, and modified dates (`Ctrl+2`, default), and a preview
  grid with image thumbnails (`Ctrl+3`). Thumbnails are for still images, and
  stop at a budget of 64 megapixels, about 256 MB decoded, a pane. Files learns
  an image's size from the start of its file, and never decodes a GIF or an
  animated WebP, since every frame would be decoded. HEIC photos keep their
  icon in the grid.
- **Inspector pane**: Live preview of images up to 40 megapixels and of
  text/code files,
  file metadata, and a primary `Open folder` / `Open` / `Restore` action
  (`Ctrl+I` to toggle). For a still picture, the inspector also shows the
  saved wallpaper source and whether it is pinned. **Pin as wallpaper**
  saves a private copy of the normalized pixels. **Follow theme wallpaper**
  returns to the current design's last background. Files checks the picture
  against its preview before and after decoding. A missing, replaced or
  unverified image leaves the saved choice alone. These actions are
  unavailable in Trash and in the file picker.
- **HEIC photos** show in the inspector and in quick preview, turned as Viewer
  shows them. Files reads the size from the start of the file and refuses a
  photo above 40 megapixels or 16,384 pixels on a side. Then
  [Viewer](../viewer/README.md) decodes it in a process of its own, within its
  limits on time and memory, and gives Files a copy of at most 1,280 pixels on
  the longer side. Files reads one photo at a time, and stops a read when you
  move to another file or close Files. A damaged or oversized photo and an
  image sequence keep the icon. Files tries a photo it could not show again
  when its file changes or you select it again. Pinning a wallpaper and
  creating a theme take the other formats.
- **Context menu**: Right-click an item to open its menu at the pointer, or
  press Alt+Enter to scroll the selected item into view and open its menu
  beside it. The menu moves only as far as it must to stay in the window, and
  scrolls when the window is too short for it. The item stays marked while the
  menu is open. Right-click another item to open its menu instead. Escape or a
  click outside closes the menu and returns to the file list. The file picker
  has no context menu.
- **Folder menu**: Right-click empty space in a folder, or press Alt+Enter
  with nothing selected, for **New folder**, **Paste** while the clipboard
  holds files, **View**, **Sort**, **Show hidden files**, **Open terminal
  here** and **Ask Agent**. In a split it opens for the pane you clicked.
  **New folder**, **Paste**, **Open terminal here** and **Ask Agent** use the
  folder named at the top, even while an item is selected. **View**, **Sort**
  and **Show hidden files** change every pane, as they do in the toolbar.
  **View** and **Sort** open the toolbar's choices in the same place, and
  Escape there goes back to the menu. In Columns, the menu opens from the
  current folder's column and from the space after the last column. The other
  columns have no menu. Before a folder has opened, or when it can't be opened,
  the menu has just **View**, **Sort** and **Show hidden files**. A folder
  whose items are on screen keeps the whole menu while it reloads. Search
  results have **View** and **Show hidden files**, and Recents and Trash have
  **View**.
- **Create theme…** starts an unsaved theme in [Theme Studio](../theme-studio/README.md)
  from one picture. Use the context menu or Ctrl+Shift+P. You can also drag
  the picture into an open editor to replace its selected image. In a narrow
  list, Files makes room for names by hiding dates first, then sizes. The
  inspector still shows both. The creation action is unavailable in Trash
  and in the picker. See the [picture menu](docs/assets/create-theme.webp)
  and [a drop beside the inspector](docs/assets/drop-theme.webp).
- **Space quick preview**: Instant full-size preview overlay for images,
  text/code files, and folder contents.
- **Sidebar**: `HOME` directories, pinned folders (`Ctrl+P`), `Views`
  (`Recents` and `Trash` with restore), `Drives`, and the `?` shortcuts sheet.
- **Split pane**: Side-by-side browsing (`Ctrl+Alt+N`, `Tab` to switch).
- **Safe file operations**: Copy, cut, paste, duplicate, rename, new folder,
  and FreeDesktop Trash with restore. You can browse while an operation runs.
  The footer names the operation until it finishes, then the panes refresh.
  Files and Viewer use [crowbar-fs](../../libs/crowbar-fs/README.md) for Trash and restore.
  Operations never replace an existing target. On a filesystem without atomic
  no-replace rename, files and links need hard link support and folder moves
  are refused. A copy is built under a hidden name,
  `.crowbaros-files-<pid>-<n>.partial`, and appears under its own name only when
  whole; if Files is killed mid-copy, that hidden copy is left for the person to
  delete. A move or a trash between filesystems removes the original only once
  the copy is whole, and keeps it if it changed meanwhile. Copied files drop
  setuid and setgid, as `cp` does. Files does not copy pipes, sockets, or devices, and
  never reads them for a preview.

- **Transfers between windows**: Copy or cut the selection in Files and paste it
  into a folder in another Files window. Files offers the desktop
  `text/uri-list` and `x-special/gnome-copied-files` formats. Other apps
  can paste the selection. Files also reads local file URIs from other apps
  and moves them when their GNOME or KDE clipboard marker says cut.
  Drag a selected item to copy the selection to another app, a folder, or a
  directory pane. Copies and moves use a free name when the destination name
  is occupied.

- [**Show in Files**](../../base/launcher/README.md#open-a-file-link)
  on a file link in the Agent's answer opens its
  containing folder and selects the item. An archive stays intact.
  On a link to a folder, both **Open** and **Show in Files** open that folder.
  If the item is hidden, the other hidden files stay out of the listing
  until you choose to show them.

- **Copy full path** puts the absolute path of each selected item on the
  clipboard as plain text, for a terminal, an editor or a message. Use the
  context menu or Ctrl+Alt+C. With several items selected, each path starts
  on its own line, in the order shown. The path is exact: spaces and other
  characters are not quoted or escaped, and a line break in a name is copied
  too. Files refuses a path with a name that isn't valid UTF-8 and leaves
  the clipboard as it was.
  The text replaces files you copied or cut earlier, so Files no longer
  offers to paste them. The action is unavailable in Trash and in the picker.

- **Archives**: Select files and folders with Ctrl-click, Shift-click, or
  Shift+Up/Down. Choose **Compress…** and pick ZIP or Zstandard tar. A single
  item keeps its name with the archive extension appended. Multiple items
  share an archive named `Archive.zip` or `Archive.tar.zst`.
- **Extract here** opens the extracted folder beside the archive. Files handles
  `.zip`, `.tar`, `.tar.gz`, `.tgz`, and `.tar.zst` archives opened from
  the desktop. If you navigate away during extraction, Files keeps your place.
  When a name is occupied, extraction picks a free folder name and compression
  reports the collision. Both operations show bytes processed and a Cancel
  button. Files archives regular files and folders and refuses links and special
  files.


## Icons

Choose the [icon treatment and folder color](../studio-settings/README.md#icons)
in Studio Settings. The sidebar, columns, list, grid, inspector, quick
preview and file picker follow the saved choice while open.

In Files and the picker, the header buttons tell assistive technology
which view and sort order are active and whether the inspector is open.
Back and Forward report when they are unavailable.

In List, Grid and Columns, a short bar marks each selected item. A
dashed outline follows the keyboard within a selection. Press **Ctrl+L**
to enter a path. The marks stay in place while you type. The picker
uses the same cues. Files shows scissors beside items you cut and
keeps their names at full contrast.

| Selected range in List | Cut items in Grid |
| --- | --- |
| ![Bars mark Artwork and Drafts. The keyboard outline surrounds Drafts.](docs/assets/contrast-range.webp) | ![Scissors mark Artwork and Drafts. The keyboard outline surrounds Reference.](docs/assets/contrast-grid.webp) |

[The same list in High Contrast Light](docs/assets/contrast-rows.webp)

Documents, Downloads, Music, Pictures and Videos have distinct folder
symbols. A video file keeps a play symbol without a folder tab. You can
tell them apart even with neutral colors.

| Outline | Solid | Duotone |
| --- | --- | --- |
| ![Outline folders with accent strokes](docs/assets/icons-outline.webp) | ![Solid blue folders with cutouts](docs/assets/icons-solid.webp) | ![Gold folders with two levels of ink](docs/assets/icons-duotone.webp) |

## Build and run on Void

Files uses the shell's copy of GPUI, `gpui-pre` 0.3.15 with our patches
(`third_party/gpui/gpui-source`, [patches](../../third_party/gpui/patches/README.md)), and the
bundled `Manrope` and `IBM Plex Mono` fonts in `libs/crowbar-ui/fonts/`. From this
directory:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --release --locked
../../target/release/crowbaros-files --version
```

Pass an optional path or `file://` URI to open directly at that location:

```sh
../../target/release/crowbaros-files ~/Code
```

## Keyboard shortcuts

| Input | Action |
| --- | --- |
| Arrows, Enter | Move selection, open folder or file |
| F6 | Move between the file list and the toolbar and sidebar |
| Tab / Shift+Tab, Down / Up | Move through the toolbar, sidebar, menu or confirmation |
| Enter / Space | Use the focused control |
| Space | Quick preview |
| Backspace | Parent folder |
| Alt+Left / Alt+Right | Back / Forward |
| Ctrl+1 / Ctrl+2 / Ctrl+3 | Columns / List / Grid view |
| Ctrl+L | Type a path |
| / | Search in current folder and below |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy, cut, paste |
| Ctrl+Alt+C | Copy the full path of each selected item as text |
| Ctrl+D | Duplicate selected item |
| Ctrl+Shift+C / Ctrl+Shift+E | Choose archive format (Z for ZIP, T for tar.zst) / Extract here |
| Ctrl+Esc | Cancel the running archive operation |
| F2 | Rename |
| Delete / Shift+Delete | Move to Trash / Delete permanently |
| Ctrl+Shift+N | New folder |
| Ctrl+P | Pin or unpin folder |
| Ctrl+H | Show or hide hidden files |
| Ctrl+I | Toggle inspector pane |
| Ctrl+Shift+P | Start a theme in Theme Studio with the selected picture |
| Ctrl+Shift+W | Pin one previewed picture as wallpaper, or show the inspector to check it |
| Ctrl+Alt+W | Follow theme wallpaper |
| Ctrl+Alt+N, Tab | Split pane, switch active pane |
| Alt+Enter | Open the menu beside the selected item, or the folder's menu when nothing is selected |
| Ctrl+Shift+T | Open terminal here |
| Ctrl+Shift+A | Ask Agent about the selected paths or current folder |
| Ctrl+Shift+S | Send the selected files or folders to Transfer |
| ? | Shortcuts help |
| Escape | Go back a step in Open With, or dismiss overlay, prompt, or search |
| Ctrl+Q | Quit |

## Licensing

Files' source is MIT ([LICENSE](LICENSE)). Its text field is `crowbar-ui`'s
`TextInput` ([`libs/crowbar-ui/src/text_input/`](../../libs/crowbar-ui/src/text_input/mod.rs)),
which adapts GPUI 0.2.2's input example and keeps its Apache-2.0 terms
([licenses/GPUI-APACHE-2.0](licenses/GPUI-APACHE-2.0)). Files uses the
Manrope and IBM Plex Mono fonts `crowbar-ui` embeds, which keep their OFL notices in
[`libs/crowbar-ui/fonts/`](../../libs/crowbar-ui/fonts/). Files draws the
[shared interface icons](../../libs/crowbar-ui/assets/icons/README.md).
