# Void Linux lab

The two graphical checks for CrowbarOS: the compositor check and the desktop
check. Both build [Base](../../base/README.md)'s image with `base/void_base.py
build --lab-account` and boot a fresh copy of it under UEFI in an isolated run
directory. Base builds the only Void root and the only disk image; this lab
keeps the checks and the code that drives a guest.

## Check a desktop change

Pick the quickest route that can show the change:

| To see | Use | What it cannot show |
| --- | --- | --- |
| How the drawer looks in one state | The [drawer gallery](../../apps/shell/README.md), a named scene from fixed records | Anything that needs an answer from Lever |
| How the drawer behaves, step by step | A [live session](#drive-a-live-session), with a scripted or a real harness | Separate accounts, the portal, the lock, the keyring |
| Those, a fixed path through a feature, or evidence for a pull request | The checks below | |

From the repository root, run one check at a time. The
[project gallery](#prepare-a-gallery-host) runs directly on the host.
The desktop and compositor checks drive a disposable guest with QEMU input.
Their [build](../../base/README.md#what-the-host-needs) replaces
`.lab/base/base.raw` with a lab image with a public password.

| Changed behavior | Run | Inspect in the printed run directory |
| --- | --- | --- |
| [Studio Settings appearance](#review-an-appearance-change) | `lab/void/desktop_check.py --only appearance` | Five `appearance-*.png` frames and the saved state checks |
| Launcher handoff to the Agent | `lab/void/desktop_check.py --only launcher-agent` | `launcher-agent-*.png`, local scripted replies, the unsent draft, completed threads and a saved project action |
| [Agent drawer](#review-a-drawer-change) | `lab/void/desktop_check.py --only drawer` | 60 `drawer-*.png` frames, projects, cloning, keyboard focus, drafts, first turns, terminal starts, waiting requests and private input |
| [Project list](#review-the-project-list-in-both-themes) | `lab/void/project_gallery.py` | 60 frames of project navigation, drafts and keyboard focus in both themes |
| [Roles and teams](#review-roles-and-teams) | `lab/void/project_gallery.py --teams` | Choose, change and remove members by keyboard, return to a teammate and keep the draft |
| [Delegated system copies](#review-delegated-system-copies) | `lab/void/project_gallery.py --system-copies` | Placement, selected files, an interrupted application, retained work and the child’s identity |
| [Delegates](#review-delegated-work) | `lab/void/project_gallery.py --delegates` | Failures, evidence, the access each delegate has and keyboard selection in both themes |
| [Subagents](#review-subagents) | `lab/void/project_gallery.py --subagent-controls` | Workflow readers, Stop, messages and unavailable controls with the keyboard in both themes |
| [Open delegate](#review-an-open-delegate) | `lab/void/project_gallery.py --open-delegate` | Overlapping edits from each child, Stop, fixed access and keyboard mode choices in both themes |
| [Paired assignments](#review-paired-assignments) | `lab/void/project_gallery.py --paired-tasks` | Two machines with the same name, a partial result, a pending decision, Stop and the assigned thread |
| [Generated images](#review-generated-images) | `lab/void/project_gallery.py --generated-images` | 24 frames of inline previews, keyboard focus and a missing original in both themes |
| [Images the Agent looked at](#review-the-images-the-agent-looked-at) | `lab/void/project_gallery.py --viewed-images` | 84 frames of thumbnail rows, the full-size view, keyboard focus, a missing larger picture and a subagent in both themes |
| [Quote from the full-size view](#review-quote-in-the-full-size-view) | `lab/void/project_gallery.py --quoted-images` | 42 frames of the Quote button, the staged picture, a full message, the reasons Quote is off and a subagent's picture in both themes |
| [Videos in a reply](#review-videos-in-a-reply) | `lab/void/project_gallery.py --videos` | 36 frames of recordings with and without a still, a long name, keyboard focus and a failed opening in both themes |
| [Draft recovery](#review-draft-recovery) | `lab/void/desktop_check.py --only drafts` | Ten `drawer-drafts-*.png` frames, staged material, first keystrokes, restarts and interrupted sends |
| [Assignment recovery](#review-assignment-recovery) | `lab/void/desktop_check.py --only assignment-recovery` | Ten `drawer-recovery-*.png` frames, a visit from another project's draft, one assignment, the rest of its group, a repeat warning, Stop group and restart |
| [Projects on the desktop](#review-projects-on-the-desktop) | `lab/void/desktop_check.py --only project-desktop` | 51 `projects-*.png` frames, project conversations and goals in both clients, quote destinations, window actions and a refused share |
| [Machine Activity](#review-machine-activity) | `lab/void/desktop_check.py --only machine-activity` | Nine `drawer-activity-*.png` frames, project limits, process owners, an overdue assignment, reconnect and Stop for a thread and a saved action |
| [Project capacity](#review-project-capacity) | `lab/void/desktop_check.py --only project-capacity` | Six `drawer-capacity-*.png` frames, two goals sharing one place with another parent, Stop, correction and terminal status |
| [A goal on a paired machine](#review-a-linked-goal) | `lab/void/desktop_check.py --only linked-goals` | Seven `drawer-linked-goal-*.png` frames, remote check, receipt, retry, unconfirmed Stop and reconnect |
| [Paired threads](#review-paired-threads) | `lab/void/desktop_check.py --only paired-threads` | Seven `drawer-paired-*.png` frames covering read, review, move, offline rows and return focus |
| [Linked projects on paired machines](#review-linked-projects) | `lab/void/desktop_check.py --only linked-projects` | Nine `drawer-linked-*.png` frames, working and finished turns, search, incomplete results and the original draft |
| [Independent threads by project name](#review-a-project-launch) | `lab/void/desktop_check.py --only project-launch` | Six `drawer-launch-*.png` frames, destination choices, the new thread link and Back |
| [Project preferences](#review-project-preferences) | `lab/void/desktop_check.py --only project-preferences` | 16 frames of the drawer and Lever Settings, starting choices, CPU and memory overrides, reset, refusal and retry |
| [Stop a task group](#review-stopping-a-task-group) | `lab/void/desktop_check.py --only group-stop` | Nine `drawer-group-*.png` frames, Pause, Resume, sibling groups, a restart and an independent thread |
| [Delegates in copies](#review-delegates-in-copies) | `lab/void/desktop_check.py --only delegate-copies` | The `drawer-copies-*.png` frames cover keyboard selection, cancellation, the applied result, a combined check, recovery, removal, a refused copy and Stop |
| [Visiting an assigned child](#visit-a-childs-workspace) | `lab/void/desktop_check.py --only task-workspace` | Six `drawer-workspace-*.png` frames, two live previews, a workspace visit, a return and **Bring here** |
| [Comparing versions](#compare-versions) | `lab/void/desktop_check.py --only alternatives` | Twenty-four `drawer-alternatives-*.png` frames, three visits, a revision, restart, correction, a choice of two and a check in the project |
| [Task messages](#review-task-messages) | `lab/void/desktop_check.py --only task-messages` | Four `drawer-messages-*.png` frames, a group discussion, a decision in the child and Back to the parent |
| [Ask in Side](#review-side) | `lab/void/desktop_check.py --only side` | 13 `drawer-side-*.png` frames, quoted text, parent and Side, Stop, promotion, search, a refused start and a shared copy |
| [Project organization](#review-project-organization) | `lab/void/desktop_check.py --only project-organization` | 12 `organize-*.png` frames, project menus, ordering, search, paging, restart and a request elsewhere |
| [Windows of an archived thread](#review-the-windows-of-an-archived-thread) | `lab/void/desktop_check.py --only archive-windows` | 14 `archive-windows-*.png` frames, Editor’s own prompt, Keep thread, End anyway, Undo, a terminal, Delete and the file on disk |
| [Project archives](#review-project-archives) | `lab/void/desktop_check.py --only project-archive` | Ten `archive-*.png` frames, Finish, Undo, Cancel, a request, a wait, a schedule and restore |
| [Project search](#review-project-search) | `lab/void/desktop_check.py --only project-search` | Ten `search-*.png` frames, both scopes, an older reply, reconnect, Back and drafts across project moves |
| [Fork and Branch from here](#review-a-fork) | `lab/void/desktop_check.py --only forks` | Ten `drawer-forks-*.png` frames, a live source, two pinned histories, a separate copy and both links after restart |
| [Thread links in answers](#review-a-thread-link) | `lab/void/desktop_check.py --only thread-links` | Four `drawer-links-*.png` frames, the current title, keyboard focus, both jumps and deletion |
| [File links in answers](#review-a-file-link) | `lab/void/desktop_check.py --only file-links` | Eight `drawer-file-links-*.png` frames, the keyboard menu, Editor, Files and a missing path |
| [Undo selected changes](#undo-selected-changes) | `lab/void/desktop_check.py --only selective-undo` | Seven `drawer-undo-*.png` frames, scope, cancellation, stale conflict, result and recovery |
| [Files changed during a turn](#review-changes-during-a-turn) | `lab/void/desktop_check.py --only turn-changes` | Nine `drawer-changes-*.png` frames, conversation, files, empty turn, text diff, saved draft, restart, long lines, scrolling and keyboard focus |
| [Project moves and folder recovery](#review-project-moves-and-folder-recovery) | `lab/void/desktop_check.py --only project-moves` | Nine `drawer-moves-*.png` frames, selected text, Undo, a lost reply and folder identity checks |
| [Project history](#review-project-history) | `lab/void/desktop_check.py --only project-history` | Four `drawer-*.png` frames, scoped tool results and a selected passage |
| [Window placement](#review-window-placement) | `lab/void/desktop_check.py --only windows` | Guide position and size, stacking, launcher, snapped capture, per-app rules, 300% scale, restarts, reboot and a second display |
| [Editor](#review-an-editor-change) | `lab/void/desktop_check.py --only editor` | Seven `editor-*.png` frames, saved file and reopened buffer checks |
| [Screenshot](#review-a-screenshot-change) | `lab/void/desktop_check.py --only screenshot` | `screenshot-*.png` in Dark and Light, region and window bounds, redaction after redo, clipboard and saved PNG agreement, focus after cancel |
| [Recording](#review-a-recording-change) | `lab/void/desktop_check.py --only recording` | `recording-*.png` in Dark and Light, frames read back from the saved files, each way a recording ends, playback in Viewer and Chromium |
| [Viewer](#review-a-viewer-change) | `lab/void/desktop_check.py --only viewer` | Picture controls, Theme Studio, visual Quote, PDF reading and signing, playback, frame capture and Lightbox comparisons |
| [Large originals](#review-large-originals) | `lab/void/desktop_check.py --only viewer-originals` | Native detail, memory use, switching, seeking and consent for a large selection |
| [Viewer actions](#review-viewer-actions) | `lab/void/desktop_check.py --only viewer-actions` | Headless reads, highlighted PDF citations, paused video, a quiet comparison offer and a decision returned to its thread |
| [Checking visible work](#check-visible-work) | `lab/void/desktop_check.py --only visual-work` | Eight `visual-work-*.png` frames, including the original, a defective edit and its correction in the thread's window |
| [Notifications at high scale](#notifications) | `lab/void/desktop_check.py --only notifications --profile compact --case dark-300` | `notifications.mp4`, card bounds in `measurements.json` |
| Date & Time | `lab/void/desktop_check.py --only date-time` | `date-time-*.png`, dark and light: the launcher's **Time Zone**, the picker, a search, and the bar before and after a change; that the person's change needs no ask, a thread's waits, that a network in another zone brings one card whose **Switch** changes the zone, and chrony starts again after a resume in `results.json`. A stand-in answers the lookup, so nothing leaves the guest |
| Text size | `lab/void/desktop_check.py --only text-size` | `text-size-*.png` at 20 and 11 px: the bar, Quick Settings, the launcher's sizes, the Agent drawer and Studio Settings; a running GTK 4 app, Chromium and a GTK 3 window at 13 and 20 px; a new terminal's font, the portal's and GSettings' factor and the display scale in `results.json` |
| Time format | `lab/void/desktop_check.py --only time-format` | `time-format-*.png`: the bar and the lock screen in 12-hour and 24-hour, on the full display and at 640 × 400 with the timer running |
| Command Launcher | `lab/void/desktop_check.py --only launcher` | `launcher-entries-*.png`, Applications with an app installed and removed while it is open, Home, search, math, Settings, window actions, shell tools, power confirmation, display scale and text size |
| App color scheme and file picker | `lab/void/desktop_check.py --only portal` | `portal-*.png`, app colors after Save and returned path |
| [Software](../../apps/software/README.md), and playback from Files | `lab/void/desktop_check.py --only default-apps` | `software-*.png`, `files-audio.png`, `files-video.png`, payload and Viewer positions in `results.json` |
| [App launch performance](#measure-launch-performance) | `lab/void/launch_timing.py --only editor,viewer` | First frame for each launch, median and range in `launch-timing.json` |
| [Shell launcher opening](#measure-launch-performance) | `lab/void/launch_timing.py --only launcher` | Idle and stalled service timings in `launch-timing.json` |
| [Typing, clicks and scrolling](#measure-interaction-performance) | `lab/void/interaction_timing.py` | Editor captures and input, sample and movement times in `interaction-timing.json` |
| [Drawer requests and recovery, Editor plain text, Viewer panning and wallpaper, other Settings pages and reboot](#the-desktop-check) | `lab/void/desktop_check.py` | Scenario captures and checks in `desktop.log` and `results.json` |
| [Fulcrum input, displays and window trees](#the-compositor-check) | `lab/void/compositor_check.py` | Compositor evidence log and screen crops |

Headless tests can check a control while leaving shell focus, window
placement and the displayed frame untested. The full desktop run reaches
many of these paths late, so an unrelated failure can leave no capture.
The full check visits every Settings page before trying Light. The focused
Appearance check opens the gallery directly. A new interaction outside
the scripted path still needs a step in the relevant [scenario](scenarios/)
and a capture of its result.

### Drive a live session

`live_session.py` runs the real drawer, Lever, Lever Settings, launcher and
Fulcrum on a private display, with no guest. You take one step at a time and
see the result.

```sh
lab/void/live_session.py up
lab/void/live_session.py do new 'send "Please look at the folder"' 'wait idle' look
lab/void/live_session.py reload
lab/void/live_session.py down
```

`look` says what is in front and captures it. For the drawer it prints the
thread, its last turn, anything the turn says beside its answer, and the ID of
every control. For an app it prints each control's role, name, value and state.
Open the picture: the text says what the program holds, and only the picture
shows how it looks. When the drawer is closed, or is a window beside others, it
is of the whole display. `press` takes an ID of the drawer's or a name of the
app's, as in `press "Add harness"`. Where several share a name, the plain one is
an open question's button, or else the first that takes a press, and
`press "Remove#2"` is the next. A press that would miss is refused with the
reason: past the edge of the display, level with the bar or the dock, or under
something else. That goes for the whole drawer while a menu is open that takes
every press: close it with `key escape`. A control scrolled out of its window is not listed: `scroll`,
then `look`. An open menu or picker in the drawer lists its items too, as in
`press picker-mode:plan`. `reload` builds, restarts what changed and shows the
same thread again. `--help` lists every step.

| To try | Steps |
| --- | --- |
| A permission request, after `up --mode ask-first` | `do new 'send "ask me"' 'wait request' look` |
| A failed turn | `do new 'send "please fail"' 'wait idle' look` |
| Stop, after `up --held turn` | `do new 'send "hold"' 'wait text "Before the hold"' 'press stop' 'wait idle' look` |
| The list of threads and back | `do 'press threads' look 'press list-back'` |
| The drawer as a window and back | `do 'press pop-out' look 'press dock' look` |
| Light, and larger text | `do 'theme nullkeel-light' look 'text-size 20' look` |
| A wider drawer, on the usual display | `do new 'drag 854 400 500 400' look` |
| Lever Settings | `do 'key super+l' 'press list-settings' 'wait control "Add harness"' look 'press Models' look` |
| Further down a page of it | `do 'scroll 640 500 5' look` |
| A field in it | `do 'press "Display name"' 'key ctrl+a' 'type "Mine"' 'press Save' 'wait gone "Unsaved fields"'` |

`send` types a message, presses Enter and says whether it started a turn,
joined one or waits behind one. `wait idle` then waits for the last turn to end
and says how it did. For a command, `type` it, `look` at the list and use
`key`. `do` reads all its steps before it takes the first. Each step has a time
limit, which `--limit` changes, also inside a step of `do`, as in
`'wait idle --limit 90'`. One that runs out prints and captures what the drawer
shows. Interrupting the command cancels its step.

Several sessions can run at once: name each with `--session`. One ends after
two hours without a step. Captures, logs and Lever's state stay in
`.lab/live/<session>/`, and starting again under the same name moves them
aside.

The scripted harness follows [`live_script.json`](live_script.json). A message
with `ask`, `fail`, `crash`, `quick`, `long`, `hold` or `remind` in it gets
that kind of turn, and any other gets a short answer. `up --held models` holds
the list of Models, and `--held turn` holds the `hold` turn, until
`release models` or `release turn`. Give `--script` a file of your own for
anything else. It stands in for OpenCode, so the Model picker shows OpenCode's
settings, and its modes are `ask-first`, `plan` and `full-access`.

`motion 2 send "A long one"` takes a step and watches the drawer until two
seconds after it. It says when the drawer changed and how far content moved,
counts the times it came straight back, and puts up to eight frames side by
side in one picture. Use it for text that jumps, which a still cannot show.

#### Compare before and after

Save steps in a file, one a line, and play them. The first line can be `up`
with its options. [`live_drawer.txt`](live_drawer.txt) takes the drawer through
15 of its main states in about 15 seconds, and
[`live_settings.txt`](live_settings.txt) goes through Lever Settings.

```sh
lab/void/live_session.py play lab/void/live_drawer.txt --session before
# make the change
lab/void/live_session.py play lab/void/live_drawer.txt --session after
lab/void/live_session.py compare before after
```

`compare` pairs pictures by the name `look` gave them, says where each differs,
puts the pairs that do side by side with the difference outlined, and exits 1
if any do. A scripted session has a clock of its own that starts at 9:41 on 5
January 2026, in UTC, so times of day do not differ. `play` stops at the first
step that fails. `wait` fails when what it names does not come, and `run` when
its command does, so a file of steps is also a check. Two plays of one build
should give the same pictures: play a new file twice before you trust it, and
end on states that stand still. `compare` leaves the sheets of `motion` out,
since their frames never fall at the same moments. A permission card takes no
keys for a moment after it appears, so `look` before you answer it with one.

`clock 1h` moves that clock ahead, for ages in the list, long turns and
reminders, as in
`do new 'send "remind me"' 'wait idle' 'clock 31m' 'wait text "The bread is ready"'`
without `--mode ask-first`. It moves the time of day only: a program that
sleeps for an hour still sleeps, and files keep their real dates. `logs` prints
what each program logged since the last time.

#### Real harnesses

Many faults show only with a real harness and Model:

```sh
lab/void/live_session.py accounts
lab/void/live_session.py up --harness claude --harness codex
```

These turns spend the quota of the person signed in. Use them when that person
asked for it or the change touches a harness, and keep messages few and short.
New threads start with a low-cost Model. `--model` and `--effort` choose
another.

| Harness | How it signs in |
| --- | --- |
| `claude`, `codex`, `antigravity` | A login of the lab's own, if the person made one with `live_session.py sign-in <harness>`. It stays in `~/.local/state/crowbaros-lab/accounts/`, and one session at a time can use it. |
| `claude`, `codex` | Otherwise the gateway and key in the person's own CLI settings, if there is one. The key is handed over in memory, and hooks, servers and instructions in those settings stay behind. |
| `opencode` | Free hosted Models, with no account |

A session never uses the login that the person's own CLI refreshes, since using
it in two places can end it in both.

Everything runs in a bubblewrap sandbox with a home folder of its own and a
sample project, `~/Projects/Reading`. The person's files, environment, session
bus and keyring are out of reach. A scripted session has no network. A real
harness has the host's, which reaches services on its loopback address too, and
what it runs can read the key or login it was given. Keep raw captures and
transcripts out of Git.

What a harness runs shares one user with the session's drawer and display, so
it could answer its own permission requests. A session shows how a request
looks and works, and proves nothing about who may answer it. The folder it
worked in is as trustworthy as the Model: a Git repository there can name
programs for Git to run. Look at it with `run`, as in
`run 'git -C Projects/Reading diff'`, which stays in the sandbox, and not with
Git outside.

#### Watch it

`up --window` shows the session in a window on the display `WAYLAND_DISPLAY`
names, where a person can watch or take over. Only the sandbox that draws the
window reaches that display, never the one the harness runs in.

#### What it cannot show

One user runs every program, so checks between accounts are not exercised, and
the launcher starts through a small library, `live_launcher.c`, that lets it go
without root. No session or accessibility bus runs, so the portal, media
controls and apps that need a bus do not work. Lever Settings is the one app
installed. The drawer keeps its text at 13 px on a display under 560 px tall,
as designed. `up --size 900x700` gives another display. Software draws it, so
use the [timing checks](#measure-interaction-performance) for any claim about
speed. The host needs `bwrap`, `sway`, `grim`, `xkbcli` and `cc`.

### Measure launch performance

Run the first two commands on the baseline and the third on the revision
under review. Use the same quiet host and app order. Each run builds a
fresh guest and measures six launches per app. Substitute a single app
such as `studio-settings` for a narrower check. See `--help` for all names.

```sh
lab/void/launch_timing.py --only editor,viewer --output .lab/before.json
lab/void/launch_timing.py --only editor,viewer --output .lab/baseline2.json
lab/void/launch_timing.py --only editor,viewer --output .lab/after.json
lab/void/launch_timing.py compare .lab/before.json .lab/after.json --repeat .lab/baseline2.json
```

The app timer starts at the shell's launch signal and stops when Fulcrum
shows the first frame. The app may still be loading content. Use the
focused desktop check to inspect that content. For the shell launcher
itself, use `--only launcher` on all three runs. This measures the open request
to the displayed layer's log timestamp, idle and with a stalled connection.

Compare works offline. The optional `--repeat` takes a second fresh,
clean run of the baseline revision and shows how much its median varied
for each app and mode. Treat shifts within that spread as inconclusive.
Add `--json` for structured results. Positive
median changes mean slower. Report both revisions, mode, sample count,
first sample, median, range and change in ms and percent. The first sample
counts toward the median. Check individual samples and Fulcrum lines in
the raw reports if the spread is large. Repeat noisy runs before claiming
a speedup. Keep raw logs local.

Each run warns if this host is busy just before timing starts. Add
`--wait-quiet 60` to wait up to 60 seconds for a quiet host. The run goes
on after that either way. The report's `host_pressure` holds the percent
of the timed window in which work stalled on CPU, memory and I/O, and the
worst sample of about a second. More than 10% CPU, 1% memory or 10% I/O over the
whole window is busy. Compare marks the result as noisy and names the side
when one is busy, unknown or has no record. The flag drops no samples and
changes no figures. Repeat a noisy pair on a quiet host. With `--ssh` the
state is unknown, because the pressure of the other machine is not read.

For a breakdown, `--apps editor --skip-launcher-open` runs the launcher
service, direct launch and cold launch with the guest page cache dropped.
Compare each mode separately. Direct launch uses guest timestamps.
Use clean builds for evidence. Comparison rejects `--no-build` reports
and labels older reports without build information as unverified.

### Measure interaction performance

Run on the baseline, repeat it to estimate noise, then make one change
and run on the candidate. Use the same quiet host, one guest at a time.

```sh
lab/void/interaction_timing.py --output .lab/before.json
lab/void/interaction_timing.py --output .lab/baseline2.json
lab/void/interaction_timing.py --output .lab/after.json
lab/void/interaction_timing.py compare .lab/before.json .lab/after.json --repeat .lab/baseline2.json
```

The [scenario](scenarios/interactions.py) opens an 800-item Markdown list
in Editor on the default 1280 × 960 Dark desktop. It runs eight trials
of each action. Use the same `--runs` (1–10) on both sides.

| Input | Measure | Cross-check |
| --- | --- | --- |
| Type `m` | Key to visible glyph | The clipboard must match the entire edited file. |
| Click Preview | Click to rendered heading | Edit restores the source between trials. |
| Scroll down 36 steps at a target of 60 per second | First motion, p95 gap between visible changes, gaps over 50 ms per burst | Check visible updates per burst, actual wheel intervals and numbered rows traversed. |

Inspect `interaction-01-source.png` through `interaction-04-scrolled.png`
in the printed run directory. Each trial in `trace` records milliseconds
from input on one host clock. The last poll for a key or click saw the
expected pixels. Scroll trials include actual sends, polls and changes.
The check rejects a burst if the visible rows move between the last
sample and the clipboard check of the final row.
Sampling QEMU's display adds overhead and can miss intermediate frames.
Physical display latency is outside this measurement.

Add `--json` to `compare` for median, p95 and maximum deltas. Lower times
are better. Check that update counts hold up and input pacing is similar.
Comparison rejects reused images, mismatched workloads and scroll positions
more than one row apart. The optional `--repeat` shows the absolute
difference between two clean runs of the baseline revision for each
statistic. Treat timing shifts within either the sampling p95 or the
observed baseline spread as inconclusive. With eight samples the nearest-rank
p95 is the worst sample. The first Preview appears separately and still
counts toward the median and p95. Repeat promising results on clean builds and
report both revisions, the spread and any regressions.

`--wait-quiet SECONDS` and the noisy flag work as they do for
[launches](#measure-launch-performance). The timed window starts once the
desktop is unlocked and covers every trial. A quiet flag does not replace
the repeated baseline or the pacing checks above.

### Review an Appearance change

```sh
lab/void/desktop_check.py --only appearance
```

Open the five PNGs in order under the printed `.lab/void-desktop-checks/<run>/`.
The [check](desktop_check.py) compares guest programs with the build.
The [scenario](scenarios/apps.py) waits for fresh app events and two
settled frames with the expected gallery and bar colors, checks
keyboard focus and reads the saved
appearance through `crowbar`. Inspect the words and layout yourself.

| Input after unlock | Frames | What to look for |
| --- | --- | --- |
| Super+Shift+A | 01 | Nullkeel Dark is active. The gallery and thumbnails have loaded. |
| Ctrl+F, Enter, Right, Enter | 02 | Right moves the focus and changes nothing. Enter applies Light: the whole window, the bar and the wallpaper change, the card has the check mark and **Undo** appears beside the tabs. |
| Right, Enter | 03 | Nullkeel Black fills the window and bar. |
| Ctrl+Z | 04 | One Undo returns the desktop, theme and wallpaper to Light. The focus stays on the Black card. |
| Ctrl+Q, Super+Shift+A | 05 | The window closes without a question. The reopened one shows Light. |

For a defect, compare the same numbered frames before and after. Give the
input, expected and observed result, revision and base on main, and relevant
`results.json` checks. Keep raw logs and `run.json` local. On failure, inspect
the last frame, `final-or-failure.png` and `desktop.log`. If a build or boot
failed, report where it stopped and which states remain unseen.
Use `--no-build` only to iterate on the driver. It cannot show a source edit.
These captures cover the default 1280 × 960 guest. Use a recording for
motion, timing data for speed and the full check for reboot persistence.

For a manual file drop check, put Files beside Theme Studio. Start a
blank theme with Ctrl+N, type a name and drag a picture from Files
without moving the pointer inside Theme Studio first. The picture should
appear beside the name you typed. Press Tab and check that keyboard
focus is visible. Close the window and discard the theme.

### Review window placement

Run `lab/void/desktop_check.py --only windows`. Read the numbered
`windows-*.png` captures in order. The check compares the outer frames from
`crowbar windows list --json` with the rule in Fulcrum and the saved file.

| Frames | What to look for |
| --- | --- |
| 01–05 | Open Windows and drag the guide by its titlebar. Resizing the lower right changes the readout. Enter saves the same numbers, Escape returns to the guide button and Space toggles the size switch. |
| 06–09 | Files opens one 32-pixel step past Editor. Super+Space targets Files. Tab on the Editor result offers the app override. Minimizing Editor lets Terminal reuse its position. |
| 10–12 | Snap Terminal left and choose it in the open-window picker. The summary reads 50% × 100%. Reset leaves the Editor override and the opt-out switch takes focus. |
| 13–16 | At 300% check the default, guide, picker and app controls for readable labels, visible focus and separation from the footer. |
| 17–18 | After restarting the shell, restarting Fulcrum and rebooting, Editor uses the same fractions on a second display at 100% and 125%. |

### Review paired threads

Run `lab/void/desktop_check.py --only paired-threads` with a fresh
disposable guest. The two scripted Lever processes talk over loopback.
The check refuses a guest with an existing fleet identity. Open
`drawer-paired-*.png` in order.

| Frames | What to check |
| --- | --- |
| 01–02 | Alt+T opens the list. Connecting shows the other owner and local threads, including No project. |
| 03 | Read shows the other machine and a read-only conversation. |
| 04–05 | Review names the owner and destination. Cancel leaves the thread here. Confirming a fresh review returns a different local ID on the destination. |
| 06–07 | With the route closed, the saved row says Offline. Escape returns focus to the original draft and typing continues there. |

### Review linked projects

Run `lab/void/desktop_check.py --only linked-projects` in a fresh disposable
guest. Both Lever processes use scripted harnesses and talk over loopback.
The check refuses a guest that already has a fleet identity. No repository
is fetched. Inspect `drawer-linked-*.png` in order.

| Input | Frames | What to check |
| --- | --- | --- |
| Type in the local thread, press Ctrl+Shift+P and Alt+M, choose Writer and enter its address | 01–02 | Both folders and the Git suggestion appear for review. The machine list keeps the destinations distinct. |
| Open Writer, type in New thread and press Ctrl+Enter | 03–04 | The folder, harness and access belong to Writer. While the turn works, Stop is available and a message explains why the text waits. Refresh shows the finished turn. The local draft stays in place. |
| Reply with the pointer, return to search and press Enter | 05–06 | The second turn belongs to the same thread. The match names Writer. |
| Close the route, search again, unlink and return | 07–08 | Results are incomplete. The local thread and its draft remain, with no new local work. |

### Review a linked goal

Run `lab/void/desktop_check.py --only linked-goals` in a fresh disposable
guest. It uses the same two scripted services and refuses an existing
fleet identity. The test command is a scripted event. No test suite runs
in the guest. Inspect `drawer-linked-goal-*.png` in order.

| Input | Frames | What to check |
| --- | --- | --- |
| Open goals with Ctrl+Shift+G, press L, choose Writer and enter the offered address | 01 | The folder, thread, available places and exact read-only choices appear before sending. |
| Choose a harness, type the brief and press Ctrl+Enter. Reconnect to read the answer | 02–03 | The draft and brief are separate. Only Writer has a test command for this task. |
| Close the route before sending a second task, then press Esc | 04 | The task in the conversation offers a receipt check and warns that retrying may start work. The draft is intact. |
| Reopen goals, reconnect and press Enter | 05 | Check assignment asks for a receipt. Writer has only the first task. Retry contact warns that it can start the saved task. |
| Retry contact, close the route again, press S and follow up Stop | 06 | Writer has one waiting task. Its Stop is unconfirmed. The goal is stopped here. |
| Offer the same thread again, follow up Stop and return | 07 | The earlier answer remains. The waiting task stopped on Writer. The local draft is intact. |

The check reads terminal status at the result, while disconnected and
after confirmation. It checks both task IDs and the original goal.

### Review a project launch

Run `lab/void/desktop_check.py --only project-launch` with the disposable
account and scripted Model. Inspect `drawer-launch-*.png` in order.

| Input | Frame | What to check |
| --- | --- | --- |
| Enter `/launch Check the ending`, search for Books and press Enter | 01 | Two projects with distinct folders stay open for a choice. |
| Pick the second folder and type in the source | 02 | The link fits above the message box. Focus and the draft stay in the source. |
| Open the link and go Back | 03, 04 | The chosen folder has the message. Back restores the draft. |
| Start another thread, search for Garden and press Enter | 05, 06 | A single keyboard choice starts independent work. The source stays in front. |

With the drawer closed, the terminal tries the ambiguous name and launches
in Garden twice with one key. Check for one new thread, the same link on
both attempts, and focus in the same terminal.

### Time a message after a network change

Run [network_timing.py](network_timing.py) with a built Lever and the native
Claude Code and Codex executables. It needs Linux with unprivileged user
and network namespaces, Python 3.12 or later, bubblewrap, util-linux and
iproute2. It opens no guest and needs no account.

```sh
lab/void/network_timing.py --lever target/debug/crowbar-lever \
    --claude "$CROWBAR_CLAUDE" --codex "$CROWBAR_CODEX" --runs 3
