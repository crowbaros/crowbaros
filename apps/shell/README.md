# CrowbarOS desktop shell

Quick Settings includes a live **Transfer** discoverability switch. It reads
and changes the person's `crowbar-transfer` setting through the launcher
service. Incoming transfer approval stays in the Transfer app.

The Rust/GPUI desktop slice: workspace bar, dock, command launcher,
Signal Feather wallpaper, and the Agent's surface.

## Build and run

Use a Void development environment with the dependencies in the
[build/run guide](../../docs/development/local-vms.md). From this directory:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --release --locked
```

CI runs `cargo fmt --check` and
`cargo clippy --locked --all-targets -- -D warnings` before the tests.

To time launcher ranking on a fixed 512-item sample, run
`cargo test --release --locked launcher::search::tests::measure_ranked -- --ignored --nocapture`.
It reports the median and 95th percentile across 1,000 local searches.

To drive the Agent drawer on CrowbarOS, run
`lab/void/desktop_check.py --only drawer` from the repository root.
The [numbered captures](../../lab/void/README.md#review-a-drawer-change)
cover ordinary and project drafts, first messages, waiting requests and
the return to the draft. The [project gallery](../../lab/void/README.md#review-the-project-list-in-both-themes)
shows the list at three widths in Dark and Light.

The drawer gallery shows the Agent's surface in each of its states from fixed
records, with no Lever and on any compositor that has layer shell, for design
work. It is built only with the `gallery` feature, which Base never builds:

```sh
cargo run --locked --features gallery -- --drawer-gallery thread \
  [--theme light] [--text large] [--display-width 1280] [--width 900] [--place window] [--scroll top]
```

Its scenes are `thread`, `thread-more`, `generated-image`, `generated-image-missing`, `viewed-reply`, `viewed-image`, `viewed-images`, `viewed-image-removed`, `viewed-image-full`, `viewed-images-subagent`, `video`, `video-no-still`, `video-long-name`, `video-failed`, `follow-up`, `follow-up-taken`, `follow-up-runs-on`, `follow-up-list`, `quotes-one`, `quotes-mixed`, `quotes-many`, `quotes-all`, `quotes-clear`, `quotes-undo`, `quote-edit`, `quote-edit-words`, `quote-edit-pictures`, `quote-comment`, `quote-structure`, `quotes-sent`, `quotes-sent-details`, `request`, `request-act`, `request-warning`, `request-question`, `request-question-multi`, `request-question-answered`, `request-question-long`, `request-question-several`, `request-question-skipped`, `request-plan`, `request-thread`, `request-thread-chosen`, `request-thread-read`, `request-note`, `request-note-long`, `share`, `share-menu`, `share-clipboard-menu`, `share-both`, `share-use`, `share-use-menu`, `mark-using`, `list`, `project-list`, `project-activity`, `list-menu`, `list-menu-copy`, `list-rename`, `list-delete`, `list-guidance`, `list-guidance-all`, `list-guidance-off`, `empty`, `first-run`, `first-run-signed-out`, `first-run-no-harness`, `commands`,
`models`, `picker`, `picker-instances`, `picker-claude`, `picker-move`, `thread-moved`, `thread-instance-off`, `thread-instance-removed`, `thread-no-harness`, `trouble`, `subagents`, `subagents-open`, `subagent-work`, `subagent-work-open`, `subagent-work-folded`, `subagent-prompt`, `subagent-prompt-whole`, `failed`, `failed-ask`, `failed-queued`, `failed-sign-in`, `failed-limit`, `failed-limit-held`, `failed-limit-jobs`, `signed-out`, `offline`, `project`, `project-name`, `project-folder`, `project-clone`, `project-clone-parent`, `notes`, `notes-empty`, `note-changed`, `draft-folder`, `draft-writers`, `draft-unchecked`, `draft-copying`, `draft-copy-failed`, `draft-copy`, `draft-recovery`, `folder-picker`, `folder-picker-plain`, `project-actions`, `action-review`, `action-running`, `action-failed`, `action-notice`, `delete`, `long`,
`delegates`, `delegates-done`, `delegates-failed`, `delegates-retrying`, `delegates-retry-spent`, `delegates-waiting`, `delegates-project-queue`, the [assignment recovery scenes](#assignment-recovery-scenes),
`delegate-child`, `delegate-brief`, `delegate-brief-whole`, `delegate-child-retrying`, `delegate-question`,
`delegate-finding`, `delegate-stale`, `delegate-proof`, `delegate-recheck`,
`delegate-unknown`, `delegates-editing`, `delegate-editing`, `delegate-copies`, `delegate-copies-done`, `delegate-copy-refused`, `delegate-copy-child`, `delegate-copy-stale`, `delegate-copy-recheck`, `delegate-copy-ask`, `delegates-nested`, `delegates-nested-list`, `delegate-waiting`, `delegate-order`, `delegate-order-held`, `delegate-result-held`, `delegate-grandchild`, `delegate-ask`, `delegate-ask-group`, `delegate-picker`, `delegate-empty`, `timeline`, `timeline-expanded`, `live-reasoning`, `live-command-tail`, `live-compaction`, `waits`, `waits-one`, `waits-list`, `waits-folded`, and `waits-many`.

The [gallery walkthrough](../../docs/development/lever-workflows-2026-12-15.md)
shows the Model picker, a pending move, tasks and their evidence.
The [keyboard and pointer checks](../../docs/development/lever-keyboard-2026-12-15.md)
cover search results and unfinished answers during Detach.

The bar gallery shows the real bar, a 24-pixel layer across the top, from a
fixed snapshot of the desktop and fixed threads, built the same way:

```sh
cargo run --release --locked --features gallery -- --bar-gallery agent-workspaces \
  [--theme light] [--display-width 1280]
```

Its scenes are `plain`, the person's terminal on workspace 1 and no thread's
window; `agent-workspaces`, the same with two threads' chips, the second with
the Agent's pointer at work; `visiting`, with the person looking at the first
thread's Agent's workspace; `menu`, with the first chip's menu of windows
open, one visible in the Agent's workspace and one minimized on workspace 2;
`themes`, the same desktop as `agent-workspaces` with the Quick Theme Switcher
open over the built-in themes, the one `--theme` names active; `yolo`, the
plain desktop with YOLO mode on until the person turns it off; and `minimized`,
showing a workspace whose windows are all minimized (3 px hollow ring and muted
number) alongside a minimized workspace that wants attention.

The dock gallery shows the real dock from a fixed snapshot, built the same way:

```sh
cargo run --release --locked --features gallery -- --dock-gallery shelf \
  [--theme light] [--display-width 1280]
```

Its scenes are `shelf`, with an all-minimized pinned app (4 px hollow ring) and
the right-hand minimized shelf showing an app icon, a non-`.desktop` window's
generic icon, and a thread window's Agent mark; `overflow`, with seven
minimized windows collapsed past five into a `+2` pill and its overflow popover
open; and `menu`, with a running app's right-click window menu
(`crowbaros-dock-menu`) listing visible and minimized windows alongside its app
actions.

[Window menu in One Light](docs/assets/dock-windows.webp) · [Minimized windows in One Dark](docs/assets/dock-overflow.webp)

The [icon treatment](../studio-settings/README.md#icons) follows the
same apps through the launcher, dock and titlebar.

| Outline | Solid | Duotone |
| --- | --- | --- |
| ![Dock with Outline icons](docs/assets/icons-outline.webp) | ![Dock with Solid icons](docs/assets/icons-solid.webp) | ![Dock with Duotone icons](docs/assets/icons-duotone.webp) |

The shell builds on our copy of GPUI, `gpui-pre` 0.3.15 with our patches,
which `third_party/gpui/packaging/prepare-gpui.py` makes in
`third_party/gpui/gpui-source/` and every app of ours shares
([patches](../../third_party/gpui/patches/README.md)). Its layer surfaces keep a stretched
axis stretched, and a still window commits nothing. GPUI caps a window that
does not have the keyboard, as the bar and dock do not, at about 30 frames a
second; the shell's layers and the Agent's surface turn that cap off, so they
draw as they did on GPUI 0.2.2.

With no display, the shell waits for one before it makes its layers. When
the display with the bar goes away, Fulcrum closes the bar, dock and any
lock screen on it. The shell exits even if a wallpaper remains elsewhere.
Its service starts it again on the remaining displays or waits for one.
While the desktop is locked, the shell stays as long as another display can
show the lock screen, or something typed or an answer from the unlock helper
would be lost. It then exits once the person unlocks. With no display left
and nothing to lose, it exits at once, so that an unlock after the display
slept does not wait for a restart. When a display's lock screen does not open,
the shell tries again every two seconds. If none opens and the shell was about
to exit, it exits.
`compositor/tests/shell_outputs.rs` runs the real shell through a lost output,
unlocked and locked, on a GPU (#271).
The [desktop check](../../lab/void/README.md#the-desktop-check) builds Base's
image and runs the shell as Base runs it, on a copy of that image. On Base the
shell runs as its own service account, `crowbar-shell`, and connects to the
compositor's shell socket and control channel, which take the shell's user ID
alone.
A [live session](../../lab/void/README.md#drive-a-live-session) runs the shell
with Lever and nested Fulcrum as one user, with no launcher service and no
separate accounts.

The [RTX 5060 record](../../docs/research/fulcrum-rtx-5060-2026-11-20.md)
shows the shell on Fulcrum on real hardware.

### Assignment recovery scenes

Use the drawer gallery command above with `--width 480` and again at
`--width 900`. Check the labels, the order of the actions under Tab and
that the confirmation wraps without hiding **Cancel**.

| Scene | What to check |
| --- | --- |
| `delegates-interrupted` | A saved answer and two prompts that never left Lever. Resume one or both. |
| `delegates-continuing` | One task continues while another still needs a decision. |
| `delegates-uncertain` | The last observed work and a warning before **Send again**. Escape cancels. |
| `delegates-repeat-failed` | Two repeats failed before dispatch. Both warn about an earlier prompt. Only one has progress to show. Neither offers another repeat. |
| `delegates-repeat-stopped` | A stopped repeat shows its earlier progress. A failed repeat with a deleted child keeps only the warning. |
| `delegates-resumed` | A long command and a question waiting for the person. |
| `delegates-saved` | All answers are saved. Return them to the parent. |
| `delegates-return-interrupted` | The report has its own parent turn. It cannot be sent twice. |
| `delegates-stopped` | A saved answer remains available. No continuation or report is offered. |
| `delegates-waiting-held` | A task waits for an interrupted one. Resume that one, or close the group. The note says that closing it ends the task that waits. |
| `delegates-waiting-message` | Two results are on hold and the last task is ready. Its row and the note say that writing to the thread releases both. |
| `delegate-order-held` | A delegate was interrupted after it gave an order. The last task is ready. Its row asks for a decision, and the group can only be closed. The parent's row says **Waiting for you**. |
| `delegate-result-held` | **1 on hold** opens the thread that gave the work and offers **Return saved results**. |
| `delegates-project-queue` | Two delegates are working in Tide. The summary waits for a project place. Its row gives the limit of two and offers **Stop**. |

Compare the labels with [the terminal](../../lever/README.md#recover-tasks).
The gallery uses fixed records. The [scripted socket checks](../../lever/tests/suite/codex/groups/recovery.rs)
exercise the choices and verify which prompts reach the harness.

## How it behaves on the desktop

- The bar and dock reserve 24 and 48 pixels through Wayland layer surfaces at the
  Comfortable density. Beside a
  text size above 13 px the bar's strip grows in proportion, to 37 pixels at 20 px,
  and popovers open below the taller strip. On a display narrower than 600 px the
  bar draws text at 13 px at most and keeps the strip of its density.
  Only the shell is offered layer shell, so no app can draw the bar, the dock,
  the launcher, the workspace menu (`crowbaros-workspaces`), the
  Quick Settings popover (`crowbaros-quick-settings`), the
  bar clock calendar (`crowbaros-calendar`), the recording countdown and
  mark (`crowbaros-recording-*`), YOLO mode's popover
  (`crowbaros-yolo`), the transient volume/brightness OSD
  pill (`crowbaros-osd`), an app's notifications (`crowbaros-notifications`),
  the wallpaper, the lock screen, or the Agent's surface.
- [Desktop style and density](../studio-settings/README.md#desktop-style-and-density)
  change the bar, the dock and what they reserve together. The bar is 20, 24 or
  28 logical pixels high, and dock icons are 16, 20 or 26 in a dock whose
  reservation is 44, 48 or 54. Windows, popovers and notifications move with
  them. Icons shrink to fit a crowded display. The bar uses the frame border
  along its lower edge when the controls leave room. Both are opaque, so
  labels and focus stay readable over any wallpaper. The timer uses the focus
  or text color if the accent would be hard to read. Stop on the
  [recording mark](#screen-recording) keeps a target 24 pixels high beside the
  smallest bar.
- The [icon style](../studio-settings/README.md#icons) is the treatment for
  native apps, the dock, launcher, Quick Settings, media key feedback
  and screenshot tools. Muted audio and disabled radios have separate
  shapes. The bar uses a clock, pause bars and a check mark for the
  running, paused and finished timer when there is room for a symbol.
  Fulcrum receives only the icon treatment when it supports
  [window symbols](../../compositor/assets/README.md). The Agent mark,
  lock screen and launcher artwork from other apps keep their own shapes.
  With an [icon pack](../studio-settings/README.md#icons) chosen, other apps wear
  its icons in the launcher, dock and window switcher, and the browser and
  terminal give up the symbols CrowbarOS draws for them. The launcher service
  finds and draws the pack's icons.
- [Cursor family and size](../studio-settings/README.md#cursors) apply
  independently of icons. The shell sends the effective pair in
  [`set_frame_style`](../../compositor/tests/fixtures/shell-control/README.md#window-frames)
  when Fulcrum advertises cursor support. A cursor change alone can
  trigger that update. The [settings bridge](../../compositor/tests/fixtures/settings-bridge/README.md)
  shares the capabilities for preview guidance. Only the shell can
  apply the cursor choice. The screenshot picker and pen ask for a
  [crosshair](docs/assets/cursor-crosshair.webp). The text tool asks
  for a [text cursor](docs/assets/cursor-text.webp). Apps can supply
  their own images.
- [Typography](../studio-settings/README.md#typography) applies to ordinary
  shell text, including Quick Themes, notifications and the screenshot
  picker. Notifications measure the displayed fonts again when they
  change. The timer uses monospace digits. When the clock and timer
  share a single narrow column, both use 10px text to fit the bar.
  The shell's account cannot read the person's fonts, so the launcher
  service [hands it the files](../../base/launcher/README.md#what-it-serves-the-shell)
  of the two fonts in use. It asks for them again when a
  font is added, changed or removed, so nothing needs a new session. While a
  font is read, is missing or fails a [check](../../libs/crowbar-ui/README.md),
  the bundled one is drawn. A font change alone sends no frame command to
  Fulcrum. The lock screen and protected confirmation prompts keep
  their own text.
- The dock shows Applications, then the person's pinned apps in pin order,
  then unpinned running apps in the order they started. Each app keeps its
  slot while it stays. Built-in apps use the shared symbols. Other apps
  use the icon from their launcher entry. After a start from the dock, the
  icon pulses until the window opens, the start fails or 12 seconds pass. The pulse steps eight times a second, and the
  dock draws nothing for it while no app is starting. Only a window
  whose app has a launcher entry is shown in the main slots. A thread's window
  counts while it is on one of the person's workspaces, and not in its Agent's
  workspace. An app whose windows are all minimized shows a 4 px hollow
  ring instead of a filled running dot (tinted in the accent color if any
  window wants attention). A click cycles visible windows first (the
  current workspace before others) or restores a minimized window when none is
  visible, and never minimizes an already-focused window; when no window runs,
  it starts the app, and a middle click starts a new window. A right click
  opens the app's menu (layer `crowbaros-dock-menu`). Choose a window to
  focus or restore it. Each visible window has a Minimize control. The
  running app's commands include New Window and Quit, which asks each window
  to close via `close_window`. An idle pin opens with Open selected. The menu
  also offers Keep in Dock or Remove from Dock where available. An unpinned
  app stays until its last window closes. Drag an app to another slot to move
  and pin it. The slots and their icons shrink on narrow displays.
  The dock reserves the bottom 48 logical pixels. Hover labels can extend
  above that space. Clicks and scrolling there reach the window underneath.
- The minimized shelf follows the apps after a small gap. It lists each
  minimized window on person workspaces in minimize order, even when several
  belong to one app. A generic window icon stands for a missing launcher entry.
  Thread windows on person workspaces and the popped-out Agent window use
  the Agent mark. Thread windows on Agent workspaces stay in the bar's thread
  chip menu. A shelf icon has a hollow dot below it. Hover for the title and
  workspace, click to restore or right-click for Restore and Close. Close puts
  away the popped-out Agent window. After five icons, `+N` opens a scrollable
  list of the remaining windows. Hover or focus a row to reveal Close.
  A double-click on a shelf icon restores just that window.
- When a window Fulcrum frames as the Agent's is on one of the person's
  workspaces, the dock's menus, its shelf and the launcher name it to a screen
  reader with "Agent" after its title. The launcher's visible text does not
  say so, since other apps can capture it. The shelf does show the Agent mark
  for a minimized thread's window, in captures as well.
- When the dock fills up, use the arrows to page through the apps and
  minimized windows, or scroll the wheel over the dock to move by whole
  icons. Applications stays on the left and the minimized count stays on
  the right when there are more than five minimized windows. An open menu
  keeps its icon in view as the display changes.
  [Apps at 300%](docs/assets/dock-pages-apps.webp) ·
  [Windows at 300%](docs/assets/dock-pages-windows.webp)
- In dock menus, Up and Down move between rows. Left and Right move between a
  window and its secondary action. Tab and Shift+Tab visit every action.
  Home and End reach the first and last rows. Press Enter or Space to act,
  or Escape to dismiss. In long lists the heading shows the visible range.
  On roomy desktops the app commands stay in place as the window list
  scrolls. When space is tight, scroll through windows and commands together
  with the wheel or the arrows in the heading. If the title already names the
  only window, choose Show window or Restore underneath it.
  [Files at 300%](docs/assets/dock-files-compact.webp) ·
  [Restore at 300%](docs/assets/dock-restore-compact.webp)
- To keep an app in the dock or remove it, select its launcher row and
  press Tab. Choose **Keep in Dock** or **Remove from Dock**.
  Click the action or press Enter. Space also works when the filter is empty.
  The pins are kept in `~/.config/crowbaros/dock.json`, which Base's launcher
  service writes and reads for the shell (`save_dock_pins`, `dock_pins`),
  at most 32 launcher entry IDs that fit one request; a full dock offers no
  Keep in Dock. Base's pins (Files, Chromium, the terminal,
  Settings) are the dock's until the person changes them, and a pin whose app
  is not installed is kept but not shown. A shell that starts while the
  launcher service does not answer has Base's pins, and a change made while
  it does not answer is not kept.
- Click Quick Settings at the top right to adjust the volume, display
  brightness, display scale, or text size. Click a slider or drag and release it. Escape
  cancels a drag. Tab and Shift+Tab move between controls. On a slider, arrows
  move by five percentage points and Home and End reach the limits. Display
  Scale adjusts the active display in real time in 5% steps from 100% to 300%
  using stepped `−` and `+` buttons, Left/Right arrows (and Home/End) when
  focused, or the mouse wheel over the row; on multi-display setups it targets
  the display Quick Settings opened on (falling back to the primary display)
  and shows its name. Text Size sits below it and works the same way: `−`
  and `+`, Left/Right and Home/End when focused, or the mouse wheel over the
  row step through 11, 12, 13, 14, 15, 16, 18 and 20 px. It changes the size
  of type in the shell, the Agent drawer and open apps at once, for every
  theme and display, and leaves display scale, spacing and icons alone. An
  Agent drawer shorter than 560 px draws text at 13 px at most, since it
  has no room for more, and so do the bar, notification cards, volume and
  brightness readout and screenshot surfaces of a display narrower than
  600 px. A new foot terminal opens at the matching size, and Ghostty
  reloads at it. The speaker button mutes output
  without changing the volume. The microphone, Wi-Fi and Bluetooth switches show their current
  state. Brightness appears on displays with a backlight. Studio Settings opens
  from the bottom of the panel.
  On a small desktop the heading stays in view. Use the wheel or drag the
  scrollbar to reach the other controls. Scrolling moves focus off the
  controls so an arrow cannot change a level out of sight. Tab brings each
  focused control into view. On narrow desktops Lock and Power show icons.
  [Volume at 300%](docs/assets/quick-volume-compact.webp) ·
  [Studio Settings at 300%](docs/assets/quick-shortcut-compact.webp)
- Lock is in the panel header. Power opens a separate page with Back focused.
  Escape returns to the main panel, then dismisses it. Press Enter or Space
  on a button or switch to use it. Suspend, Reboot and Power Off go through
  Base's launcher to the root helper as `power sleep`, `power restart` or
  `power off`. With YOLO mode off, Fulcrum shows the exact act and waits for
  the person's answer.
- The shell applies panel adjustments and media keys in order. The on-screen
  display shows a level, mute state, microphone state, or display scale
  (including the display name when more than one display is connected) above
  the dock and dismisses itself without taking focus.
  [Volume in One Light](docs/assets/quick-volume.webp) ·
  [Power in One Dark](docs/assets/quick-power.webp)
- The bar, the lock screen and the drawer show times in the person's
  [12-hour or 24-hour format](../../DESIGN.md#times). A change with
  `crowbar time-format set` arrives through the
  [launcher service](../../base/launcher/README.md#time-format) at once.
- Click the clock to open the calendar. Left and Right browse months.
  Choose Today or press Home to return to this month. Escape or a click
  outside closes the calendar and returns focus. On a narrow screen the
  month has a short name beside the year. Scroll to see more weeks on a
  short screen. Shift+Tab after opening goes straight to the timer. Tab
  brings each focused control into view. Using the wheel to scroll clears
  the focus so Enter cannot start a timer out of sight.
- Quick Timer offers 1, 5, 10 and 25 minutes. Tab to the duration and use the
  arrow keys to choose one. Tab again to Start. Enter or Space activates the
  focused button. Pause holds the time, Resume continues and Reset returns to
  the duration choices. The timer keeps running with the calendar closed.
  Click the countdown or completion message to reopen it. The bar makes
  room by dropping the window title or showing just the time.
  On the narrowest busy desktops the countdown sits below the time.
  [Calendar in One Light](docs/assets/calendar.webp) ·
  [Quick Timer in One Dark](docs/assets/quick-timer.webp) ·
  [Completion beside the clock](docs/assets/timer-complete.webp) ·
  [Calendar at 300%](docs/assets/calendar-compact.webp) ·
  [Paused timer at 300%](docs/assets/quick-timer-compact.webp)
- A shield just left of the clock is YOLO mode's switch, described below.
- **Applications** in the dock and the bar opens a grid of every app the
  launcher can start, once each, from A to Z. Type to narrow it. The arrows
  move in both directions, Page Up and Page Down move by the visible rows,
  and Enter opens the app or switches to its window. Tab, Shift+F10, Menu
  and right-click open the same actions as in the launcher, such as **Keep
  in Dock**. The footer gives the selected app's whole name and what it is
  for. Escape clears the text first, then closes the grid. An app installed
  or removed while the grid is open appears or goes, and the selection stays
  on its app. When the selected app is removed, the footer says **App
  removed** and Enter does nothing until you choose another or the app
  comes back. Commands, Settings pages, windows and threads stay in the
  launcher. On a short display the names stand beside smaller icons.
  The last tile, **Get more apps**, opens Discover in Software. It goes
  while you type.
- **Remove…** in an app's actions, in the grid and the launcher, opens
  Software on the question that removes the app. Apps that come with
  CrowbarOS do not have it, and neither does an entry you made yourself or
  one in `/usr/local`. Your own copy of a package's entry has it, and it
  removes the package. Your copy stays.
- Tap Super or press Super+Space for the launcher. **Waiting for you**
  opens Agent threads with pending requests or asks. **Recent** shows up
  to six choices, filling spare places with dock pins and built-in apps,
  and ends with **Applications →**, which opens the grid. Typing `apps`
  finds that row too.
  Clear returns here. Type to search the whole catalog. Letters can be
  skipped (`stset` finds Studio Settings) and words can be in any order.
  Highlighted letters show matches in the name. A keyword such as
  `snip` also finds Screenshot.
- Some words choose a command that has another name: `zoom` selects **Display
  Scale →**. Once an app with exactly that name is installed, it comes first
  and the command stays below it, however often you chose the command. A
  command whose own name you typed, such as **Restart**, keeps its place.
- Type the name of an app in Software's catalog that is not installed, and the
  last rows offer it: **Install Spotify**, with **Not installed** and what the
  app is below. Typed by its whole name, it comes first unless a word of
  another title starts with what you typed, or a command answers to it. Typed
  by a whole word of its name, such as `chrome`, it comes after real matches
  and before titles that only have those letters in order.
  Enter opens the app's page in Software, where you decide. The launcher
  installs nothing itself. Up to three such rows show, from two letters on,
  and only for a match in an app's name or its search words. They stay out of
  **Recent** and of the search history. Your own recipes and other Void
  packages are found in Software alone.
- While the Agent shows **Waiting** or **Working**, type
  `>agent activity` to see how many requests are waiting and how many
  other threads are working. Press Escape to leave the drawer as it is,
  or Enter to review the work. If the activity changes, use an arrow key
  to select the updated result before pressing Enter.
- Start with `>` for commands or `@` for Agent threads, projects and
  their named actions. Typing `@` alone keeps the waiting requests
  first, followed by work in progress. Search by thread title, project,
  harness or activity. In searches such as `@working`, `@waiting` and
  `@done`, threads with that activity come before matching names.
  When no result matches an activity or thread number, Enter leaves
  the search open. Threads with the same title in one project have the same
  numbers as in the Agent's surface. Their start times help tell them
  apart. For tied results with the same title, live requests come first, then
  running threads, then the other matches in Lever’s order.
  Use `@#2` to find the second one. In an `@` search the first
  letter of each word can already match a folder or activity.
  On small screens the footer names the selected thread's project.
  Press Tab to see the project and harness together.
  Each result shows the current activity or how the turn ended, such as
  **Waiting for you**, **Stopping**, **Failed** or **Done**. Enter opens
  the thread in the Agent's surface. You can start typing your reply
  as the thread opens. If a thread you highlight in `@working` starts
  waiting for permission, it stays selected and shows **Waiting for you**.
  Enter opens the request and leaves the decision to you. On Home, a
  highlighted thread that stops waiting moves to the top of **Recent**.
  If the thread finishes while its Tab menu is open, **Open thread in
  Agent** still opens that thread.
- A new title can reorder results. The highlight follows a matching
  thread, project or project action. If the selected item disappears or
  an idle thread or project no longer matches, the highlight clears and the
  footer says why.
  Use the arrows to choose another result. Editing the search selects
  the best match again.
- Use `:` for Settings pages. For example, `:resolution` finds Displays
  and `:windows` finds Windows in Studio Settings. Use `:harnesses` for
  Harnesses in Lever Settings.
  Enter focuses the app's existing window or opens one directly on that
  page. Finish unsaved edits in that window before changing pages.
  Use `#` for windows and workspaces.
- When a question has no strong match in a plain search or an `@` search,
  **Ask Agent** comes first. Enter on it, or Ctrl+Enter with any query, sends the
  text in a new thread with your usual starting choices. A leading
  scope character stays in the launcher. In **Themes**, Ctrl+Enter sends
  the filter text and closes the preview without saving it. Typing makes
  no Model calls. If a match disappears while you type, the launcher
  waits for you to edit the search before offering **Ask Agent** in its
  place. If Lever reconnects while **Enter** offers a draft, Enter still
  opens that draft. Use Ctrl+Enter to send or edit the search again.
