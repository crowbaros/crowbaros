# Viewer

Viewer (`crowbaros-viewer`, `com.crowbaros.Viewer`) opens images, PDFs, video and
audio in a native GPUI window. It follows CrowbarOS's theme and uses the shared
`crowbar-ui` typography and palette. In a window narrower than 1000 px it
draws its text at 13 px at most, so every control stays in reach at a
larger text size. Base registers Viewer as the default for
PNG, JPEG, GIF, WebP, BMP, TIFF, SVG, HEIC, AVIF, JPEG XL, PDF and the
[audio and video formats in its desktop entry](packaging/com.crowbaros.Viewer.desktop).

Large images open at a scale that shows the whole picture. Smaller images
open at actual size. The view fits the picture again on resize and
rotation until you set a manual zoom or choose Actual size. Use the arrows
to browse files in the same folder. **Image tools** groups Actual size,
Copy image, wallpaper and lock screen actions, **Create theme in Theme Studio** and image
metadata. Theme Studio receives the original picture only while the file
on disk is still the one Viewer opened. For a rotated picture, animation
frame or format Theme Studio cannot import directly, Viewer asks where to
save a PNG of the visible picture. In Markup, **Create theme…**
(`Ctrl+Shift+P`) saves the edit as a new PNG and opens that copy in Theme
Studio. Cancelling the save keeps the edit open. PDF pages use Poppler's
`pdfinfo`, `pdftoppm`, and `pdftotext` utilities and `qpdf` for outlines
and signed copies. Void supplies these in the `poppler` and `qpdf` packages.
Rendering and file reads run away from the UI thread. PDFs offer viewport-DPI
tiled rendering, page navigation, independently rendered thumbnails, a
toggleable outline rail, text search with inline on-page match highlights,
on-page text selection, and a selectable text panel. Search moves through
individual occurrences, including several on the same page, and shows the
current result with surrounding text. The page, text panel and search results
follow the same reading order. A match inside a word highlights the entire
word. Use the text panel to copy individual characters. Find checks up to
32 pages at a time and stops at 1,000 matches. If a page has unreadable
text coordinates, Viewer reports that it skipped part of the document.

`Tab` hides the titlebar, toolbar, footer and side rails, so only the
picture or page remains. Press `F` or double-click a picture or a blank
part of a PDF to enter or leave fullscreen. Double-click a word to select
it. The footer offers **Hide controls** and **Fullscreen**. Move the pointer
to the top of the window to get the controls back. `Esc` closes the shortcut
sheet, a prompt, an update, fullscreen and hidden controls one layer at a time.
While the footer is hidden, zoom,
position and outcomes such as a copy or a pinned wallpaper appear briefly in
a small notice at the bottom.

Animated GIF and WebP pictures play when they open, unless **Reduced motion**
is on in Studio Settings. Then they open paused on the first frame. Reduced
motion starts on. `Space` plays or pauses.
An animation with a fixed number of plays stops on its last frame.
Press `Space` to replay it. `.` and `,` pause and step one frame forward
or back, wrapping at either end. The footer shows the current frame.
For long animations, an ellipsis stands in for the total until Viewer
reaches the end. The frame stays as you rotate, copy or pin it.
Markup and area selection pause the animation on the frame in view.
Scroll vertically or pinch to zoom a picture around the pointer.
Drag to pan. On a PDF, Ctrl+wheel and a pinch zoom around the
pointer and keep the spot under it in place where the page can scroll that
far; a plain wheel scrolls the pages. `?` lists every shortcut.