```

Each trial runs Lever with an empty home and a scripted Model across two
private links. Only the disposable namespaces get new addresses or routes.
The default is IPv4. Add `--ipv6` to repeat the check over IPv6.
The check times each send on Lever's person socket through the end of its
answer. Compare `elapsed_ms` after two idle seconds with `startup_ms` for
the first send. A timeout fails the check. Set `--limit 150` to observe a
long stall or `--case route` to try just the loss of the old route.

Claude Code and Codex over WebSocket should keep their connection while
idle and when a changed default route still carries it. Codex should also
keep it when only its spare WebSocket loses its route. Removing the old
address or blocking its route should start one replacement harness.
Codex over HTTP opens a fresh connection itself. The check counts each
question at the Model, looks for the first answer on a new connection
and reads both exchanges back from Lever.

Use `--case split` and `--case split-source` to remove the address and
replace the default route with a route to the Model. Linux has no route
to the old address in the first case. In the second it prefers a different
source for that address than for the Model. With `--ipv6`, both cases
check that Linux can still route a packet from the old address.
The `policy` control leaves the old address assigned and hides it from a
local route lookup. Packets from the Model can still reach it. Both
clients should keep the connection.

For `--case child-route` and `--case child-survives`, a parent gives both
questions to the same ordinary child. The times cover each assignment
through the child's saved answer. Only loss of the route should start a
second harness for that child.

Four Codex checks give the first thread process a second TCP socket.
The launcher passes a copy to the check before it runs Codex. For an
open peer the check closes its copy and verifies that Codex still holds
the connection.

- `peers` cuts the routes to both peers. `closed` closes the extra peer
  before cutting the route to the Model. Both should restart the harness.
- `mixed` keeps a route to the second peer. `joined` connects the idle
  socket to that peer over the new link just before the next send. Both
  should keep the harness until the Model's route returns.

Two controls keep work running in the isolated home. `--case command`
starts a background command in each program and `--case scheduled`
asks Claude Code for a session job. The check cuts the route before the
second send and restores it 750 ms after Lever accepts the send. These
answers include the outage. Check that each keeps the original harness,
connection and job or command. One more control, `--case offline`, leaves
no route for a new connection either. Both programs should keep their
original connection until its route returns.

See the [first measurements](../../docs/development/lever-network-changes-2026-12-29.md)
and the [follow-up for split routes, multiple peers and child assignments](../../docs/development/lever-idle-connections-2026-12-29.md).

### Review a drawer change

```sh
lab/void/desktop_check.py --only drawer
```

The [scenario](scenarios/drawer.py) opens a terminal with Super+Enter
and gives it a purple background to distinguish it from the drawer.
Before setting up a Model it opens a repository and ordinary folders,
reopens one through a symbolic link, clones a local repository and
restarts Lever. A named pipe holds a test repository open for cancellation.
The scenario waits for Git to read that repository before clicking
Cancel clone. As the person, it checks that the staging folder and the
completed `~/Projects/Reading` checkout belong to that account with mode
`0700`. It then configures OpenCode in the guest to use a local scripted
Model. Only the source repository offers a second Model, Spare One.
Lever, OpenCode and the terminal client run for real. No sign-in is needed.
Open `drawer-*.png` in order in the printed run directory.

| Input | Frames | What to look for |
| --- | --- | --- |
| Super+L, Ctrl+P | 01 → 01a | The first summon offers Add project alongside the Lever Settings card. Open folder, Create folder and Clone a Git repository are separate choices. |
| Enter, type the repository subfolder, Enter | 01b | The picker offers the CrowbarOS repository above the parent folder. Enter visits the repository and Ctrl+Enter opens it. |
| Open Manuscript, then Add folder and choose Drawings | 01c → 01d | The current folder is clear before confirmation. Check the primary and additional paths. |
| Reopen through an alias, open the other Manuscript, then choose Create folder | 01e → 01f | The destination is visible before Enter. Check the two Manuscript paths and the single entry for the original folder. |
| Clone a Git repository, review, Escape, review again, Ctrl+Enter, Cancel clone | 01f1 | A status confirms cancellation above the editable remote, parent folder and name. |
| Try an occupied destination, then a missing source | 01f2 → 01f3 | The existing folder is explained before Git starts. The failed clone has its own error. Both attempts leave the fields ready to edit. |
| Correct the remote, Enter, Clone and open | 01f4 → 01f5 | The review shows the local CrowbarOS remote and full destination. The Reading project shows that destination as its primary folder. |
| Restart Lever, Ctrl+P, click the original Manuscript | 01g | Both folders are still present. No thread or Model has started. |
| Close the picker, then the lab refreshes the Model list | 02 | The message box has the keyboard. Check the Model, mode and Send control. |
| Type `please`, Shift+Enter, `show-markdown` | 03 | Both lines fit above the controls. Nothing has been sent. |
| Super+L twice | 04 → 05 | The terminal gets the keyboard back. Both lines return with the drawer. |
| Enter | 06 | One message and one answer. Check the heading, link, nested list, code block, quote and final line. |
| Ctrl+N, Ctrl+L, click the thread, click Close | 07 → 09 | From an empty composer, the list shows the saved thread. Its answer matches 06. Focus returns to the terminal without sending again. |
| Super+L, Ctrl+L, click **+** beside Reading | 10 → 10a | The folded heading keeps its button. The empty draft points at the cloned checkout. No message has gone to that project. |
| Ctrl+L, click **+** beside CrowbarOS | 11 | Type `/model spare`, press Enter, choose High effort and type the first message. Check the destination and choices. |
| Ctrl+Shift+P, search by path, Enter, try to send. Choose the other Manuscript before its folder disappears and try again | 12 → 13 | One Manuscript lacks Spare One. The other leaves the project list while its folder is missing. Each refusal explains the problem and keeps the message. |
| Recover folder, Escape, Recover folder, restore the folder, confirm recovery, Enter | 13a → 13c | The review names the missing folder. Escape returns to the warning. Recovery keeps the draft unsent at the original destination. The unavailable Model warning can appear before Enter and stay in view. |
| Choose CrowbarOS again and send | 14 | The original turn is working. Its first request uses Spare One at High effort. |
| Ctrl+L, Down to **1 working**, Enter. Return to the list, Down to **+**, Enter, then repeat by pointer twice | 15 | The count opens the original thread. Three more threads finish while the first still works. Each runs `pwd` as its first task. The folded heading shows activity and Stop all stays visible. |
| Click the arrow beside CrowbarOS and the original row's chevron | 15a | Four rows appear. Check the project path and the original thread's full title, state, Model and effort. The details show a folder when it differs from the project path. Stop and details are separate controls. |
| Open the original and let it finish | 16 | Its one answer gives the repository path. Check the message and the absence of Stop. |
| Ctrl+L, New thread, Close | 17 → 18 | **No project** and the home Model return. Focus goes back to the terminal. |
| Start a request in each of two projects while the drawer is down. Run `crowbar-agent decisions` | 19 | The terminal keeps the keyboard. The mark shows waiting work. The terminal lists both destinations without the commands. |
| Hover over **Waiting**, then move away | 19a → 19b | The summary counts two waiting requests and names the keyboard route. It goes when the pointer leaves. The drawer stays down. |
| Super+Space, type `>agent activity`, Escape | 19c | The launcher shows the same count. The terminal gets the keyboard back. |
| Super+L, Ctrl+N, type a draft, Ctrl+L | 20 | Both projects are folded. Each shows one waiting request. The count above the list shows two. |
| Press **2 waiting**, then choose Manuscript | 21 → 22 | Each choice shows its project, thread, turn, reason and consequence. The selected thread offers a decision on `echo PROJECT_REQUEST_OK`. |
| Allow once, Back, type more, Ctrl+Shift+L | 23 | Only Manuscript finished. The terminal lists just the remaining request in CrowbarOS. It opens directly in the drawer. |
| Alt+Left, start another request, Ctrl+Shift+L, highlight it, withdraw it and press Enter | 24 → 25 | The outline stays on **No longer waiting**. The other request remains available. |
| Escape, type more, Ctrl+L, unfold CrowbarOS, Stop the waiting row, Close | 26 → 28 | Check the full draft, **Stopped** on the row that was waiting and the return to the terminal. |
| Start one more request, hover over **Waiting**, stop it from Lever, then move away | 28a → 28b | The summary shows, then goes with the pointer although the work ended under it. |
| Run `crowbar-agent decisions`, press Ctrl+Shift+L, click Open localhost | 29 → 29a | The list identifies private input without showing form details. The reason and scope are legible on the card. The sample reading list opens in the person's Chromium. |
| Click the page, Ctrl+W, click Login, type the sample login, Tab, type the sample passphrase | 30 | Only the login is visible. Submit becomes available. |
| Tab, Space twice, Tab, Enter | 31 → 32 | The eye reveals only the sample passphrase. Skipping the optional code leaves a compact **Provided** receipt. |
| Open a pairing request, type a sample code, press Escape | 33 → 34 | The single field is masked. Only the label and **Declined** remain. |
| Have another client decline during entry | 35 | Unfinished input disappears. Further typing stays out of the draft. Check the **Declined** receipt. |
| Leave the next request open until the turn ends, press Enter and close | 36 → 37 | The card shows its closing time and keeps the masked input. Check the **Provided** receipt, one follow-up turn and the return to the terminal. |

Pair the frames with `results.json`. The check reads the shell’s controls,
compares pixels on the right, checks that all five project IDs survive
restart and that cloning preserves the fixtures and runs no supplied
setup script. It verifies the home thread, four independent first messages
and the actual working directories reported by `pwd`. It runs `crowbar-agent`
as the person both at home and in the repository's `src/ui` folder, checks
the replies and compares Lever's working directories and project IDs.
The two scripted tool calls reuse a harness ID. Lever assigns its own
request IDs. The check uses each request's thread, turn, kind and ID to
find its control and verifies that only the chosen thread ran the command.
The private input checks use invented values. The scripted Model reports
whether any appear in a request. The link points to a sample page
served on the guest's loopback interface.
Inspect wrapping, overlap and readability yourself. Keep the raw Model
and Lever logs local. This covers the default drawer on one display.
Use the full desktop check for locking, two displays and recovery.

[Measure drawer interaction times](project-timing.md) with two projects and
20 threads or 30 projects and 600 threads. Repeat the baseline before
comparing the list, scrolling, a new draft and its first letter.
Use the [long thread](project-timing.md#type-and-scroll-in-a-long-thread)
to time a key and a wheel step with 160 turns open.
[Measure search in GPUI](#measure-search-in-gpui) with the same list sizes.

### Review project preferences

Run `lab/void/desktop_check.py --only project-preferences`. The
[scenario](scenarios/project_preferences.py) uses a local scripted Model.
It opens two folders called Books. Only the second offers Spare One.
Open `project-preferences-*.png` in order beside `results.json`.

| Input | Frames | What to look for |
| --- | --- | --- |
| Ctrl+L, Down twice, Shift+F10, Down to Project settings, Enter | 01 → 02 | The menu belongs to the second Books heading. Check its path and the sources of the inherited values in Lever Settings. |
| Tab to each menu, Enter, Tab to a choice and Enter | 03 → 06 | The focus ring and selected value stay together. Choose OpenCode, Spare One, High and Ask first. |
| Open Mode again and choose Use Lever Settings | 07 → 08 | Only Mode returns to its inherited source. No message has reached the Model. |
| Tab past the delegate count and choose 25% CPU and 256 MiB, then reset memory | 08a → 08c | Each menu accounts for the inherited limit. Only the second folder changes. Resetting memory keeps its CPU override. The script then resets CPU. |
| Escape, Super+L, Ctrl+Shift+N, open the Model picker | 09 | The same project has the keyboard. The picker distinguishes the project choices from the inherited mode. |
| Send, start another draft and explicitly pick Spare One and High | 10 | The first thread used the project's Model and effort. |
| Ctrl+Shift+P, pick the other Books folder and send | 11 | The unavailable Model is named beside the intact draft. No second request reached the Model. |
| Pick Stub One, return to the original Books folder and send | 12 → 13 | The explicit Model wins. Reopening the first thread shows its original Model, effort and message. |

Check wrapping, clipping and focus in the narrow drawer and in Settings.
Keep the raw Model and Lever logs local.

### Review draft recovery

Run `lab/void/desktop_check.py --only drafts` on its own. The
[scenario](scenarios/drafts.py) uses two OpenCode instances and local
scripted Models in the disposable guest. The repository offers Spare
One. At home only Stub One is available. Open `drawer-drafts-*.png`
in order in the printed run directory.

| Input | Frames | What to look for |
| --- | --- | --- |
| Start two drafts in Manuscript and one at home. Stage a quote and a text file on the first. Unfold Manuscript. | 01 → 02 | One quote and attachment together, two **Draft** rows in Manuscript and one under **No project**, each with its own choices. No message is queued. |
| Switch projects, return, hide and summon the drawer, then pop it out and dock it with Ctrl+O. | 03 | The same text and staged items in the Agent window. Each first keystroke appends once. |
| Turn off OpenCode, then Work. Restart Lever and the shell, edit all three drafts and turn OpenCode back on. | 04 → 05 | The draft stays readable and editable. Enter on the unavailable harness starts nothing. The home draft keeps **No project** and follows the available harness. Both project drafts keep their explicit choices. |
| Stage a clipboard allowance. Disconnect before delivery, edit the draft, then send again. | 06 | The text remains ready for editing. The clipboard chip is gone. |
| Lose the saved reply, restart the disconnected shell, reconnect, then disconnect after a fresh message's reply. | 07 → 08 | Both home threads use OpenCode. Each has one first turn and one answer, with no repeated question or restored allowance. |
| Type a follow-up in the second home thread, restart the shell and type one more letter. | 09 | The draft reads **Check the references**. The thread still has a single turn and no live permission. |
| Return to **Threads** and unfold Manuscript after the restart. | 10 | Both project drafts remain beside the two home threads. |

The guest's [relay](scenarios/draft_relay.py) pauses the shell's surface
connection at each boundary. The check compares draft IDs, staged items
and choices with the shell's private record, counts sends and lookups
and checks Lever's threads and the local Model's prompts. Keep raw logs
local. Run `python3 lab/void/test_draft_relay.py` to check the relay and
the scenario's assertions on the host without starting a guest.

### Review projects on the desktop

```sh
lab/void/desktop_check.py --only project-desktop
```

The [scenario](scenarios/project_desktop.py) uses two synthetic projects
and the local scripted Model on one 1280 × 960 display. Lever, OpenCode,
the launcher, Files, the terminal, Editor and Viewer run in the guest.
Keep the raw logs local. Open `projects-*.png` in order and compare
them with `results.json`.

| Input | Frames | What to look for |
| --- | --- | --- |
| Leave a Beacon draft unsent. Press Super, type Atlas, press Tab, type details and press Enter. | 01–02 | Both Atlas folders have Files and terminal actions. The draft still belongs to Beacon. |
| Use Down and Enter to open Files. Select both files with Home and Shift+Down. Press Ctrl+Shift+A, choose **Project conversation in Atlas** with Ctrl+P and review it with Ctrl+Enter. | 03–04c | Check **From**, **To** and both paths. Open the staged quote and check the two spaces in `A  B.txt`. Press Escape before clicking Send. Ctrl+Shift+J returns to Files. |
| Search for Field Maps, choose **Project details**, open the additional folder and start a terminal in each folder. | 05–07 | Atlas names Field Maps in the result. Files shows the selected path. Compare the two `pwd` results. The map terminal has a unique line of unshared text. |
| Quote a PDF in Viewer to the Atlas conversation, then to a fresh Atlas thread. Quote selected words in Editor to the Beacon conversation. | 08a–09b | The PDF belongs to Atlas and refers to page one. The words belong to Beacon. Check both spaces in the Editor filename `field  notes.txt`. Each quote has a destination screen and a separate review before Send. |
| Select a second line in Beacon's Editor and choose River crossing review. | 10a–10b | Check the existing Atlas thread and its earlier message. The source and destination belong to different projects. |
| Ask the Agent to open Atlas and move Editor. Click **Show window** on the terminal request. Return with Super+L and choose **Not now**. | 11–13 | The Agent has its own Files window. Check the scope of the request, the Field Maps terminal and the same unanswered request on return. The answer reports a refusal. |
| Type a note. Click the thread's workspace button twice. Press Ctrl+Shift+W twice and keep typing. | 14–14b | Check the Agent's Files window and the number on the return button. Both trips end on the original workspace with the same unsent draft. |
| Visit the thread's workspace again, return to the source, expand Beacon and reopen the saved draft. | 15–16 | Check the same Editor on workspace two and the original Beacon draft with no added quotes. |
| Close the drawer and search for `@field maps`. Press Tab, Down twice and Enter. | 17–18 | **Open Field Maps in Files** has focus. The primary folder has a separate action. Check the path in Files. |
| Search for `@atlas` and press Enter. In the drawer press Ctrl+L, click Beacon, type a note, close and summon. | 19–20 | Atlas has the original Files and Viewer messages. Beacon keeps the separate unsent note. Opening either project sends nothing. |
| Run `crowbar-agent project Atlas --key check-map "Continue the map review"` twice. Search for `@atlas` and click the result. | 21 | The terminal names the same folder, access and thread. Its first answer streams and its retry finds the same message. Only one new turn appears in Atlas. Reopen Beacon to check its note after the goal checks. |
| Click the Atlas message box and leave a draft. Press Ctrl+Shift+G, then N. Use Ctrl+A to replace the wording and Tab through both optional conditions. | 22–23 | Check the opening message of the latest turn you started, focus and both conditions. |
| Close goals, press Ctrl+Shift+G again, then Esc and D. Press Ctrl+A and Shift+F10. Dismiss the menu with Esc, save with Ctrl+Enter and record a second goal with just the wording. | 23a–24 | **Resume draft** brings back all three fields. The editing menu appears over the goal. Saving keeps two goals from the same turn in creation order. |
| Press Enter on the second goal and type a correction. Edit that goal at revision 1 in the terminal, then press Ctrl+Enter in the drawer. Press Esc, D, Alt+C and H. | 25–26 | The conflict keeps the local draft visible. **Cancel draft** discards only that draft. History shows the original wording from the drawer and the terminal correction. |
| Press Esc, Up and F, then R. Run `crowbar-agent project Atlas --status`, press Esc and type more. | 27–29 | Only the first goal finishes and reopens. Check both current revisions against terminal output, no new turn, and typing in the original draft. |
| Use `--for-goal` in the terminal for the labels. Hold a scripted tool call and queue one message for each goal. Run `--status`, press Ctrl+Shift+G in the drawer, then S. | 30–31 | **Stop scope** shows the working turn and one queued message. Check the warning and **Resume goal** on the stopped revision. |
| Release the late tool call. Check terminal status, press R in the drawer, then Esc and type again. | 32–33 | The key has an answer and the labels turn is stopped. The second labels message never reached the Model, no wait was set and Resume started nothing. Check the original draft and keyboard focus. |
| Compare terminal status with Ctrl+Shift+G. Press O, Alt+Left, Enter and Alt+Left. | 34–35 | **Ready to review** comes before the waiting goal. Check the key's answer and turn against the terminal link. Enter opens the same result again after Back. |
| Press I, Alt+Left, Esc and type more. | 36–37 | Check the original message, then keyboard focus on its **Source** link in the same goal. Typing continues the draft. No extra prompt reached the scripted Model. |
| Press Ctrl+Shift+G and C. Replace the south key with the east key, save with Ctrl+Enter and press M. Type in the draft, then open the goal from the message box. | 38–39 | Check the warning, the earlier turn marked for review, the selected goal and revision, and typing in the original draft. The terminal links the goal and the earlier message. Correct sends nothing. |
| Press M, replace the draft with “Describe the east map key” and send. Type another draft. Run `--correct-goal` twice with one key, then open the goal and follow the link to the sent message. Press Alt+Left, Esc and type again. | 40–41 | Both earlier turns need review. Check the harness, folder and access, the exact destination and the unsent draft. Only the new brief reached the scripted Model. |
| Send “Check the east key when proof.txt changes” from the terminal for revision 4. Press Ctrl+Shift+G, replace the proof, then open the return. | 42–44 | Check the waiting condition and plan, then the separate observation of 9 bytes in Atlas. Compare the link with `--status`. One return leaves the goal open for review and preserves the draft. |
| Edit proof.txt and reopen goals with Ctrl+Shift+G. Remove the file and reopen goals again. | 45–46 | Compare **Stale** and **Unavailable** with `--status`. Both readings point to the same return. The original 9-byte observation and the unsent draft survive. No further message reaches the Model. |

Before requesting the window move, stop typing for five seconds and
click **Send**. Fulcrum leaves the keyboard where it is while the
person types.

The check matches the saved project IDs and working folders, counts
requests before and after Send, and checks every scripted Model request
for the unshared terminal line and unselected file contents. It also
checks the refusal in the tool result and that no share remains active.
This route checks explicit targeting. The scripted Claude Code suite
exercises the main session's routing tools. Neither measures a live
Model's judgment about which goal to choose.

### Review machine Activity

Run `lab/void/desktop_check.py --only machine-activity`. The
[scenario](scenarios/machine_activity.py) runs scripted work in two projects
and an ungrouped thread in a disposable guest. A short CPU workload in
Atlas reaches its shared quota. Routes has a different memory limit.
Each thread starts a separate local MCP server from the same script.
The check compares Activity with the kernel’s process ownership,
`cpu.max`, `memory.max` and `cpu.stat`, then checks the same work in
the terminal. It checks the script’s recorded process IDs again after Stop.
Finally it starts a saved action in an idle thread and compares the action’s
run ID and control group with the Stop preview and the kernel.

Open `drawer-activity-*.png` in order beside `results.json`.

| Input | Frames | What to look for |
| --- | --- | --- |
| Ctrl+Shift+A, then Down to the Routes delegate | 01 → 02 | Working and finished counts, project names, process IDs and costs stay with their threads. The overdue assignment continues. |
| Enter | 03 | The selected thread opens in the drawer. |
| Ctrl+Shift+A, select Atlas, Tab, Enter | 04 | The preview names only the work in Atlas. Cancel has focus. |
| Escape, then Enter while the test relay drops the preview | 05 → 06 | Activity drops stale owners, then refreshes without a pending Stop. |
| Select Atlas, Tab, Enter, Tab and Enter | 07 | The Atlas command and its MCP server have gone. The stopped turn explains how to continue. The Routes delegate and the other MCP servers still work. |
| Ctrl+Shift+A, select Index checks, Tab and Enter | 08 → 09 | Check the index has a run ID and a process in Atlas before the first message. Preview Stop names that action and run. Cancel has focus. |

### Review project capacity

Run `lab/void/desktop_check.py --only project-capacity` on its own.
The [scenario](scenarios/project_capacity.py) runs Lever, the drawer
and `crowbar-agent project Atlas --status` with a
[scripted Codex app server](../../lever/tests/suite/codex_stub.py).
It restores the guest's Lever settings on exit. No account or live Model
is needed. Check the six `drawer-capacity-*.png` captures in order.

| Input | Frames | What to check |
| --- | --- | --- |
| Give an independent parent Atlas's only place. Send messages for two goals in the terminal and assign a task from each turn. Open Project goals with Ctrl+Shift+G and press Down. | 01–02 | One running, two waiting, the limit of one from the project setting and unknown cost. Check each reason, position and Stop condition. |
| Press Up, S and Home. Correct the remaining goal in the terminal, repeat the command with the same key and give the new revision a task. | 03–04 | The ending moves to position one. Only the new revision waits after the correction. The index keeps running. |
| Release the index, then the new ending. Remove the project setting and press Escape. Type in the conversation. | 05–06 | One running, none waiting, then both counts zero and a default limit of two. Check the original draft takes the next keystroke. |

Check `results.json` for the two prompts that reached delegates, the
replayed receipt and the matching terminal counts and order. The service
tests cover restart, a second project and changes to access or folders.

### Review project archives

Run `lab/void/desktop_check.py --only project-archive`. The
[scenario](scenarios/project_archive.py) uses a scripted Model and two
synthetic projects. Open the ten `archive-*.png` frames in order.

| Input | Frames | What to look for |
| --- | --- | --- |
| Choose **Archive project…** on Routes, Down, Enter | 01–02 | The review starts on **Cancel**. This project has no schedule. After confirmation its heading disappears and **Undo** is available. |
| Ctrl+Z, focus Routes, Shift+F10 on the thread, **Mark finished**, filter by Riverside | 03 | The original thread returns and stays searchable with the **Finished** label. |
| Open it, send a second question | 04 | Both replies belong to the same thread. The new message clears Finished. |
| Start a draft and a scripted request in News. Review the project and press Escape | 05–06 | The review names the folder and counts the request, wait and schedule. Cancel keeps the request and both waits active. |
| Review again, Down, Enter | 07 | The project and its request disappear. The message explains what Undo can restore. |
| Ctrl+P, Up, Enter, choose News, then Watch the news | 08–09 | Both saved threads are available. Check the original reply and the restore control. |
| Escape, Enter, expand News | 10 | The draft and stopped thread return. The request stays withdrawn. |

The check compares the saved IDs, turn counts, file contents, wait
holds, harness starts and scripted Model calls across restore.

### Review the windows of an archived thread

Run `lab/void/desktop_check.py --only archive-windows`. In the
[scenario](scenarios/archive_windows.py) a scripted Model has each thread
open Editor or a terminal for itself. The window is moved to workspace 1 and
edited without saving before its thread is archived or deleted from the menu
of its row. Open the 14 `archive-windows-*.png` frames in order.

| Input | Frames | What to look for |
| --- | --- | --- |
| Type in the thread’s Editor, archive the thread | 01–02 | Editor asks about the unsaved text. The notice below the list names workspace 1, Editor and the file once each, with **Keep thread** and **End anyway**. |
| Click the prompt, Escape, **Keep thread** | 03–04 | The text, the window and the thread stay. The notice stays until **Keep thread**. |
| Archive again, Escape, Ctrl+S, Ctrl+W | 05–06 | The window closes and the thread leaves the list with **Undo** on offer. |
| Archive a second thread, **Discard** | 07 | The same, with the file as it was. |
| Archive a third thread, **End anyway** | 08–09 | Editor closes with its question open and the thread is archived. |
| Archive a thread whose Editor is still in the Agent’s workspace | 10 | No notice. **Undo** is on offer. |
| Delete a thread whose terminal runs a command | 11 | The terminal closes with no notice and the thread is gone. |
| Delete a thread with unsaved text: Shift+Tab, Enter, then Shift+Tab three times, Enter | 12–13 | The notice says **deleted** and **Keep thread** has the focus ring. Enter keeps the thread, its window and the text. |
| Delete it again, **Discard** | 14 | The thread is gone, with no **Undo**. |

The check compares Lever’s list, the processes and the bytes on disk at each
step. `archive-windows-timeline.jsonl` has the time of each change to the
windows and the threads. The notice must come two to three seconds after the
request, and the archive about half a second after the last window goes.

### Review project organization

Run `lab/void/desktop_check.py --only project-organization`. The
[scenario](scenarios/project_organization.py) seeds the small timing
fixture with ten completed threads in each of two projects. Look at
the twelve `organize-*.png` frames in order.

| Input | Frames | What to look for |
| --- | --- | --- |
| F2, type the other project's name, Enter, Shift+F10 | 01–02 | The edit keeps the first keystroke. The headings still show distinct folders. The menu opens on the renamed project. |
| Change icon, Pencil, Move down | 03–04 | The current icon has a check mark. The pencil follows its heading to second place. |
| Pin project, Ctrl+L, Shift+F10, Enter | 05 | **All projects** remains in reach above five threads and **Show more**. |
| Filter by `001`, clear the filter, Show more | 06–07 | Older matches belong to this project. The full page has ten distinct rows. |
| Enter, Ctrl+L, End, Up, restart the shell | 08 | The selected thread and keyboard outline mark different rows. Enter opens the outlined row. |
| All projects, Unpin project, Order by recent use | 09 | The visited project comes first. The expanded list stays open. |
| Ctrl+Shift+N on a thread and heading, Ctrl+N outside and inside focus | 10 | Check the project icon, folder and the text of the focused draft. |
| Ctrl+Shift+L, Alt+Left, type, Ctrl+L | 11–12 | Back leads from the other project's request to the original draft. The global count and Stop stay available. |

The check compares harness starts and Model requests before and after
list navigation. Only the final request uses the local scripted Model.
It stops the work without approving the command. Inspect `results.json`
and `desktop.log` for the checks on saved selection and each destination.

### Review subagents

Run `lab/void/project_gallery.py --subagent-controls` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
The gallery answers the drawer’s requests from fixed records. It starts
no harness. Inspect the captures in order, first in Dark and then in Light.
Each theme covers the 360 px drawer with default and large text and the
1024 px window with large text.

1. Find both readers under **Review both indexes**. Check focus as the
   keyboard selects and opens the first volume. Its prompt, Read and
   answer belong to just that volume.
2. Check the explanation for messages, then the focus on **Stop**.
   After Enter, the first reader should be stopped. Escape should return
   to the thread with the second reader still working.
3. Check the focus on **Message this subagent**, the draft and **Send**.
   After Enter, the message should appear as **You** and the box should
   be empty. Check the parent’s composer in the wide window.
4. Read the reason on the OpenCode helper. It should offer neither control.
5. Check the first reader’s **Waiting for you** badge and its two-hour
   timer. The seconds should fit even with large text in the narrow drawer.

### Review paired assignments

Run `lab/void/project_gallery.py --paired-tasks` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
The records are synthetic. This route uses no pairing or network.
Inspect the 56 numbered captures in sets of seven. In Dark and then Light,
check the 360 px drawer at default and large text, then the 760 px split
view and 1024 px window at large text.

1. Check the completed answer, **Awaiting confirmation** and **Waiting
   for you**. Both machines are called Desk. The short IDs distinguish
   them. No row should link to a local thread with the same ID.
2. Read “Check the second attempt” in the parent draft. Shift+Tab should
   move focus to a local control and preserve the draft.
3. In the fourth frame, check that the result remains and both unfinished
   tasks say **Stop requested**. The group should still say **Stopping group**.
4. In the fifth frame, check the source machine in the assigned thread
   and its read-only access. Check that longer labels fit or wrap.
5. In the handoff card, check the destination ID, thread, exact scope,
   Model and warning. The full brief and conditions should be reachable.
   Check **Allow once** and **Decline**.
6. The last frame should direct the person to answer on the assigned
   machine, without offering local answers. Stop should remain available.

### Review roles and teams

Run `lab/void/project_gallery.py --teams` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
The scenes use fixed data with no Lever or account. Inspect each set of
fifteen captures in order, at 360 px with default and large text in Dark
and Light.

- A file called `reviewer` stays in the draft as you select a role with the
  same name. Check the role, Model, effort and access. OpenCode offers
  Full access with a warning that it cannot match Auto.
- Enter chooses a team and its first member. Escape from the second member
  returns to the first. Choose a different target for the reviewer and
  type in the draft. The team should show both roles and mixed access.
- In the current team list, check each role’s Model, effort and access.
  Change the reviewer, go Back, then remove the team. Check focus and
  the draft after each step.
- A returning reviewer should be distinct from a new role, both in the
  list and on the draft. Check that it keeps messages on.

### Review delegated system copies

Run `lab/void/project_gallery.py --system-copies` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
Inspect the 30 numbered captures in order. Each set of five shows a
360 px drawer at default or large text, or a 760 px split view at large
text, in Dark and then Light. These are fixed records. No system copy
is made and no protected ask is answered.

1. Read the placement choices and the limits of a system copy.
2. Locate the copy, owner and both files waiting for approval.
3. Check which file changed, which stayed as it was, how to look up
   the record and how to ask for an undo.
4. Check that the owner and review and discard commands are still
   visible after the child is gone.
5. In the child, check the placement and access. There is no control
   to make the child independent.

### Review delegated work

Run `lab/void/project_gallery.py --delegates` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
Inspect the 152 numbered captures in order. Each set of nineteen uses fixed
records. In Dark and then Light, check the 360 px drawer at default and
large text, then the 760 px split view and 1024 px window at large text.

1. Read the reason under the failed task and check that its completed
   sibling still offers an answer. Shift+Tab twice from the composer
   should outline the failed row including its reason. Enter opens the
   child with the partial answer and a failure message. Escape should
   restore focus to the same row. Tab twice and check that “Check this
   first” appears in the parent draft.
2. The sixth frame opens a separate scene with evidence expanded.
   Check the assigned access, text, controls and scrolling space.
3. In the `@` menu, read the capacity and the access each delegate would
   have. Down twice moves from **Reference files** to a target with its
   parent’s access and then to one with less. Check that the second says
   why, that the rows stay put and that the access labels and keyboard
   hint fit in full.
4. Up and Enter select the target with its parent’s access. The next
   capture should show “before merging” in the draft with that target
   still selected. The next scene has no harness that can take a task.
   Check the explanation and confirm that **Reference files** remains
   available.
5. In the thirteenth frame, check that each interrupted task gives its
   reason above the recovery controls.
6. In the next frame, one task is done, one waits to start again and one
   is on its second attempt. Check that **Trying again** is muted and that
   the line below gives the attempt and the reason and says no prompt was
   sent. In the frame after it, the failed task shows its reason, the
   next step and how many times Lever tried.
7. In the sixteenth frame, the child is in front while Lever waits. Its status
   should say **Trying again, attempt 2 of 3**.
8. In the next frame, one task waits for two delegates, one works beside a
   delegate and one waits for you. The strip above names the asking thread and
   the task it belongs to. In the eighteenth frame a delegate of a delegate
   is in front. Beside it in the split view is the thread that gave it the work.
9. In the last frame, **Tide** has two delegates working. **Write the
   summary** waits for a project place. Check that the limit of two and
   the task’s **Stop** control fit, that **Stop group** remains separate
   and that the waiting task has no child link.

The gallery uses no provider and does not switch between real threads.

### Review an open delegate

Run `lab/void/project_gallery.py --open-delegate` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
Open the 96 numbered captures in order. In Dark and then Light, the sets
of twelve show the 360 px drawer at default and large text, the 760 px
split view at large text and the 1024 × 760 px window at large text.

1. Read the warning inside each working delegate. Both should name
   `worker/store.rs` and identify the other editor. Check that **Stop**
   stays above the warning and that the text wraps.
2. Check that the **Files only** child says it can read files and cannot
   run commands or edit the project. There should be no mode picker.
3. In the finished child, Tab from the draft should outline **Full access**.
   Enter opens the modes. Check the selected mode and the explanation of
   the parent’s limit. Shift+Tab should outline **Ask first**. Enter should
   close the picker. Check for **Ask first** in the header and the message
   box and “Check the count again” in the draft.
4. In the refusal scene, read Lever’s reason and check that **Ask first**
   is still selected. In the independent child, check that the picker
   offers the harness’s modes without a parent limit.
5. In the question, check that **Stop**, the warning, the first option
   and **Submit answer** stay in view while the child asks about coverage.
6. In the command approval, the drawer is 700 px tall. Check **Stop**,
   the scrollable warnings, the three permission choices and the bottom
   of the message box. The separate window stays 760 px tall.

The gallery uses fixed records and a scripted mode reply. It sends no
mode change to a provider.
The refusal and independent child are separate scenes.

### Review project search

Run `lab/void/desktop_check.py --only project-search` in a disposable
guest. The [scenario](scenarios/project_search.py) puts a matching
reply in each of two projects. One is the second reply in a thread
with 160 turns. Read the ten `search-*.png` frames in order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Start a project draft, type a note, press Ctrl+K and type `heron` | 01 | Both excerpts, distinct project and thread names, and keyboard focus in the search field |
| Tab | 02 | Only the result in Workshop-01 remains |
| Enter | 03 | The second reply is in view with “heron” highlighted and other messages around it |
| Restart Lever with the thread marked for import | 04 | The same saved passage and Back to results |
| Alt+Left | 05 | The same scope, search text and selected result |
| Tab, Enter, then remove the visited thread during a restart | 06 | Back to results above the thread list |
| Alt+Left | 07 | The remaining excerpt and a notice about the missing result |
| Escape, type ` here` | 08 | The original draft ends with the new text in the same project |
| Open Route notes 0002, type a draft, select its last letter, visit the other match and press Alt+Left and Escape | 09 | The original thread in Workshop-01 with the draft and selection |
| Move that thread to Workshop-02 while Lever restarts and type `hs` | 10 | The same thread in Workshop-02, with the selected letter replaced and the draft ending in “paragraphs” |

The check compares harness starts and scripted Model requests before
and after navigation. Inspect `desktop.log` and `results.json`.

### Measure search in GPUI

After preparing GPUI, run
`lab/void/search_timing.py --release --output .lab/search.json`.
The [driver](search_timing.py) builds Lever and the shell test binary.
It uses an isolated temporary home, no harnesses and no guest. It
verifies 2 projects with 20 threads, then 30 projects with 600 threads.
Both sizes include a 160-turn conversation and two matching replies.
The last run uses the same 600 threads with 9,744 turns and more than
8 MB of replies. The older match falls beyond the first 64 KiB.

Each query gets one warm-up and 20 measured searches. The clock runs
from the first key in `heron` until GPUI lays out the older reply's
result inside a 427 × 860 window, globally and within Workshop-01.
For `egret` it runs until the global search shows “No matches on this
machine” in the same window. The check verifies the accessible excerpt,
title, project, scope and input focus. It opens the reply, checks the
matching line, returns to the selected result and checks the draft.
The report includes the turn count, message and answer bytes, raw
microseconds, median and p95 in milliseconds. This measures the drawer, socket and local store. It
excludes compositor presentation and physical display latency.

`--wait-quiet SECONDS` waits up to that long before each of the three
sizes is searched, after the builds and the fixture. Each size has its own
`host_pressure`, read as for [launches](#measure-launch-performance). The
command has no compare step, so check that both runs say `quiet` before
you compare them, and repeat the baseline.

### Review generated images

Run `lab/void/project_gallery.py --generated-images` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
It uses fixed records on a private headless display. It runs without a
Provider, a guest or a connection to Lever.

Inspect the 24 numbered captures in order. Each group starts with a
generated image between the request and the answer. Shift+Tab three times
from the composer passes the reply menu and **Copy reply**, then
outlines **Reveal in Files**. Shift+Tab once more
outlines the preview and **Open in Viewer** together. The fourth frame
shows a portrait preview whose original is missing. Check the
dimensions, format, Model, Provider or Harness, and notice for wrapping,
contrast and clipping. The check covers a 360 px drawer, a 760 px drawer
with the thread list visible and a 1024 px window, in Dark and Light.
The two wider layouts use larger interface text.

The shell's `generated_image` tests check accessible names, pointer
activation, Enter and Space. Lever's `capabilities::generate_image::inline`
tests run the image worker against a local fixture and check the launcher
request with a stand-in on a private socket. To check the installed apps
in Base, open a generated image in Viewer and reveal it in Files, then
move the original and repeat after restarting Lever.

### Review the images the Agent looked at

Run `lab/void/project_gallery.py --viewed-images` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
It uses fixed records on a private headless display and answers for Lever
itself, so it runs without a Provider, a guest or a connection to Lever.

Inspect the 84 numbered captures in order, 14 to a group:

1. `one` shows a thumbnail under the folded run. Shift+Tab three times from
   the composer outlines it (`thumbnail`), Enter opens it (`full-size`) and
   Tab reaches **Open in Viewer** (`viewer`). The stand-in answers that the
   original has changed (`changed`).
2. `many` shows 16 pictures from 17 looks: one was looked at twice, and one
   file changed in between. `last` opens the sixteenth, Left thirteen times
   reaches `3 / 16` (`third`) and Escape returns to the thumbnail that
   opened the view (`back`). `unfolded` shows the row under the open run.
3. `icon` shows a thumbnail that cannot be read in the same tile. `removed`
   keeps the thumbnail and says the larger picture is no longer kept.
   `unavailable` offers **Try again**.
4. `subagent` shows a subagent's pictures in its pane and none in the thread.

Check that the rows line up and wrap without clipping, that the focus ring
stays clear of each picture and that the arrows and Close hold their place
from one picture to the next. The check covers a 360 px drawer, a 760 px
drawer with the thread list visible and a 1024 px window, in Dark and Light.
The two wider layouts use larger interface text.

The shell's `viewed_image` tests check the accessible names, Tab, Enter,
Space and the arrow keys, the return of focus, a removed or failed picture
and the reads themselves against a stand-in socket.

### Review Quote in the full-size view

Run `lab/void/project_gallery.py --quoted-images` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
Like the check above it needs no Provider, guest or connection to Lever.

Inspect the 42 numbered captures in order, 7 to a group:

1. `quote` outlines **Quote** beside Close. Enter closes the view, puts the
   picture in the message box and moves the keyboard there (`staged`).
2. `limit` starts with six images in the message. The view stays open and
   says that the limit is reached. After Escape the message is
   `unchanged`.
3. `removed` shows **Quote** off, with the focus outline at full strength and
   the reason under the picture: the larger picture is no longer kept.
4. `pane` opens a subagent's picture. `pane-staged` shows it in the thread's
   message box. The pane closes at 360 px and stays open when wide.

Check that the name, **Open in Viewer**, the arrows, the count, **Quote** and
Close fit in one row at 360 px, also with a long name. The widths, themes and
text sizes are those of the check above.

The shell's `viewed_images::quote` tests check Tab, Enter and Space, a held
key, the tooltip, the comment and removal of a staged picture, pictures from
earlier messages, a waiting question and a picture that is still loading.

### Review videos in a reply

Run `lab/void/project_gallery.py --videos` with the
[project gallery prerequisites](#review-the-project-list-in-both-themes).
It uses fixed records on a private headless display. It runs without a
Provider, a guest, a video file or a connection to Lever.

Inspect the 36 numbered captures in order, six to a group:

1. `still` shows a recording between two paragraphs, with a play mark and
   the file's name. Shift+Tab three times from the composer outlines it
   (`still-focus`).
2. `no-still` shows a list with a recording that has no still and a tall
   one that has. Shift+Tab four times reaches the first (`no-still-focus`).
3. `long-name` cuts the middle of a name and keeps its extension.
4. `failed` shows a missing and a changed file, each with a notice below.

Check that the cards line up with the words around them, that the play mark
reads on both stills and that nothing is clipped. The check covers a 360 px
drawer, a 760 px drawer with the thread list visible and a 1024 px window,
in Dark and Light. The two wider layouts use larger interface text.

The shell's `videos` tests check the accessible names, pointer, Enter and
Space, each notice, a still that comes late or cannot be read, a subagent's
pane, a parent beside its child and copying across a video.

### Prepare a gallery host

Install the tools on each machine that runs `project_gallery.py`, including
its other scenes. Both package managers supply `sway` and `swaymsg` together
in `sway`. The `wtype` and `grim` packages each supply the command of the same name.

| Gallery host | Package source | Setup from the repository root |
| --- | --- | --- |
| Native CrowbarOS development host | Void XBPS | [`base/crowbar_dev.py setup`](../../base/README.md#developing-crowbaros-on-crowbaros) includes the tools even with `--no-vm`. Use `base/crowbar_dev.py setup gallery` on an existing development host. |
| Arch or Omarchy lab host | [Arch packages](../../base/README.md#what-the-host-needs) | `sudo pacman -S --needed sway wtype grim` |

Run `lab/void/project_gallery.py --check-tools` as the user who will run the
gallery. It checks PATH without building the shell or starting a display.
Every run makes the same check and lists all missing commands and the setup
remedy before it builds.

Sway provides a private headless Wayland display. The driver uses `swaymsg`
for pointer input, `wtype` for keys and `grim` for captures. CrowbarOS runs
Fulcrum and already ships `grim`. Keep Sway and `wtype` out of the runtime
image, the build root and the VM guest. Hosts that only run the Python
tests need none of these tools.

### Review the project list in both themes

On a [prepared host](#prepare-a-gallery-host) with the
[shell build dependencies](../../apps/shell/README.md#build-and-run) and
a working Vulkan driver, run these commands from the repository root.

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
lab/void/project_gallery.py
```