- To edit before sending, press Shift+Ctrl+Enter. On **Ask Agent** you
  can also press Shift+Enter or choose **Draft in Agent…** from Tab.
  Keep typing to add to the draft or press Backspace to correct it.
  If Lever is offline or a harness needs setup, the text stays unsent.
  Tab on an app, window or Settings page offers **Ask Agent about…**.
  Its draft includes the name alone. Choose what to share in the
  Agent's surface. The launcher saves neither prompts nor thread visits
  in its search history.
- Search for a window by its title, application name or window class.
  Enter switches to that window, restoring it if minimized. Search for
  **Workspace 1** through **Workspace 9** or an Agent's workspace by its
  thread title or project to switch there directly.
- Up and Down or Ctrl+P and Ctrl+N move through results. The wheel scrolls
  and Page Up and Page Down move by the number of visible rows. Enter on
  an app switches to its most recently active window on the person's
  workspaces, a thread's window there included, or starts the app. **Shift+Enter** on an app or a window with a known app
  requests a new window even when one is open.
  The launcher uses the app's `new-window` action when available. Otherwise
  it starts the app again, and the app decides whether to reuse a window.
- **Tab** opens actions for the selected result. Shift+F10, Menu, the
  ellipsis and right-click also open actions. Type to filter them. After
  you start typing, Space separates words in the filter. Press Enter to
  run the selected action.
  Escape or Backspace with an empty filter returns to the same result.
  Escape in search closes the launcher. On small desktops the launcher
  keeps the selected action in view as you move through the list.
- Choose a window's actions to focus it, close it or move it to the
  current workspace. On a floating or snapped window, choose **Set as
  default opening place & size** for all apps or **Set as default for**
  the named app. To use the window you were working in when you opened
  the launcher, search for `>default opening` or `>default for focused app`.
- For a Settings result, open the page or copy its
  URI to the clipboard. A project's actions open the project or a new
  thread in it, show its primary folder or a matching folder in Files,
  or open the project's page in Lever Settings. Search for a named
  project action like **Build PDF**. Review the project, folder and
  command, then choose **Run action**. On a small display, page through
  the entire command to reach **Run action**. Apps can offer extra actions such as
  **New Incognito Window**. Search for these by name or choose them
  from the app's actions. Base reads the declared action from the app's
  desktop entry and runs it through GIO.