Use **Ask Agent** to quote selected text from the current PDF page.
Without a visible selection Viewer offers the file path and, for PDFs,
the current page number. **Attach visible image** in the
[quote window](../shell/README.md#ask-agent) includes the picture or page
as it looked when you asked. Until you choose it, the pixels stay in Viewer.
Check the preview and **To** before staging. Escape cancels the quote.

**Ask Agent** is also in the right-click menu of a picture, PDF page or
recording, beside the actions for what you see:

| Right-click | The menu |
| --- | --- |
| A picture | Copy image, Ask Agent |
| A PDF page or the page text panel | Copy, Select All, Ask Agent |
| A recording | Play, Pause or Replay, Copy frame for a video, Ask Agent |

A page keeps its selected text. Right-clicking another page makes that page
the current one, and the quote names it. Shift+F10 or Menu opens the menu
from the keyboard, at the caret in the page text and otherwise in the middle
of the window. Use ↑ and ↓ to move, Enter or Space to choose and Escape or
Tab to close it. The shortcuts beside the rows work too. Closing it sends
nothing, and choosing Ask Agent attaches no picture. The grid, Markup, Select
area, Trim, Fill & Sign and comparisons keep their own controls and have no
such menu.

The [attachment](../../libs/crowbar-ui/README.md#visual-attachments)
fits within 1,920 pixels on its longest side and 2 MiB. Viewer keeps
the original detail for zooming, copying and saving.

Choose **Select area** and drag to ask about just that part of a picture
or page. With the keyboard, use the arrows to start and move a selection,
Shift+arrows to resize it and Enter to ask. **Mark up** uses the
[Screenshot tools](../shell/README.md#screenshots), including arrows,
text, crop and redaction. Ask Agent includes the flattened result of your
edits. The preview locates the selection in the original picture after
file orientation, before any turns in Viewer. A small preview can refer
to a region far across a panorama. PDF coordinates use the page resolution
at the zoom where you entered Markup. A crop keeps the detail from that
zoom. After a cut, the bounds enclose the remaining source pixels.
Inserted space alone has no source location.

Use **Save copy** to choose a new PNG in Files. The copy includes rotation,
edits and the selected area. Choose a fresh name even if another file
already has the suggested name. The original stays untouched. Escape clears
a selection, cancels the active gesture or leaves Markup. Confirm before
discarding unsaved edits.

![Caldera fitted to a compact Viewer window](docs/assets/fit.webp)

Single keys act while the picture or page has focus, never while you type in
a field or a button has focus.

| Keys | Action |
| --- | --- |
| Tab | Hide or show the controls |
| F or double-click | Fullscreen |
| Escape | Return from the grid or close the top layer, including an update |
| ? | Show keyboard shortcuts |
| Ctrl+O | Choose one or more files in Files. Cancel or a failed open keeps the current view |
| Ctrl+Shift+A | Ask Agent about a selection, edit or file |
| Shift+F10 or Menu | Open the menu for the picture, page or recording |
| Ctrl+Shift+L | Select an area to quote |
| Ctrl+E | Mark up a picture or PDF page |
| Ctrl+S | Save a new PNG copy through Files |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo in Markup |
| + / - or Ctrl+= / Ctrl+- | Zoom in / out |
| 0 / 1 or Ctrl+0 / Ctrl+1 | Fit / actual size |
| R or Ctrl+R / Shift+R | Rotate an image clockwise / counterclockwise |
| Left / Right | Browse sibling images or turn PDF pages. Pan sideways when a PDF is wider than the window |
| Up / Down | Scroll a PDF up or down |
| Alt+Left / Alt+Right | Previous / next file, including from a PDF |
| Ctrl+M | Switch between the open file and the grid |
| Arrows, Page Up / Down, Home / End | Move the grid selection |
| Ctrl++ / Ctrl+- | Enlarge / shrink grid tiles |
| Enter / Space | Open the selected tile |
| Delete / Ctrl+Z | Move to Trash / undo the last move |
| Ctrl+Shift+D | Toggle the comparison after an update |
| N / P | Next / previous sibling image or PDF page |
| Home / End | First / last picture, PDF page or playlist entry. In a single recording, seek to the start / end |
| Space | Play or pause an animation |
| . / , | Next / previous animation frame |
| I or Ctrl+I | Show or hide Image tools |
| Ctrl+C | Copy the image or selected text |
| Ctrl+Shift+W | Pin the image as wallpaper across themes |
| Ctrl+Alt+W | Follow theme wallpaper again |
| Ctrl+Shift+K | Pin the image or video frame as lock screen |
| Ctrl+Alt+K | Follow desktop wallpaper again on the lock screen |
| Ctrl+Shift+P | Create a theme from the picture in Theme Studio |
| Page Up / Page Down | Previous / next sibling image or PDF page at any zoom |
| Ctrl+G | Go to a PDF page |
| Ctrl+F | Find text in a PDF |
| F3 / Shift+F3 | Next / previous text match |
| Ctrl+B | Toggle PDF thumbnails |
| Ctrl+Shift+O | Toggle the PDF outline. Move between bookmarks with Up and Down, then press Enter to jump or Escape to return to the page |
| Ctrl+T | Toggle PDF text; opening it focuses keyboard selection |
| Ctrl+A / Shift+Arrows | Select text on the current PDF page |
| Ctrl+Shift+C | Copy the current PDF page's text |
| Ctrl+Shift+S | Open or leave Fill & Sign |
| Ctrl+Shift+T | Trim a video |
| Ctrl+Q | Quit |

## Proofing Lightbox

Choose **Compare…** (Ctrl+D) to add files to the picture, PDF page or
video frame in view. From an empty window, choose at least two files.
To compare two pages or moments in the same file, choose **Hold**
(Ctrl+Shift+B), go to the other page or frame, then choose **Compare**.
Holding a frame pauses playback. **Release** clears a held view.

| Keys | Action |
| --- | --- |
| 1 | Side by side |
| 2 | Swipe. Drag the divider or press Up / Down |
| 3 | Onion skin. Drag the opacity slider or press Up / Down. Space switches between the two images |
| 4 | Grid. Click any variant to select it |
| F6 | Focus or leave the swipe divider or opacity slider |
| Left / Right | Select a variant. In paired modes, the first item stays alongside the last other variant selected |
| Ctrl+= / Ctrl+- or wheel | Zoom all views together |
| Drag / Shift+arrows | Pan the zoomed views together |
| Ctrl+0 | Fit all views and reset pan |
| P / X | Pick one winner or reject the selection. Repeat to clear the mark |
| Ctrl+E / Ctrl+Shift+L | Mark up the selected variant or select an area |
| Ctrl+Shift+A | Review the decision in Quote |
| Ctrl+S | Save the selection to a new PNG |
| Escape | Leave the comparison and clear the marks |

Marks last for this comparison. **Ask Agent** opens Quote with the selected
variant's decision, path and page or timestamp. Choose the attachment in
Quote to include the frozen picture. When you ask about an edit or region,
review the flattened crop there. Check **To** before staging. A thread ID
suggests an existing destination and cannot authorize sending.

Select a picked image to **Pin as wallpaper** or open it in **Theme Studio**
with Ctrl+Shift+W or Ctrl+Shift+P. If the original no longer matches the
picture, save a new PNG for Theme Studio. **Updated · Compare** uses the
retained previous and current rasters in Swipe. Ctrl+Shift+D opens the same
comparison while the previous version is available.

```sh
crowbaros-viewer compare first.png second.png --mode swipe --thread example
crowbaros-viewer compare draft.pdf --page 3 clip.mp4 --at-ms 1250 still.png --mode grid
```

Choose `side-by-side`, `swipe`, `onion` or `grid` with `--mode`. Two items
default to side by side and larger sets to Grid. PDF pages start at 1
and video frames default to time zero. Place `--page` or `--at-ms` after
its file. Put all options before `--`, which treats each remaining argument
as a path, including names starting with a dash. Use `./-draft.pdf` to give
such a file a page number.

Viewer loads 2–12 local items in order on one background worker.
Together the frozen views can contain up to 80 million pixels.
An unreadable or oversized set leaves the open document in place.

## Folder grid and playlists

Open a folder to start in the grid. The grid lists regular files in filename
order, skips subfolders and symbolic links, and accepts up to 10,000 items.
If a folder is too large, open a file directly to view it on its own.
Click a tile or press Enter to view it. One worker loads up to three visible
previews per batch. The grid retains at most 192 previews, each up to
224 pixels on a side. Unavailable previews keep their filenames.

When you open one file, Viewer groups photos with videos, songs with videos,
and PDFs with other PDFs. Opening a video in a folder with audio selects
the music group, which skips album covers. The grid shows all supported files.
Selecting multiple files in Files or passing several paths starts a playlist
in the supplied order, including repeated files, without adding siblings.
Move across a video tile to scrub through a short strip of silent previews.
Leaving the tile cancels the request. Hovering never opens a player.
Audio tiles identify the media type.

**Move to Trash** uses the same [home Trash as Files](../files/README.md).
Deleting an open file advances to the next file or, at the end, the previous
one. Deleting from the grid keeps the grid open. **Undo** restores the most
recent move in this folder or playlist. If the original name is taken, the
restored file gets a copy name. Earlier moves remain in Trash in Files.

## Audio and video

Opening a local recording loads `libmpv` and starts paused.
Press Space to play or pause. Move over the timeline
to enlarge it and preview a nearby video frame. Click to seek. Vertical
marks show chapters. **Media tools** lists tracks and chapters and offers
the current video frame for copying, saving, the wallpaper, the lock screen
and Theme Studio.

| Keys | Playback action |
| --- | --- |
| F6 | Move focus between the timeline and the recording |
| Left / Right | Seek back or forward five seconds. Hold Shift for one second. |
| 0–9 | Jump to a tenth of the duration, starting at zero |
| , / . | Step one frame back or forward and pause |
| Page Up / Page Down | Go to the previous or next chapter |
| [ / ] / Backspace | Slow down, speed up or reset to normal speed |
| R | Toggle looping |
| Enter at the end | Play the next item in the current group or playlist |
| Up / Down or scroll | Change this player's volume up to 150% |
| M | Mute or unmute |
| A / C | Cycle audio tracks or subtitles |

Viewer can use embedded text subtitles and nearby SRT, WebVTT and ASS
files. For example, alongside `clip.mkv` use `clip.srt` or `clip.en.vtt`.
A language tag lets Viewer match the track to your preference. If the
audio is in another language, Viewer looks for subtitles in the desktop
language. Cycling past the last track turns subtitles off. Media tools
reports unsupported bitmap subtitles.

Viewer remembers the volume and language choices. Recordings longer than
five minutes resume where you left off. Reaching the end clears the saved
position. Viewer stores up to 128 positions under hashed file identifiers
in `$XDG_STATE_HOME/crowbaros-viewer/positions.json`. Without that setting,
the directory is `~/.local/state/crowbaros-viewer`.

A media window accepts MPRIS controls even when paused. While playing, a
visible window keeps its output awake. Closing the file releases both.

Ctrl+C copies the current frame at its source size. Ctrl+S saves a PNG in
Files. Ctrl+Shift+W pins it as wallpaper and Ctrl+Shift+P saves a copy to
open in Theme Studio. Ctrl+Shift+A offers the playback time in Quote.
Attach a frame explicitly or select a region with Ctrl+Shift+L.

## Trim a video

Choose **Trim** beside **Media tools** (Ctrl+Shift+T), or **Trim** on the card
of a finished recording, to cut the start and end off a video. Drag the two
handles or move them from the keyboard. The picture shows the frame at the
handle that moved, and the times under the track are to the millisecond.

| Keys in Trim | Action |
| --- | --- |
| Tab / Shift+Tab | Move between the track, the handles and the buttons |
| Left / Right on a handle | Move it by one frame. Hold Shift for one second. |
| Home / End on a handle | Move it to the start or end, as far as the other handle allows |
| I / O | Start or end at the frame in view |
| Space | Play what is kept, again from its start once it has ended |
| Left / Right elsewhere | Seek five seconds within what is kept. Hold Shift for one second. |
| , / . | Step one frame |
| Up / Down / M | Volume and mute |
| Ctrl+S | Save |
| Escape | Leave Trim |

**Save** makes `<name>-trimmed.mp4` beside the original. **Replace original**
moves the original to the Trash once the new file is whole, and gives the new
file its name, ending in `.mp4`. If another file already has that name, the new
one keeps `-trimmed` and Viewer says so. Until the new file is whole and
checked, the folder holds the original alone, also after Cancel, a full disk or
a crash. An original that changes while Viewer saves is left as it became, and
nothing is saved.

The new file begins and ends with exactly the frames at the handles, and holds
nothing of what was cut. It keeps every track of sound with its language, except
one that Viewer cannot read, as some phones write beside the ordinary one. It has
no subtitles and no chapters. Trim says which of these a video has. The new file
has none of the original's title, date or place. A turned video is saved the way it
is shown. One with an odd width or height gets a black row or column, since H.264
needs even ones. Ten-bit color stays ten-bit, as HEVC, without the HDR mastering
details.

Trim works on any video Viewer plays that says how long it is, except an AVI
that stores its frames out of order. Such a file does not say when they are shown. How long a save
takes depends on where the video is from. A recording that CrowbarOS encoded on
the processor is mostly copied. Everything else is encoded again, and so is a
recording made with an NVIDIA or VAAPI encoder. Viewer shows how much is done
and, once it can tell, about how long is left. On four processors:

| Length | Copied, 1080p | Copied, 4K | Encoded, 1080p | Encoded, 4K |
| --- | --- | --- | --- | --- |
| 1 minute | 4 s | 4 s | 29 s | 55 s |
| 5 minutes | 14 s | 16 s | 2 min 25 s | 4 min 20 s |
| 30 minutes | 1 min 20 s | 1 min 36 s | about 15 min | about 26 min |

These are for a moving test picture at 60 frames a second with FFmpeg 6.1. The
last row's encoding times are six times the five minute ones.

Viewer asks before it drops a trim that is not saved, when you leave Trim, open
another file or close the window. During a save it asks whether to stop. The
desktop's lock changes nothing and the save goes on. Turning the machine off
ends it and leaves the original.

## Live updates

Viewer watches the open file for saves and replacements with inotify.
A successful reload keeps the zoom, pan, image rotation and PDF page, moving to
the last page if the document became shorter. If a reload fails, Viewer
keeps the last good view and tries again on the next save.

During Markup, Trim, Fill & Sign, a comparison, a prompt or another operation, Viewer waits
to reload. An unsaved signature or text box still holds the current document
after **Done**. Save a copy and leave Fill & Sign to resume live updates.
Move to Trash and Undo are unavailable during edits.

Choose **Updated · Compare** to see the previous and current renderings
with the Swipe divider. **Done** returns to the document. Viewer keeps one
previous rendering in memory until you dismiss it, change pages, rotate,
open another file or receive another successful update.

## Fill & Sign

Open an unencrypted PDF and choose **Fill & Sign**. Click a spot on any
page, then choose **Text**, **Date** or **Signature**. Without a click, Viewer
places the item on the current page. Drag the item to move it or drag its
lower-right corner to resize it. Double-click a text box to edit it.
Dates use the local time and date format, falling back to YYYY-MM-DD.

Under **Library**, choose **Import…** and open a transparent PNG or a photo
of dark ink on plain white paper. For a photo, adjust **Paper threshold**
until the preview shows just the strokes. **Keep and place** saves the
cropped ink as a private PNG and adds it to the page. **Remove** asks for
confirmation and leaves existing placements intact. Viewer keeps up to 32
signatures in `$XDG_DATA_HOME/crowbaros-viewer/signatures/`, using
`~/.local/share` when the data home is unset. The folder and files have
owner-only permissions. Anyone with access to that account can reuse them.

| Keys in Fill & Sign | Action |
| --- | --- |
| Tab / Shift+Tab, Enter | Move between controls and activate one |
| T / D / S | Add text, today's date or a signature |
| I in the library | Import an image |
| Arrows / Home / End in the photo preview | Adjust the threshold or jump to its limits |
| [ / ] | Select the previous or next item across pages |
| Arrows / Shift+Arrows | Move or resize the selected item |
| Enter / Delete | Edit selected text or remove a selected item |
| Ctrl+S | Choose where to save a signed copy |
| Escape | Back out one step |

**Save copy…** suggests `<name>-signed.pdf` in Files. Choose a new name
if it already exists. Viewer works from the PDF opened at the start of
the session and never overwrites the original or another file. **Done**
returns to the original page and keeps the items in memory. Reopen
**Fill & Sign** to keep editing. Viewer asks before discarding unsaved
edits on close or when opening another document. Open the signed copy to
quote or mark up the filled page. The copy contains permanent page
content, including searchable text. A visual signature provides no
certificate or cryptographic proof of identity.

Viewer uses bounded `qpdf` workers with JSON v2 and page overlays to
preserve the original page graphics and selectable text. A copy can
contain up to 256 items and 24 MiB of decoded signature pixels. Each
signature fits within 1,536 pixels per side and 524,288 pixels in total.
Each text box holds one line up to 512 UTF-8 bytes in the bundled Manrope
font. Viewer refuses unsupported characters, PDF metadata reaching 8 MiB
and signed PDF output reaching 512 MiB.

## Build and run on Void

With Base's GPUI build dependencies, `poppler`, `qpdf`, `mpv`, `ffmpeg6`,
`libheif-tools`, `libjxl-tools`, `vips`, `libvips-heif` and `libvips-jxl`
installed, from this directory:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --locked
../../target/release/crowbaros-viewer --version
../../target/release/crowbaros-viewer picture.png
../../target/release/crowbaros-viewer document.pdf
../../target/release/crowbaros-viewer recording.webm
../../target/release/crowbaros-viewer pictures/
../../target/release/crowbaros-viewer draft.png notes.pdf final.png
```

To start on a citation, use `crowbar viewer open document.pdf --page 2`
or `crowbar viewer open movie.mp4 --at 1.5`. Page numbers start at 1 and
media opens paused. The [Viewer actions](../../libs/crowbar-actions/README.md#viewer)
also inspect files without a display and save frames and page crops.
For local builds, put the directory containing both `crowbar` and
`crowbaros-viewer` on `PATH`.

To cite a location in an existing window, find its ID with
`crowbar windows list`. Use `crowbar viewer jump 0x2 --page 3 --highlight "total"`
to reveal matching words. On a scan, use `--highlight 40,60,120,24`
for a rectangle in PDF points measured from the top left. Escape clears
the highlight. For media, `crowbar viewer jump 0x2 --at 01:25` pauses at
the cited time. Jumps leave keyboard focus where it is and never open a
window. A thread offers **Inspect in Viewer** for a window on the person's
workspace. The jump takes effect when the person activates the card. Closing
the window expires its jump cards, even if the desktop reuses the ID.

`--inspect PATH` reads a document without opening a window and prints JSON
with its kind and dimensions or page count. It exercises the same input
guards used by the window. Viewer checks for a regular file and limits
the work needed for each read, regardless of the file's length.

From the repository root, run `lab/void/desktop_check.py --only viewer`
to [review captures](../../lab/void/README.md#review-a-viewer-change)
of image rotation, sibling navigation, PDF search, a jump to page 12 and
visual quotes in both themes. The `default-apps` scenario checks playback
from Files. To test remote playback controls locally with a private bus,
install `dbus-daemon` and `dbus-run-session`, then run
`CROWBAR_HOST_BUS_TESTS=1 cargo test --locked -p crowbaros-viewer media`.
The playback tests generate their own fixtures and use a null audio output.

The full `lab/void/desktop_check.py` builds and tests Viewer
in Base's Void build root, verifies its binary hash and libraries, then opens
real PNGs and a twelve-page PDF through their MIME defaults on Fulcrum. It
exercises zoom, panning, rotation, metadata, sibling navigation, image and
selected-text copying, individual search matches, and distant thumbnails.
It also sets wallpaper, restarts the shell to check persistence, and restores
the built-in background. The person's original preferences are restored even
when a check fails. The run retains Dark and Light captures and short image
panning recordings beside `desktop.log` and `results.json`. Recording needs
`ffmpeg` on the host; Base supplies `wl-paste` for clipboard checks.
The [November 26 validation record](../../docs/development/viewer-validation-2026-11-26.md)
records the passing full desktop run and its captures and recordings.

## Large originals

A large file can open without fitting in memory. **Fit** shows the whole
picture. Press **1** to see original pixels and drag to inspect another
part. Viewer fills in detail for the visible area and a small margin.
Changing files cancels the previous read. If the file changes in place
during a read, reopen it before using the new version.

Viewer checks the contents of local files. For large raster pictures it
keeps an overview up to 2,048 pixels on the longer side and reads from
the open original on demand. A detail request spans up to 12 million
pixels, shared across the visible pictures in a comparison. Uncompressed
bitmaps can supply just the requested rows. HEIC, AVIF and JPEG XL use
the first picture. Base includes the libheif and JPEG XL readers, ffmpeg
and libvips. The libvips worker uses one thread, up to 1 GiB of address
space, 15 CPU seconds and 20 seconds elapsed per operation. A decoder
that cannot meet its limits reports an error.

GIF and animated WebP play from a stream. Viewer reads a limited number
of frame headers at open and continues counting as you play or step.
File information shows the count and duration once both are known.
The recent frame history holds at most eight frames and 8 MiB. Stepping
back beyond that history can require decoding again from the start.
WebP uses an overview above 12 million pixels and reads native detail
on demand. Its temporary storage limit of 80 MB applies to one encoded
frame, excluding unrelated chunks. Delays under 20 ms play at 100 ms.

SVG drawings use a bounded document after skipping comments,
with up to 4 MiB of content, 20,000 nodes, 200,000 path segments and
128 nested groups. Simple vectors, gradients and text work. Viewer
refuses document type declarations, linked or embedded images, patterns,
filters, masks, clipping, opacity groups and blending.

For a PDF, Viewer tries a copy-on-write snapshot. On filesystems without
that support, it copies up to 8 MiB or keeps a checked file descriptor
for a larger document. Reading and signing use that same version.
The page overview fits within 2,048 pixels wide and 4,096 pixels on
the longer side. Zooming requests tiles of up to 1,024 pixels per side
from Poppler. Viewer keeps up to 32 tiles.
Use a page region to export detail from a scan whose full page would
exceed the output budget.

**Save copy** and **Copy** keep full picture resolution. Viewer can
process a marked picture in strips of up to four million pixels.
It applies redactions before reducing the result for Quote. Large
picture exports have a 512 MiB output limit. Copy encodes into a
buffer that stops at 128 MiB. It streams original rows, including for
rotated pictures. If the operation cannot finish safely, select a
smaller area or save a copy to disk.

Base mounts `/tmp` in memory. Resizing part of an image can use an
intermediate PNG of up to 512 MiB. Whole-picture rotations and cropped
Quote attachments stream rows to the encoder. Save copy prepares its
file in the chosen folder. Closing temporary files releases their space.
The [large originals check](../../lab/void/README.md#review-large-originals)
exercises these reads and measures memory in the Void guest.

## Wallpaper and PDF text

**Pin as wallpaper** keeps the image and its current rotation across theme
changes. Viewer reduces the image to at most 4,194,304 pixels and 4,096
pixels on either side. The [appearance actions](../../libs/crowbar-actions/README.md#concurrent-edits)
save those pixels without the source path. The launcher validates and
sends them to the shell. Removing the original file leaves the pin intact.

**Pin as lock screen** beside it saves the same pixels as the
[lock screen's own wallpaper](../../libs/crowbar-actions/README.md#lock-screen).
The desktop stays as it is, and later desktop changes leave the lock screen
alone. Both work for a still image, the animation frame on screen and, in
Media tools, the current video frame.

The footer shows the saved source of the desktop's wallpaper. In a window
under 900px wide, or a wider one with larger text, each result, instruction
and error also appears in full over the picture for as long as it takes to
read, clear of any open panel. The footer then keeps it in place of the
source. What Fill & Sign says about a spot you click or an item you place
stays in the footer, so nothing covers that spot.
**Follow theme wallpaper** under **Desktop** releases that pin and returns to
the current design's last picture. If the selected artwork is missing or
invalid, the picture stays pinned. **Follow desktop wallpaper** under **Lock
screen** appears while the lock screen shows a personal picture, and lets it
follow the desktop again. A change made in another app while Viewer is saving
cannot silently replace the newer picture.

Drag over the words on a PDF page, triple-click a line or use Shift and
the arrow keys to extend the selection. Ctrl+A selects the current page and
Ctrl+C copies the selection. **Select text** opens a separate text panel
with character-level selection and **Copy page**. Selecting in either place
clears the other selection. Ask Agent quotes the highlighted text and page.
Scanned pages without text say so. Find highlights each match on the page.
Use **Outline** to jump to a bookmark or **Pages** to browse thumbnails.
The thumbnail rail renders visible pages and their neighbors independently
of the reading position.