The driver builds the shell gallery, opens the display and prints the run
directory. Keep `gallery.log` and the PNGs together under
`.lab/project-gallery-<timestamp>/` on each host. The `project-list`
scene uses fixed records, including two requests with the same ID in
different threads. It runs without a guest, Lever or a Model.

Read the 60 numbered images in order. The first five in each group show
the folded list, Ctrl+L then Right on a heading, Right on the working
thread, Ctrl+Shift+L and a return to the draft with the keyboard. Check that the
first keystroke adds a period to “Check the closing paragraph” in the
Manuscript draft. Check that **+**, the waiting count and Stop stay distinct,
that the two Manuscript folders have different labels and that the full
title and request sources wrap. Look for the focus outline on the
heading, the row and the first choice. The next five show Shift+F10,
the icon choices, focus on Manuscript, older threads and F2. Check the
pin and current icon, the way back to all projects, all three older threads
above the footer with focus on the first, and “Second edition” in the name field.
The driver repeats those ten steps in a 360-pixel drawer at the default
text size, then with larger interface text in a 760-pixel drawer and a
1,024 × 760 separate window, first in Dark and then in Light.
Use the [drawer check](#review-a-drawer-change)
for actual answers, withdrawal and return.

### Review assignment recovery

Run `lab/void/desktop_check.py --only assignment-recovery` on its own.
The [scenario](scenarios/assignment_recovery.py) interrupts Lever twice
in the disposable guest. It uses the scripted Codex app server and needs
no live Model or account. Every assignment asks for `commands`, because
Lever never sends work again to a delegate that has its parent’s access.

Open the ten `drawer-recovery-*.png` captures in order. Compare the
choices with `crowbar-agent decisions` and `crowbar-agent tasks` in
`desktop.log`.

| Input | Frames | What to check |
| --- | --- | --- |
| Interrupt before dispatch. Type a draft in Notes. | 00 | The mark stays at **Waiting**. The terminal lists one group needing recovery and no assignment briefs. |
| Ctrl+Shift+L, Alt+Left, type more | 01–01a | The chosen group has three unsent prompts. Back restores the Notes draft and the keyboard. |
| Ctrl+Shift+L, resume the second assignment | 02 | The second answer stays visible beside the two remaining Resume controls. |
| Resume both unsent prompts. Let them finish out of order. | 03–04 | The parent receives one report with all three results in assignment order. |
| Interrupt a fourth assignment after a partial reply. Choose **Send again…** | 05–06 | The last progress and warning about repeating an action or charge are readable. No prompt repeats. |
| Cancel, open the warning again and stop that group from the terminal. | 07 | The warning closes and the group offers no retry. The first three answers remain available. |
| Restart Lever. | 08 | Both clients keep the group stopped. The interrupted child still has its partial answer. |

### Review task messages

Run `lab/void/desktop_check.py --only task-messages` on its own. The
[scenario](scenarios/task_messages.py) uses a scripted Codex parent and two
scripted Codex children in the disposable guest. Both children have the
parent’s access. The scenario needs no account or live Model. It checks
`crowbar-agent tasks PARENT` before and after the decision. Only the
person's choice appears in `crowbar-agent decisions`. The scenario opens
that question with `crowbar-agent --resume CHILD`. Open
`drawer-messages-*.png` in order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Ask the parent to discuss the draft | 01 | Draft’s question and the parent’s answer appear together. The direct message names Examples. The group reply names Examples and credits Draft. Only Draft shows **Waiting for you**. |
| Ctrl+Shift+L | 02 | Draft asks which text it may quote. The parent has made no choice. |
| Alt+1 | 03 | **Published draft** answers the request in Draft. Check that the answer is readable. |
| Alt+Left | 04 | The parent opens again with the discussion, both completed tasks and no pending decision. |

### Visit a child's workspace

Run `lab/void/desktop_check.py --only task-workspace` on its own. The
[scenario](scenarios/task_workspace.py) uses a [scripted Codex
session](scenarios/task_workspace_turn.py) to give two tasks in the disposable
guest. The children start Editor and Files through the installed actions.
It needs no account or live Model. Open `drawer-workspace-*.png` in order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Type **Keep the notes**. | 01 | Draft and Sources each show **Visit**, **Preview** and **Bring here**. The draft is unsent. |
| Choose **Preview** in each row. Scroll both rows out of view and back down to the latest reply. | 02 | Draft shows Editor and Sources shows Files. Each has its own **Hide preview**. There are no shares on the draft. |
| Choose the picture under Sources. | 03 | Files appears beside the parent. The row offers a way back to the numbered workspace. Editor stays in its own preview. |
| Choose **Back** with the workspace number. | 04 | The same rows are at the same heights. The message box still holds the draft. |
| Hide both previews, scroll up a step and use **Visit** and **Back**. Type ** here**, visit Sources again and choose **Bring here** beside Files. | 05 | Files arrives on the personal workspace. Draft still offers **Visit**. Both rows still open their conversations. |
| Open the Sources row. | 06 | The child shows the result of opening Files. Escape takes you back to the parent and the continued draft. |

The check compares live window IDs, owners and workspace numbers with the
assignment receipts. The parent and child read `desktop_context` after the
move. The parent’s attempt to send a key to Files needs its own share,
which the check declines. The scripted Agent visits Editor, returns and
brings it over. It also tries a mismatched task, an already moved window
and a closed window. None may redirect input.

### Compare versions

Run `lab/void/desktop_check.py --only alternatives` on its own. The
[scenario](scenarios/alternatives.py) uses a [scripted Codex
session](scenarios/alternatives_turn.py) in the disposable guest. It needs
no account or live Model. Three threads edit separate copies of a short
guide with an uncommitted paragraph and an untracked file. They open the
real Editor on their own workspaces. Open `drawer-alternatives-*.png` in
order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Type **Keep the map** and use **Visit** and **Back** on each row. | 01–03 | Each Editor has a different last line. The draft and the parent stay in the drawer. Back returns to the same numbered workspace. |
| Choose **Compare versions**. | 04 | The group shares a starting point. Each row gives its own answer, changed file and actions. |
| Press Tab twice and Enter. Send **Mention the tide**. | 05 | The first child answers in its own thread. Escape returns to the parent and its draft. |
| Compare again. Press Tab and Space. | 06 | The first version has a second turn. **Deselect** and **Save choice** are available. The choice is still local to the drawer. |
| Choose **Save choice**. | 07 | Check the saved turn number and the message that the files are unchanged. |
| Visit the chosen ending and return. Close the second Editor. Restart Lever and read `crowbar-agent versions`. Compare again. Tab six times and press Enter to review the second copy, then review unique work. | 08 | The terminal and drawer agree. The warning names the second copy’s unique work. **Keep** and **Discard and remove** are separate. |
| Press Escape. Repeat that review and confirm discard. Switch to light colors and 20 px text, compare again and press Tab. | 09 | The second copy is gone. Its assignment stays readable. The first choice remains. Check that focus, wrapping and controls fit. |
| Correct the goal in the terminal. Press Ctrl+Shift+G, then A. Open the first thread and press Alt+Left. | 10–11 | The earlier choice is visible. The new instructions need another choice. Back returns to the same goal and draft. |
| Press A and choose the first and third versions. Save, compare and keep the tide ending and the separate ticket note. | 12–14 | Both turns and their copies are identifiable. The competing ending stays out. The preview leaves the guide untouched. |
| Apply the selection, review the saved result and run **Check the guide**. Press Escape. | 15–18 | The applied result starts unverified. The successful check names the original folder and the corrected goal. Back shows the evidence at that goal. |
| Narrow the drawer to 360 pixels. Reopen the choice, Tab to the first thread, open it and widen the drawer. | 19–23 | The choice fits at the narrow width. The thread stays open at 744, 792, 984 and 1,032 pixels. |
| Press Alt+Left and Escape. Press Ctrl+O, Ctrl+Shift+G and A. Tab to the first version. Dock the window and type in the draft. | 24 | The same choice opens in the Agent window. The first key reaches the parent’s draft after returning. |

The route checks the window IDs, workspace owners, starting points, draft,
grants, recorded turns and file contents. An edit in one version leaves
both siblings and the original intact. Closing the discard question keeps
every copy. Closing one Editor changes no choice. The
[goal check](scenarios/goal_versions.py) compares the surviving files
with the versions that were reviewed and checks both selected changes
in the original folder.

### Check Auto across harnesses

Use the [delegate copy scenario](scenarios/delegate_copies.py) as a
starting point for a scripted check in a disposable guest. Use a new
project and isolated settings for each run. Script the harness sessions
and their own caller evidence locally. Use no account, live Model or
personal project. Record each prompt's thread, harness, mode and task
alongside the numbered drawer captures.

1. Run once each with Claude Code, Codex and Antigravity as the Auto
   parent. Leave delegation set to whenever useful. Give the other two
   harnesses one task each in the project folder. Expect both prompts
   without a Request, in Auto (`workspace-write+automatic` on Codex).
   Repeat with an explicit read-only task and check its narrower tools.
2. In a fresh parent turn give just one of the other two a copy of the
   current files. Name one text file in the assignment. Have the child
   edit and report it, then finish. Have the parent call `integrate_task`
   to compare, select the edit, preview and apply that digest. Check the
   original, the untouched copy, the saved point and the recovery preview.
   Replay the digest and check that no second write occurs. Running a
   saved project action must still wait for an answer.
3. Give OpenCode work from Auto. Capture the warning about Full access
   without review. Leave it unanswered and check that no brief arrives.
   Decline, retry and allow for this thread. Check two successive Full
   access prompts and just one approval. Give work from a fork and expect
   its own Request. Leave Auto and return to it in the original thread.
   Check the next assignment asks again.
4. Move between the three Auto harnesses and send a message after each
   move. Check the confirmed mode at the first prompt. Move to OpenCode
   and check that sending waits for a choice of access. Save the request
   counts and the compared, applied and recovered text with the captures.

### Review delegates in copies

Run `lab/void/desktop_check.py --only delegate-copies` on its own. The
[scenario](scenarios/delegate_copies.py) makes a small Git project with an
uncommitted edit and an untracked file. A scripted Codex parent with Full
access gives the work, and Lever is set to ask first. The delegates are
scripted Codex sessions that run real commands. It needs no account or live
Model. Open `drawer-copies-*.png` in order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Ask the parent to give a repair and a plan | 01 | The card names the project folder for both. **Allow in separate copies** stands between **Allow once** and **Decline**, with Alt+2. |
| Alt+2 | 02 | Both rows say **Own copy**. The finished one names the file that its command changed, without a warning, and directs you to saved results. |
| Click the finished row | 03 | The header names the access and the copy. |
| Point at **Own copy** in the header | 04 | The tooltip names the project, the copy's folder and branch, what it was made from and what it lacks. |
| Escape. Let the plan end. Add the second version and edit the original. **Review copies → Compare changes**, Tab and Enter, **Preview** | 04a-0, 04a-1 | Keep nine from the repair and the gate from the other version. The project still has the later ticket instructions. |
| Escape | 04a-2 | The parent and unsent draft return. The project still says noon. |
| Ctrl+Shift+G, P. Select both copies and repeat the selection. Shift+Tab, Enter | 04a-3, 04a-4 | **Apply selection** has focus. The result names the goal revision, original folder, both copies and recovery point. No project check has run. |
| Enter on **Review result**. Tab and Enter on **Run check**. Escape | 04a-5, 04a-6, 04a-6-goal | Review the command. Check **Verified in project** for that command and the stopping point on the open goal. |
| Escape. Add a sentence. **Review copies → Saved results → Review result**. Shift+Tab, Enter | 04a-7, 04a-8 | **Recover files** puts back the earlier time and place, keeping both later edits. |
| Escape. Click **Review copies** | 04a | Each copy names its thread, disk use, branch and unique work in `chapter.txt`. |
| Click **Review unique work** | 04b | Check the warning and the separate **Discard and remove** and **Keep** buttons. |
| Escape. Repeat the review, click **Discard and remove**, then **Close** | 04c | Both tasks say **Copy removed**. Both results are still readable. |
| Ask for a check of the project folder and for a copy to compare with a commit that isn't there. Alt+1 | 05 | The first row says **Project folder**. The second is refused with its reason and names no place. |
| Type a draft, then ask for a copy of the project with 120,000 more files. Alt+1 | 06 | The turn says in muted text above **Working** that Lever prepares a copy. **Stop** is there and the draft stays in the message box. |
| Click **Stop** | 07 | The turn has stopped with no task and no longer names a copy. The draft is still there. |
| Open the Handout conversation after applying the text and image in the terminal. Ctrl+Shift+G, V, Escape | 08–10 | Check the selected and checked revisions, the failed earlier check, both files and the return to the same goal. |

`results.json` has the checks on the files. The repair passes its check in the
first copy and changes nothing else there. The [selection check](scenarios/copy_integration.py)
gives the second copy another time and meeting place. It verifies the
same selections and saved check in the terminal, the intervening edits
in the original, the unchanged Git index and both copies. The
[goal check](scenarios/goal_integration.py) also tries a document and a
picture in an ordinary folder. It rejects competing images and a stale
preview, keeps a failed command on record, and checks the same point
again for revised instructions without reapplying the files. After recovery
the same ferry check fails again in the project. Escape keeps both copies.
Confirming the loss removes both and keeps the saved selection, check and
task answers. A new message goes to a new thread. The refused and the
stopped task send no brief and leave no copy. The route fails when the
header shows no tooltip about the copy.

### Review stopping a task group

Run `lab/void/desktop_check.py --only group-stop` on its own. The
[scenario](scenarios/group_stop.py) uses a scripted Codex harness in
the disposable guest. It needs no account or live Model.

Open `drawer-group-*.png` in order. In 01, find **Pause group** and
**Stop group** beside the group for the draft. In 01a, check that
**Resume group** replaces Pause, the running task explains that it
can’t pause and the other group still offers Pause. In 01b, check that
both groups offer Pause and the saved answer remains.
In 02, check the completed answer and the
stopped task. The other group keeps working. In 03, check its one
return. In 04, compare the same answers after restarting Lever and
repeating Stop. Check `results.json` for the matching terminal outcomes.

The last three captures show a second parent with one delegate. In 05,
the person has made that delegate independent. **Return pending** and
**Stop group** refer to the report. In 06, the group has stopped and the
independent thread is still working. In 07, it has finished. The parent
has no new turn. In the terminal, `tasks` lists the completed child.
Opening it with `--resume` shows the answer from 07.

### Review Side

Run `lab/void/desktop_check.py --only side` on its own. The
[scenario](scenarios/side.py) runs the shell and Lever against the
[scripted Codex app server](../../lever/tests/suite/codex_stub.py) in
the disposable guest. It restores the guest’s Lever settings on exit.
The script supplies the account, Models, access reports, answers and
native history. It needs no sign-in or live Model.

Open `drawer-side-*.png` in order. Check the selected text, the first
keystroke after each switch and the space around Back and Stop.

| Input | Frames | What to look for |
| --- | --- | --- |
| `/side`, `/btw Why`, clear and go Back, then drag across a link and choose **Ask in Side** | 01 | The empty questions left no thread. Only the selected passage is staged in Side. |
| Type a question, send it, then select part of the answer and choose **Add to conversation** | 02–03 | Side identifies a native copy. The quote and the answer each show the linked thread’s title and status. The parent’s draft and the new quote are together, still unsent. |
| Start work on the parent, ask two more questions with **Side**, go Back and switch between them | 04 | The narrow drawer has Back. Each Side shows the parent’s access, the shared folder and a handoff of recent parent text. |
| Widen with Ctrl+Alt+Left | 05–06 | Parent and Side have separate Stop controls. When the list fits too, attached questions stay under the parent. |
| Choose **Make independent**, confirm, stop the parent, then stop the independent thread separately | 07 | The confirmation explains which work continues. Check the saved states in `results.json`. |
| Restart the shell, reopen parent details and search for `wait` | 08–09 | Both attached questions survive. The person can also find the promoted thread in search. |
| Ask in Side when the adapter reports access it was not given | 10 | The failed start is visible. The script verifies that the adapter received neither the question nor its handoff. |
| Open Side in a managed copy, send and follow up from the terminal socket | 11–12 | The narrow draft and answer identify the shared copy. The terminal lists its parent. Both prompts reach the harness in the same folder. Check Light with 20 px text. |
| Choose **Make independent**, cancel and go Back | 13 | The confirmation says edits stay shared. Back restores the parent’s unsent draft. |

### Review a thread link

Run `lab/void/desktop_check.py --only thread-links`. The
[scenario](scenarios/thread_links.py) starts two threads on the local
scripted Model. It echoes a message with two thread links. The person's
message keeps the Markdown. In the answer, check the title and status of
the first link and the muted missing thread in `drawer-links-01-answer.png`.
The first title changes while the answer stays open. In 02, press Shift+Tab
three times from the draft to pass the reply menu and **Copy reply**.
Check the outline on the link. Enter opens the target in 03.
The check returns to the draft, clicks the link and verifies the same
target. In 04, both links should be muted after deletion. Check
`results.json` for the saved draft, original Markdown in the transcript
and message count.

### Review a file link

Run `lab/void/desktop_check.py --only file-links`. The
[scenario](scenarios/file_links.py) uses a local scripted Model in a
folder with a document, a ZIP archive, a subfolder, a script and a link
to a desktop entry. Open `drawer-file-links-*.png` in order.

| Input | Frames | What to look for |
| --- | --- | --- |
| Type a draft, press Shift+Tab three times, then Shift+F10 | 01–02 | Readable paths and a focused menu with Open, Show in Files and Copy path |
| Choose Show in Files on the bundle, then click Notes | 03–04 | Files selects `pages.zip` without extracting it. Editor opens `Reading list.txt`. |
| Click the folder, script and shortcut links | 05–07 | Files opens the right folder, then selects the two items. The check copies each selection's full path and checks that neither ran. |
| Click the missing link and choose Copy path | 08 | The notice explains what is missing. The clipboard gets the resolved path with its space and without the line number. The draft remains unsent. |

### Review changes during a turn

Run `lab/void/desktop_check.py --only turn-changes`. The
[scenario](scenarios/turn_changes.py) opens an ordinary folder and
starts a thread there. OpenCode runs one shell command from the local
scripted Model. It rewrites a chapter twice, restores the notes and adds
a binary map. A second turn answers a question without writing files.
Open `drawer-changes-*.png` in order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Ctrl+Alt+Right twice and type a draft | 01-thread | At 360 pixels wide the project row offers Changes. No file details interrupt the conversation. |
| Click Changes | 02-files | The separate view shows two changed files. The chapter path is readable and the map is marked binary. The restored notes are absent. |
| Click the next turn | 03-empty | The second turn reports no changes. The draft stays in place. |
| Click the previous turn and open the chapter | 04-diff | The departure changes from dawn to noon. Check the line markers, wrapping and keyboard focus. |
| Press Esc | 05-returned | The same conversation and unsent draft return. |
| Edit the chapter again outside the thread, restart Lever and reopen the diff | 06-restored | The same two lines remain. Check `results.json` for the saved comparison and that no harness started. |
| Click Back to thread, send the draft, open Changes and select the first file | 07-layout | The long path and paragraph wrap, the status remains visible, and the list includes a deletion and nine added pages. |
| Press End and open the last page | 08-last | The chapter folds. The last page and its added line appear above the composer. |
| Press Shift+Tab and Enter | 09-keyboard | The preceding file opens and the keyboard focus ring stays on its header. |

### Undo selected changes

Run `lab/void/desktop_check.py --only selective-undo`. The
[scenario](scenarios/selective_undo.py) uses the scripted Codex harness
in a disposable guest. Two tasks report separate edits. The harness
records **Send proof** without sending anything. A later edit changes
another line in the chapter. Open `drawer-undo-*.png` in order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Open Changes and Preview undo | 01-choices | Turn, thread, group and both tasks are reachable. |
| Tab to the group and press Enter | 02-group | The chapter keeps later edits, the key can go back and the outside effect remains. |
| Press Esc | 03-cancel | The comparison returns with focus on **Preview undo**. All three files remain as they were. |
| Press Enter, choose the group again, edit the key elsewhere, then confirm by keyboard | 04-conflict | Nothing went back. The new preview leaves the key in place and agrees with the terminal. |
| Tab to confirm and press Enter | 05-result | Only the chapter went back. Its later line and the unrelated file remain. |
| Review taking the undo back | 06-take-back | The saved restore lists only the chapter and offers no link back to itself. |
| Confirm by keyboard | 07-returned | The chapter edit is back. The key and later work are untouched. |

### Review a fork

Run `lab/void/desktop_check.py --only forks`. The
[scenario](scenarios/forks.py) uses OpenCode with a local scripted Model
in a disposable Git project. It grants the source a clipboard Share and
a root allowance through the drawer, then turns both off. The scripted
commands only print a fixed word. Open `drawer-forks-*.png` in order.

| Input | Frames | What to look for |
| --- | --- | --- |
| Open the thread menu and try Ctrl+K before answering the first request. | 01 | Fork is dimmed and explains why. The request still waits. |
| Allow the first command, correct Monday to Tuesday and leave a later command waiting. Type a draft, then use Ctrl+K and Fork. | 02 → 03 | Fork names reply 2. The independent thread ends on Tuesday with a source link, an empty message box and a notice about missing context. |
| Follow the source link, finish the command, then open the menu on reply 1 and choose **Branch from here**. | 04 → 05 | The menu belongs to Monday. The copy chooser names the project folder and explains when a Git branch is created. |
| Choose **Create and use a copy** before sending. | 06 | The chosen folder is separate. The original thread still has its draft and allowances. |
| Stop a new source turn, restart Lever and the shell, and follow both links for each thread. Send the first message in each. | 07 → 10 | Both jumps land on the selected answer. Only the latest fork includes Tuesday. Neither includes Friday. Each new answer appears in its own thread. |

Check `results.json` for the unchanged files and Git branches before
explicit copy creation, the source's request and allowances, and the
two bounded handoffs. The scripted Codex protocol check runs separately
with `cargo test --locked --all-features -p crowbar-lever --test suite codex::forks`.
The in-process check for queued work, retry and Stop is
`cargo test --locked --all-features -p crowbar-lever --test in_process service_in_process::forks`.

### Review project history

```sh
lab/void/desktop_check.py --only project-history
```

The [scenario](scenarios/project_history.py) uses OpenCode and a local
scripted Model. It seeds three completed threads in an empty disposable
store, opens CrowbarOS and Manuscript, then sends a question at home and
another in CrowbarOS. Inspect the four `drawer-*.png` frames in order.

| Input | Frame | What to look for |
| --- | --- | --- |
| Ctrl+L, unfold CrowbarOS and Manuscript | 01-person | The person can reach all five threads, including the two questions at home. |
| Open Chapter notes | 02-source | A single code block in Manuscript has a sentence on either side. Check the Copy control. |
| Copy the block, Ctrl+L, open the CrowbarOS question, Ctrl+V | 03-selected | Only “A blue heron” is in the composer. Check the destination and keyboard focus. |
| Enter | 04-refused | The selected text is sent. The Agent cannot open the Manuscript thread named by its earlier link. |

In `results.json`, compare the person's five rows with the Agent's two
in CrowbarOS and one at home. Check that a saved route in CrowbarOS is
readable, becomes unavailable with an overlapping root, returns after
the person chooses CrowbarOS and disappears on archive and deletion.
The scenario checks the scripted Model's new requests and tool results.
Keep raw logs local. Pair this with Lever's in-process history and
assignment tests for session replacement, Stop and task returns.

### Review project moves and folder recovery

```sh
lab/void/desktop_check.py --only project-moves
```

The [scenario](scenarios/project_moves.py) runs OpenCode with a local
scripted Model in a disposable guest. Open `drawer-moves-*.png` in order.
The manuscript starts in a subfolder. Each repository gives the harness
a different instruction through `AGENTS.md`. Only matching instructions
let the scripted Model ask the shell for `pwd`. When Ask first pauses
that command, the scenario answers **Allow once** for that turn alone.

| Input | Frame | What to look for |
| --- | --- | --- |
| Copy the code block, Ctrl+Shift+M, Edition, Paste excerpt | 01-compare | Both paths, who can read the history and the chosen line “A blue heron”. |
| Start fresh there, type a question | 02-draft | Edition and one quote. Neither adjacent sentence, no attachment and no send yet. |
| Send, return to Chapter notes, grant a clipboard allowance and move to Edition | 03-undo | The new destination and Undo. No active allowance. Undo returns to the manuscript subfolder. |
| Move again through a relay that drops the saved reply, reconnect and restart Lever | 04-restarted | One Chapter notes thread with its original history, in Edition. |
| Take Edition away and press Try again | 05-missing | A readable error, the recovery choices and no new folder. Restore Edition and retry. |
| Rename Edition, choose Locate folder and visit the renamed folder | 06-locate | Review the old and new paths before accepting the same folder. |
| Put a different folder at the saved path and press Try again | 07-replaced | The drawer refuses the replacement. |
| Choose Change folder and review the replacement | 08-change | The review calls out the different folder at the same path. |
| Confirm and continue Chapter notes | 09-recovered | The saved conversation and the working folder returned by the latest turn. |

Check `results.json` for the separate first send, the old and new
projects’ access to the same reference, the unchanged file, thread IDs
and turn counts across the interruption, and each working folder.
The relay records operation names and the moved thread ID locally.
Taking a folder away uses a rename in the guest. This exercises a
missing path and its return without unplugging a physical drive.
Pair the run with Lever’s in-process `history::moves` tests for queued
work, limits, held waits, shared folders and transaction rollback.

### Review a Screenshot change

Run `lab/void/desktop_check.py --only screenshot`. In both Dark and Light,
compare these frames over Calculator with their saved regions.

| Input | Frames | What to look for |
| --- | --- | --- |
| Print, hold Alt, release it, press Z and scroll up near the corner | `initial-guides`, `loupe`, `loupe-edge` | The two guides meet at the pointer before it moves. The loupe flips inside the screen with a readable color, coordinates and zoom. |
| M, Right, Enter, Enter, Shift+Right, Right, Shift+Down, Up, Enter | `anchored`, `keyboard-saved` | The 11 × 9 native pixels match the live dimensions. C in a fresh picker copies the color of the first pixel. |
| Hold Space while dragging, then release | `region-overlay`, `region-saved` | The box moves without resizing. Controls and thumbnails stay out of the drag. |
| Edit first, A, D, drag, undo and redo | `arrow-options`, `editor`, `edited-saved` | Tool groups and contextual styles fit above the picture. The redaction stays opaque in the PNG. |
| Shift+Print, undo, redo, Escape, hover for over five seconds, Ask | `recalled*`, `hovered-notice`, `notice-quote` | Undo reveals the image. Redo covers it. The preview stays open under the pointer and Quote shows the edited picture. |
| Super+Shift+E, then Edit Last Screenshot in the launcher | `super-recall`, `launcher-recall` | Both open the same edit. |
| W or D, then capture | `window-overlay`, `display-overlay`, saved PNGs | No guides in either mode. Check bounds and for controls in the output. |
| Print, click the third thumbnail, Escape, then Pin in the preview | `recents`, `thumbnail-recall`, `pin-notice` | The strip has five entries. The edit is intact on the card and Calculator keeps focus. |
| Super+2, Super+1, click Calculator, Print, Ctrl+A | `pin-workspace`, `with-pin-saved` | The card stays above windows. Clicks outside it reach Calculator. The next screenshot includes the card. |
| Edit a second region, redact its center and press Ctrl+P | `pin-two`, `pin-controls` | The new card sits beside the first. Only the hovered card has controls. |
| Edit, undo, Escape, then Edit, redo, Enter | `pin-undone`, `pin-redone` | The picture changes in place without creating a file. |
| Copy, Save, Ask, Escape | `pin-saved`, `pin-quote` | The file matches the full-size clipboard PNG. Quote previews the same edit. |
| Drag the second card, scroll both ways, double-click | `pin-motion.mp4`, `pin-moved`, `pin-zoom-in`, `pin-zoom-out`, `pin-reset` | The redaction follows the pointer throughout the drag. The card zooms about the pointer and returns to 100%. |
| Lock, unlock, Shift+Print, middle-click one pin, click the other and press Escape | `pin-focused`, `locked`, `empty-recall`, `pin-unfocused`, `pin-closed` | Both cards disappear on lock and return in place without the focus ring. Recall reports **No recent screenshot**. Each close restores Calculator focus. |

The check compares each saved PNG with the clipboard, checks its dimensions
and waits for focus to return to Calculator. Cancel and Edit first must leave
the screenshot folder alone. In the area and edited Quote captures, check
the region coordinates, preview and redaction. Escape returns to Calculator
with no extra file.

### Review an Editor change

```sh
lab/void/desktop_check.py --only editor
```

The [scenario](scenarios/documents.py) opens a temporary Markdown note
through its desktop file association. Inspect `editor-*.png` in order in
the printed run directory on the default 1280 × 960 Dark desktop.

| Input | Frames | What to look for |
| --- | --- | --- |
| Open `notes.md`, Ctrl+H, type `draft`, Enter, type `ready` | 01 → 02 | The note has a heading and two bullets. The replacement field has focus and the note still says `draft`. |
| Enter, Ctrl+W | 03 → 04 | Line 3 says `ready`. The tab has an unsaved dot. The close prompt names the file and offers Cancel and Discard. |
| Esc, Ctrl+Shift+P | 05 | The draft survives. Preview shows a heading, bold status and both bullets without Markdown punctuation. |
| Ctrl+Shift+P, Ctrl+S, Ctrl+W, reopen | 06 → 07 | The dot clears, Save confirms the file name and the edited source returns with line numbers. |

Check `results.json` for focus, unchanged bytes before Save and the exact
saved note. Ctrl+A and Ctrl+C read the reopened buffer through the desktop
clipboard. The full desktop check covers plain text in both themes.

### Review a Recording change

Run `lab/void/desktop_check.py --only recording`. It records with
Super+Print in Dark and Light and with `crowbar record`, reads each file
with `ffprobe` and compares frames from it with the display. A scripted Model
then has the Agent record for its thread
([`agent_recordings.py`](scenarios/agent_recordings.py)). A capture that
ends in `frame` comes from the video. The others show the display.

| Input | Captures | What to see |
| --- | --- | --- |
| Super+Print, W, D | `region`, `window`, `display` | The picker offers Region, Window and Display with Show pointer |
| Enter, then Escape | `countdown` | A small card counts down. Escape records nothing. |
| Super+Print, Ctrl+A, wait, a notification, Super+Print | `mark`, `frame`, `card`, `saved` | The display shows the mark and the notification. The frame has neither. The recording's card has a frame, the length and the size. |
| `crowbar record start` twice, Stop on the mark | `from-a-terminal` | The same mark shows. The second start is refused. |
| Drag a region, Enter, Enter | `region-drawn` | The second Enter skips the countdown |
| Record a covered window, then close it | `window-covered`, `window-frame` | The frame holds that window alone |
| Record, a notification, Print | `print-overlay`, `print-frame` | The display shows Screenshot over its frozen picture with the card. The frame has neither. |
| Super+F, record, Super+Print | `fullscreen-mark`, `fullscreen-frame` | The floating mark shows on the display and is not in the frame |
| Sound, the menu, a pause and Discard | `sound-*`, `discarded` | Each beep comes with its flash, the pause is absent, a lost microphone is said, and the menu is readable |
| Two cameras that are programs, B, Shift+B, Ctrl+A | `camera-choice`, `camera-switched-on`, `camera-count` | The picker offers both. The person sees themselves, mirrored, before the countdown is over |
| Move camera and its keys, a drag, a drag of its edge | `camera-corner`, `camera-keys`, `camera-by-keyboard`, `camera-by-pointer`, `camera-larger` | Each `-frame` has the bubble once, at the same place and size, and not mirrored |
| A pause, a camera that is unplugged, the switch | `camera-paused`, `camera-lost`, `camera-lost-menu`, `camera-none-once-lost` | The bubble goes with the camera and the recording goes on |
| A region, and a window that moves and is resized, with a camera | `camera-region*`, `camera-window*` | The bubble stays inside and goes along |
| The camera's surfaces in the dark theme | `dark-camera*` | They are as readable as in the light one. The menu's row for the camera has the keys once it is lost |
| A camera that answers nobody for a while | `camera-slow-waits`, `camera-slow-begun`, `camera-slow-joins` | The countdown says that it waits, and the mark that the camera is on. Enter starts the recording, and the bubble joins it |
| A shell that is stopped while the camera is on, and while a pause ends | `camera-shell-stood` | The camera's own log says that it was let go of, and that it was not opened again |
| The bubble dragged onto the mark, and Stop | `camera-under-the-mark` | The mark is over the bubble, and Stop saves |
| The display's scale from 100% to 150% while it is recorded | `camera-at-100`, `camera-at-150` | The bubble stays on the display, and each `-frame` has it at the same place |
| The countdown on a display of 320 by 240 | `camera-narrow-count`, `camera-narrow-waits` | The words fit, and the second says that it waits for the camera |
| Super+Print with the drawer open, at its usual width and wider, then the drawer away | `camera-beside-drawer-*` | The whole bubble is left of the drawer from the countdown on, and stays there once the drawer goes. Each `-frame` has it at the same place |
| The drawer over the bubble, and a thread's ask | `camera-drawer`, `camera-ask` | The ask is drawn on the drawer |
| A thread that captures the display while the camera is on | `camera-share-asked`, `camera-shared` | The second is what the thread was given. It has the dock and no bubble |
| A lock in the countdown and in a recording, with a camera | `camera-locked-*` | The camera's own log says it was let go of |
| A program that a process in a thread's group has the person's bus start | None. The log has each reply | The recorder refuses it start, stop, discard, pause, microphone, status and follow. A notification shows, and `crowbar record` works after it |
| Lock while recording | `locked`, `locked-card`, `lock-last-frame` | The lock screen shows no card. Unlocking does. The last frame is the desktop. |
| Kill the recorder, fill the disk | `after-kill` | The footage is kept and the mark clears |
| Copy on the card, Ctrl+V in Files and Chromium | `card-copied`, `pasted-in-files` | The app keeps the keyboard and gets the file |
| Delete on the card | `card-deleted` | The card says **Moved to Trash** and has no actions |
| Trim on the card, the arrows, Tab, Ctrl+S | `trim-opened`, `trim-start`, `trim-end`, `trim-saved`, and `trim` in Dark | The picture is the frame at the handle that moved. The new file has the chosen frames and no other. |
| Ctrl+Shift+T, a cut, Escape, then **Replace original** | `trim-asks`, `trim-replace`, `trim-replaced` | Leaving asks first. The new file has the name and the original is in the Trash. |
| Trim a video that hides its opening, as phones write them, then → three times | `trim-hidden`, `trim-hidden-start` | The bars count the frame at the handle. The new file has neither the hidden nor the cut frames. |
| Save a two minute video, make the window as small as it gets, then Enter | `trim-saving`, `trim-small`, `trim-stopped`, `trim-small-asks` | A percentage and the time left show, and every control is whole. Cancel leaves only the original. |
| Record with 20 px text | `large-text-card` | All five actions are readable |
| Ask on the card, Ctrl+Enter, a question, Enter | `ask`, `ask-draft` | Quote shows the file, its length and four stills. The scripted Model gets them only after the last Enter. |
| Open on the card, then the file in Chromium | `in-viewer`, `in-chromium` | Both play it |
| Record, lock, kill the shell, unlock | `shell-gone` | A notification says where the file is, and no card does |
| Record a second display 360 pixels wide | `narrow-card`, `wide-without` | The card fits the narrow display and is not on the pointer's |
| Record a window, drag it to the second display, `crowbar record pause`, Super+Print | `moved-card`, `moved-narrow-without` | The card is on the display the recording was started from |
| The Agent records a window with **Record once**, then is told **Not now** | `agent-recording-window-*`, `mark`, `menu`, `in-thread` | The card says there is no sound. The window has the outline and the mark's **Stop** is clear of the drawer. The thread offers the file. |
| The Agent records the display and what it plays with **Allow in thread**, and the person takes the sound back | `agent-recording-display-*`, `allowed` | The next recording asks nothing. It ends when one of its shares does. |
| The Agent records a window with the sound it may record already | `agent-recording-window-heard-card` | The card says that everything the desktop plays is recorded, calls included |
| YOLO mode is on and the Agent asks for the microphone | `agent-recording-yolo-ask`, `microphone-*` | The ask still shows, and Enter alone does not answer it. Its tone is in the file only after a yes. |
| The desktop locks, and Super+Print, while the Agent records | `agent-recording-lock-last-frame`, `mark-named`, `stopped` | Each saves the file. With the drawer away the mark names the thread, and the notice says that Super+Print stopped the Agent's |
| The Agent's recording begins while the picker is open with **Camera** on, then Ctrl+A | `agent-recording-beside-picker`, `beside-countdown`, `made-way`, `made-way-camera` | The picker stays, with the outline over it. The mark is back during the countdown, and the camera is off. The Agent's is saved once the person's own begins and the notice says so. With the drawer away the person sees themselves. |

The guest has no GPU encoder, so it records through the CPU. Its cameras are
[`usb_camera.py`](../../base/checks/usb_camera.py), which the kernel takes for a
USB camera and which logs when it is opened and let go of.

### Review a Viewer change

```sh
lab/void/desktop_check.py --only viewer
```

The [scenario](scenarios/documents.py) opens the [lab fixtures](scenarios/apps.py)
through the desktop file associations on the default 1280 × 960 Dark desktop.
Open `viewer-*.png` in order and compare them with `results.json`.

| Input | Frames | What to look for |
| --- | --- | --- |
| Open `sample.png`, Ctrl+R, Ctrl+I | 01 → 02 | The gold band moves from the right to the bottom. Image tools lists the source dimensions. Ctrl+C copies a 200 × 320 PNG. |
| Ctrl+I, Right | 03 | The panel closes. A blue portrait replaces the gradient and the title names `sibling.png`. |
| Open `sample.pdf`, Ctrl+T, Esc, Ctrl+F, type `CrowbarOS`, Enter | 04 → 05 | The first page and thumbnails load. The page fits beside the text panel and the counter reads 1 / 24. |
| Esc, F3 | 06 | The surrounding text changes and the active highlight moves between the two occurrences on page one. |
| Ctrl+G, type `12`, Enter, Ctrl+Shift+C | 07 | Thumbnails 9 through 12 all show page images with no “Loading…” placeholders. The selection, page heading, text panel and copied text agree on page 12. |

In each theme, check frames 08–13. Ask Agent shows the path. Ctrl+I
attaches the gold-banded picture, then removes it. Ctrl+Shift+L, Right,
Shift+Down and Enter quote a cropped area. Escape returns to Markup.
A black redaction must appear in the picture and in the next Quote preview.
Dismiss each preview without staging it. In Light, press Ctrl+Shift+P
and save a copy. Check for both the black mark and the gold band in the
Theme Studio wallpaper thumbnail. In frames 14–16, drag across the
PDF heading. Check the cropped preview, page number and region in Quote.

In frames 17–18, drag across “A quiet place” on the page and copy it.
Shift+Right extends the selection to “to”. Ask Agent shows those four words
with the page number. In frame 19, seven zoom steps
reach 300%. Check the letter edges and the joins between tiles. In frames
20–21, switch to Light and press Ctrl+Shift+O to open the outline.
Clicking **Final chapter** shows page 12 and highlights the matching
bookmark. Close and reopen the outline. Up, Enter returns to the first
page.

In frames 22–30, Fill & Sign imports a synthetic ink stroke on paper.
Two Left presses change the paper threshold. The stroke, text box and date
sit above the heading in Dark and Light. Files suggests `sample-signed.pdf`.
The copied PDF reopens with all three items in place. Check the source
hash, the private library permissions and the extracted text in the log.

For the quiet controls, compare frames 01–10 in Dark and Light.
A wheel zoom should keep the gold stripe under the pointer. Press 0 and I
to see the whole picture and the camera model. Tab hides the controls and
F fills the display. Press ? to read the shortcuts. Each press of Esc
closes one layer, leaving Image tools open. Pin the wallpaper and return
to the theme wallpaper. Check the picture and the palette in Theme Studio
before discarding the draft.

In `viewer-folder-01` through `06`, enlarge and shrink the grid tiles,
open the first image and press Ctrl+M. Delete moves it to Trash and Ctrl+Z
restores it. Check the bytes and original location in the log. In 07–09,
Right follows the argument order. Replace the zoomed picture on disk.
**Updated · Compare** opens Swipe with the old picture on the left.
Press 1 to see the gold band beside the blue portrait.
In Light, frames 10–12 show a save on page 12. The heading turns green,
the clipboard includes the new title and Ctrl+Shift+D compares the pages.

Check that the picture and PDF windows have no playback library loaded.
In `viewer-player-01` through `03`, move across the first tile. Red turns
blue and then green without registering a player on MPRIS. In 04, press F
and then F6. Check that the window returns with a dashed outline on the
timeline. Shift+Right moves one second and F6 returns focus to the clip.
Hover over the timeline for a blue preview, then press Page Down to reach
the blue chapter. English captions appear over the French track. C hides
them. Check the forward and backward frame steps and the change in volume
from 150% to 145% in the log.

In `viewer-media-01` through `08`, start a red clip, seek five seconds
to blue, inspect the tracks and previews, copy and save the same frame,
then pin it as wallpaper. Check the time and blue pixels in Quote for
both a frame and a selected region. In Light, check the red frame
in Theme Studio and the separate audio window in frames 09–11.
In 12–13, Space starts the track, the clock advances and MPRIS pauses it.

Open the numbered `viewer-dark-compare-*.png` and
`viewer-light-compare-*.png` captures in order. The Lightbox compares the
two pictures and page 2 of the PDF.

| Input | Frames | What to look for |
| --- | --- | --- |
| Ctrl+=, Shift+Left | 01 → 02 | Both pictures zoom and pan together. |
| Ctrl+0, 2, drag the divider left | 03 → 04 | The blue portrait covers more of the gradient. |
| 3, Up twice, Space twice | 05 → 07 | The blend gives way to the blue portrait, then the gradient. |
| 4, X, Right, P | 08 | The grid shows the rejected gradient, the picked portrait and a PDF page. |
| Ctrl+Shift+A, Ctrl+I | 09 | The pick starts with the decision alone. Attaching the portrait shows it in Quote. |
| Escape, Ctrl+Shift+L, Right, Enter | 10 | Quote previews a crop of the picked portrait. Dismiss it without staging and return to the comparison. |

The full desktop check covers panning recordings, wallpaper persistence,
text selection and both themes.

## Review large originals

Run `lab/void/desktop_check.py --only viewer-originals` on a fresh build.
The guest makes a 100-megapixel poster, a 40,960-pixel-wide strip, a
scan over 64 MiB, a 2,100-frame GIF and a seekable movie with a sparse
tail beyond 256 GiB. The local scripted Model records whether a turn
contains pixels. No live Model is needed.

Open `viewer-originals-*.png` in order.

| Frames | What to check |
| --- | --- |
| 01–05 | Fit shows the poster. Actual size and pan reveal the fine pattern. Switching back and forth leaves the strip in focus. |
| 06–07 | The page action preserves the scan's alternating pixels. Zooming into the page reveals detail absent at Fit. |
| 08–10 | The GIF advances from blue to gold. The movie pauses on blue at five seconds. |
| 11–14 | Ask Agent offers the strip. Attach the picture and dismiss Quote. The original view stays in place. |
| 15–16 | Review and send a path alone. Neither Lever nor the scripted Model receives an image. |
| 17–21 | Select the far end. Only gold appears in Quote and in the sent thumbnail. The location is in source pixels. Check the thread and confirm before Send. |
| 22–24 | Attach the full poster and dismiss its preview without sending it. |
| 25–30 | Redact the pattern in Markup. The black rectangle lies between blue and gold in Quote. Dismiss the preview and undo the mark. |
| 31–33 | Rotate the poster clockwise and save a copy. Blue appears above gold. The copy keeps all 100 megapixels and the fine pattern. |

Check `desktop.log` for peak memory in KiB for opening, zooming, panning,
switching, the scan, animation, seeking, sharing, marking and rotating.
The lab budget is 1 GiB in each phase. Each sample adds the resident
memory of Viewer and its descendants to any increase in the space used
on the guest’s memory-backed `/tmp` since sampling began. The log also
gives each peak separately. The sampler counts shared pages in each
process. Other programs can affect `/tmp` and the 40 ms between reads
can hide short peaks. The check also
compares file lengths, allocated blocks and hashes before and after.
For the sparse movie it checks the data and the extent of the hole.

## Review Viewer actions

Run `lab/void/desktop_check.py --only viewer-actions`. The guest runs
`crowbar viewer` without a display to inspect pictures, documents and
movies, render a PDF crop, extract a movie frame and find a citation.
The Agent uses the lab's scripted local Model.

Open `viewer-actions-*.png` in order.

| Frames | What to look for |
| --- | --- |
| 01–03 | The same window moves from page 2 to the highlighted title on page 12 and a rectangle below the heading on page 3. |
| 04 | A jump during playback pauses on the blue frame at five seconds. |
| 04a–04b | The drawer offers a citation while page 2 remains visible. Activating the card highlights the title on page 12 without taking focus. |
| 05–06 | The thread offers **Inspect in Viewer**. Only a click opens the three drafts in Grid. |
| 07–09 | With a different draft active, Quote addresses the pick to Visual review. The decision stays in the composer until Send. |
| 10–11 | The person's workspace stays put while the thread opens the PDF. Visit the Agent workspace to see page 3. |

## Check visible work

Run `lab/void/desktop_check.py --only visual-work` from the repository
root. The guest uses a scripted Codex adapter with no sign-in or inference.
The [script](scenarios/visual_turn.py) gives the turn only `desktop_context`,
`capture_window` and `key` through Lever's Crowbar bridge. Viewer actions
are unavailable to this script. Fulcrum supplies the window images.

Open `visual-work-*.png` in order. The request is “Make the sky gold and
keep the hills green.” It goes straight to Lever while the person stays
in the Writing window.

| Frames | What to look for |
| --- | --- |
| 01, 03, 05, 07 | Writing keeps focus on the person's workspace throughout the edit. The landscape stays in the thread's own workspace. |
| 02 | The first fresh capture shows a blue sky, a pale sun and green hills. |
| 04 | The sky turns gold. The same edit turns the hills brown. |
| 06 | The hills return to green. Only the sky differs from the original. |
| 08 | Writing stays in place through an explicit opt-out, a pixel count and a request with no visual input. A click and P still reach it without moving the pointer. |

The [check](scenarios/visual_work.py) compares the captured pixels before
letting the script proceed. It allows up to three fresh captures per
state while the window redraws. Check `desktop.log` and `results.json` for
the window identity, focus, pointer events and the follow-up turns.
The script chooses the replies in those turns, so they show only that
the desktop stays undisturbed. They make no desktop calls. With capture withheld, the script
checks the saved dimensions and reports the colors as visually unverified.

<a id="review-a-desktop-assignment"></a>Last, the thread opens Editor and gives a
task to a child with the same access. The child tries to press a key in that
window. The check declines the child's own share request and confirms that the
key was refused.

This exercises [the completion rule](../../lever/README.md#checking-visible-work)
and the tools available to one thread. A scripted comparison cannot
tell us whether a live Model would notice or correct the defect.

## Lab tools

| Path | Contents |
| --- | --- |
| `compositor_check.py` | The check of the [compositor](../../compositor/README.md) on a TTY in Base's image |
| `live_session.py` | Runs and drives a [live session](#drive-a-live-session), with `live_input.py` for its keyboard and pointer, `live_tree.py` for the controls of apps, `live_wire.py` for the Wayland messages both need, `live_picture.py` to read captured frames, `live_accounts.py` for sign-in, `live_compare.py` for pairs of pictures, `live_clock.c` for the time of day, `live_launcher.c` to start the launcher, `live_script.json` for the scripted harness and `live_drawer.txt` and `live_settings.txt` as steps to play |
| `desktop_check.py` | Thin CLI orchestrator for the desktop check and Base boot checks, on a fresh copy of Base's image, with retained diagnostics |
| `desktop_session.py` | Deep `DesktopSession` guest driver: QMP input/captures, pixel/region checks, IPC queries, `~/.config` backup/restore, and diagnostics |
| `launch_timing.py`, `launch_report.py` | Measures app launch times (through the launcher service, directly via `crowbar-launcher as-app`, and cold with dropped page cache) and shell launcher open times (idle and stalled) from Fulcrum's `first frame shown:` and `layer <namespace> shown again` log lines, writing `launch-timing.json` |
| `quiet.py` | Reads this host's CPU, memory and I/O pressure for the launch, interaction and search timings, and flags noisy comparisons |
| `interaction_timing.py`, `interaction_report.py` | Drives Editor through [typing, Preview and scrolling](#measure-interaction-performance) and compares saved traces offline. |
| `scenarios/` | Domain-organized desktop check scenarios including `shell.py`, `apps.py`, `fulcrum.py`, `notifications.py`, `compact_notifications.py`, `drawer.py`, `project_desktop.py`, `project_history.py`, `interactions.py`, `agent_surface.py`, `agent_threads.py` (with `StubModelSession`), `portal.py`, `date_time.py`, `default_apps.py`, `documents.py`, `launcher_entries.py`, `lever_settings.py`, `recording.py`, `agent_recordings.py`, `screenshot.py`, `snapshots.py`, and `text_size.py` |
| `claude_check.py` | Headless Base boot check installing real Claude Code via `crowbar vendor-apps install claude-code` and driving Lever against `stub_model.py` |
| `evidence.py` | Shared timestamped evidence log and structured result recording used by the checks |
| `stub_model.py` | Scripted OpenAI-compatible and Anthropic `/v1/messages` stub Model in Python, installed only in lab images |
| `tree_apps.py` | A GTK 4 app and a Qt 6 app whose trees the compositor check reads from the accessibility bus, copied into the guest |
| `guest.py` | What both checks share (building on `base/vm.py`): isolated UEFI VM runs on a copy of Base's disk, QMP input/screendumps and their pixels, VNC monitor hotplug, framed Unix-socket requests (`ask_framed`), and SSH |
| `batch.py` | Runs [several desktop scenarios from one build](#several-scenarios-from-one-build) and records them |
| `disks.py` | Lists the disks finished runs left and [releases the ones you name](#release-a-finished-runs-disk) |
| `test_*.py` | Unit tests for the guest driver, session helpers, and checks |

```sh
lab/void/compositor_check.py   # build Base, boot a copy, run every compositor check, record evidence
lab/void/desktop_check.py      # build Base, boot a copy, run Base's boot checks and the desktop checks
lab/void/claude_check.py       # build Base, boot a copy, install Claude Code, drive Lever against stub_model.py
```

The scripts use only the Python standard library and need no sudo. Base keeps
downloads in `~/.cache/crowbaros/void` and its roots, Cargo target, and image
in `.lab/base/`. Each check run gets its own directory under
`.lab/void-compositor-checks/` or `.lab/void-desktop-checks/`, outside git,
with its own grown copy of Base's disk, firmware variables, and SSH port. Its
Unix VNC and QMP sockets are in a short directory of its own under the
system's temporary directory, since a socket's path may be no longer than 107
bytes and a worktree's run directory can be. Neither check touches Base's own
`.lab/base/disk.raw`.
Both reach the guest with Base's SSH key, `.lab/base/id_ed25519`. A run that passes
deletes its disk, 12 GB a run; a run that fails keeps it until you
[release it](#release-a-finished-runs-disk).

Either check takes `--no-build`, for trying a change to the check itself
sooner: it boots the image the last build left and builds nothing. That image must
be one a check built: a person's own `base/void_base.py build` leaves one
without the lab account, which refuses the checks' login, and without what
the checks run inside the guest, `crowbar-probe` and `crowbar-tree-driver`
among it. Such a run
says `NOT EVIDENCE` in its log and on its `RESULT` line, and the desktop check
writes `results-not-evidence.json` in place of `results.json`. Graphical checks are optional.
When a check supplies evidence for a pull request, run it with a fresh
build and include its revision and results.

The host needs what [Base's README](../../base/README.md#what-the-host-needs)
lists, QEMU's virtio-gpu device included. Avoid running two checks or a Base
build at once: they share Base's build directory, `.lab/base/`, and both
checks overwrite `.lab/base/base.raw` with the lab account. Build Base again
before writing `.lab/base/base.raw` to a real disk.

### Several scenarios from one build

```sh
lab/void/desktop_check.py --only time-format,portal
```

This builds Base's image once and runs the scenarios in order. Each gets its
own run directory, with its own copy of the image, firmware variables, log,
captures and `results.json`, as if it ran alone. A scenario that fails keeps
its disk, and the next one still runs. When its guest does not stop, the batch
ends there. Ctrl+C stops the guest and the batch. During the shutdown it waits
until the guest has been stopped and the results are written.

The build is pinned to the revision, every uncommitted change, the build
options and the image file. The batch checks them before each scenario and
again when the guest has its copy, just before it boots. When one differs, the
batch stops and the remaining scenarios are not run. Another Base build in the
same checkout replaces the image, so it stops the batch too.

`batch.json`, in the batch's directory under `.lab/void-desktop-batches/`,
gives the build, each scenario's result and its run directory. Each run's
`run.json` names the same build under `build`, with the image's SHA-256. The
build's log is beside `batch.json`.

A batch always builds, so it refuses `--no-build`, and it refuses `--profile`.
The launch, interaction and other timings are not scenarios here. Give each
side of a performance comparison a fresh build of its own.

### Release a finished run's disk

A failed or interrupted run keeps its disk so that you can boot it and look.
`disks.py` covers the desktop, compositor, Claude and launch timing runs of
this checkout:

```sh
lab/void/disks.py                          # each disk, and why it is kept or can go
lab/void/disks.py release RUN...           # check the named runs, change nothing
lab/void/disks.py release --delete RUN...  # delete the disk of each named run
lab/void/disks.py hold RUN...              # keep a disk until unhold
lab/void/disks.py unhold RUN...
```

`RUN` is a name from the list, such as
`void-desktop-checks/20260101T120000-abcd1234`. There is no way to release all
of them at once. A release deletes `disk.raw` and nothing else, so the record,
firmware, logs, results and captures stay readable. Releasing it again does
nothing. A release that was killed partway can leave the disk as
`disk.raw.releasing`. The list still shows that run, and a second release
finishes the job.

A disk goes only when all of this holds, checked under the lock a starting
guest takes:

- `run.json` is for this directory and names this file as the disk the run made.
- The check has ended and its guest is gone. The guest inherits the run's
  lock, so the lock outlives a check that was killed. A guest that has just
  powered off can hold it for a few seconds.
- The disk is not on hold, and no other program has it open.
- No part of the path under the checkout is a link, and the disk has no second
  name.

Runs from before `run.json` recorded the disk are always kept. Delete those by
hand once you have looked at them.

A release gives the disk's apparent size, its allocated size and the change in
free space. They differ: the disk is sparse, and on Btrfs or XFS it shares
blocks with Base's image. A copy of the current image can free almost nothing.
Once a later build has replaced that image, the last disk that shares its
blocks frees them. Other programs writing at the same time also move the
free space.

## The compositor check

From the repository root:

```sh
lab/void/compositor_check.py
```

`compositor_check.py` builds Base's image with `base/void_base.py build
--lab-account` (which builds Fulcrum from `compositor/`,
in Base's Void build root), boots a copy under UEFI, stops Base's boot-time
desktop services, and starts Fulcrum directly on virtual terminal 2 with
seatd, debug logging, and no systemd. The evidence log names the commit, and
says when the build had changes that were not committed. It drives the guest
from outside: keys and the pointer through QEMU, and a second monitor plugged
into QEMU's second virtio-gpu connector. Use it to check changes in how
the compositor serves clients. For a window tree change, run
`lab/void/compositor_check.py --trees` to start the disposable desktop
and run just the tree checks below.

Void’s `grim` captures the output and a region as the lab account. The check
compares the probe window’s known color and every pixel of the crop, then
locks Fulcrum and checks that both requests fail without returning any pixels.
The run directory holds `grim-output.png` and `grim-region.png`.

The compositor has two kinds of client, and the check connects each the way
it allows:

- The compositor runs as `crowbar-compositor`, the only member of `_seatd`.
- `crowbar-shell` connects to the shell's socket and its control channel.
- The lab account (`crowbar`, UID 1003) runs every app at the apps' socket.

It checks what the shell and an app are offered; that an app is refused
layer shell, session lock, security contexts, the shell's socket, and the
control channel; that only the person's user ID is served at the apps'
socket, `/run/crowbar-apps/wayland-0`, and at Fulcrum's Harness socket; that Void's own `foot` runs as an
app; that a new window takes the keyboard; that switching to the console and
back while a second keyboard is unplugged keeps typing working; that a still
desktop draws no frames; and a monitor plugged in while it runs. On the
root helper's socket it raises and cancels the person's ask and a thread's.
It checks that the shell raises no ask for YOLO mode without the person's
press on the shell, or for a thread's root allowance without their press
on the Agent's surface, and turns either off with no ask.

It reads the trees of real windows through Lever's bridge (#530): with
Base's launcher up, it checks that the person's accessibility bus runs beside
the session bus, in the apps' environment that tells Qt and Chromium to offer
a tree; starts `tree_apps.py`'s GTK 4 and Qt 6 apps, the person's Chromium,
and a probe window whose app is not on the bus, each as the launcher starts
an app; and starts `crowbar-tree-driver`, which only an image built with the
lab account holds, as Lever's connection. The check verifies that Fulcrum
refuses a read before the person shares a window. GTK 4 and Qt 6 supply
trees with AccessKit's roles, states, text and acts. When one process has
two windows with the same title, each read must give the right window's tree.
The larger GTK window has a view share. The thread cannot click **Save big**.
The smaller has a use share. Taking its **Save small** click through the
bridge changes that label alone to **Saved small**. The person's Chromium
gives its window and no controls. The probe's window has no tree, and the
refusal says why. A click through QEMU at the place a tree gives must
press the control, and the bridge must report the change. Fulcrum refuses
a read once the share ends and while the desktop is locked.

Calculator exercises the app protocol (#544). The check verifies the
Calculator and tree driver binaries against the build. It reads one
Standard tree with a clickable Scientific button and the named Calculator
commands, with no bus watch. In both a Calculator shared for use and one
the thread opens, it takes `calc::Scientific` by name, checks that the
earlier revision refuses, then takes the **7** button's advertised click
and checks the expression and result. Captures 11, 12 and 13 show Standard,
Scientific and the result in the shared window. It also sends Alt+2 and
Alt+1 through a thread's
input ops. Each op must report a draw. The first read after each draw
must show the change in the `sin(` button, first present and then absent,
without retrying. It clicks the reported center of **7**, types **2** and checks
the expression and result for **7** and then **72**. It checks the selected
mode and verifies that **Copy result** becomes available.
The check also tries a read before sharing, while locked,
after unlocking and after revoking the use share.

For a thread's Chromium (#545), the check verifies that a start
with the person's profile, on a thread's socket, is handed to the person's
running Chromium and loses the flag; that Base's wrapper, given the thread's
ID as Lever sets it, starts Chromium as a process of its own with the
thread's profile and `--force-renderer-accessibility`, its window the
thread's in its Agent's workspace; that the thread reads the page's
document, heading, and button in its tree with no share. It uses the
advertised click on **Agent Page button** and checks that its label becomes
**Accepted**. It checks that the thread's
second start goes to its own Chromium; and that the person's Chromium has no
flag before a thread starts one and after, running and started anew. The lab image carries what these apps need (`gtk4`,
`python3-gobject`, PyQt6, and Qt's Wayland client).

The guest uses software rendering. Hardware GPU qualification is separate.

## The desktop check

From the repository root:

```sh
lab/void/desktop_check.py
```

`desktop_check.py` builds Base's image with `base/void_base.py build
--lab-account`, boots a grown copy under UEFI through the firmware and GRUB as
a person's machine would, runs every Base boot check from `base/void_base.py`
(Void, the kernel, the Btrfs root growing to fill the disk, UEFI, runit,
services, microcode, Wi-Fi, SSH, the person's account, the system's log,
reboot/poweroff, the network, package groups, NVIDIA's module and command
line, the compositor's service restarting, and kernel messages) and reports
each in `desktop.log` and `results.json`, exercises the desktop, and powers
the guest off.

At boot the check presses Enter to show the sign-in card, tries a wrong
password, then unlocks with the right one. It uses real QEMU keyboard and
pointer events for sign-in, launch, focus, workspaces and the bar's lock
button. With the password typed, Ctrl+Alt+Enter leaves the desktop locked
and a plain Enter unlocks it. The check also covers the suspend hook's lock
and a compositor restart mid-session. The desktop comes back locked and
the app behind it hears none of the keys typed. The check chooses a theme
in Settings, undoes it and relaunches. It visits every Settings page by keyboard
in Dark before choosing Light, then in Light after reboot. Each capture waits
for that page to load. The Light pass also checks volume and mute in Sound.
The check verifies that the saved appearance and a file in the person’s home
survive a clean reboot. It also checks service identities, linked libraries,
binary hashes, render activity, and shell restart. It checks that a
PNG and a PDF open through their MIME defaults in Viewer, with Dark and Light
captures, and exercises zoom, rotation, metadata, PDF page navigation, and search.
Viewer checks also browse independently loaded thumbnails, copy image pixels
and selected PDF text through the compositor, and set a custom wallpaper that
survives a shell restart. The check runs `crowbar appearance get --json` as
the person to verify the saved preferences and Viewer's wallpaper override.
In Theme Studio, it chooses two pictures through Files and cancels a close.
It verifies that **Save** adds the theme and leaves the saved revision alone.
Only **Apply** should change the desktop, with the selected picture first and
the saved palette intact. Short panning recordings
use `ffmpeg` on the host. `wl-paste` reads clipboard contents as another app.
It checks that a
still desktop, locked at boot and unlocked with apps open, commits nothing and
draws nothing once it settles, and that the bar draws a workspace that
Super+1 to 9 show within two frames, by the times Fulcrum logs. It unplugs
the only display, by forcing its connector off in sysfs while QEMU raises a
hotplug event, and plugs it in
again: the shell must stop once without panicking, wait for a display, and
draw its layers when it comes back (#271). It summons the Agent's surface with Super+L and checks where it comes
up, by what Fulcrum and the shell log and by a pixel of the drawer's ground
in a screenshot: on the right of the display, its full height and a third of
its width, with the keyboard; Escape leaving it up; a click on a window
taking the keyboard and leaving it up; the gesture bringing the keyboard
back, then putting the drawer away with the keyboard back in the window that
had it; the drawer over a fullscreen window; its close control; Super alone
and Super+Space opening the launcher; the gesture doing nothing while locked, with the
drawer up or put away after unlock as it was; and, with a second display
plugged in, the drawer on whichever display the pointer is on. A still
desktop with the drawer up must commit and draw nothing, too. It checks that
the drawer connects to Lever's surface socket with OpenCode configured and no
OpenCode process started while idle, then drives a thread in the drawer against
the local stub Model: a new thread in Ask first asking before the Model's
command runs, with the exact command, the request waiting with the drawer put
away and the desktop locked while the mark shows `waiting`, answered once in
the drawer; a thread installing a package as root, whose ask waits with the
drawer down while the mark shows `waiting`, and which, with the drawer opened
over it, the confirm chord through QEMU lets run; a second command answered
no, which does not run and which the Model is told of; Full access and the starting mode chosen from the drawer's
mode menu, where the same command runs with no request;
the drawer message reaching the Model without ambient desktop context or window
contents, a command's output and streamed answer in the drawer, work
continuing behind a put-away drawer with the `working` and `done` mark in the
bar and over a fullscreen window, Stop ending a turn and its spawned commands,
a failed turn showing why, a message sent from the drawer while a turn works
steered into that turn by the pinned OpenCode and answered by the Model in
the same turn, after the command it was held on, a shell restart redrawing the
thread from Lever, a
command the person's own OpenCode settings refuse refused in Ask first with no
request to allow it, real `foot` use sharing (typing a command, reading both
visible screen and scrollback back as fenced plain text with raw text kept out
of Lever's SQLite act details, refusing non-`foot` windows, person step-in
hold, and Stop via the mark and Super+Escape), a Chromium a thread starts
from its shell opening in its Agent's workspace with its profile and the flag,
the Agent's tree tool returning its page, the person's own Chromium without
the flag before and after, and the thread's profile removed when the thread is
deleted (#545), and the person's own OpenCode
settings left unchanged and free of Lever's additions in a session they start
by hand.
The recovery checks restart the shell and Fulcrum during real OpenCode work,
send a surface message while Fulcrum is unavailable and verify it has no desktop
context, and kill Lever and OpenCode separately while a request waits. They
verify interrupted turns, withdrawn requests, readable records, no automatic
retry, and the next message receiving earlier act output from the loaded
OpenCode session. Before and after captures show each recovery in the drawer.
It checks that apps run as the person at the ordinary socket for apps, that
copy and paste, the primary selection, and drag and drop work between two apps,
that Fulcrum's Harness socket serves the person alone, and that the shell's
sockets, its control channel, and the unlock helper refuse an app. An error
returns nonzero and retains `desktop.log`, `results.json`, the build log,
service/kernel diagnostics, screenshots, and the failed disk in that run's
directory. The desktop's accounts and services are described in
[Base's README](../../base/README.md#the-desktops-accounts).

`--only` takes one scenario, or [several separated by commas](#several-scenarios-from-one-build).

`desktop_check.py --only default-apps` unlocks the desktop and exercises Software
and playback from Files. Software searches a local XBPS repository with a
single fixture, installs it from the search, brings it up to date from
**Updates** and removes it from its page, all from the keyboard, and each is
confirmed through Fulcrum. The check reads the installed version and payload after each
transaction and restores the guest's repository configuration. Files opens
a WAV and a WebM by double-click. The check starts playback with Space,
reads the file title, status and advancing position from Viewer's MPRIS
player, and checks that the player exits with its window. The host needs
`ffmpeg` to generate the media. Both scenarios also run in the full suite.

`desktop_check.py --only portal` boots the same image, unlocks, and runs the
portal's scenario alone, in place of Base's boot checks and the rest.
libadwaita's demo, from the lab-only `libadwaita-demo` package, draws light
with the portal shut off, then dark through the portal on a dark desktop, and
turns light and dark again, with no restart, as Light and then Dark are saved
in Studio Settings. Each reading is inside the demo's window, found by what its
opening changed on the dark desktop, so the shell's colours count for nothing. A file picker asked for through the portal, as an app asks,
opens, and returns the file typed into it. Captures of each are in the run's
directory, as `portal-*.png`.

### Notifications

| Entry point | What it checks |
| --- | --- |
| `cargo test --locked --all-features -p crowbaros-shell notification_cards::tests` | Card layout, input and resizing in headless GPUI |
| `lab/void/desktop_check.py --only notifications` | Desktop delivery, dismissal, overflow and locking in Dark and Light |
| `lab/void/desktop_check.py --only notifications --profile compact` | Three persistent cards at 640 × 400 in both themes, from 100% through 300% in 25% steps |

To reproduce one case directly, append `--case dark-300` to the compact
command. Use `dark` or `light` followed by the percentage.

The compact run checks the guest programs against the build. It compares
each QEMU frame with the desktop before delivery, measures the three cards,
replaces and clicks the newest one, and checks the dismissed ID, keyboard
focus and clearance on lock. It restores the display even on failure.

In the run directory, `measurements.json` gives the revision, physical
bounds, IDs and capture prefix of each case. Bounds are left, top, right
and bottom in pixels, excluding the right and bottom edges. The PNGs and
`notifications.mp4` show the six stages in order. `desktop.log` and
`results.json` record the checks. A cached run labels both JSON files
`-not-evidence`.

### Investigate a notification stack covering the dock

For a notification report, confirm the reporter means three persistent cards
covering the dock. Keep the issue in the project's `Backlog` while the
reproduction is being established. Export the issue to a private directory
and select the reported theme and scale. The example uses Dark at 300%.

```sh
gh issue view "$number" --repo crowbaros/crowbaros --json number,title,body > "$private/issue.json"
lab/void/desktop_check.py --only notifications --profile compact --case dark-300
python3 lab/void/notification_report.py "$private/issue.json" --case dark-300 --before "$failed"
```

Use the failing run directory as `failed`. The report checks the display
and percentage, matches the failure to the stack, and measures its
overlap from the PNGs. A timeout, an unrelated failure or a diagnostic
run is inconclusive. Leave the issue in `Backlog` and request the missing
details in an issue comment.

For a bounded reproduction, confirm the project status and
[ownership](../../docs/agents/issue-tracker.md#claiming-an-issue). Keep
a failing headless test for the specific defect. After the fix, run the
same case at the committed revision. Add `--after "$passing"` to the
report command with that run's directory. The two runs must use different
clean revisions. The passing one must match HEAD.

Review the paired captures with the signed clearance in physical pixels.
A negative value means overlap. Only the compact stack is covered by
this comparison. Keep the raw issue and guest logs local. The command
writes no labels, comments or assignments.

Check the merged revision's CI run. Until CrowbarOS ships, match subsequent
reports by signature and confirm them against the images. On recurrence,
find the copied example, repair the shared sizing or measurement code
and add the smallest failing check there. Track time to reproduction,
first-pass CI and human corrections with each confirmed recurrence.

### Other focused checks

`desktop_check.py --only launcher-agent` uses a disposable guest with
only the local scripted Model. Check that typing a question makes no
request. Enter on **Ask Agent** and Ctrl+Enter on **Editor** each send
one prompt in a fresh thread. Shift+Ctrl+Enter should leave the question
in a new draft. The check types a space and `tx` immediately after the
shortcut, then presses Backspace to correct the typo. The draft should
end in ` today` once typing finishes, with no click or send. Check the
**Done** badges under `@done` and the thread that Enter opens. Enter on
`@#9` should leave the empty search results open. Replacing the search
with `@#2` should find the second thread and open it without sending.
Under `@build proof`, Tab should show the command and its folder.
Only **Run action** should write the proof in LauncherBook. Check for
**Succeeded** on the action. With nothing running, Enter on `@working`
should leave the launcher open. Watch the highlighted thread change
from **Working** to **Waiting for you** while the search stays the same.
Enter should open the pending command with the unsent follow-up intact.
The same request should appear on Home and under `@waiting`. Enter returns
to the request so the person can decline it. The nineteen captures are
named `launcher-agent-*.png`.

`desktop_check.py --only launcher` checks the shell, Fulcrum and launcher
service against the build. It opens **Applications** from the dock, then
installs and removes a sample entry and icon while the grid is open: check
that the app appears, its actions, and that it goes. The launcher's
**Applications →** row opens the same grid. The check then installs the
sample again, types `smplvndr` in Dark and starts Sample Vendor App with
Enter. Check the matched letters, the app's own icon, the calculator
answer and the return to the app. After a shell restart in Light the
chosen app should lead Home and Enter should open it without typing.
Check that `:resolution` opens Displays. With the sample app in focus,
`:sound` should return to the same Studio Settings window on Sound.
Check `:harnesses` and `:capabilities` the same way in Lever Settings.
From Workspace 2, check the sample window's title and workspace, its
Tab actions, and the return to Workspace 1 on Enter. Shift+Enter should
open a second window. The app's actions include **Extra terminal**.
Check the Restart question and Escape cancellation. Confirm that
Clipboard History, Character Picker, Screenshot, Quick Themes and
the YOLO duration picker open. The check dismisses each, mutes and
unmutes the current output, applies a five-point change in Display
Scale and restores the original settings. Search for `theme`, enter Themes
and move down one row. Check the palette and the desktop behind the launcher.
Escape restores the saved design and search. Typing `nullkeel dark`
in the main search should leave the desktop alone. Enter previews that
design without saving it. A second Enter keeps it. At 640 × 400 and 300%, check
the selected row, the first two Tab actions, the Shut Down question,
cancellation by moving the selection and the current scale. Neither
power request should reach Base. Captures are in the run's directory as
`launcher-entries-*.png`.

`desktop_check.py --only lever-settings-install` unlocks the same way and
installs Claude Code from Lever Settings (#632). It opens the window from the
launcher, picks Claude Code, off and not installed, presses Install, confirms
where the download comes from, and waits for the real `vendor-apps install` of
the `claude-code` recipe, so the guest needs the network. It then sees Lever
report Claude Code on and not signed in, with no ask raised. Captures of the
row before, at the confirm, during, and after are in the run's directory, as
`lever-settings-install-*.png`.

The focused `lab/void/desktop_check.py --only snapshots` check creates a named system snapshot, changes system and personal files, stages a restore and boots it. It checks that edits, additions and deletions in the person’s home all survive.

### Checking Studio Settings captures

Pair each `06*-settings-*-dark.png` with the corresponding
`05*-settings-*-light.png` in the run directory. The page heading and the
focused sidebar entry should agree in both images. The palette should
change across the whole page, including the sidebar and footer.
In `06a0-settings-remote-access-dark.png` and `05a0-settings-remote-access-light.png`,
check that Remote Access is off on a fresh desktop, the machine name and HTTPS
port are legible and the page offers a next step when Tailscale is missing.
If the service is unavailable, check for an explanation and **Refresh**.
In `06f0-settings-mcp-servers-dark.png` and `05f0-settings-mcp-servers-light.png`,
check that MCP Servers shows an empty list with **Add server** and **Import**.
Visiting the page should leave the harnesses’ own settings alone.

| `06f-settings-defaults-dark.png` | `05f-settings-defaults-light.png` |
| --- | --- |
| ![Default Apps selected in the dark sidebar with six categories visible](docs/assets/settings-defaults-dark.webp) | ![Default Apps selected in the light sidebar with the same six categories visible](docs/assets/settings-defaults-light.webp) |

## The ask card's captures

`lab/void/ask_captures.py` captures each of [#707](https://github.com/crowbaros/crowbaros/issues/707)'s twelve asks, so a design change to the ask card can be judged on the same shots every time. It needs the windowed VM, with this checkout's Fulcrum and shell pushed into it:

```sh
base/void_base.py boot --window
python3 lab/void/ask_captures.py <folder> --unlock
```

It takes the shots through QEMU's screendump, since a screencopy leaves an ask out. It raises the person's asks on Fulcrum's root helper socket as root. It asks for YOLO mode and a root allowance as the shell does, after a press through a tablet the guest's kernel sees as real. Every act, and each thread's title, is fixed in the script. `--only` takes the names of the shots to take again.