- **Start Screensaver** plays [The Fjord](../../base/README.md#murmuration-idle-art)
  once. Search for `screensaver`, `screen saver`, `fjord` or `murmuration`, then
  press Enter. A key returns to the desktop. Search for `wake on mouse`
  or `:screensaver` to open **Power** in Studio Settings. Turn off
  **Wake on mouse** for keyboard-only dismissal.
  Manual starts work with the idle timer off. Lock and suspend take priority.
- **Lock Screen** locks immediately. **Sleep** asks Base to suspend.
  For **Restart** or **Shut Down**, press Enter once to see the question
  and again to confirm. Escape, changing the selection or editing the
  query cancels. This step also applies in YOLO mode. Fulcrum handles
  any further ask.
- **Screenshot**, **Edit Last Screenshot**, **Clipboard History**, **Character
  Picker** and **Quick Themes** open the same tools as their desktop shortcuts.
  **YOLO Mode** opens the duration picker when off. When active,
  **Turn Off YOLO Mode** turns it off with one press.
- The launcher reads devices in the background each time it opens.
  Search for `wifi off`, `bluetooth`, `mute`, `mic` or `transfer` to
  see the current state and change it. Controls appear only for
  available devices. A request for the current state leaves it alone.
  **Cycle Wallpaper** chooses the next picture. If the picture is saved
  but an app could not update its settings, the launcher stays open and
  names the app to check. **Display Scale →** opens the current
  display's scale choices in five-point steps from
  100% to 300%. **Text Size →** opens the eight text sizes with the
  current one marked. Type to filter, press Enter to apply or Escape to go
  back. A failed request leaves an explanation with the query.
- Repeated choices rise in searches and in **Recent**. The shell asks
  Base's launcher service to save the item ID and, for a single short
  search term, the normalized term. Calculations, multiword queries
  and visits to waiting threads stay out of this history. Pending
  requests keep their own place above **Recent** until answered.
  Counts halve every seven days. If the service is unavailable the
  launcher still learns for this session.
  [Search at 300%](docs/assets/launcher-compact.webp) ·
  [Dock action at 300%](docs/assets/launcher-dock-compact.webp)
- Search by project name or by any of its folder paths. Click the project
  or press Enter to open its conversation in the Agent drawer. Press Tab
  for **New thread in** the project or **Project details**. The details
  keep the selected thread and draft and offer **Open in Files** and
  **Open terminal here**. The full paths
  are at the top. When there are several folders, each group of actions
  names its folder. If a name is too long or appears twice, the path
  appears below each action. Up and Down move the highlight. Enter
  chooses the highlighted action.
- Type a calculation in the search field. Click the result or press Enter
  to copy it. Start with `=` to treat the input as an expression.
  [Launcher in One Light](docs/assets/launcher.webp) ·
  [Keep in Dock in One Dark](docs/assets/launcher-dock.webp)
- The launcher lists the system's launcher entries and the person's own, in
  `~/.local/share/applications`, which Base's launcher service reads for the
  shell.
  Desktop-entry discovery, parsing, merging, and `launch` requests to Base's
  launcher service go through [`crowbar-actions`](../../libs/crowbar-actions/README.md)
  (`crowbar_actions::apps`)
  so the shell's launcher and `crowbar apps list|start` share one catalog and
  one launch path (the shell passes each entry's resolved path rather than
  re-reading the person's home directly, since `crowbar-shell` cannot read
  `~/.local/share/applications`).
  A person's entry takes the place of a system entry of the same ID. The
  shell reads both again on a thread of its own each time the launcher
  or the grid opens, and each time the launcher service
  [says that an entry or an icon changed](../../base/launcher/README.md#what-it-serves-the-shell).
  The list it had shows until then, so a new entry appears without
  a restart, in an open list as well. Base's own apps keep the shell's icons. Any other entry is drawn
  with the icon its `Icon=` names, which the launcher service looks up and
  draws into 48 by 48 pixels, so the shell decodes no image file; an entry
  with no icon it can draw gets the generic one, as does one whose icon the
  service has not had time to draw yet. The shell reads again up to five
  times, half a second apart, while icons are left to draw or the service
  does not answer. Base's own
  apps are known by their exact IDs, so no other app's entry takes their
  icons by its name. While the launcher service does not answer, the list
  stays as it was last read.
  The same reply names the catalog's apps that are not installed, with their
  icons drawn, and the entries whose app Software can remove. The shell reads
  no recipe and does not link the installer. It hands Software a link
  (`crowbar_actions::software::links`) and Software does the rest.
- Workspace and window focus requests go over the compositor's control
  channel, and the compositor tells the shell of each change to the windows
  and workspaces as it happens, so the bar shows it at once. The bar always
  offers workspaces 1 to 4. Higher numbers appear while in use or selected.
  A filled chip marks the current workspace. A dot under another number
  means it has a visible window. A hollow ring means all its windows are
  minimized. An underline calls attention to a window.
- When space runs short, click the current workspace in the bar to see all
  the numbers together. Tab, Shift+Tab and the arrow keys move focus. Home
  and End reach the first and last choices. Click or press Enter or Space to
  choose. Escape or a press outside dismisses the menu. Super+1 to 9 still
  switches directly. The menu also holds any shortcuts that no longer fit
  beside the clock. The shield, activity, Stop and root access indicators
  keep their places in the bar when present.
  [Workspaces in One Light](docs/assets/workspaces.webp) ·
  [Shortcuts with a paused timer in One Dark](docs/assets/workspaces-compact.webp)
- While updates for Void packages or vendor apps wait, a refresh icon stands
  first among the bar's tools. It opens Updates in
  [Software](../software/README.md#updates), and goes once nothing waits. On a
  bar with no room for it, it is in the workspace menu. The Command Launcher
  has **Updates** at all times and says how many are ready. The number comes
  from the [launcher service](../../base/launcher/README.md#updates).
- A window a thread's program opens is that thread's, and opens in the
  thread's Agent's workspace, not on the person's. After the numbered
  workspaces, the bar shows a chip for each thread that
  has a window anywhere, with the Agent's sign, in the order of the threads'
  IDs. Resting the pointer on a chip shows the thread's title, and a dot on
  it says the Agent's pointer is at work in one of that thread's windows.
  Clicking a chip shows that Agent's workspace in place of the person's on
  the display the pointer is on (`show_agent_workspace`). While the person
  is there, its chip fills with the accent and no numbered chip does, and a
  numbered chip, or Super+1 to 9, brings them back. A thread with a window
  has a button in its header in the Agent's surface that goes there too.
- Right-clicking a thread's chip or its row in the workspace menu opens a
  menu of its windows, wherever they are (`crowbaros-agent-window-menu`).
  Use Tab and Shift+Tab to move between actions, Enter or Space to choose,
  and Escape to close. A long list scrolls to keep the focused window in
  view. Each row shows whether the window is minimized and which of the
  person's workspaces it is on, if any. It offers
  **Minimize** (`minimize_window`) or **Restore** (`focus_window`), and
  offers **Bring here** (via `arrange_agent_workspace`, which checks the
  owner, moves the window to the person's workspace, restores it and ends
  any visit) or **Send back** (for a window on a person workspace, via
  `return_window`). **Close** asks the window to close (`close_window`), and
  the app may ask first. **Close all**, after the windows when there are
  several, asks first how many to close, with those on the person's
  workspaces counted, and closes only the windows it named. By keyboard, the
  launcher's **Show windows** on an Agent workspace opens this menu, as do the
  Menu key and Shift+F10 on a thread in the workspace menu. The keys move
  windows as well:
  Super+Shift+1 to 9 move the window with the keyboard to that workspace,
  and Super+Shift+0 sends a thread's window back. A window keeps its place
  and size where it lands, does not take the keyboard, and stays the
  thread's to use.
- A still desktop draws nothing: the bar, dock, lock screen, and wallpaper
  commit only when what they show changes.
- Each connected display has its own full-size wallpaper layer. All show the
  same artwork. The [shell](src/chrome/background.rs)
  targets each layer by GPUI display ID and follows display events. Moving
  a display keeps its layer. A mode change updates the layer's size in device
  pixels, while Fulcrum configures its logical size. A disconnected display
  leaves no layer behind.
- A personal picture pinned from Viewer, Files, Studio Settings or the
  terminal stays across themes. The shell fetches bounded, already-decoded
  pixels through the launcher when the picture header changes. It keeps
  the pin visible even if the pixels fail to arrive.
- [Fit, Dim and Tint](../studio-settings/README.md#fit-dim-tint-and-keep)
  hold for every wallpaper on every display. The layer lays the picture out
  and draws the tint and the dimming as one translucent quad over it, so the
  shell decodes nothing again when they change. A solid color or gradient is
  drawn at the display's own size, with dither. The theme's canvas lies
  behind every picture, so it shows where a picture is transparent or ends
  before the edge. **Center** uses the size of the picture itself, also when
  the shell received a smaller copy.
- The cards of the theme switcher show the wallpaper with its tint, dimming
  and **Fit**. They draw **Center** as **Fill**, since a card is too small to
  show a picture at its own size. A pinned wallpaper is on every card.
- The theme switcher marks bundled artwork when the displayed pixels match
  the revision saved for that background. For a built-in wallpaper it checks
  which entries the launcher identified as the shell's own artwork. Personal
  and unmarked pictures keep their pixels without selecting a catalog entry.
- Super tapped alone toggles the launcher, an app the shell launches takes the
  keyboard with its first window, and the bar and dock mark a window that
  wants attention.
- Super+Ctrl+Shift+R restores the embedded desktop on Fulcrum's
  `reset_appearance` event. The shell discards temporary artwork and
  asks the launcher to [reset the saved choice](../../libs/crowbar-actions/README.md#recover-a-readable-desktop)
  in the background. Older snapshot replies, pictures and frame commands
  cannot replace the fallback. On failure, the launcher reports the
  saved revision it can verify. If that is unavailable the shell uses
  observed revisions, including notices waiting behind a transfer.
  A later save takes effect even if an old request reads it first.
  Use the terminal action to make the recovery permanent.
- Super+Enter opens the person's default terminal: the app Studio Settings
  saved for Terminal in Default Applications (`x-scheme-handler/terminal` in
  `mimeapps.list`), or foot, which Base ships, when none is chosen or the one
  chosen is gone. The shell cannot read the person's settings, so it asks the
  launcher service (`open_terminal`), which picks the entry and starts it.
  Locked, the chord does nothing. The Agent reads a terminal's text only in
  foot; in another terminal it sees pictures.
- Super+Shift+Enter opens a new window of the person's default browser: the
  app Studio Settings saved for Web Browser (`x-scheme-handler/https`), or
  Chromium, which Base sets, when none is chosen or the one chosen is gone.
  The launcher service (`open_browser`) starts its `new-window` action where
  it has one. Locked, the chord does nothing.
- Super+L, the summon gesture, brings up the Agent's surface:
  a drawer on the right of the display the pointer is on, that display's
  full height, above every window including a fullscreen one. It opens at
  a third of the display width, with at least 340 logical pixels for the
  composer or the whole display if narrower. Drag the left edge to resize.
  Ctrl+Alt+Left and Ctrl+Alt+Right move it 48 pixels at a time.
  The drawer normally leaves at least 120 pixels beside it. Its narrowest
  width is 360 pixels or 5% of the display, whichever is greater, up to the
  starting width on a small display. Double-click the edge to restore the
  starting width. The drawer's pop-out
  control, or Ctrl+O, moves the surface into a window of its own, app ID
  `com.crowbaros.Agent`, which the compositor lays out with the person's
  other windows and takes for the Agent's surface; the popped-out header adds
  **Minimize** and **Maximize/Restore** controls beside **Dock** and **Close**,
  with single-click drag and double-click maximize. Dock opens the drawer
  on the window's current display. What the surface shows stays through
  the move, and the surface does not move while the project form is open.
  When the display size or scale changes, the drawer fits the new space
  without changing the saved width. The width,
  as a part of the display's, and whether the surface is a window are kept
  with the person's other preferences, in `~/.config/crowbaros/drawer.json`,
  which Base's launcher service writes and reads for the shell
  (`save_drawer_place`, `drawer_place`), so they outlast a restart of the
  machine. The launcher service is the one writer of that file: while it
  does not answer, where the person leaves the surface is not kept.
  Summoned again, the surface
  comes up as it was left, with that drawer width or in the separate window.
  The conversation fills its space up to 1,300 pixels, then stays centered.
  The header, messages, notices, requests and message box share its edges.
  The margin on each side is at least 40 pixels where there is room and
  eases to 16 in a narrow drawer. An empty message box is 140 pixels tall.
  It takes less room in a narrow or short drawer and beside an open request.
  Click anywhere in it that is not on a control to write.
  From 760 pixels wide, the thread list fits beside the conversation. An
  open task takes that space for the parent. At 1,024 pixels the list
  fits alongside both.
- Drag either column edge to make room for thread names or a longer task.
  Escape cancels a drag. Double-click the edge to reset that width. With
  the keyboard, Tab to the edge, move it with Left or Right, and hold
  Shift for one pixel at a time. Home and End move the edge to its
  limits. Enter resets it. The thread list starts at 288 pixels and the
  conversations divide the remaining room evenly.
  The launcher keeps chosen widths in logical
  pixels, separately from the drawer width and placement. Smaller windows
  fit the columns without erasing those choices. See the
  [column walkthrough](../../docs/development/lever-columns-2026-12-14.md).
- The compositor tells the shell of
  each gesture, with the display and whether the keyboard is in the drawer,
  and the shell holds whether the drawer is up. A gesture brings the drawer
  up with the keyboard; with the drawer up and the keyboard in a window, it
  brings the keyboard back; with the keyboard in the drawer, it puts the
  drawer away and the window that had the keyboard has it back. The drawer's
  close control puts it away too, and as a window the gesture and the
  control do the same: closing the window puts the surface away. Escape does not. Locking leaves the drawer
  as it is, and it is up or put away after unlock as it was.
- When `CROWBAR_LEVER_SOCKET` is set, the shell connects to Lever's surface
  socket (`/run/crowbar-lever/surface`) with backoff using the shared version-1
  framing, waits for Lever's initial `status` (and restores the active thread,
  or after a fresh start the one waiting for the person, else the working or
  newest one, via `list` and `resume`) before reporting connected, then sends
  `watch`. When no harness is on or ready and there are no threads, the
  drawer offers **Open Lever Settings**. The person can turn on a harness
  and set up its Models there. Lever's `instances`, `models` and
  `free-models` events keep the drawer up to date. A change to another
  instance's free hosted Models leaves the active Model list in place.
  The drawer sends messages and `stop` for the thread, streams the answer,
  each act, notes, and stopped/failed/interrupted states,
  refuses a message with an explanation when no Model is available, and
  shows when no harness is configured. For an empty Model list, the drawer
  suggests sign-in or free hosted Models only when the selected instance
  offers that choice. Putting the drawer away stops nothing.
  While a turn runs, the composer invites a follow-up. It says **Queue a
  follow-up** if the harness cannot take a message during a turn or another
  message is already waiting. The message can otherwise join the current
  turn or wait for the next one. The Send button explains what needs
  attention when it cannot send. A required access choice also holds back
  **Retry** until a mode is selected.
  A transient history-read failure preserves the selected thread. If the next
  send finds that turn still working, the client reads its history again and
  rejoins its events; it never sends the message a second time. A delayed
  recovery reply cannot replace a later selection. A failed socket clone also
  keeps the first connection's thread discovery available for the retry.
- All waiting Lever asks on the active thread — harness permission requests
  (exact commands, wrapped `plan` text rather than a diff block, edits with
  removed `-` and added `+` lines in the mono face, or what an OS action will
  do — `Start Chromium` for `apps start` — over each field of its input, never
  one its catalog marks `writeOnly`), Share/Use requests, and
  structured `question` prompts (`AskUserQuestion`) — dock in a unified
  collapsible ask panel directly above the composer instead of inline cards in
  the transcript (keeping the transcript uncluttered while one queued ask is
  frontmost; `Ask 1/N` shows when more than one ask is waiting):
  - *Permission, Plan, and Share asks* show a collapsible header with a
    command, clock or Share icon, the command, diff, plan or Share target,
    and the choices. No answer starts selected. In a tall drawer, a command
    awaiting permission leaves a status in the conversation. A short drawer
    places the choices side by side above the composer.
    Opening a permission or Share request from Threads puts the keyboard
    on its heading. Enter there folds or unfolds it. A request arriving
    while you type leaves the keyboard in the message box.
    Tab to a choice and press Enter, or use Alt+1 through Alt+9.
    These shortcuts stay off while the keyboard is in **Threads**.
    A number alone never grants or declines access. The choices must be
    visible, and the request must still match what you saw.
    On the shortest screens the request takes the place of the conversation.
    If there is too little room to review both the request and the material
    attached to a draft, the paperclip **Review draft before sending** takes
    the place of Send. Click it or press Enter in the message to fold the
    request and review the draft. This sends nothing.
    Answering returns focus to the composer. A double-click or a click
    started on another request cannot answer the next one.
    When the same Agent or subagent asks
    again for the same command in the same turn and folder, the heading
    says **Allow the same command?**
    The drawer exposes `pending-ask-toggle:<request>`,
    `answer:<request>:<answer>` and `share-answer:<request>:<answer>`
    bounds in `controls`. A permission warning appears on its choice.
    In a short drawer or for a long warning, read it with the choice's
    name in the scrollable request details. When the name itself is long,
    the details pair the complete name with its keyboard shortcut.
    When a harness offers **Always allow**
    without further detail, the drawer explains that the Agent may act
    again without asking. Sending and answered
    summaries use the first line of its label. The turn records declined
    and withdrawn requests separately from commands that ran. A resolved
    request with no act row keeps a compact card in the turn.
  - *Structured `question` asks* (`kind == "question"` with `questions`) show a
    header with a counter for multiple questions (`1/2`) and **Decline to
    answer** when the request accepts `no`. The button reads **Decline**
    on a narrow screen. The choices use
    radio buttons or checkboxes with optional monospace previews.
    If a question arrives while you write a message or a quote, choose
    files, paste attachments or have a delegate selected, it appears above
    your draft. You can keep typing. Enter in the message
    moves focus to **Answer** without sending anything. Activate
    **Answer** to set the draft aside and open the choices. A question
    arriving at an empty composer opens right away. If you add a quote
    to that thread while the question is open, you return to the message
    with the quote attached. Choose **Answer** to resume at the same
    question with your unfinished answer and earlier choices.
    Alt+1 through Alt+9 pick options. Bare digits also work when the input
    lacks focus. Choosing a single option advances or submits after about
    180 ms. Tab and Enter operate the choices and disclosure
    (`pending-question-toggle:<request>`).
    Typing a custom answer takes precedence over the selected options.
    Clearing it restores those options. When several choices are allowed,
    the question lists your selections, including when you go back to a
    previous question and return. Enter advances or submits.
    The drawer keeps the ordinary draft separate and leaves slash completion
    closed. The turn shows each question with its answer or says it was
    skipped or withdrawn. If an older thread kept only a summary, it appears
    below the questions. This also applies in a subagent’s pane. Answering
    or stopping returns you to your draft. **Stop** stays clear of **Send**
    as the controls change.
  When a request is folded, Alt+1 through Alt+9 open it for review.
  Press a shortcut again with the choices visible to answer.
  A scroll bar beside a long request shows how much is left to read.
  Scroll there or Tab to **Request details** and use the arrow keys,
  Page Up, Page Down, Home or End. These keys leave the choices alone.
  A request that waits is kept with no time limit, as long as
  Lever says it does, after its turn ended too: the drawer redraws it when
  summoned again and after the shell restarts, from `resume`. Stop shows
  while the thread works or a request of its waits, and withdraws it. A long
  change shows as Lever cut it, what it takes out and what it puts in.
- In a project thread, **Changes** opens the most recent turn with changed
  files in the loaded history, or the latest comparison if none has changes.
  The arrows move between turns and load older history when needed.
  If earlier turns have no saved comparison, the drawer checks up to
  four pages at a time and shows how far it looked.
  Expand a turn’s work to go straight to its comparison. Open a text file
  to read its saved diff. Click **Back to thread** or press Esc to return
  to the same reading position with the draft intact. The comparison
  includes edits by anyone during the turn. **Partial** means Lever could
  compare only part of the project or show part of a diff.
  **File changes unavailable** means there is no reliable result.
  Only a complete comparison can say **No changes found**. It covers
  the [files Lever checks](../../lever/README.md#read-changes).
- In **Changes**, choose **Preview undo**. Use Tab and Enter to review
  the turn, the whole thread, a file, a task or a group. For a file with
  separate text edits, choose the first line of one edit to narrow the
  preview. Check the folders, later edits, conflicts and recorded tool
  effects before confirming. Esc or **Cancel** returns to the comparison
  without acting. A second Esc returns to the draft.
  A stale preview shows the current choices for another decision. Files
  with conflicting edits stay in place. **Review how to take this back**
  opens the saved undo for a separate confirmation. Reopen the same
  selection after an interruption to check what went back.
- On a short screen, choose **…** beside the message to reach the model,
  permission mode, attachments and sharing controls. Press Esc or use the
  up arrow button to return to the draft. A scroll indicator appears when
  the message or custom answer has more lines than the box can show.
- The composer also includes quiet **Clipboard**, **Window/Display**, and
  **Use** (`share-use`) Share icon buttons in its bottom toolbar on new and
  open threads outside a task.
  **Share once** attaches the clipboard (and primary selection) or a window/display
  to the next message only (or, for Use, grants a turn-scoped use share that ends
  when that turn finishes), while **Allow in thread** grants a memory-only
  Allowance in Fulcrum. Active shares — including active use allowances and live
  turn-scoped use shares — appear in a dedicated chip strip at the top
  of the composer (`Clipboard · Allowed ×`, `Editor · Allowed ×`, `Use Editor · Allowed ×`,
  collapsing at three or more) and switch off in one click. Both the capture and
  use window/display popovers list every open window on the current workspace and
  each display with per-row **Once** / **Allow** / revoke controls and keyboard
  navigation (`↑`/`↓`, `Enter` for once, `Shift+Enter` for allow, `Delete`/`Backspace`
  to revoke), pinning to a specific window ID and clearing automatically if that
  window closes (never silently following keyboard focus). When the Agent calls
  `read_clipboard`, `read_selection`, `capture_window`, `capture_display`, or an
  input tool (`click`, `type`, `key`, etc.) without an active Share, a Share ask
  docks in the panel above the composer (**Share once** / **Allow in thread** / **Not now**,
  or **Use this turn** / **Allow in thread** / **Not now** for window/display use, also
  keyboard-accessible with Tab/Enter and `Alt+1/2/3`). On a request for one of your
  windows, **Show window** puts the drawer away and brings that window to you.
  Press Super+L to return to the request. Looking at the window shares nothing.
  The choices stay in place while the shell sends your decision. In the thread,
  the result keeps the name recorded when the Agent asked, even if the window
  has since changed its title or closed.
  A use share lets the Agent see, click and type in the window. In a terminal
  that includes running commands. The shell grants to Fulcrum
  over its trusted control channel before answering Lever (using atomic `grant_shares`
  when multiple shares are granted together on one press). An allowance given
  on a card Lever answers holds, even when the act it let through failed; a
  **Share once** share is revoked once Lever answers its card, used or not; and
  a share whose card Lever withdrew before the answer arrived is revoked. Turn-attached
  Shares fold into the turn's work header (`Shared: Clipboard`, `Shared: Window
  (Editor)`, `Shared: Use window (Editor)`, `Shared: Display (Virtual-1)`) with
  metadata only (never raw clipboard text or image payloads), capture pulls
  render as readable acts (e.g. `Captured Editor`, `Captured Virtual-1`) with
  no picture unless the thread opened the window, input acts render under the
  `Use` badge with expandable typed-text detail, and the bar mark (and fullscreen `MarkOverlay`) shows `Using` (with the pointer icon
  in an accent pill, below a live request and above a held result)
  whenever Fulcrum reports the Agent's pointer is actively using a
  window (`active_uses` in `shares_changed` / `list_shares`), and `Looking`
  while any thread holds a live Allowance or an active capture stream
  (`active_streams` in `shares_changed` / `list_shares`, highlighting the pill
  during capture even if a finished group needs review),
  also highlighting briefly on each single take.
- A new thread opens with the keyboard in the message box. In a project
  and under **No project**, the conversation stays blank until you send
  a message. If the Agent is unreachable or needs setup, the drawer
  explains what to do. The controls below the message box let you choose
  a Model and permission mode, share the clipboard, or share a window or
  display. Opening and closing a menu keeps your draft and leaves access
  unchanged.
- The person drives a thread from the drawer's message box, with slash
  commands. Type `/` at the start of any word to see commands above the box.
  The list follows the cursor, including on later lines. Typing narrows the
  list. A match at the start of a name comes before one in the middle, then
  a match in its description. Click a row or press Tab to pick it.
  While typing, use Up or Down and Enter to pick a match. If the list
  opened because you moved the cursor, or if it has no matches, Up and
  Down move between lines of your draft. If a row has scrolled out of
  sight, the first keypress brings it back into view. Escape closes the list
  and keeps the draft. With just the command in the box, Enter takes the
  highlighted row.
  In a sentence, Enter sends the message unless you moved through the list
  with Up or Down or typed the complete `/team` command at the cursor.
  Hovering over a command leaves Enter free to send.
  The drawer lists its own commands first, including `/model`, `/effort`,
  `/mode`, `/default-mode`, `/settings`, `/new`, `/launch`, `/team`, `/threads` and, where they
  apply, `/free-models`, `/sign-in`, `/project`, `/stop`, `/archive` and
  `/delete`. Mentioning `/stop`, `/delete` or `/model` in prose leaves the
  thread alone. Pick a drawer command there to use it and keep the words
  on either side. A command with choices opens its list. Delete still asks
  for confirmation. An unavailable command shows why. If the turn finishes while
  the list is open, `/stop` stays in place and cannot stop a later turn.
  Commands, Models and permission choices keep their positions while
  the list updates. New choices appear at the end. A withdrawn choice
  stays disabled. Edit the command, switch providers or reopen the list
  to see the current order.
- Type `@` to reference files or name a delegate. **Reference files**
  stays beside the message box while the choices load. Use Down and Enter
  to choose a **Role**, a **Team**, **Return** to an idle teammate or
  pick an individual delegate. Type part of a name to narrow the list.
  A role and a file with the same name can both go on the message.
  Each Model choice shows its effort and the
  [access a delegate would have](../../lever/README.md#access-of-a-delegate),
  such as **Full access**. Where that is less than this thread has, the
  choice says why, as in **Read-only commands · Can’t match Ask first**. The
  choices are the same for a draft that will start in a separate copy. The heading
  shows free places when known. A choice whose access changes stays unavailable
  under the pointer or keyboard highlight. Select the new choice to use it.
  If the access changes between the choice and the message, Lever refuses
  the message and keeps your draft.
  If two harnesses have the same name, the drawer shows their instance IDs.
  Enter on an unavailable delegate explains why. Removing a delegate
  returns the keyboard to the draft. Type `$` to look for a skill. Both lists
  keep the highlighted choice as results arrive. If it disappears or
  the list is empty, Enter leaves the draft alone. Press Escape to close
  the list, then Enter to send what you typed.
- With `@reviewer`, choose **Role** for a fresh review. With `@second-look`,
  choose **Team**, then a Model and access for each member in order.
  **Back** or Escape returns one step and keeps the draft. **Return**
  continues a teammate in the same parent and project. It keeps that
  child's earlier conversation. The other choices start fresh.
  See [named teams](../../lever/README.md#named-teams).
- Type `/team` and press Enter to choose a team, change one member for
  this message or remove the choice. **Edit saved teams…** opens **Threads**
  in Lever Settings. A saved choice of harness, Model and effort stays fixed
  until you revise that definition. Remove the role or team with its own
  button to keep files, skills and text on the message.
- The message box (and the quote comment fields that share it) keeps plain
  Markdown in its buffer while assisting with multi-line prompts:
  - `Shift+Enter` continues ordered (`1. `, `1) `), bullet (`- `, `* `, `+ `),
    and task (`- [ ] `, `1. [ ] `) lists, renumbers following ordered siblings
    (widening or shrinking nested child indentation when digit width changes),
    and exits or outdents an empty list item. Inside fenced code blocks it
    preserves leading indentation instead of continuing lists; it also skips
    list continuation during IME composition or when text is selected.
  - `Tab` and `Shift+Tab` indent and outdent list items (renumbering affected
    siblings and nested lists) when no menu or ghost suggestion is active, and
    otherwise move keyboard focus as usual.
  - Typing `` ` `` wraps a selection in backticks, auto-closes an inline code
    pair outside fenced blocks (with immediate Backspace removing the empty
    pair), or skips over a closing backtick.
  - Live styling highlights inline code, fenced code blocks, bold, italic,
    strikethrough, headings, blockquotes, and list markers while keeping raw
    Markdown visible and composing cleanly with spelling waves and IME
    underlines; drawer slash commands skip Markdown styling.
- A command that needs a choice lists the choices in the same place: `/mode`
  lists the selected harness's modes and describes the commands, writes
  and requests each allows. The mode control and the Model picker explain
  the active mode. The harness applies its rules. In **Ask first**, a
  command or edit that a rule already allows can proceed without a prompt.
  **Plan** alone gives no guarantee that files stay unchanged.
  Switching harnesses clears an incompatible pick.
  Choose access before continuing a terminal Codex thread or moving between
  harnesses whose restrictions Lever cannot compare. The drawer shows the
  mode before you send. With no choice made, Claude Code, Codex and
  Antigravity start in **Auto**, OpenCode in **Full access** and other ACP
  programs in **Ask first**. Use `/default-mode` to save **Ask first**,
  **Auto** or **Full access**. OpenCode has no Auto and uses Full access
  for that choice. The thread's own pick comes first, then the project,
  a choice remembered for this harness instance, the saved mode, explicit
  Codex settings and finally the built-in default. Use `/effort` to choose
  effort and `/model` to pick a Model. On an enabled OpenCode instance, `/free-models` switches its free
  hosted Models on or off. When the active harness offers sign-in,
  `/sign-in` opens that instance's sign-in command in a terminal.
  A failed turn that needs a sign-in has its own **Sign in** for the
  instance it ran on, even after the thread moves to another harness.
  The list starts on the choice the thread is at. A command typed whole, as
  `/mode plan`, needs no list. Press Enter to use it. Send stays disabled
  even when the cursor moves back into the command name.
  The drawer asks Lever for `models` and `efforts` when the list opens,
  since those requests start the harness.
- `/model` is the Model picker: when one harness is on, the providers it has
  Models from sit on a rail beside the Models of the one picked, and Left and
  Right move between providers; when more than one harness is on, `/model`
  fetches offers for every enabled harness, tags each row with its harness, and
  supports `<instance>:<model>` or `<harness> <model>` disambiguation.
  An exact instance ID wins. A match ignoring case must be unique. The
  free hosted Models switch appears for a single selected OpenCode instance
  or one explicitly named in the query. A search across harnesses or an
  unresolved instance name has no switch.
  Picking a Model sends `set-model` (with `instance`, moving an idle thread to
  that harness when it differs), and where the Model has effort levels the
  drawer lists them next. A thread keeps its Model and effort, and the drawer
  shows them as soon as Lever says them. For the drawer's new thread a pick goes
  with its first message, and a new thread starts with Lever's configured start
  or else the Model and effort last picked, which Lever keeps in SQLite across
  restarts (`set-last-pick`). Which harnesses, providers, and Models are offered
  comes from Lever's harness settings. Once the drawer has loaded a harness's
  Models, it refreshes them when that harness's Model settings or availability
  change. An empty composer follows the saved default while it is available.
  An explicit pick, a project's own Model or a thread's Model takes precedence.
  If the harness cannot select a Model, the composer shows the harness's
  name and leaves the inherited Model and effort out of the first message.
- The commands the thread's harness offers follow the drawer's own in the
  list, each marked with the harness's name and described in the harness's
  words (`commands`). Picking `/review` in `Please /rev before lunch` leaves
  `Please /review before lunch` ready to edit or send. The harness receives
  the whole message, including whitespace and arguments. Quotes, files,
  secrets and a selected delegate stay staged for another message. If you paste
  a possible command into a reopened thread with something attached, the
  drawer checks the thread’s commands before sending. It waits for a
  pending check, even if typing opened the list first. Editing the draft
  cancels that send. Moving the pointer over the list leaves it pending.
  If the check ends without a list, words such as `/tmp` in `Read /tmp first`
  keep the attachments. A slash word in a quote or its comment leaves the
  message's history in place.
  When a thread reopens, the harness's general list may lack a command
  offered only in that project. Until the session lists it, a mention in
  prose can send the quotes, files and attached secrets with the message.
  To keep them staged, start a single-line message with the command or
  pick it once it appears.
  Use whitespace around a command in prose. Paths like `/tmp/foo`, URLs,
  `//comment`, `a/b` and unlisted names in sentences stay ordinary text.
- When the harness offers skills, type `$` at the start of a word to
  search for one. Pick a skill to insert its name into the message. The
  `@` button opens **Insert path** to put quoted file paths in the
  message. The paperclip opens **Attach** to include file contents.
  Tab to either button and press Enter or Space to choose files.
  The docked drawer steps aside while the picker is active. Canceling
  returns to the draft. A path alone leaves it to the harness to request
  or read the file under the thread's access rules.
- To share an external credential, open **Attach** beside the paperclip
  and choose **Add a secret**, or type `/secret` and press Enter.
  Enter a public name and the value in the masked field. Press Enter
  to advance, then **Add secret** to attach it. Escape cancels. The chip
  shows the name. Tab to its remove button to discard the value.
  Names, including names in messages and thread titles, are public.
  Keep credentials out of names, commands and message text. The drawer
  refuses an edit or paste that repeats a staged value in the same
  draft or a quote comment. Keep the value out of image labels, file
  names and paths too. If a paste mixes a staged value with other lines,
  the whole paste stays out of the draft. Words already in other drafts
  stay in place when you switch threads.
- The drawer keeps unsent values in memory. Restarting the shell leaves
  an **Add again** chip for each missing value. Add it again or remove it
  before sending. Discarding the draft clears the values, even if you
  undo the discard. Stop, archive and delete clear them too. Stopping a
  parent also clears the values in each working Side it stops.
- On send, even in a new thread or a queued or steered message, Lever
  gives the Agent the name and a temporary file path. The thread needs
  access that allows edits. Apps on your account can read the file.
  Stop clears the file, and it expires after about 24 hours. If a queued
  file is gone, Lever drops that message and explains why. To retry a
  message with a secret, attach it again in a new message. See
  [External credentials](../../docs/architecture.md#external-credentials)
  for the limits of redaction and cleanup.
- When you paste into a message, the drawer checks locally for GitHub
  personal access tokens (`ghp_` and `github_pat_`), Google API keys
  (`AIza`), OpenAI project keys (`sk-proj-`), Anthropic API keys
  (`sk-ant-api03-`) and Stripe keys (`sk_live_` and `sk_test_`).
  The check includes keys that the paste completes at the cursor.
  If a key is complete at the end of the paste, words you type
  while the clipboard is loading stay in your draft. Replacing a selection
  in a key checks the whole word, including the part after the selection.
  It sends nothing to check the text. This short list **cannot find
  every key**. Use **Add a secret** when you know you have one.
- The drawer holds a match outside the draft while you keep typing.
  Tab to **Keep private** to attach each detected key. A line such as
  `SERVICE_KEY=value` keeps its name and shows `SERVICE_KEY=[private]`.
  The other lines stay in place. **Fill request** puts a single key into
  the one empty masked field of an open request for you to review.
  **Paste as text** puts the original text in the draft, where it can be
  saved and sent to the Model. Escape dismisses the offer without pasting.
  A quote comment refuses a paste that looks like a key. Paste it into
  the message box to choose how to share it.
- Send waits for that draft's file choices and pastes to finish.
  The drawer returns as soon as Files closes. You can keep typing while
  the files are prepared. Pressing Enter early leaves the draft unsent.
  A stalled paste ends with a warning after at most 30 seconds.
  The clipboard can time out sooner.
  When a selection exceeds a limit, the notice names the first file
  left out and counts any others over that limit.
- In a message, answer or quote comment, you can keep typing or paste
  again while the clipboard is busy. The words stay in the order you
  entered them. If one transfer fails, the other can finish and the
  warning stays visible until you edit again. If you change the selection,
  the drawer keeps it and asks you to paste again. A new question cannot
  take the paste. Answers accept text, including paths. Wait for a paste
  to finish before adding a quote, saving a comment or submitting an answer.
  A clock replaces **Add** or **Save** while a comment is pasting.
  You can keep typing in the comment. Canceling drops any paste still
  on the way.
- Quotes, attached files and the selected delegate scroll together above
  the message. Tab or Shift+Tab to a file to open it or to its remove
  button to leave it out. Enter and Space activate the focused button.
  Focus a quote to edit its comment with Enter. In the comment, press
  Enter to save or Escape to cancel. Tab and Shift+Tab move between
  the comment, its actions and the link to the original message for a
  quote from a thread. Enter on the link saves the comment and opens
  the message. The link and Save wait for any paste to finish.
  Leaving the card saves the edit, including when you hide the drawer,
  go to **Threads** or select another passage.
  If a paste is still in progress, finish it or cancel before switching threads.
  You can keep writing your message while you wait. A successful paste
  saves the comment without moving the keyboard. If the paste fails,
  Send waits for you to review the quote. Tab or Enter from the
  message returns to the comment so you can try again, save the words
  you have or cancel. The source stays visible as text until you
  edit or save the comment. If you put the drawer away during a paste or
  after a failure, the comment reopens with the same thread.
  Ctrl+O moves the open quote between the drawer and a separate window.
  Keep typing at the same spot without saving first.
  Adding a quote from a reply returns the keyboard to the message.
  If a question is waiting, you can keep drafting. Choose **Answer**
  to return to the question before sending the message.
  **Clear quotes** removes all the quotes.
  After removing one or more quotes, Shift+Tab from the message reaches
  **Undo** for six seconds. It stays available while focused and restores
  the quotes in order, including the comment you were editing.
  **Clear files** removes the images and documents. The text, quotes
  and delegate stay in the draft. Removing a file or quote returns the
  keyboard to the message. You can dismiss a skipped file notice.
  A separate warning about saving drafts stays until storage recovers.
- For Codex, type `/` to see available controls and usage. `/context` shows
  the thread's last reported token use, and `/limits` shows account limits
  and reset times for the instance. Send `/compact` alone to summarize
  the context and keep the thread’s record. Codex receives `Please /compact`
  as a full message. Its built-in compaction takes no message.
  `/plan on` and `/plan off` leave access unchanged. `/fast on` and
  `/fast off` override the configured speed for Models that offer Fast.
  Use each control on its own. Mentioning `/plan`, `/fast`, `/context`
  or `/limits` in a sentence keeps your attachments and settings.
- After a reply, a harness can suggest a next message in muted text in
  the empty box. Press Tab or click the Tab hint to edit the suggestion.
  Enter sends only what is in the box. Typing hides the hint and Escape
  dismisses it for that turn. Quotes, attachments, questions and menus
  take precedence. A delegate gets no hints. If you make its thread
  independent, hints can appear the next time the harness starts unless
  the thread stays read-only. To skip predictions, open **Lever Settings → Harnesses
  → Models**, expand the suggestions row and turn off **Suggest next message**.
- A thin red wave marks an unfamiliar word once you finish typing it or
  move away. This works in messages, custom answers, thread titles while
  renaming, and comments on quotes from the drawer or **Super+Q**. The
  quoted text and images stay untouched. Checking runs locally and skips
  command syntax, files, code, attachments and unaccepted hints. It stays
  off in searches, filters, project names, paths, the launcher, Calculator
  and password fields. You can always send the text as written.
  To turn checking off, open
  **Studio Settings → Input → Check spelling as I type**.
- Right-click a word or place the caret on it and press **Shift+F10** or
  **Menu**. Use ↑ and ↓ to choose a correction, then Enter or Space to
  apply it. Escape closes the menu and keeps the selection. **Ctrl+Z**
  undoes a correction and **Ctrl+Shift+Z** redoes it. **Ignore** lasts for
  this draft or answer, including across thread switches and hiding the
  drawer.
  In a title or comment it lasts until you finish or cancel that edit.
  **Add to Dictionary** saves the word across apps. On a learned word,
  **Remove from Dictionary** reverses that choice. Both choices update
  open [Editor documents](../editor/README.md#spelling). If saving a word
  fails, Enter retries and Escape closes the menu. Your draft stays intact.
  If the dictionary cannot load, you can still type and send. Check
  [Input](../studio-settings/README.md#input-and-power) for the status.
- The message box holds many lines: Enter sends, Shift+Enter begins a new
  line, and pasted text keeps its lines. It grows with what it holds, to
  eight lines, and then scrolls. What the person typed in a thread and did
  not send is there when they come back to that thread, and when the drawer
  is put away and summoned again. In the box, under what is typed, two
  controls show the harness mark with its Model and effort, and the
  thread's mode. A long Model name shortens without cutting into the
  effort. The attachment, sharing and send buttons move below these
  controls when space is tight. Either control opens the picker.
  Before the list loads, the drawer uses a saved Model name when
  available. It makes simple names such as `big-pickle` readable as
  **Big Pickle** and keeps version numbers and opaque IDs intact.
  When the list arrives, the label and tooltip follow the selected
  Model even if the pointer stays still. The mode control stays put.
  Each harness has a name and a mark. The Harness, Provider and Model
  lists sit side by side. In a narrow drawer the harnesses sit above
  the providers and Models.
  **Current** marks the thread’s harness and a check marks the selected
  Model. During a pending move **Next** marks the new destination.
  A fill shows the harness and provider being browsed. Keyboard focus
  has its own outline.
  A search on an idle thread looks through every enabled harness. Each
  match names its provider and harness under the Model. When harnesses
  share a name, their instance IDs distinguish them in the picker and
  move history. You can search for the ID shown. Point to a result
  or focus it with Tab to see where a move goes and how access will change.
  During search, **Current settings** keeps effort, switches and mode in reach.
  On an idle thread, picking a harness lets
  the person browse its Models without moving the thread. A note
  names the destination and says when to choose access or how the mode
  will change. When browsing a destination, expand **Current settings**
  to adjust effort, switches and mode. This row reads **Current** in short windows
  with a setting to show and **Next message** during a pending move.
  Picking a Model on the original harness during a pending move restores
  the mode the thread had there. The picker shows any change in access.
  When you choose another Model before sending, Lever tries the original
  mode if it tightened access automatically, or the mode you explicitly
  picked. This also applies on the pending destination. The preview includes
  changes to network access and review. Some moves require a fresh choice
  of access before sending.
  Picking a Model sends `set-model` with that instance. While a turn works, other
  harnesses are dimmed and locked until the turn ends. When a
  thread moves between harnesses, a centered heading appears in the
  timeline (`Moved` directly before the turn that
  committed the move, `Move failed` in danger tone only on move/handoff
  failure, and `Move pending` at the foot of the thread before the next turn
  runs). A clock marks the pending move. It and the composer show the same
  harness name and mark for the next message. Until the next turn starts,
  picking a Model on the original harness cancels the move. The timeline
  explains this choice when that harness offers a Model the person can pick.
  The history keeps each mark's
  own colours. A corner swatch distinguishes two instances of the same kind
  and preserves the saved accent when an instance is gone. The heading
  includes the mode when it tightened. The harness and Model names stay
  together below it, with full names in tooltips. When a thread's target harness is off,
  removed, not installed, not signed in, locked, or unsupported, or when no
  harness is on, the composer stays lightweight with no stacked warning banner:
  Send is disabled (drawer slash commands stay usable), the input placeholder
  states the short reason, and the controls row either keeps a muted clickable
  harness chip (`Claude Work (Off)`, `Gemini CLI (Removed)`) with a subtle
  **Lever Settings** link when fixable there, or replaces the picker with a
  compact **Open Lever Settings** button when no harness is on. Beside
  `Codex (Not signed in)` the link is **Sign in**, which opens that harness's
  own sign-in in a terminal. When no enabled harness can answer, a new
  thread offers sign-in for one that needs it. If a check ended without
  an answer, the heading says **Lever couldn’t check sign-in** and
  **Open Lever Settings** leads to **Check harnesses**. With sign-out
  confirmed, the heading says **No harness is signed in**. When the heading
  or chip leaves the choice unclear, the button names the harness, as in
  **Sign in to Codex**. The person can write the message
  first. The draft stays through the sign-in, and `crowbar-agent login` has
  Lever check again as it ends. The picker
  includes the effort levels of the thread's Model, its switches, the modes
  and **Lever Settings**. A switch, such as **Fast** or **Ultracode**, is a
  row with what it costs, and shows only when the harness reports it for this
  Model. One that is on also shows while no list has it, as when its Model is
  hidden or Lever has not read what the Model offers, so it can always be
  turned off. The control in the message box
  names each one that is on. A typed `/fast` changes the same switch. Picking
  another Model turns them off. With the free hosted Models switch present, narrower windows
  show **Lever Settings** as a gear. The switch names the OpenCode instance
  it affects. This applies across threads. Requests for these Models go
  to OpenCode’s makers. A harness's icon is the mark of its kind in the mark's own colour,
  with the instance's accent colour at its corner where the person has two
  of that kind, and a harness with no mark shows its letters on its accent.
  Each thread's details show the same icon. A pick in the picker sets the thread as `/model`, `/effort`, and `/mode` do,
  and leaves what the message box holds. Escape, the control again, or a
  click anywhere else puts the picker away. The picker reserves space for
  the list so the harnesses stay under the pointer as Models arrive.
  Tab moves through its harnesses, providers, Models, current settings, switches,
  the free hosted Models switch when available, and Lever Settings. The focused item
  scrolls into view. Enter picks it. The picker shows over a list a slash in the
  message box would bring up. A thread in full access, which
  asks nothing for what the person's account can do, shows its mode in the
  warning colour with a mark, in the box and in the picker. While a turn works, a message sent from
  the box goes into that turn where the thread's harness can take one, as
  Lever's `models` says (`steering`): it shows in the turn's answer where the
  harness took it, as the person's message does, set to the right, and stays
  there when the thread is read again. Where the harness cannot take one, or
  did not take this one, it waits under the turn, faded, and goes as its
  own turn when the turns before it end. The text stays in the box until Lever
  has saved the message. Then the box is empty and the message shows under the
  turn, while the harness has yet to take it, with **The Agent will read this
  when the current step ends**. A message the harness took says **To be read
  after this step** for as long as a command that began before it holds the step
  and the Agent has done nothing since. A command that moved to the background
  holds nothing back. A message Lever has yet to answer holds back only the next
  one from its own thread. The list, **New thread** and every other thread
  stay open meanwhile. Lever answers one request at a time, so a thread you
  open then can say **Opening thread…** until it has answered the message. You
  can leave it for another one. A message that is refused after you left its
  thread stays in its box, and the drawer names the thread. A command that
  moved so that the Agent could read your message says **In the background**
  until it ends. **Stop** stays for that long, also after the Agent has
  answered. **Take back** (`unqueue`) removes
  a waiting message while connected and returns the keyboard to the
  message box. Anything you were typing stays there. The box says
  **Queue a follow-up** when a message will queue, including while an
  earlier message still waits. Otherwise it says **Write a follow-up**.
  Stop drops what waits, which then shows as not sent. If delivery is
  uncertain, Lever says so and never resends the message on its own.
- **From** and a thread title above a message tell you which Agent sent
  it. This includes messages waiting for a turn, messages taken into the
  current turn and the first message of a thread the Agent launched. Open
  the title to go to the sending turn. When the sending thread is gone,
  the title stays as plain text.
- **Side** lets you ask something or get something done alongside a
  conversation, with or without a project. The original turn keeps
  running. Choose **Side** above the conversation. The button says **Ask in Side** when there’s
  room and shows two speech bubbles when space is tight. You can also
  type `/side` or `/btw`, or select a passage and choose **Ask in Side**. Words
  after a shortcut become the question.
  A selection appears as a quote. Check the draft and press Enter to
  send. The parent keeps its own draft, reading position and focus.
- Side starts with the parent’s folder, harness, Model, effort and access,
  and with every switch off.
  The lines under its title show the access it has now, the folder
  it shares with the parent and the [context Lever could verify](../../lever/README.md#ask-side).
  A native copy includes the completed conversation through the named
  reply. A handoff includes excerpts of recent text, including an answer
  in progress. The first message takes text and text quotes. After that,
  attach files, share a window or allow root there as in any thread.
  Side doesn’t inherit the parent’s Shares, attachments or root allowances.
  It asks for its own.
  If Side can’t start, it explains why. The unsent question and quote
  stay in a draft you can reopen and retry.
  The Side list counts drafts separately from threads.
  When the parent works in a managed copy, the Side draft tells you
  both threads see edits in that copy. Lever checks the original folder’s
  limits and the copy before each send. If the copy was removed, you
  can still read the conversation.
- Side can edit files, run commands and use the desktop with the same
  approvals as its parent. Ask it to tell the parent something and it
  sends one message with a link back to Side. It can’t delegate, start a
  thread or move to another folder or harness. Choose a mode, Model or
  effort for it in the message box. A mode with more access than the
  parent’s, or one that can ask for more, is refused. If the parent’s access tightens while Side works,
  the Side turn stops and says so. Side gets its own mode back once the
  parent allows it and Side’s work is done. Both work in one folder and nothing is
  locked. When files changed while both were working, the changes row under
  the Side turn says how many may not be its own:
  **3 files changed · 2 may be another thread’s**. The count appears once the
  other turn has ended too, and on that turn as well.
- **Back** returns to the parent. At 760 pixels the parent stays beside
  Side and **Close Side** returns to the conversation. At 1,024 pixels
  the thread list fits too. Open **Side threads** under the parent title
  or **Switch Side** in a question to switch between them. An empty,
  unused Side disappears when closed. Drafts and sent questions survive
  a restart. Search finds them even while they have no ordinary list row.
- To use part of a Side answer, select it and choose **Add to
  conversation**. The quote joins the parent’s draft. You decide when
  to send it. Side returns nothing automatically. Stop in Side ends its
  own work. **Stop all** in the parent stops attached work too and
  keeps the records. **Make independent** asks for confirmation, gives
  the thread its own row and lets it keep working when the parent stops.
  It stays in the same copy. Both threads still see the same files.
  It keeps the access it has and follows the ordinary project history
  rules. If its mode and the parent's [differ in when they ask
  you](../../lever/README.md#set-mode) so that Lever can't keep to both, it asks
  first and only reads until you pick another mode. If the parent is planning
  then, pick another mode in the thread to let it do more.
  See the [scripted drawer check](../../lab/void/README.md#review-side).
- A thread link in an answer or a quoted passage from a thread shows the
  thread's current title and status. So does a bare `crowbar-thread://`
  address in a message. Links inside code and excerpts from other apps
  stay literal. Copy Markdown keeps the original link. Deep message
  links (`crowbar-thread://t-<id>#turn-<N>`, `#turn-<N>-steer-<K>`, or
  `#turn-<N>-reply`) also name the message and scroll straight to it, including
  inside the current thread. Click it or use Tab or Shift+Tab and press Enter
  to open that thread. Return through **Threads** to pick up your draft. A link
  can only open a thread already in your list. A missing, archived or deleted
  thread shows **Unavailable** in muted text. Following a link gives the Agent
  no access to another thread.
- A quote from a thread tells the Agent where it came from: the thread,
  the message and up to 32 characters of that message on each side of
  the selection. The quote shows that text dimmed around the marked
  words while you write its comment, in its row and card while it is
  staged, and after you send it, so you see everything the Agent gets.
  A sent quote shows the words you selected, including when you copy
  or quote them again. The Agent also gets the Markdown for headings,
  lists, tables, quotes and code.
  When the words are too long for the room, the comment card, the row
  and the open card leave out the middle of the words, so their start,
  their end and the text on both sides stay in view; the Agent still
  gets every word.
  The parent beside a Side shows sent quotes the same way. A staged or sent quote
  names its message and opens it, and shows **Unavailable** once the
  thread is archived, deleted or missing. **Ask in Side** and **Add to
  conversation** carry the same place.
- An answer shows Markdown paragraphs, headings, lists, quotes, strong and
  emphasised words, links, inline code, fenced code in the mono face and
  tables as rows of cells. The drawer keeps line breaks in paragraphs,
  list items and quotes while wrapping long lines to fit. It reads the
  answer again as each piece arrives.
  Select words in a reply and press Tab to reach **Copy**. Tab moves
  through **Copy Markdown** when the selection has formatting, **Quote**
  and any available Side action. Enter or Space uses the focused action.
  **Ctrl+C** copies the text, **Ctrl+Shift+C** copies the Markdown and
  **Super+Q** opens the quote card, the same card Quote shows for a quote
  from another app ([Ask Agent](#ask-agent)). Tab and Shift+Tab move
  between the comment, **Cancel**, **Add** and **Close quote** in the
  title row. Enter adds the quote. Escape or **Close quote** cancels it.
  A long comment scrolls inside its field.
  Clicking outside closes an empty comment unless a paste is in progress
  or needs another try. Once you type, the comment stays open even if
  you click outside or the linked thread changes name. Hide the drawer
  or visit another thread from the launcher. When you return, each thread
  keeps its own unfinished comment and caret until you add it, cancel it
  or end the thread. If the passage is still in view and matches your
  selection, the drawer highlights it again beside the comment.
  Unfinished comments last only while Shell is running.
  Escape cancels the comment. Escape on a selection clears it and puts
  the keyboard back in the message.
  A web link shows the destination's host beside the title. A bare address
  shows it too when a user name comes before the host. Click an `http://` or
  `https://` link to open it in your default browser, or use Tab or Shift+Tab
  and press Enter. The draft, the thread's place and the clipboard stay as
  they were. A link is followed only when you press and release it in place:
  dragging across it selects its words, and scrolling, another button or a
  link that changes under the pointer calls the click off. Right-click the
  link, or press Shift+F10 or Menu while it has the keyboard, for **Open
  link** and **Copy link**. **Copied** shows beside the link for a moment.
  If the browser cannot be opened, a notice above the message box says so
  and offers **Copy link**.
  A Markdown link to a local file shows its path beside the title. Click it
  or press Enter to open the file in your default app. A folder opens in
  Files. Files selects a program, an executable script or a `.desktop` file
  so you can inspect it safely. Right-click or press Shift+F10 or Menu for
  **Open**, **Show in Files** and **Copy path**. If the file is missing,
  the notice offers **Copy path** too.
  The drawer reads local `file:` addresses and absolute paths. It resolves
  a relative path in the working folder of the thread that contains the
  answer, including an archived thread or the parent beside a Side.
  A quote uses the folder of the thread the words came from.
  For spaces, put angle brackets around the path or write `%20`.
  `[Plan](<notes/First draft.md:42>)` and `[Plan](notes/First%20draft.md)`
  open the same file. Line numbers such as `:42` and `#L42`, columns
  such as `:42:7` and `#L42C7`, and ranges such as `:42-50` and
  `#L42-L50` stay out of the copied path. For a literal colon, number
  sign or question mark, write `%3A`, `%23` or `%3F`. Start a filename
  containing a colon with `./`, as in `./plan%3A42.md`, so it cannot be
  mistaken for an address scheme.
  For a name without an extension, write `[Readme](./README:42)` or
  `[Readme](file:README:42)`. A bare `README:42` looks like an address
  scheme, so clicking that link copies its address.
  Plain paths, code and excerpts from other apps stay literal.
  Clicking a link to a named section such as `README.md#setup` copies
  the address and shows **Copied**. The same applies to a relative link
  without a known working folder, a path starting with `~/`, a remote
  `file:` address or another scheme such as `mailto:`. The drawer also copies a web
  address the launcher refuses, such as one with a user name or password,
  a host outside ASCII (its `xn--` form opens) or a malformed escape like
  `50%`.
  Links in an archived thread's messages work the same way, and the notice
  shows in that panel. Characters that reverse the direction of text are left
  out of a line with a link, so the host always reads as it is.
  A block of fenced code says the language its fence named and is coloured
  by it, with the desktop theme's terminal colours, from syntect's grammars;
  code with no grammar, over 64 KiB, or with a line over 2000 bytes shows
  plain. Its copy control puts the code on the clipboard exactly as written,
  with no line added at its end, so it can be pasted into a terminal and
  read before it runs. **Wrap long lines** is highlighted while wrapping
  is on. Turn it off to scroll sideways. Clicking either control leaves a
  focused draft ready for typing or pasting. Tab to either control and press Enter
  to use it without sending a draft. A path in a sentence stays on one line
  where it fits ([GPUI's line breaking](../../third_party/gpui/patches/README.md#what-became-of-the-patches-the-022-copy-carried)). The person's message sits to
  the right. Each turn renders as a permanently interleaved chronological timeline of
  compaction rows, settled reasoning rows (`thought:<id>`), grouped one-line work bursts
  (`burst:<first-act-id>`), inline agent rows (`subagent:<id>` and `task:<id>`), assistant
  prose, and steered user messages. Consecutive tool calls (and any reasoning between them)
  collapse into a single natural-language summary line ordered by first appearance (for example,
  `Ran 1 command`, `Changed 2 files and ran 3 commands`, or `Running 1 command…` with an active
  dot while working) that opens to its individual reasoning and act rows (`act:<id>`). Expanding
  an act shows its detail, with **Show all of it** (`act-whole:<id>`) and **Read more**
  (`read-act:<turn>:<id>`) when Lever cut a long non-share detail short. Standalone reasoning
  rows show a single-line headline and expand to the full reasoning trace, with **Read more**
  (`read-thought:<turn>:<id>`) when truncated. Context compaction renders inline as a quiet
  one-line row (`Context compacted`, `Compacting…`, `Compaction failed`, or `Compaction
  cancelled`).
  A turn's `turn.changes` file link stays visible after the answer without opening a burst.
  The first send shows **Sending message…** until the turn arrives. You can open
  another thread meanwhile, and the new one waits in the list.
  Below the message, **Working** gives way to **Replying** as the answer
  streams in. After ten seconds with no activity from the Agent, the status
  says **Waiting for first response**. The elapsed time covers the whole turn.
  In a child that Lever waits to start again, the status says **Trying
  again, attempt 2 of 3** with the reason below. Once that attempt starts,
  **Attempt 2 of 3** and the time stay until the Agent's first activity.
  Under **Working**, a row names the command or other act once it has run for
  0.3 seconds, and it opens to the output so far. When the act ends, its room
  stays until the reply starts or the turn ends, so the conversation above
  holds still from one command to the next. A command that needs an answer
  shows at once.
  If you scroll up, the drawer keeps the passage in view as the answer
  grows, including when you hide the drawer and come back. Choose **Jump to
  live reply** to follow new text or **Jump to latest** after the reply ends.
  Tab to the button and press Enter or Space to return to the message box
  without sending the draft.
  A command can reach the drawer before its permission request. In
  **Ask first**, the drawer shows **Command** until it can confirm that
  the command was allowed. A command request in any mode shows
  **Allow this command?** and the choices. **Allow once** has a heavier label. No choice is
  preselected. If you were typing, the message box keeps the keyboard.
  A tall drawer shows **Waiting for permission** under the message.
  The command appears with its choices. Other commands and any extra
  details stay in the conversation.
  If the card is folded or there is other live work to show, the status
  reads **Waiting for you**. The drawer shows when it sends the decision.
  In a tall drawer, **Review** (`review-request`) beside the waiting status
  unfolds the request and puts the keyboard on its heading. It leaves the
  draft and every choice untouched.
  For an external credential, the drawer shows who asked, the reason,
  when the card closes and how long the temporary files can last.
  The card stays open for up to an hour, even after the Agent finishes
  its turn or the turn is interrupted. If you submit it later, the Agent
  can continue in this thread. **Submitted** means Lever has your answer.
  **Provided** means Lever passed it to the Agent. If delivery is
  unconfirmed, check with the Agent before trying again.
  Stop, archive, deletion, changing the Model or access, or restarting
  Lever closes the card. Other apps on your account can
  read those files. **Open** names the sign-in host
  and opens it in your default browser. Check the host before signing in.
  A private field hides what you type. Use its eye button to check it.
  Tab and Shift+Tab move between the link, fields and buttons. Enter
  advances to the next field or submits from the last field. Leave an
  optional field empty to skip it. Escape declines the request.
  Closing the drawer or folding the card clears the fields. The first
  answer from any client settles the request. If another client answers,
  the request expires or Lever disconnects while you type, focus moves
  off the fields. Press Tab or click a control before using number
  shortcuts on the next request. History keeps the label and outcome.
  Never enter your local CrowbarOS password here. Fulcrum handles
  requests to act as root.
  When the Agent asks for one of your threads, the card **Read a thread?**
  shows its reason and [your own threads](../../lever/README.md#a-thread-the-person-chooses).
  Search by title or project. Up and Down choose a thread and Enter allows
  it. Tab moves on to **Don’t allow** and **Allow**. Escape in the card
  allows none. Nothing is chosen for you. The thread you chose keeps its
  mark and scrolls into view when you clear the search or the list
  reorders. **Allow** waits while the search leaves it out. If the text
  would go to another harness or Model, the card names it once you choose.
  The turn then keeps a link to the thread, with **Take back** while the
  Agent can read it.
  When the Agent suggests a [project note](../../lever/README.md#project-notes),
  the card **Keep this note?** shows its kind and all of its text and source
  in fields you can change. **Keep note** or Ctrl+Enter keeps it as shown,
  once every line has been in view at the drawer's present size. Until then
  **Read the rest** or Ctrl+Enter goes to the first part you have not seen.
  **Don’t keep** or Escape keeps nothing. Enter in the text starts a new
  line. What you change stays while you look at another thread or panel. The
  Agent waits about 3 minutes. If it stops waiting first, or the note is
  answered somewhere else, your version is in the project's notes as an
  unsaved note. After **Don’t keep** it is there under **Undo**. There too you
  can keep it only once every line has been in view. The controls are
  `note-ask-kind:<kind>`, `note-ask-text`, `note-ask-source`, `note-ask-more`,
  `note-keep:<id>` and `note-refuse:<id>`.
  When there are live details, press the status (`working-footer:<turn>`)
  to fold or reopen them. A folded row names the current action. Compaction,
  reasoning and tool rows shimmer only while visible and connected, and stay
  steady under reduced motion. Open a reasoning row (`thought:<id>`) to
  follow the trace or a command (`act:<id>`) to follow its output. Scroll up
  to read earlier lines or Tab to **Command details** and use the arrows,
  Page Up, Page Down, Home or End. Choose **Jump to live** (`tail-live:<key>`)
  or press End to follow again. Share reads show only `ShareAudit` metadata.
  A capture of a window the thread opened also shows its picture with the
  others the Agent looks at, described below. A capture of the person's
  windows, another thread's windows or a display never does.
  A completed `generate_image` act stays visible between work bursts. The
  preview names the Model and Provider or Harness and gives the original
  dimensions and format. Choose **Open in Viewer** on the preview or
  **Reveal in Files**, or focus either button with Tab and use Enter or
  Space. The shell gets the preview from Lever. It sends only the thread,
  image ID and choice of app back to Lever. A moved or changed original
  leaves the preview in place with a notice beside the action.
  [Check the image gallery](../../lab/void/README.md#review-generated-images).
  The pictures the Agent looks at show as a row of thumbnails under the run
  of work they belong to (`viewed:<place>:<act>:<id>`), folded or open, also
  while the Agent still works. A picture it looked at twice in a run shows
  once, and a file that changed in between shows both versions. A subagent's
  pictures are in its pane. Choose a thumbnail to see it full size. The
  arrow buttons (`lightbox-prev`, `lightbox-next`) and Left and Right go
  through that row, Tab stays inside the view, and Escape or Close
  (`lightbox-close`) returns to the thumbnail. The larger picture is read
  from Lever when its thumbnail is opened, on a connection of its own, and
  decoded away from the drawer's thread. When Lever no longer keeps it, the
  thumbnail stays with a line that says so. **Open in Viewer**
  (`lightbox-viewer`) is there while the original file is unchanged. As with
  generated images, the shell sends only the thread and image ID and never
  sees a path. The same view shows the pictures in a message or a quote.
  **Quote** (`lightbox-quote`) beside Close puts the picture in front in the
  message box as a quote, closes the view and moves the keyboard to the
  message. Add a comment, remove it or send it from there. It works for
  pictures the Agent looked at and for those in earlier messages, and takes
  the larger picture, so the original file can be gone. A subagent's picture
  goes to the message box of its thread. In a narrow drawer its pane closes
  to show it. While the button is off, its description and its tooltip say
  why: the picture is loading or its larger copy is gone, or the message box
  takes text only, as for the first message in a Side. The line under the picture says so too, for
  text only while the button has the keyboard. When the message
  already holds six images it stays as it is and that line says so.
  [Check the viewed images](../../lab/void/README.md#review-the-images-the-agent-looked-at)
  and [Quote in the full-size view](../../lab/void/README.md#review-quote-in-the-full-size-view).
  A local picture on its own line in an answer (`![description](path)`)
  shows there with its description. Choose it by pointer, Enter or Space to
  see the copy kept with the thread at full size. A picture shown there
  leaves the row under the work. A picture Lever can’t read shows as a link
  with the reason. A web address stays a link.
  A local video the Agent embeds in its reply (`![name](path)` on a line of
  its own) shows in that place as a card (`video:<id>`) with a still, a play
  mark and the file's name. Choose it by pointer, Enter or Space to play it
  in Viewer. A video with no still shows its name with **Open in Viewer**.
  A file that was moved, has changed or can't be opened leaves the card in
  place with a notice below it. Lever finds the videos and makes the stills.
  The shell reads no file and sends only the thread and video ID. Until
  Lever knows of a video, and for a link or a remote address, the reply shows
  as it was written. Copying a reply, or words selected across a video,
  copies the embed.
  [Check the videos](../../lab/void/README.md#review-videos-in-a-reply).
  Native subagents render inline as flat one-line rows (`subagent:<id>`) showing their harness
  mark, title, live activity or settled excerpt, optional **Waiting for you** badge, and elapsed
  or completion time. Clicking a native subagent row opens it in a right-side pane beside the
  thread (or full-width with **Back** below `WIDE_FROM`, closed by `subagent-close` or Escape),
  with any waiting request on narrow viewports. The pane reads as a turn does: each prompt is a
  folded row (`prompt:<id>:<message>`) in its place, the acts between two passages fold into
  one work burst, and what the subagent says has the size and color of an answer. While the
  subagent works, the turn's live footer (`working-footer:<id>`) shows below its work. The pane
  then opens at its newest, and follows new output until the person scrolls up. While a
  subagent still works after its turn ended the thread stays working and Stop remains available.
  A message can still be sent then, and the mode, Model, and effort changed, though a message
  waits while a subagent's request does: Lever says to answer it, or stop the thread, first.
  When the harness goes on by itself after a subagent reported, its turn shows a quiet line,
  `The Agent went on after a subagent reported`, in place of a message, and a message sent
  meanwhile takes that turn over. A job that starts a turn shows
  `Claude Code started a scheduled turn`. Automatic `/compact` turns render as an inline compaction
  status row without a user message bubble. Messages sent during compaction wait for the turn
  to finish.
  The brief of a delegate folds the same way in the child thread (`brief:<turn>`). The row says
  **Brief** or **Prompt** and how the text begins, or only that word when none of the text can be
  read. Open, it shows the text as Markdown, with
  **Show all of it** (`brief-whole:<turn>`, `prompt-whole:<id>:<message>`) past 12 lines or 800
  characters. A brief ends with **You can’t recall the brief or files sent to a Model.** A picture
  in either shows as its link. A row stays open or folded while the thread is in front.
  A search result, a quote's source or another link to a brief opens it whole. When Markdown hides
  the words that were found, the saved text around them shows right under the brief.
- When an Agent [gives work to other threads](../../lever/README.md#delegate)
  and has to ask first, the request is titled **Give this work to another
  thread?** or **Give this work to 2 threads?**. For each thread it shows the
  harness, Model, effort, [folder or copy](../../lever/README.md#where-a-delegate-works)
  with the copy's branch, exclusions and commit to compare with, access and why that is less, then the whole brief. **Allow in separate copies**,
  **Allow in the project folder** or **Allow in the shared copy** can stand between
  **Allow once** and **Decline**, to change where the threads work. The text scrolls inside the
  request, which takes up to half the room above the message box. A note says that a Model can receive the
  brief and the files it reads.
- A [task](../../lever/README.md#tasks) the Agent gave out
  appears on the parent turn under the group's purpose and ID.
  [**Pause group**](../../lever/README.md#pause-group-and-resume-group)
  holds new starts and returns, including work given out under the group.
  The rows distinguish **Paused**, a request that needs **Resume group**
  before you can answer, an operation still finishing and a turn that
  cannot pause. A task that ended can still show **Answer on the desktop**
  or **Finishing an operation** beside its outcome.
  **Resume group** leaves unanswered requests for you.
  After a restart it also leaves interrupted work for recovery.
  **Stop group** (`stop-group:<id>`) stops unfinished attached assignments and cancels that
  group's automatic return. While a group of several works, its heading
  says **Reports each result** or **Reports when all finish**. **Return
  pending** appears when a result waits for the parent, or the report waits
  for independent threads to finish. With no attached work left to stop,
  **Stop group** then cancels just the report. If a task was interrupted,
  the line below the group says when the other results still return. When
  Lever tells a working Agent that a task ended, a quiet line at that place
  in the turn says so, beginning `Lever told the Agent`. It is not one of
  your messages, so it has no bubble and nothing to branch from.
  The same control works beside a child. The heading shows **Stopping group**
  until the attached work ends, then **Group stopped**. Completed results stay
  readable. Other groups and threads marked **Independent** beside the timer
  keep working.
  Each assignment renders inline at its chronological place as a row
  (`task:<id>`) showing the harness mark (with a tooltip naming the Model,
  effort, assigned turn and access),
  purpose or **Task 2** when it has none, optional **Waiting for you** badge, **Can edit** or
  **Read only**, live activity or settled excerpt,
  optional `Draft` / `May be stale` indicators, and elapsed time or completion time.
  Before **Can edit** the row says where the thread works: **Project folder**,
  **Parent’s copy** or **Own copy**. Its tooltip has the path, the branch and why
  Lever chose a copy. For a thread that only reads, the tooltip says what it reads.
  Once the thread that the parent’s copy was made for is archived or deleted, no
  place is shown for others that work there.
  In a narrow drawer the access shows as its icon alone, and beside **Waiting for
  you** it can give way entirely. The row’s spoken name
  gives it in a sentence, such as **Has its parent’s access: Ask first.** It
  says that only while the two are the same. A child with another mode than
  its parent has now is named by its own, such as **Access: Ask first.** When a
  child got less than its parent, or less than was chosen for its target, a
  line below gives the reason.
  When the attached child has windows in its Agent’s workspace, the current
  assignment offers **Visit** and a separate **Bring here** for each named
  window. A hidden window is marked **Minimized**. **Visit** prefers an
  unminimized window. Both actions restore the chosen window if necessary.
  **Back to 4**, for example, returns to workspace 4. The drawer
  keeps the parent open at the same passage, with its draft and keyboard
  focus. Use Tab or Shift+Tab to reach a control and Enter or Space to choose
  it. The assignment itself still opens the conversation, even when there
  is no window or Fulcrum is unavailable. No preview or share is needed.

  Choose **Preview** to see the child’s workspace in the row. You can
  open more than one. Choose a picture to visit that workspace, or to
  return if you’re already there. **Hide preview** ends its permission.
  Scrolling a picture out of view clears it and stops requests for new
  frames, even in a long conversation. Scroll back to see a fresh picture.
  Covering the picture in a popped-out window pauses just that preview.
  If the Agent window spans two displays and you visit on one, pictures
  still visible on the other keep updating. An approval, the screensaver
  or a check on a new app can also pause a preview. It resumes when the
  picture can be shown safely.

  Minimizing the Agent window or hiding it entirely with a visit or
  workspace switch ends its previews. Closing the row or drawer,
  minimizing or moving the chosen window, locking the desktop, Stop or
  losing access also ends the preview. Choose **Preview** again when
  the window is available. If an app is protected or a window belongs
  to someone else, the drawer says **Preview unavailable**. Choose
  **Retry preview** to ask again. You can still
  open the conversation, inspect results or use **Visit**. The pictures
  stay out of the Agent’s shares.

  For [alternatives](../../lever/README.md#trying-alternatives), choose
  **Compare versions** on the parent’s group. The comparison shows the
  common starting files, each answer, file evidence and any later revision.
  Choose **Open thread** to inspect the work or ask for another pass. Escape
  takes you back to the parent. **Visit** and **Back** on the assignment
  let you try its windows while keeping your place in the parent.

  From the project conversation press Ctrl+Shift+G and choose the goal.
  Tab to **Visit workspace** to try a version and use **Back to workspace**
  to return. **Compare versions** opens the group for that goal. Press A
  when there’s one group, or Tab to the group you want. The goal lists
  up to eight groups, separately from its latest tasks. For older
  groups, open the assignment in the project conversation.
  **Open thread** lets you revise just that copy. Alt+Left takes you
  back to the same goal and draft. Focus returns to the task link.
  If only the group is still listed, focus returns to its
  **Compare versions** link.
  If a window closes, the thread and copy stay available.

  Use Tab and Shift+Tab to reach each version. Press Space or Enter on
  **Select** or **Deselect**, then choose **Save choice**. To clear a
  choice, deselect every version and choose **Clear choice**. Escape
  closes the comparison without saving a pending selection. A later edit
  can make a saved choice stale. **Check again** reads the current files.
  A failed version can be opened for revision. Neither saving nor clearing
  applies files or removes copies. **Review removal** checks a single
  copy. **Keep** leaves it alone. Discarding unique work takes a separate
  decision.

  **Earlier choice** keeps the old turn on record. If one chosen version
  changes, review the whole set, including the unchanged versions. For
  an open goal, check the current instructions before choosing. A change
  to the goal also requires a new choice. After Finish or
  Stop, **Recorded choice** shows the turn and goal revision you chose.
  If you made a thread independent, press P on the open goal to
  select its copy separately.

  **Compare changes** opens the copies in the saved choice. Match
  **Version** to the files you chose. Use **Keep** for the parts you
  want, then **Preview**. Escape before **Apply selection** leaves
  the project alone. After applying, choose **Review result** and run
  the agreed project check in the destination. Escape returns to the
  goal with the result and the versions that contributed to it.

  When the child gave work to others, the line below says **2 delegates
  working**, or **Waiting for 2 delegates** once its turn has ended. With only
  tasks left that wait for others, it says **Waiting for 1 task to start**. The badge
  takes its place while the child or one of them needs you. Open the child to
  see its own rows. An answer it gave before their results came is labelled
  **Answer so far**, then **Earlier answer**. **Task answer** is the one that
  goes back. When the drawer can’t tell which one did, such as after the parent
  was archived, both are labelled **Answer**.
  A failure, interruption or refusal can add a reason and next step
  within the same keyboard target. So can the files that changed while a
  thread with its parent’s access worked. **Changed worker/store.rs and 2 other
  files.** names what its harness reported. A warning names a file that
  Lever can’t account for, or one that another thread changed too. The row
  shows two of these lines and says how many more there are. They update after the
  task ends, as Lever learns more. If the thread has its own copy, Lever names every
  known change and all are in it, the row adds **This task changed its copy. See Saved results
  for the project.** A copy that can’t be made leaves a refused row with the reason.
  **Review copies** opens **Compare changes** for a task or group. In a
  project thread, **Project copies** also offers independent copies
  and **Saved results**. Find it in the header or under **More** when
  space is short. Select a copy or a change with Tab and Enter.
  **Preview** shows the combined changes and any conflicts. Escape cancels
  before **Apply selection** and restores the draft. **Review result**
  shows the recovery point, saved checks and a fresh recovery preview.
  After Stop, open **Saved results** to see which files changed. **No files
  changed** means there is nothing to recover. If recovery stopped before
  the first file, the earlier result and checks remain available.
  [Applying, checking and recovering](../../lever/README.md#integrate-copies)
  are separate decisions.
  A task that [comes after others](../../lever/README.md#starting-after-other-tasks)
  shows a clock in place of its time. The line below says what it waits for,
  such as **Waits for “Check the API”**, or **Ready to start** once they have all succeeded.
  When only you can let it go on, the line also says how, such as **Write to this thread to go on.**
  It has no thread to open until it starts. If it can never start, the row says
  **Not started** and gives the reason.
  When an assignment fails to start before its prompt is sent and
  [Lever starts it again](../../lever/README.md#tasks), its row says
  **Trying again** in muted text. The line below names the next attempt,
  why the last one failed and that no prompt was sent. The next attempt
  looks like other work and adds **Attempt 2 of 3**. Once finished, the
  row looks like any other and its tooltip says **Finished on attempt 2**.
  After the last attempt the row says **Failed**, gives the reason and the
  next step, then how many times Lever tried. Other rows in the group
  keep working and open as usual. Clicking a delegated row opens the
  child thread in the right-side pane beside the parent (at 760 pixels
  wide or more) or full-width on narrow screens. **Back** (`review-back`)
  or Escape returns to the parent, one level at a time. The pane beside a child
  shows the thread that gave it the work. When you open a task by keyboard,
  focus returns to its row at each level if still visible. A refusal or deleted child
  has no thread to open.
  A [collaborating group](../../lever/README.md#task-messages) shows
  messages below its rows. **Question for parent** and the parent's answer
  belong to that discussion. Only **Waiting for you** calls for a decision.
  Press Ctrl+Shift+L to visit the waiting child, choose the request if
  several are waiting and use Alt+Left to return to the parent.
  [Check the keyboard route](../../lab/void/README.md#review-task-messages).
  A group with an unfinished answer notes
  how many results are available and links straight to a single available result. **Waiting for
  you** above the parent conversation opens the asking child, even if the task is on an
  earlier page or the question comes from a thread the child gave work to. It then
  names both, such as **Check the queue limits › Try a slow disk**. Lever brings results back automatically when the parent is free; if the parent
  reuses an idle child, each task still opens at its assigned turn and only the latest task
  shows live activity. The brief and answer are labelled separately from personal follow-ups.
- When [an assignment is interrupted](../../lever/README.md#recover-tasks),
  choose **Resume** beside an unsent prompt or resume the unsent members
  together. For a prompt that might already have reached the Model, open
  the child to check its work first. **Send again…** asks for confirmation.
  **Cancel** or Escape keeps the report on hold. If the repeat fails or
  stops before sending, the row warns about the earlier prompt and shows
  its last progress when available. Deleting the child removes its link
  and progress. The warning stays with the outcome. Once the group has no
  active members, **Report and close group** sends the saved answers and
  partial progress to the parent without repeating work. Tasks that still wait
  to start don't prevent this. The note beside the button says that closing the
  group ends them. If the parent
  already claimed the report, open the indicated turn to see how far it got.
- The child shows the Agent’s brief, the Model, effort, access and
  a separate conversation. The access is the thread’s mode, or a limit such as **Read-only commands**.
  A child in a copy has the copy icon in its header, with **Own copy** or
  **Parent’s copy** where there is room. The tooltip adds the path, the project
  it came from, the branch, what an own copy was made from and what was left out.
  Type a follow-up or answer a question there.
  It can reference paths. Its assignment fixes the harness, Model, effort and
  folder. Attachments and Shares stay with the parent.
  If the child was given its parent’s access, choose its mode in the message
  box between turns. Tab to the current mode and press Enter, then Tab or
  Shift+Tab to a choice and press Enter. Escape returns to the draft.
  `/mode` offers the same choices. If the harness is off, it tells you
  where to turn it on. When a new turn starts during a choice, the picker
  closes and focus returns to the draft. Lever explains a refusal and leaves
  the current mode selected. A stricter choice holds when the parent’s limit
  tightens and lifts again. **Detach** removes that limit. An explicit
  restriction such as **Files only** stays in force even after detaching,
  with an explanation in the header and no mode control.
  [Overlapping edits](../../lever/README.md#overlapping-edits) appear below
  the header, with **Stop** in reach. Each warning names the file and the other
  thread. It updates without taking keyboard focus. When the list needs
  scrolling, Tab from **Stop** reaches it. If it disappears while you’re
  reading it with the keyboard, focus returns to the draft. An unavailable
  parent leaves no old warnings on display. Restoring the parent refreshes
  the assignment and its warnings, and checks the evidence for an idle child.
  **Back** (`review-back`) returns to the parent. At 760 pixels wide the
  drawer shows the parent conversation beside the child. Read replies as
  they arrive or open a sibling. **Reply in parent** returns to the parent
  composer. **Hide task** returns without stopping the work. The × beside
  Pop out puts away the whole drawer. In split view, **Drawer** labels
  both controls. At 1,024 pixels the list fits too. If the parent is archived or unavailable,
  the child still opens on its own. See the [desktop walkthrough](../../docs/development/lever-drawer-2026-12-14.md).
- In a child, choose **Detach** (`ask-promotion`) even while
  it works. The confirmation takes the place of the composer while keeping
  any unfinished answer. Read what will continue, then choose **Make
  independent** (`confirm-promotion`) or **Cancel** (`cancel-promotion`). The
  [independent thread](../../lever/README.md#promote) gets its own row
  and keeps the access it has, unless Lever [can't compare its mode with the
  parent's or keep to both](../../lever/README.md#access-of-a-delegate). In
  that case it asks first, and a Codex thread only reads, until you pick another
  mode. **Open source** returns to the turn that asked. The original task can still return its result once.
  The threads it gave work to go with it. **Stop thread** reaches this branch. Stopping the former parent leaves
  the branch running. Super+Escape still stops everything.
- **Show evidence** opens the [local comparison](../../lever/README.md#task-evidence)
  for the latest assigned turn and describes the thread’s access.
  A change to the revision, folder or Lever settings
  can make the answer stale. **Refresh** checks again without contacting a
  Model. A missing observation stays unknown. If Lever can’t read the
  comparison, **Try again** asks for it. A thread with its parent’s access
  that changed files in its folder has none, since its own edits would make its answer look
  stale. Its row lists the files instead. An independent one has none either,
  since no parent is left to check it against. For a thread with its own copy the
  comparison looks at the project, which the copy doesn’t follow, and says for
  example **The project changed since this copy was made**. Choose the revision to copy
  it, or a turn to inspect its work. When the assigned turn has an
  answer and its comparison shows a change, the parent marks the open
  assignment and its group’s return. Switching
  tasks or reopening the drawer mid-check discards the old result
  and checks the open task.
  A matching project-relative path means the thread reported reading
  it and the assigning turn reported an edit. The comparison cannot
  identify the changed file or tell when an edit happened. Capture counts
  include only Share records of delivered images. **Read more** retrieves
  the next part of a long answer from Lever.
- **Draft recheck** prepares an editable follow-up in the same thread when
  its composer is empty. It can quote a short finding from the assigned
  answer. Only completed, fully loaded answers supply a quote. The warning,
  answer link and draft refer to the latest follow-up when it has an
  answer and either the assignment has none or only the follow-up shows a
  change. If neither turn has an answer, the draft asks the thread to
  check the assignment. The person can add
  text quotes and choose what to send. **Clear** removes an unedited
  suggestion, even after reading more of the answer. For a thread with its own
  copy, the draft names the project’s folder and asks it to read there and change
  nothing. A restart keeps the draft tied to its assignment. If the thread has a different assignment
  when the person returns, the draft stays visible and cannot be sent to it.
  If another message reaches the thread first, the draft stays ready to retry. An accepted
  [recheck](../../lever/README.md#recheck) gets its own turn and leaves
  both the original answer and the return to the parent intact. A message sent to a Model
  cannot be recalled.
- Changing width keeps the selected thread. Switching threads, closing the
  drawer or popping it out keeps each draft and unfinished question with
  its thread. The shell remembers the reading position and whether the
  composer had focus in the last 16 conversations. It can load earlier
  pages to return to the same turn. The parent beside a task scrolls
  independently. A follow-up in the child leaves the assigned answer intact.
- The thread list shows the parent where its most recent attached child activity
  would appear. It counts working tasks, questions and child drafts on
  that row. Search includes the children. A child whose parent is missing
  or archived still has its own row. Groups working on an earlier page
  stay above the loaded turns. An older child's follow-up can still ask
  for attention there. **Show earlier turns** brings the group back to
  the turn that asked.
- **Result on hold** means the person can bring back a result that would
  otherwise stay there, including one for a child whose own task ended.
  The **on hold** count above the list opens the group in the thread
  that gave the work or offers a choice of groups. A folded project shows its own count
  when no question, failure or live work takes its place.
  Each count includes a thread once, even when it holds several results.
  A parent row can show a child's hold without adding to that count.
  A question still shows **Waiting for you**.
- **Results for turn 2** introduces the parent's answer and names the
  originating turn. Neither the return prompt nor the assignment brief
  has a personal message bubble or **Retry**. **Stop all** in the
  parent, including alongside a task, stops that parent and its
  attached work, even between parent turns. **Stop task** (**Stop** in
  a narrow pane) stops just that child. While a child works, the parent’s Send arrow stays beside
  **Stop all** and lights up when a message is ready.
- The mark covers every thread, from Lever's `activity` and watched list
  and Fulcrum's `shares_changed` and `asks`. A live request or an ask to act as
  root takes priority. The mark shows **Waiting**. Fulcrum draws a root
  ask only over the Agent's surface and never brings that surface up.
  Stop refuses it. Next come **Using** while the pointer works in a window
  and **Looking** during live capture. A held group shows **Waiting** even
  when other threads are working. The mark still announces **Done** for
  work that finished while the drawer was away. Summon the drawer to
  review the result. With no decision pending the mark shows **Working**
  during work or **Looking** for a live Allowance. It is shown in the bar and, whenever a fullscreen
  window covers the bar while the drawer is put away, in a floating overlay
  surface (`crowbaros-mark`) at the top right. Hover over **Waiting** or
  **Working** for a count of decisions and other working threads. Each
  held group counts once here, including work held by a finished child.
  Two asks from one thread count as two separate decisions.
  Move away to dismiss it. Super+Space, then `>agent activity`, shows
  the same counts by keyboard. Neither preview opens the drawer.
  Click **Waiting** to review a decision or **Working** to visit a
  running thread. If the work changes under the pointer, the first click
  refreshes the preview. With several decisions, the chooser groups
  them by project and goal. When a turn ends
  with the drawer put away, click **Done**, **Failed**, **Stopped** or
  **Review** (an interrupted turn) to open that thread. **Results** lists
  the threads that finished while the drawer was away, with the outcome
  beside each project. Older unread threads stay in Threads.
  Opening the chooser or a project leaves the thread behind it unread.
  Only the thread you bring into view is marked read.
  A closed drawer opens on the display where you clicked. With several
  matches, choose one by project and thread. A result that changes while
  you choose keeps its place and cannot be opened as a different turn.
  Escape dismisses the chooser and preserves the draft. If you left
  a draft or another thread to visit the work, **Back** (Alt+Left)
  returns you to it. Opening a request leaves the decision to you.
  When Fulcrum has its own question
  waiting, **Waiting** brings up the Agent's surface for that question.
  While a window is in use, work is running or a request is waiting,
  a compact **Stop** control sits beside the mark in
  both the bar and the fullscreen overlay. Clicking **Stop** (or pressing
  `Super+Escape`, which Fulcrum forwards as `stop_agent`) immediately stops the
  Agent's hands across every window in Fulcrum (`stop_agent`) and interrupts
  every active turn in Lever (`stop-all`) without revoking active Shares or
  Allowances. A held result alone offers no **Stop**. Sending the person's next message calls `resume_agent` in Fulcrum
  before dispatching so the thread continues without re-sharing. If that
  resume fails, or a Stop comes while a message still waits to be sent, the
  message is not sent, it stays in the message box with the shares picked for
  it, and the drawer says so. **Stopping** stays beside **Stop** while
  Lever interrupts the turns. You can press **Stop** again. New activity
  and questions from Fulcrum still appear.
  The drawer never comes up on its own, not even for a request.
- **YOLO mode and a thread's root allowance.**
  YOLO mode's switch is a shield in the bar, just left of the clock, so it
  reads as the whole machine's: muted while YOLO mode is off, amber while it
  is on. While YOLO mode is on, only the Agent’s wish to record with the
  microphone asks, and `sudo` takes no password.
  Press the muted shield to choose **15 minutes**, **1 hour**, **1 day**
  or **Until I turn it off**. No duration has focus at first. Tab and
  Shift+Tab or Down and Up cycle through the choices. Home and End go
  to the first and last. On a short desktop the list scrolls to keep
  the focused choice visible. Scrolling it with the wheel clears focus.
  Escape or a press outside the menu closes it without asking.

  Click a duration or press Enter or Space on a focused choice to ask
  Fulcrum (`ask_yolo_mode` with the `duration`). The protected question
  explains what YOLO mode opens and for how long. Only the person’s yes
  there turns it on. Press the amber shield to turn it off at once
  (`yolo_mode_off`).
  [Duration menu in One Light](docs/assets/yolo-duration.webp) ·
  [Keyboard focus in One Dark](docs/assets/yolo-duration-dark.webp)

  A thread's header holds **Fork** and its root allowance beside **Make a project**:
  **Act as root**, which asks Fulcrum for its ask (`ask_root_allowance`), or,
  while the thread holds one, an amber **Root ✕** chip that ends it at once
  (`end_root_allowance`). A project thread also offers **Project copies**.
  When the thread is narrow these actions sit in one menu under
  **More** (`thread-more`), and the amber chip stays in
  the header. Enter on More opens the menu on its first item that can be
  taken. Tab and Shift+Tab or Down and Up move among its items only, Enter
  takes one, and Escape closes the menu and returns to More. Other plain
  keys stay with the open menu. A taken item returns the keyboard to More,
  or to the message box when the pointer opened the menu. A click outside
  the menu only closes it. Opening the menu puts away Share and the model
  picker. The request chooser, Ctrl+K, Ctrl+L to the list beside and the
  model picker put the menu away in turn. The menu closes when the header
  grows wide enough to show the actions itself, and the keyboard on More or
  in the menu moves to the message box. Fulcrum's ask for a thread's act also offers
  **Allow this thread…**. The shell tells Fulcrum the title of each thread
  whose ask waits, and of a thread before its allowance is asked for
  (`thread_title`), so the ask names the thread by its title beside its ID. Fulcrum's `root` event says what is on; the shell
  never turns either on itself, and an ask Fulcrum would not raise is said in
  the drawer. Over a fullscreen window, where the bar is hidden, a filled
  amber **YOLO ✕** beside the mark shows the whole time YOLO mode is on,
  whatever the Agent is doing, and one click on it turns YOLO mode off. While
  a thread holds a root allowance and YOLO mode is off, a quiet amber
  **Root** shows beside the mark, in the bar and over a fullscreen window. Either keeps the fullscreen overlay up while the Agent is
  idle.
- The shell's own `crowbar-shell`-only `control.sock` answers `agent` beside
  `snapshot`: whether the drawer is up and on which display, the mark, the
  bounds of the mark's Stop control when shown (`mark_stop`, in display logical
  pixels), and of YOLO mode's state on the mark (`mark_yolo`), the
  thread with its turns, requests, Model, effort, switches, and mode, the starting
  mode, what the message box holds (`draft`), the list open above it
  (`list`: what it is a list of, its rows in order, and the row the keys are
  on), and `controls`, the bounds of each control the drawer shows, in the
  display's logical pixels, in the order it draws them, and how many of them,
  from the first, are behind an open menu or panel that takes every press
  (`behind`, left out while there is none), for checks to click: `answer:<request>:<answer>`,
  `burst:<first-act-id>`, `act:<id>`, `act-whole:<id>`, `read-act:<turn>:<id>`,
  `thought:<id>`, `read-thought:<turn>:<id>`, `subagent:<id>`,
  `brief:<turn>`, `brief-whole:<turn>`, `prompt:<id>:<message>`, `prompt-whole:<id>:<message>`,
  `parent-subagent:<id>`, `subagent-close`, `task:<id>`, `task-workspace:<id>` (visit or return),
  `task-preview:<id>` (show or hide), `task-preview-visit:<id>` (a live picture),
  `task-bring:<id>:<window>`, `pause-group:<id>`, `resume-group:<id>`, `stop-group:<id>`,
  `working-footer:<turn>`, `working-footer:<id>`,
  `tail-live:<key>`, `waits`, `end-wait:<id>`, `stop-wait-child:<thread>`, `stop-wait-turn`, `thread-more`,
  `context:<turn>`, `newest`, `send`, `stop`,
  `close`, `minimize`, `maximize`, `pop-out` or `dock`, `resize`, the drawer's edge, `back` out of a form, and
  `retry:<turn>`, `retry-at:<turn>`, `cancel-retry-at:<turn>`, `retry-in:<turn>`,
  `confirm-retry-move:<turn>`, `confirm-retry:<turn>`, `continue-turn:<turn>`, `cancel-retry`, `sign-in`, `sign-in:<turn>:<instance>`,
  `filter`, the list's filter field, `copy:<block>` and
  `wrap:<block>` of a block of code, `picker` and `mode`, which bring up the
  picker, and in it `picker-harness:<instance>`, `picker-provider:<id>`,
  `picker-model:<id>` (in a search, `picker-model:<instance>:<id>` for a
  Model on a different harness), `picker-current-settings`, `picker-effort:<id>`,
  `picker-switch:<id>`, and `picker-mode:<id>`, and, of an open list, `command:<name>`, `choice:<value>`, and
  `provider:<id>`. A thread adds `root-allowance`. Model setup controls add
  `open-lever-settings`, `picker-settings` and, on OpenCode, `toggle-free-models`.
  Thread navigation adds `new-thread`, `threads`, `thread:<id>`,
  `thread-details:<id>`, `attached:<id>`, `stop-thread:<id>`, `stop-all`,
  `cancel-delete` and `confirm-delete`. The waiting counts use `waiting`
  and `project-waiting:<id>`. The chooser has `close-waiting` and
  `waiting:<thread>:<turn>:<kind>:<request>`, with `request` or `share`
  as the kind. A visit adds `request-back`. A row's menu adds
  `thread-menu:rename`, `thread-menu:regenerate-title`,
  `thread-menu:mark-unread`, `thread-menu:copy`, `thread-menu:copy-path`,
  `thread-menu:copy-thread`, `thread-menu:copy-id`, `thread-menu:archive`,
  and `thread-menu:delete` while it is up, and `thread-rename` is the field a
  title is named in. The drawer offers `add-project`, `project:<id>` for a
  known project and `choose-project` for an uncertain thread. A project
  heading has `project-heading:<id>`, `new-thread-in:<id>` and
  `project-options:<id>`, with `project-details:<id>` when expanded.
  Open thread details add `thread-guidance:<id>`, then
  `thread-guidance-all:<id>` and `thread-guidance-edit:<id>`.
  The project menu has `thread-menu:project-actions`,
  `thread-menu:project-settings` and `thread-menu:archive-project`. An
  action has `project-action:<project>:<action>:<copy>`, with the last part
  empty for the project folder. Its review has `run-action`, or
  `check-actions` when the action must be checked first. A run has
  `action-run:<number>` and `stop-action:<number>`. The line above the
  message box has `stop-action` and `dismiss-action`. The review offers `confirm-project-archive:<id>`.
  A thread that waits for its windows has `keep-thread:<id>` and `end-windows:<id>`.
  The picker’s `archived` row leads to `archived-project:<id>`,
  `archived-thread:<id>`, `archived-transcript`, `restore-project:<id>` and
  `restore-thread:<id>`. The thread menu adds `thread-menu:finish`.
  The immediate Undo offers `undo-organization` and `dismiss-undo`.
  Each unsent row keeps its
  `draft:<number>` control across restarts. An open draft has `draft-destination`.
  The warning for an unavailable folder offers `recover-draft-folder`.
  If the saved destination changes, it offers `choose-draft-destination`.
  The destination picker offers `destination:<id>` and `destination:none`.
  The project picker adds `project-source:new`, `project-source:folder`,
  `project-source:add-folder`, `project-back`, `project-close`, `project-search`,
  `project-name`, `project-parent`, `project-parent-browse`, `confirm-make-project`, `project-dir:<path>`,
  `project-use-folder`, `choose-project:<id>` and `choose-project:none`.
  `move-thread` offers `destination:<id>` and `destination:none`. Review
  uses `move-conversation`, `start-fresh` and `project-source:paste-excerpt`.
  A saved move offers `undo-move`. Each `recover-folder:<path>` offers
  `locate-folder`, `change-folder` and `confirm-recovery`. A failed folder
  check shows `project-error`.
  `project-source:clone` opens `project-clone-remote`, `project-parent`,
  `project-parent-browse` and `project-name`. The steps offer `project-clone-review`,
  `project-clone-edit`, `project-clone-confirm`, `project-clone-cancel`,
  `project-clone-status`, `project-clone-error` and `project-clone-open`. Control IDs carry no
  remote or other input from the form.
  When there are saved projects, `projects` holds their IDs, names, primary
  paths, any additional folders, pins, custom icons and any saved starting
  choices in `start`. While the picker shows a project’s folders,
  `inspected_project` holds its ID. A control scrolled out of view is left
  out, but for a thread in the list beside the thread.
  While the surface is a window, `popped_out` is true, `drawer_output` is
  null, and the bounds are from the window's corner.
- **Threads**, `/threads` or `Ctrl+L` brings up the thread list. When the
  list takes the place of a thread or draft, the back arrow beside
  **Threads** or `Alt+Left` returns to it. Back keeps incoming replies
  in view when the same conversation is still open and up to date.
  If Lever needs to reopen a saved thread, the heading shows its title
  while the history loads. Each saved
  project groups its drafts and threads under a folded heading. **No project**
  starts open and includes work outside home that Lever has left unrelated
  to a project. A folded heading shows urgent activity and identifies the
  current thread. At 760 pixels the list stays beside the thread. An open
  task gives that space to its parent until all three columns fit.
  An expanded heading shows drafts and the five most recently active threads.
  Older threads stay visible when selected, waiting, working, queued or
  holding a draft or a result. **Show more** reveals up to five more
  threads at a time.
  The list scrolls to fit the new rows and puts the keyboard on the first one.
  Click a failed or unread count to open the thread, or choose one when
  several match. The count stays available when a matching thread is
  behind **Show more**.
  Filter by project, title or folder to see matches across all pages, including folded projects.
  Clearing the filter restores the folds and pages.
- Click a project's name or focus it with `Ctrl+L` and the arrow keys
  and press Enter. The **Project conversation** opens in its own folder
  or copy. Check the location and access before sending. When there's
  no conversation yet, you can write a draft. If the drawer offers
  **Check access**, click it or press Enter to see the access available
  in this folder. Review it, then send. Only sending the first message
  starts the thread. The [terminal](../../lever/client/README.md)
  opens that same conversation with `crowbar-agent project PROJECT`.
  A newer thread, a matching title or a shared folder never replaces it.
  Summoning the drawer restores the place and draft you left. A link,
  waiting request or search result still opens its own target.
  Returning from **Focus on project** with `Alt+Left` keeps the same
  project and conversation. Reading it starts no harness.
- Choose **Project goals** or press `Ctrl+Shift+G` in that conversation.
  Decisions come first, then results to review, work underway and
  waits. Finished and stopped goals follow. Each goal has one row
  with its next step. Ties keep creation order. Reading needs no Model.
  The drawer refreshes when work changes or Lever reconnects.
- Up and Down select a goal. Home and End reach the first and last.
  Press `O` for the first request or the latest result. With neither,
  it opens your original message. Press `I` for that message directly.
  Tab through the links and press Enter or Space for a specific
  assignment, request, change, test command or workspace. A result
  names the revision it came from. **Back** or `Alt+Left` returns
  from a thread to the selected goal and link. A link that is no
  longer available leaves you in the goal list.
- Press `H` for the goal's history, then Up or Down to read each
  revision and who saved it. Escape returns to the list. Escape again
  returns to your conversation draft.
- **Project delegates** shows running and waiting counts, the limit
  and whether it comes from this project or the default in Lever Settings.
  Estimated cost is unknown. Select a goal to see the revision for each
  assignment and why it waits. The summary says how many waiting tasks
  still hold a place, for example during a retry. Queue positions count
  ready starts across the project. A refused task never joins the queue.
  Use Page Down to read **Other work in this project** and Page Up to
  return. You can still ask a question while every place is in use.
- For alternatives, press `A` for **Compare versions** when the open
  goal has one group. For several groups, Tab to the one you want.
  **Save choice** keeps the versions for **Compare changes**.
- Press `P` for **Compare copies** on an open goal. Select copies,
  choose edits and review the combined proposal. **Apply selection**
  saves a recovery point and brings back just those changes. Press
  `V` on the goal for **Review result** to return to that point,
  including after a restart. Page Up and Page Down scroll the review
  without changing the selection. Escape returns to the same goal.
  **Run check** runs the named project command separately.
  **Verified in project** applies to that command, the current files
  and the current goal revision. A test in a copy describes that copy.
  **Proposed in copy** includes edits you left out of a selection,
  recovered edits and new work in the same copy. A final answer
  without edits leaves earlier work by the child or its helpers
  available for review. Compare the copy
  again if Lever can't account for every edit. The drawer shows up to
  eight recent tasks and points to earlier work in the conversation.
  If the check ends but Lever cannot refresh the result, the drawer
  keeps the command's outcome and the recovery point. Choose **Review
  again** to check the current instructions and files before proceeding.
  Check the conditions before continuing. A pass leaves the goal open
  and grants no permission to publish or discard work.
- Ask a quick question in the conversation or describe several
  results together. With a harness that can verify the main session,
  the Agent can record each goal and give out separate assignments.
  The selected goal shows recent destinations, the harness, folder or
  copy and access. Follow a message or assignment link to see the work.
  Check which requests have yet to start.
- Press `M` for **Message** on an open goal. The message box keeps
  your draft and shows the goal and revision. Open that link to check
  the goal again. **Remove goal target** keeps the text. You can also
  pick a delegate with `@`. Send when ready. The whole message
  belongs to the goal and waits for its own turn if the conversation
  is busy. A lost reply prompts a receipt check without another send.
- Press `C` for **Correct** to replace the selected goal's instructions.
  Review the wording and conditions, then press `Ctrl+Enter`. Earlier
  work on that goal is asked to stop, queued messages drop out and
  earlier results need review. Check what already took effect. To
  redirect a request, select the intended goal and press `M` to write
  a fresh message. A correction alone sends nothing.
- Press `N` for **New goal** from the opening message of the latest turn
  you started. Steering leaves that source unchanged. To use an earlier
  turn, open the **…** menu on its opening message and choose **Record
  goal…**. Keep the wording or write the result you want. Tab reaches
  **Done when** and **Stop when**. Both are optional. Press
  `Ctrl+Enter` to save. Repeat for another goal from the same message.
  `Shift+F10` opens the editing menu. Wait for pastes to finish.
  If the clipboard cannot be read or the text would put a field over
  4 KB, the field keeps its old wording. The drawer names the field
  to edit or paste into again before saving. The same warning appears
  when you return after leaving a paste unfinished or losing the
  connection to Lever.
- Escape keeps an unfinished goal in the running drawer. Press `D` for
  **Resume draft**. Starting again from the same turn or editing the
  same revision also brings back your draft. Closing the panel or
  switching projects keeps it for your return. The drawer checks the
  conversation and the source with Lever before showing it again.
  To discard just the draft you're editing, press `Alt+C` for
  **Cancel draft**.
- Enter edits the wording and keeps work running. If someone saved a correction in
  the [terminal](../../lever/client/README.md), the drawer shows the
  current wording and keeps your text available to copy. Go back with
  Escape and open the latest revision to edit it. If the reply is lost
  or Lever cannot read the receipt, choose **Retry save** after the
  drawer checks the conversation again. The drawer shows your wording
  for review. Each retry uses the original change and key, even if
  you closed the drawer or archived and restored the conversation.
  If Lever refuses the wording, edit it and save again.
- A selected goal shows what it is **Waiting** for, what is **Pending**
  and why work is **Blocked** or **Held**. **Open request** goes to the
  turn that gave the work. **Open return** takes you to the result.
  Compare **Observed** with the Agent's answer and check the current
  files in the named folder or copy. If a return may already have
  reached the Agent, check what took effect before sending more work.
- Check the selected goal's **Stop scope**. It covers whole turns
  [sent for this goal](../../lever/client/README.md), its assignments
  and their attached work. Press `S` for **Stop goal**, even while work is in
  progress. Its queued messages drop out, its waits and reports stay
  held and attached work is asked to stop. Other goals, Side work and
  independent threads continue. Check what already took effect.
  **Stop thread** at the top covers the conversation, including queued
  messages for other goals and work still attached to the thread.
  Press `R` for **Resume goal** to allow new work. Nothing restarts.
  A new message for the goal uses the usual access checks.
- When the conversation and its attached work are idle, `F` finishes the
  selected open goal and `R` reopens a finished one. A reply ending
  leaves goals open.
  Saving a goal sends no message and leaves project notes alone.
  Escape from the list returns you to your conversation draft.
- The conversation keeps its identity through a rename, folder recovery,
  archive and restore. Restore starts no work. Deleting its thread or
  moving it into a different project leaves the name ready for a new
  conversation. An independent thread stays independent even if you
  move it back. If another client sends first, Lever checks the folder,
  copy and choices before accepting your message there. A refusal keeps
  your draft. Reopen the project to check the destination.
  If a move or deletion happened after Lever accepted your first message
  but before the drawer received its reply, the drawer keeps later edits
  and leaves the old thread closed.
- Open **…** beside a project name, right-click the name or press Menu or
  `Shift+F10` on the heading. **Pin project** keeps the project above unpinned
  projects. **Move up** and **Move down** set a manual order within those
  groups. **Order by recent use** puts the last project you used first in its
  group. A project you use while the list stays on screen moves up the next
  time the list appears or the drawer opens. Background activity updates the
  rows without reordering projects.
- **Notes…** in the same menu opens the project's
  [notes](../../lever/README.md#project-notes), newest first. Type to search and pick a kind to narrow the list. Up and
  Down move between notes and Enter edits one. Tab reaches its source,
  **Edit** and **Forget**. **Forget** acts at once. **Undo** or `Ctrl+Z`
  brings the note back, also after you close the panel, until the shell
  restarts. If Lever refuses it, the drawer says why and the note waits
  under **Unsaved note**. The source opens the message, the address or the
  file. The list shows up to 50 notes and says how many more match.
- In a thread of a project, select text and choose **Keep as note**, or
  choose **Keep as note…** in the menu of a message or reply. The form
  has the text and a link to the message. Change them and the kind, then
  press **Keep note** or `Ctrl+Enter`. The first 4 KB of a longer passage
  are filled in. A Side thread has no such choice. Bring the passage to
  the conversation first.
- Escape goes back from a note to the list, where **Undo** returns to what
  you had typed until the shell restarts. A press outside the form keeps it
  open. If the panel or
  the drawer closes, the text is there when you open that project's notes
  again until the shell restarts. If you left several, **Unsaved notes**
  opens the next one. A long note opens at its first line. When a note
  changed elsewhere, the form shows the note as it is now and keeps yours.
  **Replace it** saves yours. The controls are `thread-menu:project-notes`,
  `notes-search`, `note-filter:<kind>`, `note:<id>`, `note-source:<id>`,
  `note-edit:<id>`, `note-forget:<id>`, `note-undo`, `note-new`, `note-resume`,
  `note-kind:<kind>`, `note-text`, `note-source`, `note-more`, `note-save`,
  `note-cancel` and `keep-as-note`.
- To put a project away, choose **Archive project…**. Check the name
  and folder. The review shows which work will stop, which requests
  will be withdrawn, how many queued messages and reports will be
  dropped, and which waits and schedules will be held. It shows up to
  three names per group and counts every item. Windows these threads
  have on your workspaces are asked to close first, and nothing is
  archived while one stays open. The drawer then offers **Keep
  project** and **End anyway**. Attached work outside
  the project can also stop. Use Page Up
  and Page Down to read the review. Enter starts on **Cancel**. Press
  Down and Enter to archive. If work changes, review it again.
- Press `Ctrl+P`, choose **Archived**, then open a project or thread.
  You can read the saved conversation without starting a session.
  **Restore project** brings back the project, its drafts and the
  threads archived with it. Files, copies, notes and settings stay
  intact. **Restore thread** brings back a separately archived thread.
  Work stays stopped. Waits and schedules stay on hold until you send
  another message in their thread.
- **Undo** reverses the last finish, archive, removal, rename, pin,
  icon or order change, or draft discard. Press `Ctrl+Z` on a list row
  or Tab to **Undo** and press Enter. Text fields keep their own Undo.
  Undo leaves Shares and allowances off and can’t recall information
  already sent. A conversation move has its own **Undo move**.
- Choose **Remove project…** and check the folder before choosing
  **Remove from Lever**. Escape cancels. The project leaves the drawer,
  launcher and Lever Settings. Files stay in place and work continues.
  Find its conversations and drafts under **Other threads**. Reopen the
  original primary folder or an additional folder that only this project
  uses to bring it back. In an existing thread, choose the project name
  to see its recovery options.
- A project also leaves the lists when all its folders disappear. It
  returns automatically when an original folder is back in place, unless
  you removed the project yourself.
- Press `Ctrl+P` and choose **Recover projects** for removed projects and
  missing folders. Select a project and **Recover folder**. Choose
  **Restore project** to check the original folder, **Locate folder** if
  it moved, or **Change folder** to review a replacement. Check the names
  of all projects sharing the folder before confirming a change.
- Choose **Rename project** or press `F2` on its heading. Enter saves a
  one-line name of up to 128 bytes. Escape cancels. Renaming leaves the
  folder in place. For matching names the drawer shows enough of each path
  to tell them apart. **Change icon** offers Folder, Pencil, Image, Terminal
  and File. The same icon accompanies the name in the launcher and draft.
- Choose **Focus on project** to see just its drafts and threads. The filter
  searches that project, while the waiting and working counts still include
  every project. Press **All projects** to return to the full list. The
  drawer remembers the focused project, order, expanded headings, selected
  work, keyboard row and reading positions across restarts.
- Press `Ctrl+K` or click the magnifying glass in the thread list to
  find work or a command. Type a project name, folder, thread title or
  words from a saved message. Names and folders match words in any
  order. Messages match the phrase you type. Use Up and Down to choose
  a result and Enter to open it, or click it.
- Search covers **All projects** on this machine, including completed
  work, Side threads and older messages. A focused project starts
  with just that project. With a project selected, press Tab or click
  the scope below the search field to switch between it and all projects.
  Archived threads stay out of the results.
- Each matching message shows an excerpt, the turn, the thread and the
  project. **More messages** reaches the next page. Open an excerpt to
  see the matching words highlighted in the thread. If the message is
  cut short or Markdown makes the exact match hard to locate, the
  drawer shows a passage from the saved text in that turn.
- **Back to results** or `Alt+Left` returns to the same result. Escape
  closes search and puts the keyboard back where you started. It keeps
  your draft and text selection. If a result moves or disappears, choose
  another result or edit the search. When Lever reconnects, the drawer
  repeats the current search and follows a selected passage onto later
  pages. If saved messages are unavailable and no row is selected, press
  Enter to retry the same page once Lever is connected. A selected
  passage reappears only when Lever can confirm it still matches.
  Reopening a result reads the saved copy. If the matching thread
  has moved or disappeared, **Back to results** stays available above
  the list. Back follows your original thread if it moves to another
  project, even while the drawer is opening it. If that thread goes
  away while you have a draft, quote or file ready to send, the drawer
  opens the list. It keeps that material out of new threads. Deleting
  a thread makes its draft unavailable.
  If you go back to a saved thread while Lever is offline, the
  drawer shows the search over the thread list. Reopen the thread once
  Lever reconnects.
  If you search while answering a request, Back keeps your partial answer and
  selection while the same request still waits. You can then go back
  from that request to your original draft. Escape returns to a
  request control only while the same request waits. If the request
  changes, check its heading before choosing an answer. If you started
  on **Stop** or **Stop all**, Escape returns to it only for the same work. When a
  request or the work you meant to stop has ended, press Tab to choose
  where to continue. Enter leaves your draft unsent.
  If the folder for a new thread
  changes, Back keeps your unsent command and asks you to choose a
  destination before sending. Opening a result from a second search
  replaces the first set of results, including any unsaved slash command
  you left with that search. Opening a waiting request from a match
  also ends the search and can discard an unsaved command or empty Side
  question. Closing the drawer or popping it out clears the results.
- You can search and read saved messages without starting a Model.
  If you open a thread by title and its harness has messages left to
  load, choose **Load history** to read them. This can start the
  harness. Other commands from that drawer, including Stop, can wait for
  the import to finish. You can still go back to the same result.
  This leaves [what the Agent can read](../../lever/README.md#who-can-read-a-thread)
  unchanged. **Stop all** and the waiting count stay available during a search.
- Each row shows the title and a state or age. When titles match within
  a project, the drawer numbers them in start order. Hover or open the
  details for the start time, or the thread ID if the times match or
  are missing. **Draft** means unsent work. **Queued** means a message
  has been sent and is waiting for a turn. If a follow-up is queued
  while a thread is working or waiting for you, the row keeps its live
  state and shows **Queued** in the details. Press the chevron or use
  Right on a row for the full title, harness, Model, effort, folder,
  waits and attached work. Left closes the details. In them,
  **Instructions, skills and tools** shows what the thread's session was
  [given when it started](../../lever/README.md#what-a-session-is-given),
  the saved revision and whether it has changed since. A personal skill
  listed by name and description is available to read on request. The
  details also name the guidance files in the folder and the shipped
  skills and tools Lever offers this
  thread, with the unavailable ones marked. One section is open at a time.
  It follows its thread and is checked again when you come back to the
  drawer. It does not say what a Model used. In a project, **Edit this project’s instructions** opens them in
  Lever Settings. Press the square
  beside an active row to stop that work without opening it. Up and
  Down reach both controls. Enter activates them.
- Shift-click the Agent's mark for **Activity** across this machine,
  including threads without a project. In the drawer, press `Ctrl+Shift+A`
  or choose **Activity** at the foot of the thread list. Use the arrow
  keys to choose a thread and Enter to open it. Each row shows the thread's
  subagents, processes and MCP servers. Tab reaches **Preview Stop** on
  rows with work to stop. Review the affected threads, queued messages and
  paired assignments before choosing **Stop work**. Work sent to another
  machine can continue until that machine confirms Stop. Escape cancels the
  review or closes Activity.
  Activity refreshes while open, drops the snapshot and any pending
  confirmation on disconnect, and reads it again after reconnecting.
- The list counts waiting requests and threads that are working, queued
  or stopping. If you stop work at a request, its choices and shortcuts
  close immediately. The thread says **Stopping** until Lever reports
  the outcome or new work arrives. You can keep writing your draft
  while you wait. If Stop fails while the question is still open,
  its choices and your unfinished answer return.
  Counts include work outside the filter, below the visible rows and in
  attached threads. Press a count to open the matching work. New counts
  can appear above **Lever Settings** while you point at a row so that
  the row stays under the pointer. Open the list again to see all the
  counts together under the filter.
  One thread or request opens directly. For several, click a row
  or use Up, Down and Enter. A thread that stops working or leaves the
  queue stays in place in the chooser and cannot be selected by mistake.
  When the last thread finishes while you browse, the counts give you a shortcut
  to unread replies and failures from that work. Stopped or interrupted
  turns count as updates. The row keeps **Stopped** or **Interrupted**
  after you read the thread. If you start a follow-up, the row says
  **Draft** and the outcome moves into its details. Leave the list and
  those results stay on their threads and projects.
  **Stop all** stops work and clears queued messages in every thread,
  including those outside the filter. It stays available when all work
  is queued. Press a project's waiting count to visit requests there,
  or press `Ctrl+Shift+L` for decisions in all projects, including results
  on hold and requests outside any goal. With one decision the shortcut
  goes straight to its request or group. With several, use Up and Down
  to choose one and Enter to open it. The chooser shows the reason,
  project, goal when known, owning thread, turn and what your decision
  allows. A hidden project says **Project unavailable**.
  **Waiting for an answer** opens a request in its own thread.
  **Recovery needed** takes you to interrupted work or a task that
  needs help starting. **Ready for review** takes you to the held
  results. Tab reaches the actions there. Reading the list and visiting
  the work grant no access. Each request needs its own answer.
  A folded project's working and queued counts open just that project's
  matching threads. Tab moves through the counts and **Stop all** in
  the order they appear. If work ends while a Stop button has the
  keyboard, it stays in place, disabled, until focus moves. Tab can
  also reach **Lever Settings** at the foot of the list. Press Enter or
  Space to open it and keep your draft.
  A request ID distinguishes requests on the same turn. A request withdrawn while
  the chooser is open stays in its place as **No longer waiting**.
  It leaves the count and Enter on that row does nothing.
  Escape closes the chooser. **Back** or `Alt+Left` returns
  from a request to the draft or passage you left. If the drawer reopened
  on the list after a restart, Back returns to your place in the list.
- A right click on a row, or the Menu key or `Shift+F10` on a row that has
  the keyboard, brings up the row's menu. **Rename thread**, or `F2` on the
  row, turns the title into a field with all of it selected: Enter, or
  leaving the field, takes what was typed, and Escape leaves the title as it
  was. An empty title is refused. **Regenerate title** has Lever ask a Model
  for the title again:
  the title dims while it is written, and the surface says why when none is.
  **Mark finished** keeps an idle thread in the list and search. Choose
  **Mark active** or send a message to reopen it. Age and a completed
  turn alone never mark a thread finished.
  **Mark unread** shows the thread as not looked at since its last turn. The
  thread the drawer is showing is looked at, and Lever is told so, but for
  one the person marked unread while it was in front. **Copy** opens a
  second menu, beside the first as the pointer comes to it where there is
  room, and over it on a press where there is not: **Path** copies the thread's folder, **Thread** the thread as
  Markdown, which Lever gives, and **Thread ID** its ID. **Archive thread**
  stops work and puts the thread and its draft away. The command reads
  **Stop and archive thread** when a thread is working, waiting for
  a decision or has a queued message. **Delete** and
  `/delete` ask first. Deleting removes the draft, messages, answers,
  notes, attachments and record of acts. Lever asks the harness to
  delete its session. You can’t undo deletion. Both archive and deletion
  end Shares. When the thread opened a window that is on one of your
  workspaces, Lever asks it to close first and leaves the thread alone until
  it has. If it is still open after two seconds, the drawer names it and its
  workspace above the message box and below the list. The app may be asking
  about unsaved work, in its window or in one that opens in the Agent's
  workspace.
  Press Tab to **Keep thread** or **End anyway**, which loses what is not
  saved. It does nothing in the first half second, also after the windows it
  names or what it ends has changed. If you cancel what the app
  asks, or the window stays open for a minute, the drawer says that the thread
  was not archived or deleted, and only you go on with it: closing the window
  later offers **Archive thread** or **Delete thread**. If the desktop stops
  answering as the last window closes, the drawer says so, and Lever goes on
  once it answers. A window that has opened
  since is asked to close first. Sending the thread a
  message keeps it too. When Lever refuses, the
  surface says why and
  the thread in front stays in front. An item that cannot be taken now stays
  in its place, dimmed. Up, Down, Enter, Right, Left, and Escape work the menu, a press off
  it puts it away, and it opens inside the surface at any width.
- To continue independently, choose **Fork** in the thread menu or the thread's header, or press
  `Ctrl+K`, type `fork` and press Enter. The menu shows the last completed
  reply. You can fork while the Agent works on a later turn. Before the
  first reply finishes, there is no reply to fork from. To start at an
  earlier reply, a question or a follow-up, open **…** on that message or
  right-click it and choose **Branch from here**. **Copy reply** copies a
  completed reply with Markdown. On very short screens its buttons sit
  above the text so the final line stays in view. For a reply that has only
  partly loaded, **Copy visible reply** copies the loaded text. The **…**
  menu also offers **Copy link** for the reply. Person messages and steered
  follow-ups have an **…** menu beside the time under the message.
  The menu and hover actions offer **Edit in fork**,
  **Copy message**, and **Copy link**. **Edit in fork** starts a new draft in
  the same project prefilled with turn 1's text, or forks immediately before a
  later turn or follow-up and prefills the fork's composer while leaving the
  source thread intact (fetching full text via `read-text` first when Lever
  truncated a long message). **Copy link** copies a deep link
  (`crowbar-thread://t-<id>#turn-<N>`, `#turn-<N>-reply`, or `#turn-<N>-steer-<K>`). An attached
  Side offers neither fork nor edit until it is made independent, and its Fork
  reads **Make independent first**. A thread whose project Lever cannot decide
  reads **Choose project first**, an archived thread reads **Restore first**,
  and a child thread reads **Not for a child thread**.
- The new thread opens with an empty message box in the same project or
  in **No project**. Follow **From** to the exact message and the link
  under it to return. The source keeps its draft, pending requests,
  queued messages, Shares and root allowance. The fork starts in the
  source's mode, so a source in **Full access** makes a fork in Full
  access. Stop applies to the thread you are looking at.
- Both threads work in the same folder unless you choose **Separate copy…**
  in the fork before its first send. It opens the [same choice](#where-a-draft-works)
  as in a new draft, for the folder the source works in. Once you choose a
  copy, the fork says what it leaves out. Only creating a copy can create a Git branch or worktree. Forking
  copies conversation text and leaves the files alone. If the harness
  cannot fork at the chosen reply, a new session starts with up to 64 KiB
  of that text. The Agent can read more of the saved conversation on demand.
- **New thread**, `/new` or `Ctrl+N` opens a draft in the focused project.
  When the header is too narrow for **New thread**, open **Threads** to
  find it or press `Ctrl+N` directly.
  In **All projects** it opens a draft in **No project**. Its first message
  starts in the person's home, even after working in a project.
  A terminal thread keeps its terminal's working directory.
  Summoning returns to the view left behind.
  Opening a record reads Lever's history without starting its harness. Tab and
  Shift+Tab move among controls. Enter activates the focused control.
- To start independent work and stay here, type `/launch Check the ending`
  and press Enter. Search by project name or folder. With several matches,
  check the folders and click one or use Up or Down and Enter. Choose
  **No project** to start at home. Escape leaves the command in the box.
  Use `/launch` alone to create an empty thread.
  Only the message after the command goes to the new thread. Quotes,
  attachments, delegation targets, Shares and allowances stay behind.
  Explicit harness, Model, effort, switch and mode picks on a draft take precedence
  over the destination's preferences, then Lever Settings. From an existing
  thread the new one takes its choices from the destination.
- [Lever](../../lever/README.md#launch-thread) returns a link above the
  message box. Follow it to visit the thread and use **Back** to return.
  If the reply is lost, **Retry launch** repeats the same request and
  recovers the link if the thread already started. If Lever refuses a
  retry, the drawer keeps the original request for the next attempt.
- If Lever refuses the first attempt or you dismiss an unconfirmed
  launch, the message returns to the box with `/launch`. If you have moved on or started
  typing, find it as a draft in **Threads**. Dismissing the notice leaves
  the work alone and forgets the retry key. Sending the command again
  starts a separate request. Check **Threads** first.
  Restarting the shell loses a pending launch's message and retry key.
  Stop on the source leaves independent work running. Super+Escape stops
  all Agent work.
- A new thread reuses an empty draft at that destination. Once you type
  a message, stage a quote or attach a file, **Threads** keeps a separate
  **Draft** row for it. You can have several in the same project. Open a
  row to keep typing, even with the harness turned off. A draft waits
  for you to send it. A queued message already belongs to a thread.
- A line above the message box says [where the draft works](#where-a-draft-works)
  and offers a separate copy when another thread works there.
- After the shell or Lever restarts, the drawer restores the list or
  draft you left open. Each draft keeps its destination, text, quotes,
  attachments and the harness, Model, effort, switches and mode you picked for it.
  Choices you leave to the project follow its current preferences. Resetting
  a project preference lets the draft use Lever Settings for that choice.
  If a choice is unavailable, choose another or return when it is available.
- Unsent follow-ups stay with their own threads across restarts. The
  shell saves their text, quotes and attachments in the same private
  record as new drafts. Reopening a thread sends nothing and restores
  no live permission. Clear the text and remove the staged items to
  discard a follow-up.
- If the connection breaks on the first send, the drawer checks with
  Lever. Until the check finishes, that draft keeps its destination.
  If the result is uncertain, **Check delivery** asks Lever again
  without resending the message. Send stays unavailable until Lever
  confirms what happened.
  You can still edit it or start a separate draft in another project.
  A saved message opens in its thread if you stayed on that draft.
  Text and attachments you added while waiting remain there for your
  next message. If Lever received nothing, the draft stays ready for you
  to send again. Recovery never sends a message or grants access.
  If the drawer reports it cannot save drafts, keep the shell open and
  check local storage before restarting.
- A thread's durable Lever waits, schedules, and active in-turn waiting or
  background commands (such as `sleep`, `tail -f`, `watch`, `monitor`, or
  waiting tool acts) share one inline `Waiting · <summary>   Details  Stop` row
  above the message box. For one saved wait with a note, a short version
  of the note has its own line. The state or countdown and the condition
  stay together below it. **Details** and the thread's details show the
  full note with the condition.
  Claude Code jobs share one entry. It says that Stop or restart ends
  all Claude Code jobs in this thread. **Details** lists the jobs with
  their next local times when known and when repeating jobs expire.
  Stopping that group leaves saved waits alone. If other work is using
  the process, wait for it to finish or stop the whole thread.
  While any wait is active and reduced motion is off,
  the icon and summary label animate with the left-to-right shimmer; held waits
  render steady. **Details** (`waits`) expands real-time details in place:
  live auto-scrolling terminal output tails for waiting commands (pausing when
  scrolled up, with **Jump to live**), schedules with live remaining countdowns
  and held or came status for durable Lever waits, and a scrollable per-wait
  list when several waits are active together. A new request folds these
  details to leave room for the decision. Open **Details** to return to
  the log at the same line and fold the request without answering it.
  When one wait is active, **Stop** sits inline beside **Details** and ends
  that saved wait or group of Claude Code jobs (`end-wait:<id>`), stops the
  explicitly named delegated child (`stop-wait-child:<thread>`), or interrupts the active turn
  (`stop-wait-turn`) for an in-turn harness command that cannot be cancelled
  individually. When several waits are active together, the collapsed row omits
  an ambiguous bulk **Stop** and expanding **Details** offers a scoped **Stop**
  on each entry. Each thread's details in the list still show how many
  waits it has and how many are held. Claude Code jobs count as one group.
  The shell asks Lever for every wait when it connects, and follows each
  change. A turn a saved wait started shows
  what came, with a clock, where the person's message would be, and offers no
  **Retry**.
- **Running** above the message box identifies a command or server still
  running after an answer. **Details** lists each one alongside any waits.
  **Stop** beside a command (`stop-running:<act>`) stops just that command.
  Other commands and waits continue. When several commands are the only
  work left, the folded row offers **Stop all**. The result stays with
  the turn or helper that started the command.
  [Lever](../../lever/README.md#harness-instances-and-settings-file) keeps the harness open for
  that work. An idle harness stays open for eight minutes while the drawer
  shows its thread. Closing the drawer or switching threads restores the
  two-minute limit without restarting the clock.
- A failed or interrupted turn says **Not answered**, or **Not finished**
  under a partial reply, and why when [Lever knows the
  cause](../../lever/README.md#the-harness). Otherwise it shows what the
  harness said. **Show technical details** reveals the harness's own words
  when the drawer says something shorter. **Retry** is on the thread's newest
  turn where [Lever offers it](../../lever/README.md#sending-a-message-again),
  while the thread and its subagents are idle and it can send. It sends the
  same message with its attachments and delegate as a new turn, and says when
  the message had Shares that it leaves out. What is in the composer stays
  there, staged shares included. If the turn did something, Retry first names it and
  asks. **Retry anyway** goes on, **Continue instead** puts a message to edit
  in an empty composer, and **Cancel** or Escape takes the question back. The
  question takes no Enter until you move to a button, so a second press sends
  nothing. If Lever learned of more work since, the press brings up its
  question. A message that waits for
  [Retry or another message](../../lever/README.md#sending-a-message-again)
  says so in place of **Queued for a later turn**. The failed turn also says
  when the result of an assignment waits behind it. **Choose model**
  opens the ordinary picker when the choice is available and applies
  to the retry, including at a usage limit.
- At a usage limit the drawer shows the account's reset in local time
  when the harness reports it. **Continue at** that time sends once.
  The pending retry has **Cancel retry**, survives a restart and stays
  on hold after Stop. A new message cancels it. Another wait or a
  job in the session also cancels it if it starts a turn first.
  To choose the time again, cancel the held retry. Each refusal
  needs a fresh choice.
  If you declined a request for the chosen goal, the drawer shows
  the reset time and explains why you cannot schedule the retry.
  **Retry** still works without a reset. **Continue in** names the one
  other signed-in harness that accepts this folder and access. With
  several, **Continue in…** opens the Model picker with just those
  choices. If none qualify, the button stays out. The drawer explains
  when Claude Code jobs in this thread prevent a move. After any question
  about repeating work, **Review move** or **Choose a harness** lets
  you check the destination and Model. The destination uses its own
  plan and resumes the session if the two instances share it. Otherwise
  it gets a shortened history. **Move and retry** sends the unanswered
  message there once.
  A message that names a delegate needs **Retry** to check its folder
  and access again. A child or side thread that depends on its parent
  stays on its harness so the parent can follow its work. A read-only
  child keeps its session even after you make it independent. These
  messages offer only **Retry**.
  Tab reaches these choices. Enter or Space selects one. A question
  takes focus first. Tab reaches its answer and Escape backs out.
  While Lever cannot be reached, work pauses on screen and a waiting
  request's answers cannot be picked.
- **Add project** or `Ctrl+P` opens the list of saved projects even
  before the first thread or the choice of a harness. In a narrow draft
  with a project selected, look for the folder with a plus sign on the
  right of the project name. The drawer watches
  Lever’s project list on each connection. Each entry shows its name and
  primary path so two projects named alike can be told apart. Open an
  entry to see its folders or choose **Add folder** to include another
  existing folder. The project stays in the list when it has no threads.
  In a thread with a project, press the project name or `Ctrl+Shift+P`
  to open that project's menu. Escape returns to the thread. If you
  opened the project from the project list, Escape returns to that list.
  You can also search the launcher by project name or folder. Choosing a
  project there opens its conversation on the launcher's display and
  keeps the draft you left in its own folder. Press Tab and choose
  **Project details** to inspect its folders without leaving the draft. When a search finds an
  additional folder, the result names it. Press Tab to open that folder
  in Files or choose the primary folder. If several folders match,
  the result gives the count and Tab shows their paths.
- Press Alt+T or choose **Paired threads** beside the thread filter.
  [Connect to the owner](../../lever/paired-threads.md) and search by
  thread, project or machine, including **No project**. Offline rows
  show the last saved list. **Read** leaves the thread on its owner.
  **Move…** on a local row lets you review both machines and confirm
  the move. Choose access on the destination before continuing there.
  Tab steps through the controls. Escape goes back to the list and
  then to the original draft.
- In a project's menu, press Alt+M or choose the **Paired machines**
  link button. [Link an existing folder](../../lever/linked-projects.md)
  after checking the machine and both paths. Choose **New thread here**
  or open the other machine to search, start a thread, reply or stop its
  working turn. Ctrl+Enter sends the linked message. Use **Check receipt**
  after a lost connection. Escape goes back one level. The local draft
  stays in its own message box.
- A project's menu lists its named actions, such as **Build PDF**. Choose
  **Actions…** from the menu on a project heading to go straight to
  them. **Set up actions** opens Lever Settings when there are none.
  Opening a project runs nothing. Choosing an action shows the project,
  folder and whole command. If the command is longer than the card, read
  every line before **Run action** appears. Enter goes on from the last
  line you read. Page Up and Page Down move through it. A new window or
  text size asks you to read it again. In a short drawer the choices
  scroll below the command. If not even two lines fit, a line asks for a
  larger drawer or window and nothing runs. No press counts in the first
  half second. **Run action** also needs half a second without a press
  before it, so a double-click or a repeated Enter never runs an action. In
  a thread that works in a separate copy the action starts
  there. Choose a different copy or the project folder below **Run action**.
  If the copy is missing or changed, the review stays on it and offers
  **Check again**. The project folder is a separate choice.
  If the action or its project changes, review it again. A run refused
  for that reason checks the actions again by itself.
  While it runs, the drawer shows the elapsed time, the output so far
  and **Stop action**, which takes a press once this view has been open
  for half a second. Afterwards it shows the exit code or signal, what
  went wrong and **Run again**, which opens the review. Nothing starts
  again on its own or moves to another folder.
  Output and error output each have their own box, so the newest lines
  of both stay in view while the action runs and when it ends. Scroll
  back in a box to read and its text holds still. Return to its end, or
  press the down arrow in its corner, to follow again. Page Up, Page
  Down, Home and End move the lower box, then the folder and command
  above it. Tab reaches each box that scrolls, and the arrow keys work
  there too. Long output keeps its start and its end, and the label says
  how much was left out of the middle. It isn't saved as a log.
  Closing the drawer leaves the action running. A line above the message
  box, or at the top of the thread list, names it and offers **Details**
  and Stop. An action the Agent runs appears the same way in its thread and in the
  project's menu. Setup for a new copy appears in the project's threads
  while it runs. The menu lists what is running and the latest result. See [what Lever allows](../../lever/README.md#run-project-script-and-cancel-project-script).
- **Open folder** starts at home. Type part of a folder name to narrow the
  list, or a full path from `/` or `~` to reach a hidden or unlisted folder.
  Inside a repository, the picker also offers the repository root. Up and
  Down move through the rows. Enter visits the highlighted folder.
  **Open this folder** or `Ctrl+Enter` saves the folder on display.
  Home and the filesystem root are starting points for browsing.
  If a path is unavailable, enter another path or choose a different
  folder in the last successful listing.
  **Create folder** asks for a name and a **Parent folder**, which starts at
  `~/Projects`. It shows the full destination before Enter confirms
  creation. Type or paste another parent, or choose **Browse…** to pick one
  with the same browser. There, **Use this folder** or `Ctrl+Enter` takes
  the folder on display. Escape or Back returns to the form with every field as you
  left it. The parent stays chosen while the project list is open, in
  **Clone a Git repository** too. `~/Projects` is created when it is needed.
  Any other parent must exist. If it is missing, is not a folder or cannot
  be written to, or the name is already used there, the form says so and
  nothing is created. Page Up and Page Down scroll a form that does not
  fit, here and in **Clone a Git repository**. Escape goes back one step.
  The close button or a click outside the picker closes it.
- **Clone a Git repository** accepts an HTTPS or Git SSH address without
  credentials, or an absolute local path. The field hides an incomplete
  or invalid address, also while you browse. **Parent folder** works as in
  **Create folder**. **Name** follows the address until you change it, and
  the full destination shows below. Changing the address keeps a parent
  or a name you chose.
  **Review clone** or Enter checks the folders before anything starts. A
  remote, parent or name that cannot be used, or a destination already in
  use, is explained below the field to change, and the keyboard goes there.
  The review shows the remote and the full destination with links resolved,
  and says when `~/Projects` will be created with it.
  Use Page Up and Page Down to read long paths. **Edit** or Escape
  returns to the form. **Clone and open** or `Ctrl+Enter` asks the
  [launcher service](../../base/launcher/README.md#cloning-a-repository)
  to run the [Git action](../../libs/crowbar-actions/README.md#clone-a-git-repository)
  as the person. The checkout is private.
  **Cancel clone** or Escape asks Git to stop. The form confirms
  cancellation or shows the problem and keeps the fields for another
  attempt. On success the drawer opens the saved
  project at its primary folder. If Git finished before cancellation,
  the folder stays on disk and **Open project** is optional. If Lever
  could not open the checkout, **Open project** or Enter retries that
  step without running Git again. If Lever disconnected, wait for the
  button to become available. If the checkout moved or another folder
  took its place, Lever leaves both alone.
  Restore the checkout to the destination and retry, or press Escape
  and choose **Open folder** to open it elsewhere.
- **New thread in** followed by the project name is the **+** beside
  that name. Press it even on a folded heading to type straight into a
  fresh draft in the project's primary folder. Click the arrow beside
  the name or focus it with Tab and press Enter to show or hide the path,
  drafts and threads. Open the path to inspect the project.
  `Ctrl+L` focuses the first row or the filter when no rows match.
  With **Threads** beside the conversation, `Alt+Left` returns the keyboard
  to the message box or passage you left. A request's **Back** takes
  precedence. If the window gets too narrow for both panes, a search or
  rename stays open in **Threads**. Otherwise the conversation keeps your
  place. Up and Down move between controls,
  Left and Right fold and unfold, and Enter activates the focused control.
  `Ctrl+Shift+N` starts in the project of the focused row or the thread
  in front. With no such project it opens a destination picker.
- **Project settings** opens [Lever Settings](../lever-settings/README.md)
  on that project. Press the menu button beside **+**, right-click the
  heading or press Menu or `Shift+F10` on it. Escape closes the menu.
  In Settings, Escape closes the window after any open menu. Use
  Super+L to give the keyboard back to the same drawer row.
- Open the Model picker on a project draft to see which choices come
  from the draft, the project, Lever Settings or the harness. A draft
  choice wins over a project choice. A project choice wins over the
  corresponding default. Open **Project settings** and choose **Use
  Lever Settings** in a field's menu to reset just that preference.
  If the starting choices change while the drawer checks a first
  message, review them before sending again.
- Press the destination in the draft header or use `Ctrl+Shift+P` to
  find a project by name or path, or choose **No project**. The draft
  keeps its text and attachments. Beside the destination, the drawer counts
  waiting requests in that folder. If none are waiting, it shows working
  threads, then queued threads. Press the count to visit that work. Hover
  for the folder and any other counts. **Back** returns from a request
  to the draft. Opening a project draft starts no harness. Asking
  for choices or sending checks the Models, modes and effort levels for
  that folder. Changing the destination cancels the old lookup and
  checks the choices again. Picking a replacement Model on the same
  harness keeps the access mode you chose. If the project or its folder
  changes, choose the destination again before sending. If the folder
  is temporarily unavailable, restore it and choose **Check & send**
  or press Enter. To check a saved folder without sending, choose
  **Recover folder** in the warning, then **Try again**. Escape returns
  to the draft. If you locate or change the folder, use **Choose destination**
  in the warning to confirm where the draft belongs before sending. The
  picker highlights the same project at its new location, or **No project**
  if the project was removed. Type to search for another destination.
  If the selected project drops out of the search results, Enter waits
  for a new choice. Use Up or Down, change the search or click a project.
  If the folder picker is still waiting for a listing, let it finish and send again.
- Inspecting a project leaves the current thread and its draft in place.
  If a project moves in the list, the keyboard highlight follows it.
  Changing the search starts at the first match. If the folder under a
  pressed button changes, release it and click again to use the new folder.
  When Lever finds more than one possible project for a thread, **Choose project** or
  `Ctrl+Shift+P` offers the candidates and **No project**. This choice
  keeps the thread’s working folder. Stop remains available in the picker.
- In an idle thread, choose **Move thread** or press `Ctrl+Shift+M`. A thread with
  no project can also open destinations with `Ctrl+Shift+P`. Search for a
  project or choose **No project** to work at home. Read the old and new
  paths and who can find the history. Page Up and Page Down scroll the
  review. The destination’s instructions and access limits apply on the
  next turn. Files stay where they are.
  - **Move conversation** keeps the thread and its history. Agents in the
    destination project can find it. Agents in the old project lose that
    access. At home the thread shares no history with other home threads.
    Finish current work and requests first. Stop any Claude Code jobs in
    the thread or let them finish. A Side stays where it was asked, and a
    conversation with an attached Side moves once you archive the Side or
    make it independent. Shares and root allowances end. Saved waits
    pause until your next message. **Undo move** returns to
    the previous folder if the thread and folder still match. It cannot
    recall information already read, restore grants or replay work.
  - **Start fresh there** opens an independent draft with just the text
    you selected in the conversation before pressing `Ctrl+Shift+M`, or
    supplied with **Paste excerpt** during review. Check the excerpt
    and add a message. Sending starts the new thread. The original
    conversation, its draft and any attachments stay in place.
- If a saved folder is missing, the conversation is still readable.
  Open its project with `Ctrl+Shift+P` and choose **Recover folder** for
  the affected path. **Try again** checks the original after reconnecting
  a drive. **Locate folder** follows the same folder after a rename.
  **Change folder** accepts a different existing folder, including a
  replacement at the same path. In the browser, Enter visits a folder
  and `Ctrl+Enter` opens the review. Check every project listed before
  confirming. Threads keep their relative subfolders. Restore any that
  are missing before continuing. Retry creates nothing. If a move loses
  its reply, check the saved destination after Lever reconnects.
- **Make a project** in a thread’s bar or menu, or `/project`, changes that
  thread’s working folder. Choose **New project** to name a folder and
  choose its parent as in **Create folder**, or **Local folder** to browse
  from `~/Projects` and confirm with **Use this folder**. **New project**
  refuses a name already used there. Use **Local folder** for a folder
  that exists.
- The person’s home shows as `~` at the start of a path. Lever says where home is
  with any list of folders, so the shell asks for one as it connects.
- `/archive` hides a thread but keeps its record. `/delete` asks for
  confirmation; Escape cancels that confirmation. Stop active work before
  deleting it. Lever requests harness session deletion, and explains when the
  harness cannot remove its own copy. The Mark follows all threads, including
  terminal and archived work, while the drawer is hidden or displaying another
  thread. Waiting requests take precedence over working threads; working
  takes precedence when another thread finishes. Stop also withdraws requests
  that remain after a turn ends, before the thread can be deleted.
- At the end of a thread, the drawer follows the answer as it arrives and
  keeps following when the draft grows or a quote or file joins it. Scroll
  up to keep reading the same passage. **Jump to live reply** or **Jump
  to latest** returns to the end. What an act gave shows its first lines,
  and all of it when asked. On-demand `desktop_context` MCP calls show as readable
  acts in the work list. A turn
  with more than eight acts shows its newest six, and the earlier ones when
  asked. An act on a file keeps the file's name where its path is too long for
  the row.
  What the person put between backticks in a message shows as code.
- The desktop starts locked. While the compositor has it locked, the shell
  shows its lock screen, and the bar's lock button locks it. The
  sign-in card takes the person's password and sends it to Base's
  unlock helper (`CROWBAR_UNLOCK_SOCKET`), which checks it and tells the
  compositor to unlock; a wrong one shows "Wrong password" after a pause.
  Without a helper, as in the nested experiment, its Unlock button or Enter
  asks the compositor to unlock.
  The password field shows up to 22 dots and keeps its value out of the
  accessibility tree. Backspace removes the last character and Escape
  clears the field. While Caps Lock is on, the field has a sign for it and
  the line below says so. Progress and errors use that same line, and
  nothing moves.
- By default the sign-in card and pointer start hidden. Press a key,
  move the mouse or click to show them. The wake key and its repeats
  leave the field empty. Enter always shows a hidden card, even with
  **Mouse** selected. Press it again to submit.
- In Studio Settings under Wallpapers → Lock Screen, choose **Keyboard**,
  **Mouse** or **Both** to show the card. It hides again after 30 seconds
  of inactivity. Choose 10 seconds or a minute for a different delay, or
  **Never** to keep it visible from the start. A partial password or a
  pending check keeps it visible. **Hide clock with card** hides the time
  and date too, leaving just the wallpaper. **Dim clock** works independently
  of the wallpaper and the card.
- While locked, [every display](src/lock.rs) shows the lock screen's
  wallpaper, also one plugged in later. The clock and the sign-in controls
  start on the primary display, the one with the bar. A click anywhere on
  another display moves them and the keyboard there, with what was typed,
  the progress or the error, and Caps Lock. When their display goes away,
  they move at once to the one with the bar, or to another. With no display,
  what was typed waits for the next one.

  ![Two displays before and after a click on the second](docs/assets/lock-displays.webp)
- The lock screen has [four layouts](../../DESIGN.md#lock-screen) and draws
  the desktop's wallpaper with its Fit, Dim and Tint, or
  [its own](../../docs/appearance/architecture.md#the-lock-screens-wallpaper).
  It follows the applied theme and style, and keeps Manrope and its own
  sizes. The [shared face](../../libs/crowbar-ui/README.md#lock-screen)
  chooses the ink of the clock and the date from the pixels behind them. The
  shell [makes it ready](src/lock/look.rs) for each display, at the size
  and scale its wallpaper layer has, on a background thread, and first for
  the display that signs in. It does so when the appearance, a display, its
  scale, the time format or the number of digits in the hour changes, so the
  lock screen opens finished and a click on another display finds it finished
  there. Theme previews never reach it. A picture that was replaced leaves
  every display as soon as the shell reads the new choice, before the next
  picture's pixels arrive. Until the next one is ready, and until the
  launcher sends the first appearance, every display has the plain canvas
  color of the saved theme, and one of them the controls. A new color,
  dimming or layout for the same picture keeps the last look until the new
  one is ready, also during a preview. If its own picture cannot be read, it
  shows the desktop's.

  ![The Centered layout over Signal Feather in Nullkeel Dark](docs/assets/lock-centered.webp)

  [Split over a gradient in Warm Paper](docs/assets/lock-split.webp) ·
  [Left in Nullkeel Light](docs/assets/lock-left.webp) ·
  [Minimal with Caps Lock on](docs/assets/lock-minimal.webp) ·
  [An error on a small display](docs/assets/lock-compact.webp)
- The shell asks Base's launcher service to start an app, and the launcher
  starts it as the person's account. The shell follows the person's
  [saved appearance](#following-the-saved-appearance) through that service.
- The shell lends Studio Settings display, Input, and Power settings through a bounded socket
  of its own (`CROWBAR_DISPLAY_SOCKET`), which takes only the person's and
  the shell's user IDs and passes on only `outputs`, `configure_output`,
  `trial_output`, `confirm_output`, `revert_output`, `input_config`,
  `configure_input`, `power_config`, and `configure_power`.
  It also answers `frame_capabilities` from the same negotiation the shell
  uses for window frames. Apps cannot set frames or cursors on this socket.
  `lock` locks the desktop, for `crowbar power lock` and **Lock Now** in Studio
  Settings. Only the person's own programs may send it: it is refused to an
  Agent's thread, to Lever, to a program that a bus started and to a caller
  the shell cannot identify. `unlock` is refused to everyone.
  Before serving requests, it reads saved Input and Power files through the
  launcher and restores them through the same validation. This runs at every
  shell start, including after a compositor restart or reboot; it never
  gives apps general shell or compositor control.
- The shell draws an app's notifications.
  The person's notification service, `crowbar-notify` in
  [`base/notify/`](../../base/notify/README.md), connects to a socket of the
  shell's (`CROWBAR_NOTIFY_SOCKET`) that takes only the person's user ID
  (`CROWBAR_NOTIFY_UID`) and the shell's own, states version 1, and sends each
  notification as a frame of JSON
  ([`crowbar-protocol`](../../libs/crowbar-protocol/src/notifications.rs)). One service
  is connected at a time, and a new one takes the last one's place and its
  cards down. A peer has 2 s to state its version, and at most four may be
  stating theirs at once. The shell answers when a card goes, so the app hears why.
- Notifications appear as [plain-text cards](docs/assets/notifications.webp)
  at the top right, usually 12 pixels below the bar. Each names the app
  and shows up to two lines of summary and four of body text. The newest
  comes first. A fourth card pushes out the oldest one that is not critical.
  When all three are critical the shell drops the new one.
- On a [short desktop](docs/assets/notifications-compact.webp), the shell
  tightens spacing and trims messages to fit above the dock. At 300% scale on
  a 640×400 display, [one short message](docs/assets/notification-single-small.webp)
  can show its summary and body. A [stack of three](docs/assets/notifications-three-small.webp)
  shows one line per app with the summary beside the name.
- A card stays 8 s, a low-urgency one 5 s, and an app may ask for 1 to 30 s.
  A critical card has no timeout. It shows “Click to dismiss” or a × when
  space is tight. Click anywhere on the card to dismiss it. If the app
  replaces it before you release the button, the replacement stays up.
  A double-click leaves the next card in place. The app can also withdraw
  a card.
- A card may have up to two buttons, under its text. A press tells the app
  which one and takes the card down. A click anywhere else on the card only
  dismisses it. Cards squeezed to one line each show no buttons.
- Cards take no keyboard focus and keep no history. They sit left of the drawer while it is up, or over it at the
  display's edge when it is too wide to leave a card room. Locking takes
  every card down and the shell drops any that arrive while locked. It
  bounds and cleans the text again, clamps every timeout and takes at most
  8 notifications waiting to be drawn. It drops and answers any beyond
  that limit. The log records `SHELL notification show`, `hide` and
  `dropped` with the ID and, where applicable, the app name or reason.
  It never records the summary or body.
- A thread may wait on a notification.
  For each one the service sends, drawn or not, as while the desktop is
  locked, the shell tells Lever which app sent it (`notified` on the surface
  socket): the app's name, bounded and cleaned as a card shows it, and never
  the summary or the body.
- Desktop-entry discovery honors XDG precedence, visibility, locale, and executable availability. Search text is never executed as a command.
- The compositor and the shell restart independently under runit. A shell
  restart keeps the person's windows open; a compositor restart comes back
  locked.

The compositor's README lists the messages and their framing, under
[the control channel](../../compositor/README.md#the-control-channel). Desktop shortcuts and window-layout behavior come
from the compositor.

The shell talks to one compositor, Fulcrum, over the control channel
(`src/compositor/`), and starts apps only through Base's launcher service
(`src/launcher_client.rs`). It reaches the person's files through that
service alone too: their launcher entries, saved appearance, custom
wallpaper, dock pins, the place of the Agent's surface, screenshots,
recordings, and saved Input and Power settings. A shell started without
`CROWBAR_SHELL_CONTROL_FD` has no compositor to talk to. One started without
`CROWBAR_LAUNCH_SOCKET` has no launcher service, and does what it does when
the service cannot be reached: it starts no app, lists only the entries it
read as it started, shows the built-in appearance and wallpaper and Base's
dock pins, saves and opens no screenshot, restores no saved Input or Power
settings, and keeps nothing the person changes. The service and Lua hook
from before Void are archived and are not installed.

The [desktop acceptance record](../../docs/development/void-desktop-smoke-2026-11-15.md)
covers the desktop as it was on that date. Accessibility and input methods are
not established yet.

### Where a draft works

In a project's draft, the line above the message box names the folder the
new thread will work in. That is the project's primary folder until you
choose another place. If other threads work there or in a folder that
contains it, a second line names one of them and the files it is known to
have changed, and counts the rest. A thread that works in your home folder
is named once it changes a file there. Lever
can't tell what else they will change, and says so. **Use a separate copy**
makes one from the current files. Nothing keeps you from sending without it.
The line follows the work: it changes when a thread starts, ends or changes
another file. If Lever can't check the folder, the line says why and offers
**Check again**. You can still send. The line names only the project folder
until Lever has said whether the project starts there or in a copy, and a
later check that fails doesn't change that.

**Change** opens **Where to work**. Choose with Tab and Enter, and leave
with Escape.

- **Project folder** lists the folders of a project that has several. A copy
  covers the one you choose.
- **Work in the folder itself** shares it with whoever works there.
- **New separate copy** starts from **Current work**, with edits that are not
  committed. A Git folder also offers the last commit, the default branch of
  `origin` as it was last fetched and the other local branches.
- **New copy from a recovery point** shows the turn and thread for
  each available start. Choose **Show all** for older points. The copy
  has the files saved before that turn in the chosen folder. Sensitive
  and generated names stay out even when committed. The draft shows
  the point and exclusions before you send. If the point has expired,
  choose another start with **Change**.
- **Saved copies** shows each copy's folder, its new branch and what it
  leaves out. One that another thread uses, or whose folder is missing, says
  so and can't be chosen.

A copy is made before you send. Keep typing meanwhile, open other threads or
press **Cancel copy**. When it is ready the line says what it leaves out,
such as an uncommitted file with a sensitive name, and where the copy is. In a short drawer,
point to the line to see where. Then send. Setup
actions don't run in such a copy. The line names them so that you can run them
from the project's menu, which starts with this copy.

If a copy can't be made, for example because the disk is full, the line says
why. The draft and its attachments stay, and Send waits until you try again
or choose another place. The same holds after you cancel, or when the shell
or Lever restarts meanwhile. A message never goes to the project's folder in
place of a copy you asked for. A project that starts work in copies makes
one when you first press Send, and waits for you to look and send again.
Discarding the draft or choosing another project stops a copy being made. A
new attempt starts once the stopped one is gone. If you leave a fork while its
copy is made, the fork still moves to the copy, or says why it could not when
you return. A finished copy stays with the project.

## Ask Agent

In [Files](../files/README.md), [Editor](../editor/README.md) or
[Viewer](../viewer/README.md), choose **Ask Agent** or press Ctrl+Shift+A.
**From** names the source and shows its file path when available.
Files supplies the selected paths. Editor
and Viewer supply the selected words or a file path. A quote grants no
window or clipboard access.

For a picture or PDF page in Viewer, **Attach visible image** (Ctrl+I)
asks Viewer for the picture or page you saw when you opened Quote. Use
the same control to remove it. Selecting an area or asking about a marked
picture includes its flattened PNG directly. Each attachment has a preview
and a remove button. The preview shows the PNG prepared for sharing,
up to 1,920 pixels on the longest edge and 2 MiB per image. The file,
page, time and selection identify the original even if the preview is
smaller. With an image attached, **To** lists destinations
that can receive images. Escape closes Quote without staging anything.

Check **To** before staging. Click it or press Ctrl+P to search by
project, folder or thread title. Click a row or use Up, Down and Enter.
Choose **Project conversation in** a project to stage material in the
same conversation as the drawer and terminal. When two projects with
the same name work in the same folder, compare their primary folders
or search by primary path or project ID. If it has no thread yet,
the selection waits in its draft. Staging starts no thread and sends
nothing. Choose **New thread in** a project for a fresh draft in its
primary folder. You can also choose **New thread** with **No project**, an
unsent draft or an existing thread. The active app's folder does not
decide where the quote goes.

**Ask the Agent to find it** in [Software](../software/README.md) quotes nothing.
It sends its words in a new thread, as **Ask Agent** in the Command Launcher does,
or leaves them in a draft when Lever is offline or needs setup. Only an app you
opened can do this. One that a thread or the session bus started is refused, and
neither the Agent's surface nor the keyboard moves.

Quote shows the same [quote card](src/quote_card.rs) as a selection in a
thread, at the pointer and with **From**, **To**, any pictures and
**Attach visible image** added. Tab and Shift+Tab move through
**Close quote** in the title row, **To**, **Attach visible image**, each
picture's remove button, the comment, **Cancel**, **Stage** and
**Open draft** or **Open thread**. A long comment scrolls inside its
field, above the actions.

Add an optional comment. **Stage** (Enter) saves the quote at that
destination. **Open draft** or **Open thread** (Ctrl+Enter) also brings
it up in the drawer. If the drawer is closed, Ctrl+Enter and **Open**
on the staging confirmation bring it up on the display where you staged
the quote. Check the destination and wording there, then choose **Send**.
Other drafts stay where you left them.

In a thread, click its project or press Ctrl+Shift+P to open its folder
actions. Ask the Agent to open a folder or move a window. Sharing what
is inside a personal window is a separate decision. Use the workspace
button (Ctrl+Shift+W) to visit that thread's Agent windows. During the
visit the button shows your workspace number. Click it or press
Ctrl+Shift+W again to return with the thread and draft still open.
To visit an assigned child’s workspace, choose **Visit** in its row,
or choose **Preview** and then the picture. The same
shortcut and the header button return you to your workspace even if
the child’s last window closes or you have a sibling open beside the parent.
If you popped the Agent out into a window, a visit can hide it. Each row
shows the shortcut back before you leave. From workspace 4, for example,
press **Super+4** or choose **4** in the bar to return. **Super+L** brings
a hidden Agent window back with the keyboard.
**Bring here** moves the selected window and its attached dialogs to your
workspace and returns you there. The child still owns the window. The parent
needs its own share to see or use what’s inside. A brief notice tells you if
the window changes hands or closes. If the desktop takes too long to confirm
the move, check where the window is before trying again. Your draft and
reading position stay in place.
After sending a quote from a desktop app, use **Return to** (Ctrl+Shift+J) to focus
its source while the window and shell session are still open. If the
app has several windows and the quote does not identify one of them,
the drawer leaves out **Return to**.

## Following the saved appearance

The [appearance worker](src/theme_catalog.rs) opens `watch_appearance`
before it asks the [launcher](../../base/launcher/README.md) for the
first snapshot. Each notice identifies a saved revision and a sequence
within that connection. The worker skips duplicates and older revisions.
For a gap, an overflow or a catalog edit it reads the latest preferences,
palette, theme list and picture header together. After a disconnect it
subscribes again and reads a fresh snapshot. The built-in appearance
remains available while the launcher starts.

The worker converts changed pictures off the interface thread. If a
picture fails, the palette still reaches the shell and Fulcrum. The
worker retries that picture once. It asks Fulcrum for
[frame capabilities](../../compositor/tests/fixtures/shell-control/README.md#window-frames)
and remembers the reply for that connection. If the reply is late, it
sends the three colors alone and asks again on the next frame update.
After a successful fallback, changing only the wallpaper or reduced
motion skips that request.

The shell sends the colors and supported frame measurements together
when available. If Fulcrum refuses either request, the shell sends just
the colors. If that also fails, the worker retries without
rereading the launcher or redrawing shell surfaces. Only the
latest complete update waits for GPUI. A still desktop makes no
appearance requests and schedules no redraw to check for changes.

A [desktop preview](../../base/launcher/README.md#desktop-previews)
arrives on the same subscription. The snapshot carries `trial_sequence`
with the saved revision. A switcher preview also carries `requires_receipt`.
The shell waits for the switcher's matching receipt before it loads the
picture or sends the frame settings. If the notification arrives first,
the worker asks for a fresh snapshot once the receipt arrives. Other
apps can preview a theme independently.

A later notice during a picture transfer displaces the stale result.
The shell rejects queued pictures and colors after replacement, dismissal
or expiry. Escape, Customize and a return to the saved tile restore the
committed desktop even if the preview was ready for its first draw. Keep
holds the preview until the launcher answers, even if you close the
switcher. A saved choice stays on screen while you dismiss
an application warning. If the launcher refuses the request after
you close the switcher, the desktop returns to the saved choice.

A lost subscription retires its receipts immediately. The next launcher
can start again at sequence one. On disconnect or a stale saved revision
the shell uses the cached committed choice for that revision or a newer
one. Without a matching save it shows the built-in fallback with the
latest motion setting until a fresh snapshot arrives.

A separate [lock reporter](src/theme_catalog/locks.rs) writes Fulcrum's
lock state back over the open watch even during picture transfers.
It preserves a lock followed immediately by an unlock and reports the
current state again after reconnect. The shell's frame settings apply
to ordinary windows. The desktop tone lets Fulcrum choose one of its own
[system palettes](../../DESIGN.md#the-ask-card) when a question opens.

Run `cargo test --locked --all-features -p crowbaros-shell theme_catalog`
for startup, idle behavior, reconnection and missed updates.

## Wallpaper transitions

**Reduced motion preference** in Studio Settings is on by default.
When it is off, a settled change fades the previous wallpaper over the new one for 240 ms. All shell text
and surface colors switch together as the fade starts. A palette change
that keeps the same picture needs no fade.

Rapid arrow presses, a return from a preview and the shell recovery
shortcut take effect immediately. An outgoing picture with transparent
pixels also switches immediately so the next picture cannot show through.
A display only fades a picture it has drawn. While a replacement loads,
a display can keep showing the previous preview. A screen that never
drew that preview shows the saved wallpaper instead. A late native
frame cannot change the picture during the wait. If the next built-in
picture is still loading, the shell shows it directly when ready.

A second rapid arrow press ends a fade even if you return to the live
tile before the next preview starts. Changing the picture again ends
the previous fade. Locking the desktop, losing the compositor or turning
reduced motion on releases the old frames and prevents another fade while
that condition lasts. An output without an exact backing size shows
the current picture directly. A new output never inherits another
screen's transition.

Only participating wallpaper layers request animation frames. The
[native painter](#native-wallpapers) resumes after the shell releases
the old frames, even when a display stops drawing. A still wallpaper
schedules no more frames. Run `cargo test --locked --all-features
-p crowbaros-shell chrome::background` for the headless checks.

## Native wallpapers

Choose an original in the theme switcher. The launcher supplies the ordinary bounded picture and, for a verified
system original, its theme ID, family and filename. The shell waits for
the same revision in the active selection, and for the same theme and
filename where the picture belongs to the applied theme. The catalog has
to name the same family for the desktop's picture or the lock screen's own,
so an override of the theme brings the ordinary picture back. A
[built-in painter](../../libs/crowbar-theme/README.md#procedural-wallpaper)
then draws the centered crop at the display's physical dimensions.
Personal pictures, local overrides, unmarked pixels, artwork with no
painter and any picture shown with **Fit** or **Center** keep their ordinary
rendering.

- The [worker](src/wallpaper/native.rs) runs one job at a time, including
  cache I/O and conversion for GPUI, over the desktop's artwork and the lock
  screen's own. For each of the two it keeps at most four distinct
  targets and 256 MiB of native RGBA frames.
  Equal sizes share one result. An extra display outside either budget
  continues showing the fallback.
- Each render allows up to 16,384 pixels per edge, 33,554,432 pixels in
  total and a 384 MiB working budget including the result. A layer also
  needs an exact backing size within the GPU texture limit. The display
  surfaces, GPU textures and ordinary fallback are separate from the
  worker's memory budget.
- Changing the picture or losing a target cancels obsolete work. A late result cannot replace a newer selection. A failed
  draw leaves the fallback in place without an idle retry loop. Only the
  layers awaiting that size need a redraw when a frame arrives.

The [cache](src/wallpaper/native/cache.rs) lives in the shell account's
`$XDG_CACHE_HOME/crowbaros-shell/originals` or
`$HOME/.cache/crowbaros-shell/originals`. Its four slots each hold up to
128 MiB plus a 32-byte key and a 32-byte checksum. A writer uses at most
one more slot's worth of temporary space and replaces the earliest
written entry when full. The key covers the cache format,
`crowbar_theme::procedural::RENDER_VERSION`, family, filename and both
physical dimensions. Unreadable or corrupt entries are misses. A busy
or unwritable cache still allows an uncached render.

Run `cargo test --locked --all-features -p crowbaros-shell wallpaper`
for the worker, cache and wallpaper transfers. The GPUI tests under
`chrome::background::tests` exercise display changes, fractional rounding,
delayed updates, image eviction and idle frame requests.

## Licensing

Native source is MIT. Manrope and IBM Plex Mono retain their OFL notices in
[`libs/crowbar-ui/fonts/`](../../libs/crowbar-ui/fonts/).
syntect, which colours code, is MIT, and the Sublime Text grammars it carries
keep their own permissive notices in its source.
The adapted GPUI input example and our GPUI patches retain Apache-2.0 terms.
Brand origins remain in [assets/README.md](assets/README.md).

## Themes in the launcher

Press **Super+Space** and type a theme name, or search for `theme` and
press Enter or Tab on **Themes →**. Type to filter the installed designs.
**Active** marks the saved choice. **Switch to Dark** and **Switch to
Light** prefer the matching variant of that design when available.

In **Themes**, select a design with Up and Down, Ctrl+P and Ctrl+N,
Page Up and Page Down, the wheel or the pointer to preview it on the
desktop. Typing never starts a preview: in the main search or after
filtering, press Enter on a design to preview it, or Tab to preview it
with its actions. When the footer offers **Keep**, press Enter to save
the preview. Moving or typing away from the previewed design restores
the saved desktop. In **Themes**, Escape, Backspace with an empty search
or the back arrow cancels the preview and returns to the previous search.
Losing focus closes the launcher. Closing cancels a preview but lets
a save finish.

On a theme row, press Tab to apply it, mark or unmark it as a favorite,
or open it with **Customize in Theme Studio**. Customize ends the
preview. Marking a favorite leaves the preview open and does not save the
design as the desktop theme.

The launcher and [Quick Themes](#quick-theme-switcher) use the same
connected preview. If another app is previewing a design, finish that
preview first. If the desktop reconnects, choose a design again before
keeping it.

## Quick Theme Switcher

Open the palette button in the bar or press **Super+Shift+T**. Use
**Super+Shift+B** to start on **Wallpapers** and **Super+Shift+A** to
open Appearance in Studio Settings. Fulcrum reserves Super+W for closing
the focused window, with or without Shift.

A strip along the bottom edge leaves the desktop visible. Click a tile
or scroll over the strip to try a choice. The arrows at either end
appear when there are more choices. **Keep** appears when the desktop
has shown the preview. A check mark follows the selection.

Choose **All**, **Dark** or **Light** beside the search field to see
themes in one tone. Open **•••** for favorites, recent choices and
**Create theme…**. Use the arrow keys in the menu. Escape dismisses the
menu first and a second Escape leaves the switcher.

The tone combines with **Favorites** and **Recent**, and the search looks
inside both. For example, press Ctrl+2 and then Ctrl+T for your dark
favorites. The first tab says **Favorites** or **Recent** while one is on.
The switcher keeps the filter until you close it, even if the desktop
changes meanwhile, and opens on **All** again. When only the filter hides
what you typed, press Enter for **Search all themes**, which drops the
filter and keeps the words.

With large text on a narrow desktop the tone moves into **•••**, and the
first tab names the whole filter, such as **Dark favorites**. It also moves on
a small desktop, where the line at the bottom names it.

On a small desktop, the arrows frame one choice. Use the picture button
beside search for **Wallpapers** and **‹ Themes** to return. On the
shortest screens the name and check mark take the place of the thumbnail.
Open **•••** for **Customize**. In a short menu, **Edit** names the
preview or saved theme that opens in Theme Studio. The favorites action
names the search result it affects. If a search hides the preview, clear
the search to bring back **Keep**, or choose **Cancel** to go back to
the saved desktop. **Keep** stays hidden for a wallpaper the desktop
could not preview, even when you return to **Themes**.

![Browsing wallpapers at 200% scale](docs/assets/quick-themes-wallpaper.webp)

![Theme options at 300% scale](docs/assets/quick-themes-options.webp)

| In the switcher | What happens |
| --- | --- |
| Left or Right, Home or End | Try a choice in the current row |
| Down or Up | Switch between **Themes** and **Wallpapers** |
| Type or Ctrl+F | Search by name or catalog ID. Enter tries the result, or widens a search that found nothing |
| Ctrl+1, Ctrl+2, Ctrl+3 | Show all themes, favorites or recent choices in the chosen tone |
| Ctrl+T | Change the tone from All to Dark to Light |
| Ctrl+D | Add or remove a favorite |
| Ctrl+L | Clear the search and filters |
| Enter on a displayed preview or **Keep** | Save that preview once |
| Ctrl+E or **Customize** | End the preview and open its theme in Theme Studio. Without a preview, open the saved theme |
| Escape or a click outside | Drop the preview and return to your work |

The outer ring marks keyboard focus. Tab and Shift+Tab move it without
trying a choice. They stop once at **All**, **Dark** or **Light**, on the
chosen one. Left and Right change the tone there, and Enter goes on to the
themes. Immediately after opening,
Shift+Tab goes to **Create theme…**. While typing, Left and Right edit the search. Press Down to
return to the themes. **Wallpapers** shows the design name in place of
the search field. Press Ctrl+F to return to the same search. An empty
result keeps the preview in place. Press Enter or choose **Show all
themes** to clear both the query and the filter. **Clear search** in the field clears only
the words. **Create theme…** opens Theme Studio. For example, try **Ember**, then
press Down and Right to browse its five studies. Each card shows its own
colors in the saved desktop style and density.

**Edited** marks the applied theme when its colors, name or tone changed
after you applied it. Press Enter to preview the new version, then
**Keep** it. If the applied theme is no longer in the library, **Customize**
waits until you preview another one.

[**Contrast adjusted**](docs/assets/contrast-adjusted.webp) identifies
a design that needs more legible ink. On a narrow desktop, look for
**Safer colors** beside **Keep**. If a search hides the preview, the
footer names the design still on the desktop. On **Follow theme
wallpaper**, it warns that the action unpins the wallpaper.
Cancel returns to the latest saved desktop, including preferences
changed during the trial.

| Trying a private theme at 300% | Releasing a pinned wallpaper in high contrast |
| --- | --- |
| ![The Haze preview shows Safer colors beside Keep and Cancel at 300% scale.](docs/assets/quick-themes-safer.webp) | ![Follow theme wallpaper has keyboard focus in high contrast. The footer warns that it unpins your picture.](docs/assets/quick-themes-unpin.webp) |

The shell, window frames and participating apps follow a
[connected preview](../../base/launcher/README.md#desktop-previews).
Only one app can preview the desktop at a time. If another app has a
preview open, finish it before trying a theme here. In Theme Studio,
turn off **Preview on desktop** to release it and keep your edits.
Terminals and GTK apps wait for a save and may need reopening. A lock,
dismissal or expiry brings back the latest saved desktop. If a preview
does not reach the desktop within ten seconds of the launcher reply,
the switcher releases it so you can try again. If a preview fails while
you are on **Wallpapers**, focus returns to the theme. The **Close**
button reads **Cancel** during a preview. It keeps its position and
focus when the preview expires. A change to the saved picture
never moves focus to **Follow theme wallpaper**. If a narrower window
hides the focused tile, focus returns to the selection.

A warning about an app that needs attention stays visible when the save
arrives. When the saved design matches the catalog, choosing a wallpaper
changes only the picture. A pinned wallpaper stays visible across themes.
On a small desktop, open **Wallpapers** to see which saved theme will
supply the picture. While a different theme is hidden behind this choice,
return to **Themes** to change its favorite status. **Follow theme wallpaper**
checks the saved revision, design ID and picture revision before releasing
the pin.

The launcher supplies catalog details and bounded pixels without giving
the shell access to the person's home. The switcher requests one
thumbnail at a time for up to five visible themes or wallpapers.
It can reuse the desktop's decoded picture. Old replies cannot replace
a newer choice.

See [the installed originals](../../libs/crowbar-theme/README.md#installed-originals)
for the other families and their starting backgrounds.

## Screenshots

Press **Print**, **Super+Ctrl+Alt+C**, or **Super+Shift+S**, or choose
**Screenshot** in the launcher. The shell freezes the display under the
pointer before its controls appear. Drag a region and release to capture it,
click a window to capture its visible rectangle, or click open space for the
whole display. A window capture includes anything covering that window.
A click stays on the window where you pressed. If a drag ends less than
three logical pixels wide or tall, the picker waits for another selection.

**Choose Edit first (`E` or `A`) before selecting anything sensitive.** A
quick capture saves and copies the original immediately. Edit first opens
the selection in the editor without writing a file or changing the clipboard.
Only the flattened PNG leaves the editor when you copy, save or quote.

Choose **Ask Agent** (Ctrl+Shift+A) before dragging to send a selection to
[Quote](#ask-agent). Use the same action from the editor to include your
marks. The preview shows the original bounds of the selected pixels
relative to the top left of the frozen display. The display name stays
private. This path leaves the clipboard and screenshot folder alone. Review the destination and
confirm before anything enters a draft.

In **Smart** and **Region**, two fine lines meet at the pointer as soon as
the display freezes. The readout shows the pixel coordinates, or the size
of a highlighted window or region. Hold **Alt** for a closer look. Press
`Z` to keep the loupe open, or scroll up to magnify the pixels. The
loupe starts at 8×. Scroll to zoom from 4× to 16×, or below 4× to
dismiss it. The center square marks the pixel whose color
and coordinates appear below the grid. Press `C` to copy its `#RRGGBB`
value and close the picker.

![The 16× loupe beside the crosshair at the edge of the display](docs/assets/screenshot-loupe.webp)

The controls start at the bottom edge. Press **Space** to move them to
the other edge. They hide while you drag. Hold **Space** during a drag
to move the whole region without changing its size. Click the current mode or press
`M` to see all four modes. Use the arrows or Tab to move, then
Enter or Space to choose. Escape returns to the same selection.
A check marks the current mode. A dashed outline follows the keyboard
in both the mode and tool menus. The capture and crop edges carry a
second stroke to stay visible over matching picture colors. The strokes
stay out of the saved image.

[Keyboard focus in the mode menu](docs/assets/capture-mode-focus.webp) ·
[Large text at 300%](docs/assets/capture-compact.webp)

- Click the ratio or press `Tab` or `Shift+Tab` to cycle through free, square,
  3:4 and 16:9. The keys also work during a drag. The dimensions count
  native image pixels.
- The arrow keys in **Smart** and **Region** show the loupe and move one
  native pixel. Hold Shift to move ten. In **Smart**, Enter captures the
  window under the crosshair or the display in open space.
- Choose **Region** with `M`. Press Enter to set one corner, move with
  the arrow keys, then press Enter to capture. After a mouse drag,
  use the arrows to adjust the last corner. Click inside the selection,
  choose **Capture** or press Enter to confirm.
  `R` recalls the most recent region on the same display at the same size.
- `W` chooses a window. Point at it or use the arrow keys, then press Enter.
  `D` selects the display. `Ctrl+A` captures it immediately.
- `?` shows shortcuts in the picker or editor. Scroll with the wheel,
  arrows or Page Up and Page Down. Home and End reach the first and last
  entries. Escape or a click outside closes the card.
- Escape cancels a drag or dismisses the picker. Press Print again to
  close the picker. It leaves an open editor alone.

![Choosing a capture mode on a small desktop](docs/assets/screenshot-modes.webp)

### Editing a screenshot

Point at a tool in the top row to see its name and key. The row below
offers the variants, colors and sizes that apply to the tool or selected
mark. Use **Tab** or **Shift+Tab** to cycle through variants in either
direction. Click a swatch, or sample a color with `I`. Use the minus and plus
buttons to set the size. The editor remembers the last ink color and
stroke width in image pixels for the session. Undo, Redo, **Fit** with the picture
dimensions and **Shortcuts** follow the tools. Output actions sit below
the picture.

Below 640 pixels wide, click the active tool for the drawing menu or the
color dot for the style menu. `M` opens drawing tools and `P` opens color
and size at any width. A [dashed outline](docs/assets/capture-tool-focus.webp)
shows where Enter or Space will act. While typing a label, choose **Pill**
or **Plain**, a color and a size in the row above the picture. On narrow
displays, click the dot to style the label and close the menu to resume
typing. Color and size choices while typing apply only to that label.
The pen keeps its settings. **Done** places the label and **Cancel**
abandons that label edit.

Right-click inside the field or press **Shift+F10** or **Menu** to edit
the text and check spelling. Use the arrow keys, then Enter or Space to
choose a correction. Escape closes the menu. **Ctrl+Z** undoes a
correction while you type. Ignore lasts until you finish or cancel the
edit. Only the finished text appears in the picture, with no spelling
marks or menus. You can still finish the label, copy the picture and save
it if checking or saving a dictionary word fails.

On very small displays, the controls share one row below the picture.
This happens below 360 pixels wide, below 192 pixels high or when the
display is both narrower than 640 pixels and shorter than 250 pixels.
**Finish** (`O`) offers **Ask Agent**, **Pin**, **Copy**, **Save**,
**Copy and save** and **Discard**. Choose an action by clicking it, or move with the arrow
keys or Tab and press Enter. The menu opens without a choice. Escape
or the same menu key closes a menu and leaves the picture open.

![The grouped tools with Pointed Arrow, ink colors and stroke width](docs/assets/screenshot-editor.webp)

![Drawing tools with Duotone icons](docs/assets/icons-tools.webp)

| Tools at 300% | Color and size at 300% |
| --- | --- |
| ![Choosing a drawing tool at 300% scale](docs/assets/screenshot-tools.webp) | ![Selected pen color and minus and plus controls for line width](docs/assets/icons-size.webp) |

Escape deselects a mark first. With edits and nothing selected, Escape keeps
a draft in memory without saving or copying. To abandon the current edits,
click **Cancel** or choose **Discard** from **Finish**. This returns to the
preview you opened, if any. Clipboard history can open over the editor
while you type a label.

Drawing tools stay active so you can add several marks in a row. You can
start a stroke on top of an existing mark. With `C` active, drag a numbered
marker to reposition it or click elsewhere to place the next one. Press
`V` or right-click to return to Select.

| Keys | Action |
| --- | --- |
| `V` | Select a mark. Drag it to move it or use its handles to resize it. With nothing selected, drag an edge or corner to crop or restore pixels from the capture. |
| `A`, `L` | Draw an arrow or line. Repeat `A` to cycle standard, pointed, curved, and double arrows. |
| `F`, `H`, `C` | Draw freehand, highlight, or place a numbered marker. |
| `R`, `E` | Draw a rectangle or ellipse. Repeat the key to toggle fill. |
| `S`, `D` | Spotlight an area or cover it with an opaque redaction. Repeat `S` for another shape. `D` cycles through Solid, Mosaic and Blur. The patterns use generated pixels so the original content stays hidden. |
| `T` | Click to type a label. Enter or Escape finishes the label. Right-click outside the field cancels it. Repeat `T` before placing it to toggle the background. Double-click to edit a label, or clear it to delete it. |
| `K`, `X`, `Ctrl+X` | Crop to a rectangle, cut a strip, or insert a transparent strip. Drag vertically for rows and horizontally for columns. |
| `1`–`8`, `I` | Pick a color or sample one from the image to recolor a selected mark or draw the next one. |
| Arrow keys, `Alt+D`, Delete | Nudge, duplicate, or remove a selected mark. Hold Shift to nudge by ten pixels. |
| `Ctrl+Z`, `Ctrl+Shift+Z`, `Ctrl+Y` | Undo or redo. |
| `Ctrl+P` | Pin the picture on the desktop, or update the pin you opened. |
| `Ctrl+C`, `Ctrl+S`, Enter | Copy, save, or do both. When editing a pin, Enter updates it. Enter on selected text opens the label for editing. |

Hold Shift while drawing to constrain a shape or snap a line to 45°.
Alt draws a shape from its center. The wheel adjusts the tool size or scales
the selected mark. Ctrl+wheel zooms at the pointer, middle-drag pans, and
`0` fits the image. Zoom leaves the exported pixel dimensions alone.
Right-click cancels a drawing and returns to Select. One held arrow key or
one burst of wheel resizing takes one undo step.

**Copy and save** puts identical PNG bytes on the Wayland clipboard and in
`~/Pictures/Screenshots/screenshot-YYYYMMDD-HHMMSS.png` through the
person's launcher service. Same-second captures get numbered suffixes.
If a save fails, the selection stays open for retry or **Copy**. Locking
discards the editor, preview, remembered region and recent captures.
Saved PNGs stay in your Screenshots folder.

### Screenshot preview

The preview sits above the dock on the captured display. It fits the screen
as you resize it or change scale. The app you were using keeps focus.

- **Save** writes the PNG. A separate click on **Open** shows the saved
  file in your default viewer.
- **Copy** puts the full image on the clipboard. **Edit** brings back the
  captured pixels, layers and undo history. Saving another edit leaves the
  first file in place. If the editor cannot open, you can try again
  from the preview.
- **Ask** opens Quote for review. You choose the destination and confirm
  before sharing the image.
- **Pin** keeps a [reference card](#pinned-screenshots) above your windows.
- The preview closes after five seconds of idle time, even for an
  **Unsaved draft**. Point at it to pause the countdown. Moving away
  resumes it. If Save fails, you can try again or copy the draft.

![A saved screenshot with Open, Copy, Edit, Pin and Ask](docs/assets/screenshot-preview.webp)

### Reopen a capture

Press **Shift+Print** or **Super+Shift+E**, or choose **Edit Last Screenshot**
in the launcher. The shell keeps the last five captures in memory with
their editable marks and undo history. Press **Print** and click a thumbnail
on the right to reopen any of them. For the same choices from the
keyboard, press `H`, use the arrows and press Enter. The strip hides during a drag and
collapses to **Recent** with a count when space is tight. Editing an older
capture keeps its place in the strip. Closing a preview leaves the capture
available here until it drops out of the last five or you lock the desktop.
If there is no capture in memory, the shell shows **No recent screenshot**
and leaves files on disk alone.

![Five recent screenshots with keyboard focus on the newest](docs/assets/screenshot-recents.webp)

### Pinned screenshots

Choose **Pin** in the preview or editor, or press **Ctrl+P** in the editor.
A card stays above your windows across workspaces. Pinning leaves your
clipboard and files alone. Click a card to give it keyboard focus. A ring
around the picture shows which card receives the keys. Enter edits it, **Ctrl+C** copies it,
**Ctrl+S** saves it and **Ctrl+Shift+A** opens Quote. Locking hides the
cards. Unlocking puts them back in place.

Drag a picture to move it. Scroll over it to zoom from 25% to 200%.
Double-click to reset to 100%. **Visible cards appear in screenshots.**
Move them aside or close them before taking a picture without them.

Point at a card to show its controls. **Edit** brings back the layers and
undo history. **Update pin**, Enter or Escape applies edits to that same
card. **Cancel** leaves the card as it was. **Copy** and **Save** use the
full-resolution PNG at any zoom. A check takes the place of Save once the
picture is saved. **Ask** opens Quote for review. Click **×**, middle-click
the picture or press Escape with the card focused to close it.

![A focused pin with Edit, Copy, a check for Saved, Ask and Close above the picture](docs/assets/screenshot-pin.webp)

## Screen recording

Press **Super+Print**, or choose **Record Screen** in the launcher. The
[screenshot picker](#screenshots) opens in Record mode with **Region**,
**Window** and **Display**. Drag a region, or press `W` or `D`, then press
Enter or **Record**. `Ctrl+A` records the display at once. **Show pointer**
(`P`) and **Desktop sound** (`S`) start on. **Microphone** (`V`) starts off
every time, and so does **Camera** (`B`), which is there when the machine has
a camera. With more than one, the button beside it or `Shift+B` opens the
choice. The other keys aim as they do for a screenshot, and `?` lists them.

A 3-second countdown follows in a small card (layer
`crowbaros-recording-countdown`). It sits beside the region or window where
there is room, and in the middle of a whole display. Press Enter or click
the card to start at once. Escape, **Cancel**, Super+Print and the lock
each cancel it, and so does opening the launcher or another popover. The
card is gone before the shell asks the recorder to start.

While recording, a red mark in the bar shows the time and **Stop**. It
is a layer of its own (`crowbaros-recording-mark`) over a space the bar
keeps to the right of the clock, because Fulcrum leaves that layer out
of the video. A bar with no room for it has the mark just below. A
recorded display with no bar shows it at the top. Over a fullscreen
window it becomes a small floating mark
(`crowbaros-recording-floating-mark`), on an Agent's workspace too while
you visit it. Neither takes the keyboard, as the bar does not:
Super+Print stops the recording from any window, and the launcher's
command reads **Stop Recording**. For the Agent's it names the thread, which
the recording stays with.

A microphone takes the place of the mark's dot while the microphone hears.
The time opens a menu under the mark (layer `crowbaros-recording-menu`), and
**Super+Shift+Print** opens or closes the same menu with the keyboard in it:
**Stop and save**, **Pause** or **Resume**, **Microphone** and **Discard**. The
arrows, Tab, Home and End move through it, and Enter or Space chooses. While
paused, the mark is outlined with a pause sign and its time stands still. A
lost microphone says so in its row, and choosing it tries again. **Discard**
moves the file to the Trash and says so in the notice above the dock. When
something else ended the recording first, as a lock can, it is saved, and its
card says so and keeps **Delete**.

With **Camera** on you see yourself in a round bubble (layer
`crowbaros-recording-camera`) as soon as the countdown begins and the camera is
ready. The recorder draws the same bubble into the video, at the same place and
size, and Fulcrum leaves the one on the desktop out. You see yourself mirrored,
and the video does not. Drag the bubble to move it, and drag its edge or scroll
over it to resize it. From the keyboard, choose **Move camera** in the menu:
the arrows move it, with Shift further, `+` and `-` resize it, and Enter or
Escape is done. It stays inside the region or window you record, and goes along
with a window that moves.

A camera takes the place of the mark's dot from before the camera is opened
until the recorder says that it is closed, and the mark says **Camera on** in
the countdown. If the count ends before the camera is ready, the card says
**Waiting for the camera** for up to five seconds. `Enter` starts at once. A
pause, the lock, the switch in the menu and the end of the recording each turn
the camera off. A camera that is unplugged takes the bubble along, and **Camera
lost. Try again** in the menu looks for the same one again. If that one is gone,
the next press takes a camera that is there. If the bubble cannot be shown, the
shell turns the camera off and says so. The mark stays over a bubble that is
dragged onto it. On a window that lies across two displays the bubble is on the
one with its middle: when you let go of it, it moves off the edge between them.
While you drag it, move it by keyboard or move the window, the part past the
edge is not shown. The shell holds the camera through a connection to the
recorder, so the recorder closes it if the shell goes.

**Stop** takes a click in at least 24
by 24 pixels, past the pill it is drawn as. In the bar it takes the
whole height of the strip the bar reserves, however low the bar. The
mark says **Starting…** and **Saving…** in words, on a plain ground with
a red edge. While the person's last recording is saved, Super+Print and
**Record Screen** say so in the notice above the dock. Super+Print and **Stop**
also end a recording that is still starting, without a message.

A recording the Agent makes has the same mark, with its thread's title
before the time where the bar has room for it. Its menu says which thread it
is for, and has no pause and no way to turn the microphone on. Super+Print
stops it and says so in the notice above the dock, and starts the person's
own at the next press, also while the Agent's is still saved. One that begins
while the picker or the countdown is up leaves it open. The picker covers the whole display and so the mark, but
not the outline of what is recorded. The mark shows during the countdown, on
the display of the Agent's recording. When the person's own then starts, the
recorder saves the Agent's first and the notice says that it was stopped. If
theirs is refused, the Agent's has its mark back. When the microphone goes
while its row in the menu has the keyboard, **Stop and save** takes it.

The Agent's recording never has the camera, and its menu has no row for one.
**Camera** chosen in the picker while the Agent records shows nothing in the
countdown. It comes on once the person's own recording runs. The Agent cannot
begin a recording while the person sees themselves in a countdown.

The [card that asks](../../lever/README.md#recording) for a recording says
every sound it is to have, also one the thread may record already. A share for
once given there goes to Fulcrum as one for a recording.

The shell follows the recorder service at `/run/crowbar-recorder/surface`,
or the socket `CROWBAR_RECORDER_SOCKET` names, so a recording that
`crowbar record` starts has the same mark. The mark clears when that
connection ends and comes back with the right time when the recorder
answers again. A refused start shows the recorder's reason in the notice
above the dock.

A finished recording has the card a screenshot has, on the display the
recording was started from, wherever a recorded window went since. For a
recording that ran before the shell did, it is the display the window was on
when the shell first saw it. The card shows a frame, the length and the size,
and why the recording ended when you did not stop it.

- **Open** shows the file in your default video app, which is Viewer until
  you choose another. Viewer starts paused. Press Space to play.
- **Copy** puts the file on the clipboard, to paste in Files or a web page.
- **Trim** opens the file in [Viewer](../viewer/README.md#trim-a-video) to cut
  off its start and end.
- **Ask** opens Quote for review with the file's path, its length and up to
  four stills. Nothing reaches the Agent before you confirm.
- **Delete** moves the file to Trash.

The card closes after five idle seconds, counted from when its frame is
read. A recording the lock ended has its card on unlock, and so does one
whose card was up when the desktop locked. The shell cannot read the file,
so the launcher service has Viewer make the stills. When it cannot, the card
keeps a video icon in the frame's place and its actions still work. When the
file is gone the card says **File no longer there**. With no
shell to show a card, or nothing saved, the recorder sends a notification
instead.

The recording gallery shows each of these from fixed records:

```sh
cargo run --release --locked --features gallery -- --record-gallery recording \
  [--theme light] [--text large]
```

Its scenes are `picker`, `picker-window`, `picker-modes`, `countdown`,
`countdown-camera`, `starting`, `recording`, `microphone`, `paused`, `menu`,
`saving`, `floating`, `agent`, `agent-menu`, `picker-cameras`, `camera`,
`camera-menu` and `camera-keys`.

## Clipboard history and characters

On Fulcrum, **Super+V** opens clipboard history and **Super+.** opens
characters and emoji. Type to filter. **×** resets just the search.
Up and Down choose a result, the wheel scrolls the list, and Page Up and
Page Down move by the number of rows that fit. Click a row or press Enter
to copy the full text and return to the earlier app. Paste there when ready.
Escape, the same shortcut or a click outside closes the picker.

When a new copy arrives, the selection follows the chosen text. If that
text leaves history, choose again. During a refresh or after a failed read,
the rows stay visible and unavailable. **Retry** reads history again,
including after an unconfirmed clear.

Tab moves between the search and **Clear history** or **Retry**.
Enter or Space activates the focused button. **Clear history** removes
all entries, including those outside the search results.

History lives in memory and holds at most 50 text items, 8 KiB per item
and 64 KiB total. Consecutive duplicates count once. Oversized, empty
and non-UTF-8 copies are skipped, as are images, file lists, primary
selection and drags. Clearing history, locking and ending the shell session
discard history and any unfinished capture. Clearing history leaves the
current Wayland clipboard alone. Neither picker opens while locked.

![Clipboard history with a selected copy](docs/assets/clipboard-history.webp)

On a short desktop the heading shows the visible range, or the position
of the single item in view. **Clears on lock** stays beside the history
action. With **Clear history** focused, **Enter clears all** reminds you
that the action also covers entries hidden by the search.

![The second of eight copies at 300% scale](docs/assets/clipboard-compact.webp)

The character catalogue includes common emoji, typography, arrows, math
and currencies. Search matches names, categories, keywords and the glyph
itself. Base supplies Noto Color Emoji. Both pickers follow the desktop
palette and use `crowbar_ui::TextInput`. Enter during input method
composition leaves the picker open.

![Searching for emoji](docs/assets/characters.webp)

On a narrow desktop the glyph and name have priority over the category.
The result count and Enter hint sit below the list.

![Rocket in character search at 300% scale](docs/assets/characters-compact.webp)

Fulcrum captures text without blocking the shell's UI or moving focus.
Its shell-only channel never exposes history to the Agent. Contents do not
enter snapshots, logs, or preferences. The shell holds display text only
while the overlay is open.

`cargo test --locked` checks symbol search, selection, focus and recovery.
Fulcrum's tests check bounds, clearing, stalled sources, lock and channel
authority. The full `lab/void/desktop_check.py` exercises Wayland copies, history restore,
character search, focus, toggles, Clear, and lock in Dark and Light, saving
`clipboard-*` and `characters-*` captures alongside its log and results.
