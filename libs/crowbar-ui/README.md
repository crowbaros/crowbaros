# crowbar-ui

Shared GPUI UI library for native CrowbarOS apps following `DESIGN.md`. It builds on the shell's copy of GPUI, `gpui-pre` 0.3.15 with our patches.

## What it provides

- **[Ask Agent](../../apps/shell/README.md#ask-agent)** (`src/quote.rs`). `quote::paths` and `quote::document` build a bounded quote of selected paths or text. `quote::open` asks the shell to show it and reports a refusal to the app. `quote::png` bounds a flattened image. `quote::offer` waits for consent on a bounded worker before encoding the visible image or frame. Under `test-support`, `quote::Intake` runs a test in a process of its own and receives what it would send to the shell. The shell owns the destination and the drawer owns Send.

- **Bundled typography & bootstrap** (`fonts/`, `load_fonts`, `quit_on_last_window`, `bootstrap_app`, and `bootstrap_component_app` under `gpui-component`): Each of the [six embedded faces](fonts/README.md) registers independently. Base includes [Manrope and IBM Plex Mono with their OFL notices](../../docs/appearance/collection.md#offline-installation). The library provides `DESIGN.md` type scale constants (`FONT_UI`, `FONT_MONO`, `TEXT_TITLE`, `TEXT_SECTION`, `TEXT_BODY`, `TEXT_LABEL`, `TEXT_SUPPORTING`, `TEXT_TECHNICAL`, `TEXT_SELECTION_LABEL`).
- **Live theming** (`src/theme.rs`): `UiPalette` (derived from `crowbar-theme` `ActiveTheme`, with `on_danger`, `selection_bg`, and `signal_fg`), `ThemeWatcher`, `load_user_active_theme`, `watch_user_theme`, `watch_user_palette`, `spawn_theme_watcher`, and (under the optional `gpui-component` feature) `sync_component_theme` and `watch_component_theme`. `sync_component_theme` edits `gpui_component::Theme` through `Theme::update`, so the library's tokens, which its `Root` and controls draw with, take our colours.
- **The component library's text field** (`src/component_input.rs`, under `gpui-component`). `component_input` draws a single-line field with 12 px of padding on each side and the window's background. The input border uses the palette's line color at rest and its focus color while editing. High contrast suppresses the shadow.
- **Shared text editing** (`src/text_buffer/`, `src/text_input/`): Pure-Rust `TextBuffer` (single-line and multiline UTF-16/grapheme/selection/IME/bounded-edit engine with optional masking and best-effort secret zeroization) and GPUI `TextInput` for one line of text (`TextInputStyle::Field` and `TextInputStyle::Bare`, `with_wrapping` to show a long line on several rows, an ellipsis on a hint that does not fit, configurable submit/cancel key ownership, `bind_text_input_keys`).
- The [OKLCH color picker](src/color_picker/) shows a lightness × chroma plane and a hue strip. Keep one `ColorPicker` per editor and supply the working RGB value at render time. Use `inline` with a role’s `ContrastTargets` or `expanded` with the active theme’s colors for a study’s starting color. Both check that theme’s surfaces. Pass `None` to `expanded` for a sample that leaves the accent alone. `ColorPick::Preview` updates local examples during a drag. `Commit` on release or a keyboard step can update history and the desktop. Use its `repeated` flag to group a held key into one Undo step. `Cancel` restores the previous value. A host that handles Escape itself calls `cancel_drag`. The picker reuses the plane image until its hue, targets, size or canvas changes and retains hue through gray. Dragging the hue strip limits the plane image to 320 × 144 pixels. Release or Escape restores full detail.
- **Interaction state** (`src/draft.rs`, `src/focus.rs`): `DraftGuard` (unsaved-changes close-confirmation guard handling async saves) and `FocusPool<K>` (typed focus-handle allocation replacing fixed-size magic-indexed `Vec<FocusHandle>` arrays).
- **[Interface icons](assets/icons/README.md)** (`src/icons.rs`). Call
  `palette.icon(Icon::Search, palette.text, 16.)` to draw a shared symbol.
  The palette supplies the chosen treatment. Use `palette.icons.folder`
  for folders and keep a text label or accessible name on the control.
  `Icon::native` matches native desktop IDs exactly.
- **[Cursor previews](assets/cursors/README.md)** (`src/cursors.rs`).
  `CursorShape::Arrow.image(family)` draws the selected family. Set the
  sample's side to the logical size. The [exporter](examples/cursor_masks.rs)
  makes Fulcrum's masks, colors and click points from the same catalog.
- **`DESIGN.md` primitives** (`src/components.rs`): `titlebar` (app toolbar when Fulcrum draws the frame, 48px fallback titlebar on desktops using client decorations), `window_controls` & `WindowControlFocus` (quiet Minimize, Maximize/Restore, and Close icon buttons with dashed focus rings), `sidebar`, `button` (`Primary`, `Secondary`, `Ghost`, `Danger` with dashed focus rings), `action_button` & `bind_activate` (pointer + `Enter`/`Space` keyboard activation), `action_chip`, `card`, `section_header`, `badge`, `divider`, `status_footer`, `confirm_bar`, and `prompt_bar`. `window_controls`, `button`, `action_chip`, and `TextInput` set AccessKit roles, labels, and states (with sensitive `TextInput` fields staying `Role::PasswordInput` and keeping secret text out of the tree even when visually unmasked).
- **Harness marks** (`src/harness_marks.rs`, `assets/harness-marks/`): each harness's mark and the colour it is drawn in, `for_kind` for the kinds Lever runs, and `HarnessMarkAssets` to serve them. The shell and Lever Settings draw a harness as its mark from here.
- **[Window tree checks](#window-tree-checks)** (`src/tree_check/`, under `test-support`). Capture the tree GPUI publishes, check the controls a window should have and click where the tree places them.

GPUI sends a toplevel's tree, its controls' acts and its available
commands with the frame it draws on Fulcrum. Without `crowbar_app_tree_v1`
it uses the accessibility bus. The [adapter tests](tests/gpui_copy/app_tree.rs)
exercise both paths with synthetic windows. See the
[GPUI patch](../../third_party/gpui/patches/README.md#app-tree).

[FontBook](src/typography.rs) looks for the fonts the person chose on a
background thread, when a program starts and whenever the choice changes,
so a program never waits for a font it does not show. It checks the family
match, line metrics, printable ASCII and `é·…`. A monospace face also needs
a constant advance. A panic in the text engine during these checks counts as a
failed one. A font installed while the program runs is read from the
files Fontconfig names, within the bounds of `crowbar_protocol::launcher`.
Once the person chooses a font, the program follows the font folders and looks again when one changes:
changed files replace the faces drawn before, and a font that is gone gives way
until it is back. If a font is missing or fails a check, controls use
the bundled one, and `FontBook::state` tells which it was.
The shell sets `FontFiles` to get the files from the launcher service.
`watch_user_palette` and `watch_component_theme` react to both the
saved appearance and a completed look. Use `UiPalette.interface`
for ordinary text and `UiPalette.mono` for paths and code. Each
`Typeface` supplies its own font and emphasis, and carries the
person's text size: `px(designed)` is a size designed beside 13 px body
text at that size, and `line(designed)` a pixel line height.
`UiPalette::grow(designed)` is a measure that holds text, never smaller
than designed.

The [desktop scene](src/desktop.rs) draws a supplied wallpaper and palette
behind two sample windows, a bar and a dock. The front window shows the
design's text on its canvas, even when variants share a wallpaper. Studio
Settings, Theme Studio and the shell's switcher scale the same 16∶9 scene to the available
space without reading any window content. `desktop_scene_over` takes a picture
the app prepared, such as one that is still fading in. For installed themes, `artwork_title` turns simple filenames
like `blue-vent.webp` into **Blue Vent**. Keep personal filenames intact.

[`SampleWallpaper`](src/backdrop.rs) draws the
[fit, dim and tint](../crowbar-theme/README.md#wallpapers) of the desktop in
a scene of any size, the way the shell draws them on a display. `layer` shows
the whole display and `piece` the middle of one, for a sample of another shape.
`render_wallpaper` makes an image for the GPU. It repeats the pixels of a very
small picture, whose edges would otherwise mix with whatever lies next to it
in the texture atlas.

## Lock screen

[`lock_screen`](src/lock_screen/mod.rs) draws the
[lock screen](../../DESIGN.md#lock-screen) at any size. `Geometry::new` places
the clock, the date and the sign-in card for one of the four layouts on a
display, with room for the widest time and date. With the time to show,
`Geometry::saying` leaves out the room of a second digit in the hour where the
clock starts at an edge. `Face::new` then reads the
wallpaper behind the clock and the date, after its fit, tint and dimming, and
chooses their ink and the least shade that lets them be read at the chosen
clock brightness. It reads every pixel there, so make it on a background
thread and keep it until the wallpaper, theme, layout, clock brightness or
display changes. When you replace one,
drop its `backing.image()` from the window to free the texture.

The shell adds typing and unlocking to the parts with `Face::around`.
`Face::clock_only` leaves the clock and date in place without the sign-in
card. For a preview, set `scale` and draw `Face::still`, which takes no input.

## Window tree checks

In a GPUI test, call `assert_window_tree` on the app's window. It fails if
there is no tree, no control or an unnamed control. A custom control with
no role can disappear from a tree that passes all three checks. Give it
an ID, role and name, then use `TreeReport::assert_visible` for each
expected role and name. This requires one visible match with a nonempty
box. Use `find` to check a control that should be absent or scrolled away.

Check the returned control's state and text, then use `click` to press
its center at the window's scale. Capture again after pointer and keyboard
input to check the effect and focus. Use `assert_window_omits` to check for a
sensitive string on raw nodes, including hidden controls and text runs.

Interface runs these checks on GPUI test windows with synthetic data.
The [compositor check](../../lab/void/README.md#the-compositor-check)
checks the tree sent with the app’s frame and the fallback through the
accessibility bus and Lever’s bridge.

| Window | States exercised |
| --- | --- |
| [Calculator](../../apps/calc/src/tree_tests.rs) | Every mode and keypad, word width, expression, result, bases, history and an invalid calculation |
| [Monitor](../../apps/monitor/src/tree_tests.rs) | Overview charts, process search, sort, selection, stale samples, Force Quit confirmation, service actions, storage and errors |
| [Software](../../apps/software/src/ui/tests.rs) | Every page at each width and text size, search, an app from **Install** to **Open**, a failed install, removal with and without the Trash, long lists, offline, one window for all links, and each state of [Updates](../../apps/software/src/ui/updates/tests.rs) |
| [Files and the file picker](../../apps/files/src/tree_tests/named.rs) | Lists, grid and columns, navigation and split panes, search, file menus, name prompts, archive progress, preview, shortcuts, permanent deletion and unavailable folders |
| [Editor](../../apps/editor/src/tree_tests.rs) | Tabs, unsaved edits, overflow, file picker and open error, line and replacement prompts, Find controls and match count, Markdown preview, discard and the [right-click menu](../../apps/editor/src/tree_tests/menu.rs) |
| [Viewer](../../apps/viewer/src/tree_tests.rs) | Empty window and open error, shortcuts, PDF pages, outline, search, page text and scroll bar, Fill & Sign, image tools, markup, comparison, media previews and chapters, the [right-click menu](../../apps/viewer/src/tree_tests/menu.rs), and [Trim](../../apps/viewer/src/trim/tests/window.rs) with its kept length, save progress, questions and errors |
| [Theme Studio](../../apps/theme-studio/src/ui/tests.rs) | Library sections, empty drafts, study and accent selection, name errors, Save theme and discard, including a narrow window |
| [Transfer](../../apps/transfer/src/tests.rs) | Send, incoming review, simultaneous transfers, receipts, failure and offline states, Settings and [Browser Drop](../../apps/transfer/src/browser/tests.rs) with a private link |
| [Studio Settings](../../apps/studio-settings/src/tree_tests.rs) | All twelve page tabs, appearance changes and Undo, device and display controls, Wi-Fi prompts with the passphrase masked and revealed, application defaults and snapshots |
| [Lever Settings](../../apps/lever-settings/src/tree_tests.rs) | Page and harness tabs, Add harness, installation and discard prompts, masked environment values and Provider keys, locked Providers and disconnected states |

## Settings navigation

Studio Settings, Lever Settings and Software call `settings_navigation::acquire_or_forward`
before opening a window. The first process holds an advisory lock and accepts
one bounded request at a time on its private socket. Later invocations forward
the requested page or link, then show the existing window with
`crowbar_actions::windows::show_running_app`. A launch from the shell brings
it to the person, with the token Fulcrum gave for the launch. Any other start,
or a token Fulcrum does not take, focuses it where it is. `SettingsNavigation`
delivers requests on the window thread so each app can protect its drafts. A
disconnected listener leaves a socket that the next lock holder can replace.

## Visual attachments

[`crowbar_ui::quote`](src/quote.rs) prepares images for Viewer, its
Lightbox, Screenshot and the shell. Use `dimensions` to choose a decoder
target with the original proportions, up to 1,920 pixels on the longest
edge. A smaller picture keeps its size. Pass the flattened selection to
`png`. For a large selection, pass full-width strips to `AttachmentRows`
in order. It uses the same alpha-aware reduction as a single image.
The encoder tries edges of 1,280, 960 and 640 pixels as needed to fit
the 2 MiB PNG budget. The shell
calls `preview` after its own input checks. The thumbnail comes from the
same pixels as the attachment.

Keep source coordinates and any page or time in the request. Use
`offer` for an optional picture so the work starts only after the
person asks to attach it. Saving and copying use the original resolution.

## Spelling settings

A participating app calls `spelling::install` once with a subscription,
a stream of complete `SpellingSnapshot` values and a callback for explicit
word edits. Editor uses the [actions](../crowbar-actions/README.md#spelling)
and the shell uses the [launcher](../../base/launcher/README.md#spelling).
Each app owns its subscription and writes. The toolkit has no action dependency.
Editor and Studio Settings use `spelling::subscribe` to retry a failed
subscription with increasing delays. No timer runs while subscribed.

A writing field calls `Dictionary::observe` and reads `Dictionary::current`
when it opens and on each change. Clear marks and dismiss spelling choices
when the dictionary changes. A missing snapshot or a disabled preference
means checking stops. Call `checker` on a worker and confirm `is_current`
before applying a result. A new snapshot retires every outstanding copy.
`Dictionary::change` returns a task with the save result. Only a
published change updates vocabulary, so a failed save leaves the
previous checker intact.

### Opting in to corrections

A single-line `TextInput` starts with spelling off. For a prose field such
as an editable thread title, set its text and call `begin_writing` once
per edit. Observe the input and attach `TextInput::editing_overlay` at
the window root while editing. Call `end_writing` on both completion
and cancellation, before reusing the input. This drops pending choices,
undo history and temporary exceptions. Keep technical, read-only and
secret fields out. An input that has been masked cannot opt in.

A custom bounded control keeps a default `spelling::Writing` alongside its
`TextBuffer` and implements `WritingField` and `MenuHost`. Call `enable`
only for editable prose. Return the appropriate `Prose` format or `None`
for structured input. A sensitive buffer stays excluded even when revealed.
Keep one `IgnoredWords` per draft, answer or edit and pass a fresh one for
the next edit, even if the text is identical.

Use `track_focus` to dismiss choices on blur. Call `changed` after each
edit, including pasted, restored and composing text, and `moved` on caret
motion. Use `runs` for the unmarked text style
and `description` for accessibility. The control keeps input method
composition styling. Route keyboard and pointer requests to `open` with
a caret or a hit on a character, keep the field focused, and attach
`menu_keys` with the `WritingMenu` key context while the menu is open.
Render `EditMenu::overlay` at the window root. A view that owns the
control observes it so asynchronous choices repaint the overlay.

Suggestions run on demand. Dispatch the chosen `EditAction` to the field,
using `correct` for a replacement, `refresh` after Ignore and `undo` for
correction undo or redo. An ordinary edit or a new scope ends that history.
For a document with its own edit history and background scanner, share
`EditMenu` and use its `lookup` callback to locate the requested word.
If the document scan is still pending, call `set_word_pending(true)` to
hold the default choice. Start `lookup` when a word is ready or call
`set_word_pending(false)` if there is no word at the target. This keeps an
early Enter press from choosing Cut while corrections are loading.

### Adding an app's commands

`EditMenu::command` puts a `MenuCommand` below the editing choices, as Editor
does with **Ask Agent**. For a view with no text to edit, `EditMenu::of_commands`
opens a menu of commands alone, as Viewer does. Choosing one closes the menu
and dispatches its action from the focused element, so keep the document
focused while the menu is open. In the `WritingMenu` key context, the arrows
move, Enter and Space choose, and Escape and Tab close the menu. A view with
single-key shortcuts leaves out its own key context until the menu closes, and
keeps the shortcuts its rows show working. Give no shortcut for a key the menu
uses itself, such as Space.

Call `close_menu_on_shortcuts` once when the view is made. Any shortcut then
closes the menu, so a row never acts on something other than what it was
opened on. Build the commands from the view's state and pass them to
`EditMenu::follow` on each draw. Rows then stay right while the menu is open,
as when a recording ends or a page's text arrives, and the marked row stays
marked. For a component text field, `component_input::press_keeps` says
whether a right-click landed in the selection, and
`component_input::pressed_character` finds the letter under it.

## Time format

An app that shows a time calls `time_format::follow` once at startup with a
way to open its subscription. The [actions](../crowbar-actions/README.md#time-format)
supply `TimeFormatWatcher::for_user`. The shell calls `time_format::install`
with the choices it takes from the
[launcher](../../base/launcher/README.md#time-format). Read
`time_format::current` while rendering and give it to the shared formatter.
A change redraws every window. The last choice stays through an outage.
`time_format::observe` runs a callback for text kept outside a render.

## Choosing a file or a folder

Call `choose_file` from an Open or Choose action and await its answer.
It asks the desktop for one file and returns an absolute path, a
cancellation or an error. `choose_path` takes a `PathChoice` and asks for
a folder the same way. Beside a path field, let a chosen path go through
the checks a typed one gets, and keep typing possible if the chooser
fails. Keep the current document and its edits until the
chosen file has loaded successfully. Decode and validate it on a worker.
For a new filename use GPUI’s save prompt and verify the destination
before writing. See [Files](../../apps/files/README.md).

## Following Appearance

Pass `crowbar_ui::with_user_theme` the app's launch callback before handing
it to GPUI's `run`. This subscribes before loading the palette for the first
frame. Every view uses the same subscription through `watch_user_theme`,
`watch_user_palette` or `watch_component_theme`. A view that opens later
starts from the current snapshot.

Every app follows the desktop, including a theme on trial. A trial keeps its own
theme while every saved preference applies to it. Losing the connection
restores the latest saved appearance.

`watch_user_wallpaper` uses the same store subscription. It reports the
saved revision and picture origin independently of palette changes,
including while another theme is on trial. `wallpaper_label` gives
Viewer, Files and Settings the same description of a pin. A picture
with no verified origin stays pinned. If the record cannot be read,
the source is unavailable.

The [store watcher](../crowbar-theme/src/store/watch.rs) waits on filesystem
notifications and reads changes on a worker. A busy app keeps only the
newest pending theme. GPUI updates the views that are still open, including
the shared component colours, when that theme reaches its event loop.

The app also shares one [trial palette subscription](src/theme/trials.rs)
to the launcher's private socket. It uses the default socket only for
the login account's configuration directory. An empty `CROWBAR_LAUNCH_SOCKET`
disables the subscription. The app checks the service's user ID and
accepts bounded palettes without filesystem paths. A trial supplies
colors that already pass the [readability checks](../crowbar-theme/src/accessibility.rs).
The colors alone decide whether a palette is a high contrast one, so a
publisher cannot claim it. On a trial change the worker rereads that revision so dismissal shows
the latest choice even before a file notification arrives. A failed
read preserves the last verified colors.
Loss of the stream clears the trial and starts a reconnect with
increasing delays.
Neither healthy subscription needs an idle timer.

Use `UiPalette::from_display` for a resolved preview. `surface_style` gives the
borders, corners and shadows of the bar, the dock and windows, stronger on a
high contrast palette. Fill them with `canvas` and draw their edge with `line`.
Use `selection_bg` for tinted rows and draw keyboard
focus separately. A selected button keeps its check or fill when focus
moves. On a filled button, use `on_accent` for the label and inset
focus ring. Primary buttons draw their hover and pressed fills from
`UiPalette.inks`. The same resolved inks supply selection and Editor syntax.
While it has the focus, `TextInput` tints the selected range and draws a solid edge under it.
The display uses focus ink if the author's edge would blend into the tint.
Use `compact::color_sample` for a color choice. It leaves the
sample intact and adds an edge if the fill blends into the panel or its
selection tint.

## Test

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo test --locked
cargo test --locked --all-features
```
