# Void Linux lab

The two graphical checks for CrowbarOS: the compositor check and the desktop
check. Both build [Base](../../base/README.md)'s image with `base/void_base.py
build --lab-account` and boot a fresh copy of it under UEFI in an isolated run
directory. Base builds the only Void root and the only disk image; this lab
keeps the checks and the code that drives a guest.

Through the substrate vision this lab also ran
[Milestone 1](../../docs/archive/substrate-vision/milestones/milestone-1.md)
and the Warden's tests; those are at the
[`substrate-final`](https://github.com/crowbaros/crowbaros/tree/substrate-final/lab/void)
tag.

| Path | Contents |
| --- | --- |
| `compositor_check.py` | The check of the [compositor](../../compositor/README.md) on a TTY in Base's image |
| `desktop_check.py` | Thin CLI orchestrator for the desktop check and Base boot checks, on a fresh copy of Base's image or on real hardware, with retained diagnostics |
| `desktop_suite.py` | The registry of the desktop check's scenarios, by name and in the suite's order, with the setup each needs to run alone and why a scenario only the VM can run |
| `desktop_session.py` | Deep `DesktopSession` driver of either target: input and captures through the target's devices, its fixed points placed on the target's display, pixel/region checks, IPC queries, `~/.config` backup/restore, and diagnostics |
| `hardware.py` | The desktop check's real-hardware target: SSH to a machine named at run time, the refusal of a disk that is not a fresh lab build, placing the lab's fixed points on its display, captures with `grim`, and the uinput driver's connection |
| `uinput_driver.py` | A uinput keyboard and absolute pointer run as root on real hardware, driven a line at a time, with QEMU's key names |
| `scorecard.py` | The scorecard each desktop check run writes, and the tool that compares two and measures each timing's noise |
| `timing_noise.json` | Each timing's noise threshold, by target, as `scorecard.py noise` measured it |
| `scenarios/` | Domain-organized desktop check scenarios: `shell.py`, `apps.py`, `fulcrum.py`, `notifications.py`, `agent_surface.py`, `agent_threads.py` (with `StubModelSession`), and `portal.py` |
| `claude_check.py` | Headless Base boot check installing real Claude Code via `crowbar-install claude-code` and driving Lever against `stub_model.py` |
| `evidence.py` | Shared timestamped evidence log and structured result recording used by the checks |
| `stub_model.py` | Scripted OpenAI-compatible and Anthropic `/v1/messages` stub Model in Python, installed only in lab images |
| `tree_apps.py` | A GTK 4 app and a Qt 6 app whose trees the compositor check reads from the accessibility bus, copied into the guest |
| `guest.py` | What both checks share (building on `base/vm.py`): isolated UEFI VM runs on a copy of Base's disk, QMP input/screendumps and their pixels, VNC monitor hotplug, framed Unix-socket requests (`ask_framed`), SSH, and where the VM puts a point |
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
deletes its disk, 12 GB a run; a run that fails keeps it.

Either check takes `--no-build`, for trying a change to the check itself
sooner: it boots the image the last build left and builds nothing. That image must
be one a check built: a person's own `base/void_base.py build` leaves one
without the lab account, which refuses the checks' login. Such a run
says `NOT EVIDENCE` in its log and on its `RESULT` line, and the desktop check
writes `results-not-evidence.json` and `scorecard-not-evidence.json` in place of
`results.json` and `scorecard.json`. A pull request needs a run without it.

The host needs what [Base's README](../../base/README.md#what-the-host-needs)
lists, QEMU's virtio-gpu device included. Avoid running two checks or a Base
build at once: they share Base's build directory, `.lab/base/`, and both
checks overwrite `.lab/base/base.raw` with the lab account. Build Base again
before writing `.lab/base/base.raw` to a real disk.

## The compositor check

From the repository root:

```sh
lab/void/compositor_check.py
```

`compositor_check.py` builds Base's image with `base/void_base.py build
--lab-account` (which builds Fulcrum from `compositor/`,
[ADR 0031](../../docs/adr/0031-the-compositor-is-built-in-this-repository-again.md),
in Base's Void build root), boots a copy under UEFI, stops Base's boot-time
desktop services, and starts Fulcrum directly on virtual terminal 2 with
seatd, debug logging, and no systemd. The evidence log names the commit, and
says when the build had changes that were not committed. It drives the guest
from outside: keys and the pointer through QEMU, and a second monitor plugged
into QEMU's second virtio-gpu connector. Every pull request that changes how
the compositor serves clients runs it.

Void’s `grim` captures the output and a region as the lab account. The check
compares the probe window’s known color and every pixel of the crop, then
locks Fulcrum and checks that both requests fail without returning any pixels.
The run directory holds `grim-output.png` and `grim-region.png`.

The compositor has two kinds of client, and the check connects each the way
it allows ([ADR 0032](../../docs/adr/0032-fulcrum-serves-the-shell-and-the-persons-apps.md)):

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
It checks that the shell raises no ask for YOLO mode or a thread's root
allowance without the person's press on the Agent's surface, and turns
either off with no ask. The
[slice 1 record](../../docs/research/compositor-slice-1-2026-11-15.md) holds an
earlier run. The run of the
[spike](https://github.com/crowbaros/crowbaros/tree/substrate-final/lab/compositor-spike)
is in the [spike record](../../docs/research/compositor-spike-2026-11-15.md).

It reads the trees of real windows through Lever's bridge (#530): with
Base's launcher up, it checks that the person's accessibility bus runs beside
the session bus, in the apps' environment that tells Qt and Chromium to offer
a tree; starts `tree_apps.py`'s GTK 4 and Qt 6 apps, the person's Chromium,
and a probe window whose app is not on the bus, each as the launcher starts
an app; and starts `crowbar-lever tree-driver` as Lever's connection. It
checks that a read is refused before the person shares a window; that GTK 4's
and Qt 6's trees come with AccessKit's roles, states, text, and acts; that of
one process's two windows titled alike, each read is that window's tree; that
the person's Chromium gives its window and no controls; that the probe's
window is refused as having no tree, with the reason; that a click through
QEMU at the place a tree gives presses the control; that the bridge gives the
change it makes; and that a read is refused once its share ends and while the
desktop is locked. Then a thread's Chromium (#545, ADR 0061): that a start
with the person's profile, on a thread's socket, is handed to the person's
running Chromium and loses the flag; that Base's wrapper, given the thread's
ID as Lever sets it, starts Chromium as a process of its own with the
thread's profile and `--force-renderer-accessibility`, its window the
thread's in its Agent's workspace; that the thread reads the page's
document, heading, and button in its tree with no share; that the thread's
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

The check drives real QEMU keyboard/pointer events for unlock at boot (a
wrong password, then the right one, with nothing typed first), launch, focus,
workspaces, lock by Super+L and by the bar's button, Ctrl+Alt+Enter neither
locking nor unlocking, the suspend hook's lock, a restart of the compositor's
service mid-session that comes back locked behind the lock screen, with an
app's window behind it hearing none of the keys typed, Settings
preview/Save/Undo, and relaunch. It checks saved appearance, and a file the
person wrote in their home, after a clean reboot, service identities, linked
libraries, binary hashes, render activity, and shell restart. It checks that a
PNG and a PDF open through their MIME defaults in Viewer, with Dark and Light
captures, and exercises zoom, rotation, metadata, PDF page navigation, and search.
Viewer checks also browse independently loaded thumbnails, copy image pixels
and selected PDF text through the compositor, and set a custom wallpaper that
survives a shell restart. Short panning recordings use `ffmpeg` on the host;
the lab-only `wl-clipboard` package reads clipboard contents as another app.
It checks that a
still desktop, locked at boot and unlocked with apps open, commits nothing and
draws nothing once it settles, and that the bar draws a workspace that
Super+1 to 9 show within two frames, by the times Fulcrum logs. It unplugs
the only display, by forcing its connector off in sysfs while QEMU raises a
hotplug event, and plugs it in
again: the shell must stop once without panicking, wait for a display, and
draw its layers when it comes back (#271). It summons the Agent's surface with Super+Space and checks where it comes
up, by what Fulcrum and the shell log and by a pixel of the drawer's ground
in a screenshot: on the right of the display, its full height and a third of
its width, with the keyboard; Escape leaving it up; a click on a window
taking the keyboard and leaving it up; the gesture bringing the keyboard
back, then putting the drawer away with the keyboard back in the window that
had it; the drawer over a fullscreen window; its close control; Super alone
still opening the launcher; the gesture doing nothing while locked, with the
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
desktop context reaching the Model without window or
clipboard contents, a command's output and streamed answer in the drawer, work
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

### The scorecard

Every desktop check run writes `scorecard.json` beside `results.json` in its
run's directory, whether it passed, failed, or stopped partway. A run with
`--no-build` writes `scorecard-not-evidence.json`. Nothing commits a
scorecard. Comparing two tells whether `main` got better or worse between the
runs (#620). The Claude Code check writes none.

| Field | What it holds |
| --- | --- |
| `scorecard` | The format's version, 1. The tool refuses a scorecard of another |
| `evidence` | `false` for a `--no-build` run, which is no evidence |
| `commit` | The commit the run's checkout was on; on real hardware, the commit the disk's lab build was built from |
| `dirty` | Whether that checkout had changes that were not committed |
| `written` | When the run ended, in UTC |
| `target` | `kind`: `vm`, or `hardware`. `renderer` and `gpu`: what Fulcrum chose, from its last `crowbar_compositor: renderer=` line in the run's `compositor.log`, or `null` without one. `renderer_reason`: why Fulcrum drew on the CPU, when it did. `how`: where these came from |
| `only` | The scenario `--only` named, or `null` for the whole suite |
| `model` | The Model the Agent's scenarios answered with: `stub` |
| `harness` | `name`, `version`, and `how` the version was read. The suite's is OpenCode as Base pins it in `base/config.json`. `--only lever-settings-install` names the Claude Code it installed, from Lever's line for the instance |
| `result` | `pass` when every scenario that was to run passed or was skipped; otherwise `fail` |
| `scenarios` | Each scenario that was to run, in order: its `result`, and its `checks`, each with `name`, `result`, and `detail` |
| `outside_scenarios` | Checks recorded before any scenario began: a run that stopped there |
| `timings` | Each timing: `unit`, its `value` (the median of its `samples`), and `how` it was measured; or, with no source yet, a `null` value and what it `needs` |
| `shots` | The run's captures, by name |

A scenario is `pass`, `fail`, `skipped`, or `not run`, and a check is
`pass`, `fail`, or `skipped`. A failed check ends the run, so the scenarios
after it are `not run`, and hold no checks. A scenario whose checks are all
skipped is `skipped`. A check is skipped when the target cannot run it, with
the reason as its `detail`: a scenario calls
`session.skip(name, reason)`, and its row in `results.json` has `passed`
`null` and `skipped` true. A target skips a whole scenario with
`run_suite(session, built, skip={name: reason})`, or the same `skip` to
`run_alone`, and the scenario records one skipped check, `scenario skipped`.
An unknown name or an empty reason is refused before the guest is touched.
Where the scenarios after it count on what a skipped scenario leaves, such
as the Terminal the compositor's restart opens, the setup steps it names as
`leaves` run in its place.
Nothing on the VM skips. Real hardware skips what
[the run on real hardware](#on-real-hardware) lists.

The timings, and where each is read:

| Timing | Source |
| --- | --- |
| `bar-after-workspaces-change` | Fulcrum's `layer crowbaros-bar drew N ms after the workspaces changed`, every one in the run |
| `boot-to-unlock-screen` | None yet |
| `unlock-to-desktop` | None yet |
| `super-space-to-agent-surface` | None yet |
| `ask-to-answer` | None yet |
| `app-start-to-first-frame` | None yet |

The lines Fulcrum, the shell, and the apps write carry no time, and runit
adds none, so a timing needs a line that states its own duration, as the
bar's does. Until Fulcrum or the shell writes one, the timing's `value` is
`null` and its `needs` says what line would give it.

The shots are the PNG captures the scenarios take, each at a fixed point and
under the same name every run, so two runs' shots of one name show the same
moment side by side. The run's `shots.json` names the scenario that took
each.

To compare two runs, give their scorecards or their run directories, the
earlier first:

```sh
lab/void/scorecard.py compare A B          # lines a person or a skill reads
lab/void/scorecard.py compare A B --json   # the same report, as JSON
```

Each line starts with what it reports: `NEWLY FAILS`, `NEWLY PASSES`, `RAN
DIFFERENTLY` (a scenario skipped or not run in one run and not the other),
`SKIPPED DIFFERENTLY`, `SLOWER`, `FASTER`, `WITHIN NOISE`, `NOT JUDGED` (a
timing with no measured noise, measured in one run alone, or from runs on
different targets, with different renderers or GPUs, of different scenarios,
of one scenario, since noise is measured over the whole suite, that did not
reach the same scenarios, or on a renderer or GPU the noise was not measured
with), `SHOT ONLY IN A` or `B`, and `DIFFERS` when the runs
differ in uncommitted changes, target, `only`, Model, or harness. A detail
of several lines is put on one. The last line is `RESULT: nothing regressed` or `RESULT: regressed:`
with what did. Either run being no evidence adds `NOT EVIDENCE`. The JSON
holds the same: `newly_failing`, `newly_passing`, `ran_differently`,
`skipped_differently`, `timings` (each with its `verdict`), `shots`,
`differences`, `evidence`, and `regressed`. In a check's `a` and `b`,
`absent` means that run recorded no such check: its scenario did not run, or
did not record it. For `SKIPPED DIFFERENTLY`, the detail is the skip's
reason. The tool exits 0 when nothing
regressed, 1 when a check fails that did not fail in A or a timing is slower
by more than its noise, and 2 when it cannot read a scorecard or the noise
file, or one lacks a field the tool reads.

Each timing's noise threshold is measured over repeated VM runs of one
commit, and held by target in `timing_noise.json`, with the renderer and GPU
it was measured with: it judges no run on another. It is the spread of the
runs' values, so only a move larger than any seen between runs of the same
commit counts. To measure it, run the whole suite at least three times on
one commit with no changes, on one target, renderer, and GPU, then give each
run once. A run of one scenario is refused, and so is a run that failed or
did not reach every scenario: a timing is over all a run did.

```sh
lab/void/scorecard.py noise RUN RUN RUN --write
```

No threshold has been measured yet, so `timing_noise.json` holds none, and
the comparison reports each timing as not judged until one is.

### On real hardware

`desktop_check.py --target hardware` runs the same scenarios, from the same
source, on a real machine in place of the VM, and writes `desktop.log`,
`results.json`, and `scorecard.json` as a VM run does, with the scorecard's
`target` `kind` `hardware`. `--only <name>` works the same way. It builds
nothing, and takes no `--no-build`.

```sh
CROWBAR_HARDWARE=<ssh destination> lab/void/desktop_check.py --target hardware
```

The machine is named at run time, never in this repository:
`CROWBAR_HARDWARE` is its SSH destination, a host or a name in your own SSH
config, and `CROWBAR_HARDWARE_KEY` the key that logs in as root there, by
default Base's `.lab/base/id_ed25519`, which every image of Base authorizes.
The run keeps the machine's names, its network addresses, its network
cards' addresses, the model the kernel names, each monitor's maker, model,
and serial, and the names Fulcrum's log and the kernel's give its keyboards,
mice, and disks out of its log, its results, and the files it saves. The
kernel's log names parts in more ways than the run knows, so read
`kernel.log` before you share it. SSH
keeps its record of the machine's host key outside the run's directory, and
the run removes it as it ends. Its captures are of the machine's
real display, so look at one before you share it.

**Each run wants a freshly written lab build.** Every VM run boots a new copy
of Base's disk, and the scenarios count on that: they reboot and expect the
desktop locked at boot, `snapshots` stages a restore and boots it, Base's
boot checks change the person's password and keyring and restart the
desktop, and `lever-settings-install` expects Claude Code not yet installed.
So build Base with `base/void_base.py build --lab-account` and write
`.lab/base/base.raw` to the machine's disk before each run. Writing the disk
stays outside this repository. Before anything on the machine changes, the
run stops, and says why, unless:

- the disk is a lab build: it has the stub Model at
  `/usr/local/lib/crowbar-lab/stub-model.py`, and its person is the lab
  account;
- it carries the mark of the build it is, `/usr/local/lib/crowbar-lab/build.json`,
  which the run's log names: the commit, whether the checkout had changes,
  when it was built, and each program's digest, which the `boot-lock`
  scenario checks the programs on the disk against;
- it has not run the scenarios before: a run makes
  `/var/lib/crowbar-lab/scenarios-ran` as it begins, with one `mkdir`, so
  two runs cannot both claim the disk.

A disk built from another commit than the checkout the scenarios come from
runs, but the run says `NOT EVIDENCE` and writes `results-not-evidence.json`
and `scorecard-not-evidence.json`, as `--no-build` does on the VM.

On the machine, the keyboard and pointer are `uinput_driver.py`, run as root
over one SSH connection: Fulcrum takes it up as a new device, as it would a
USB mouse. A capture is `grim` run as the person, at the display's own scale,
so a capture of a 4K display at 3x is 3840 by 2160. Fulcrum's asks are left
out of every capture by design, so a scenario confirms an ask by Fulcrum's
log and by where the keyboard went, never by a pixel. A locked desktop gives
a capture no pixels, so each capture of the lock screen is recorded as a
skipped check, `capture <name>`, with the reason. Before a scenario reboots,
the run sets the firmware's `BootNext` to the boot entry the machine booted
from, so it comes back to the same disk. Once the machine has booted
again, the first command it answers must find this run's own claim on the
disk; if it finds another disk, the run stops there, runs nothing more on
the machine, and reads none of its logs.

The scenarios' fixed points were measured on the VM's 1280 by 960 display.
On another display the target places each one. Across the display, a point
in the first third keeps its distance from the left, one in the last third
its distance from the right, and one between its distance from the middle.
Down the display, a point in the last third keeps its distance from the
bottom, and any other its distance from the top, so a list down a window
stays in order. The dock's entries, the bar's controls, and the rows of a
window below the bar land where they do on the VM; a point centred down the
display, such as the launcher's, lands higher on a taller display than on
the VM's. Pixel and region reads
are placed the same way, in the capture's own pixels: a box keeps its size,
goes where its middle is placed, and stays within the capture. A scenario that finds
a point at run time clicks it as it is (`click_at`): the drawer's controls
and the mark's Stop, from the shell's control socket, and a window's middle,
from Fulcrum. The rest are placed: the dock and the bar, the windows of
Files, Viewer, and Lever Settings, the screenshot overlay's drag, the
notification cards, and the launcher's first icon. A point inside a window
is placed by where it sits on the display, not in the window, so on a
display of another size it can miss the control even when the window keeps
its size. Lever Settings' Install, in the last third of the lab's display,
is the plainest case, so `lever-settings-install` runs only on a display of
the lab's size, and is recorded as skipped on any other.

What real hardware skips, each with its reason in `results.json`:

- `display-unplugged`, whole: it unplugs the display by forcing QEMU's
  connector off and raising QEMU's hotplug event, which a real display has no
  way to do from software.
- In `agent-surface`, the checks with a second display: a program cannot
  plug one in. The rest of the scenario runs.
- Each capture taken while the desktop is locked, such as
  `00-locked-at-boot`: the run records it as a skipped check.
- In `settings-pages`, the checks that the Network page shows the VM's one
  Ethernet card and no Wi-Fi, and that the Bluetooth page shows no adapter:
  a real machine's devices are its own (`VM_DEVICES` in `desktop_suite.py`).
- The captures of Quick Settings, of the OSD shown over it, and of Studio
  Settings' Displays, Network, Bluetooth, Sound, and About pages, which may
  show the machine's addresses, its network's name, its monitor's serial,
  its audio devices' names, or what it is (`SHOWS_THE_MACHINE`), each
  recorded as a skipped check. The
  checks of those pages still run. A failed run's `final-or-failure` capture
  is skipped too while the display may show one of them: after such a
  skipped capture, while Quick Settings is open, while Studio Settings is
  open, or when the desktop cannot be read.

`agent-threads` runs on one display, as its `second-display` setup step
cannot plug in a second.

### One scenario at a time

`desktop_check.py --only <name>` boots the same image and runs one scenario
alone, in place of the suite. `desktop_check.py --help` lists the names with
what each checks; `desktop_suite.py` holds them. In the suite, each scenario
finds the desktop as the one before it left it. Run alone, it first has set up
what it needs, and only then records its own checks. Each row of
`results.json` names the scenario that recorded it, as `scenario`.

The setup steps:

- `unlocked`: the password typed at the lock screen the session starts behind.
- `light`: the Light appearance saved, and the shell following it.
- `terminal`: a Terminal opened from the dock.
- `settings`: Studio Settings opened from the dock, and drawn.
- `second-display`: a second display plugged in to the right of the first.

The scenarios, in the order the suite runs them:

| Name | Set up first when run alone |
| --- | --- |
| `boot-lock` | nothing: it starts locked |
| `default-apps` | unlocked |
| `apps-dark` | unlocked |
| `screenshot-dark` | unlocked |
| `notifications-dark` | unlocked |
| `popovers-and-locks` | unlocked |
| `compositor-restart` | unlocked |
| `settings-appearance` | unlocked, terminal |
| `identities` | unlocked, terminal, settings |
| `socket-refusals` | unlocked |
| `display-bridge` | unlocked |
| `between-apps` | unlocked |
| `shell-restart` | unlocked, terminal |
| `rendering-idle` | unlocked, settings |
| `display-unplugged` | unlocked, terminal |
| `reboot-persistence` | unlocked, light |
| `apps-light` | unlocked, light |
| `screenshot-light` | unlocked, light |
| `notifications-light` | unlocked, light |
| `settings-pages` | unlocked, light |
| `files-archive` | unlocked |
| `files-transfers` | unlocked |
| `files-and-browser` | unlocked |
| `agent-surface` | unlocked, light |
| `lever-idle` | unlocked |
| `agent-threads` | unlocked, terminal, settings, second-display |
| `snapshots` | unlocked |

These run only with `--only`, and are not in the suite:

| Name | Set up first |
| --- | --- |
| `portal` | unlocked |
| `launcher` | unlocked |
| `lever-settings-install` | unlocked |

`desktop_check.py --only default-apps` unlocks the desktop and exercises Packages
and playback from Files. Packages searches a local XBPS repository with a
single fixture, previews an install, update and removal, and confirms each
through Fulcrum. The check reads the installed version and payload after each
transaction and restores the guest's repository configuration. Files opens
a WAV and a WebM by double-click. The check reads mpv's selected track,
filename and advancing playback position over its IPC socket. The host needs
`ffmpeg` to generate the media. It also runs in the full suite.

`desktop_check.py --only portal` boots the same image, unlocks, and runs the
portal's scenario alone, in place of Base's boot checks and the rest
([ADR 0041](../../docs/adr/0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md)).
libadwaita's demo, from the lab-only `libadwaita-demo` package, draws light
with the portal shut off, then dark through the portal on a dark desktop, and
turns light and dark again, with no restart, as Light and then Dark are saved
in Studio Settings. Each reading is inside the demo's window, found by what its
opening changed on the dark desktop, so the shell's colours count for nothing. A file picker asked for through the portal, as an app asks,
opens, and returns the file typed into it. Captures of each are in the run's
directory, as `portal-*.png`.

`desktop_check.py --only launcher` unlocks the same way and runs the
person's own launcher entry alone
([ADR 0040](../../docs/adr/0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md)).
It writes an entry and its SVG icon in the person's home, with the shell
running, then in Dark and in Light opens the launcher, sees the shell read the
person's entry, finds the entry's own icon on the first result, and starts it
with Enter. Captures are in the run's directory, as `launcher-entries-*.png`.

`desktop_check.py --only lever-settings-install` unlocks the same way and
installs Claude Code from Lever Settings (#632). It opens the window from the
launcher, picks Claude Code, off and not installed, presses Install, confirms
where the download comes from, and waits for the real `vendor-apps install` of
the `claude-code` recipe, so the guest needs the network. It then sees Lever
report Claude Code on and not signed in, with no ask raised. Captures of the
row before, at the confirm, during, and after are in the run's directory, as
`lever-settings-install-*.png`.

The focused `lab/void/desktop_check.py --only snapshots` check creates a named system snapshot, changes system and personal files, stages a restore and boots it. It checks that edits, additions and deletions in the person’s home all survive.

## The exploratory run

`exploratory_run.py` gives the Agent a real Model, Claude Fable 5.2, through
a signed-in Claude Code harness instance, and asks it for things a person
might. Nobody scores this run. It finds what the stub Model can't, and writes
findings and shots for the hill-climb skill to file. Scored runs, such as the
desktop check and the Claude Code check, use `stub_model.py`, so their result
moves only when CrowbarOS does. They are given no sign-in and no provider but
the stub, and `test_exploratory_run.py` shows it.

```sh
CROWBAROS_LAB_CLAUDE_CODE_OAUTH_TOKEN=... lab/void/exploratory_run.py
lab/void/exploratory_run.py --only take-a-snapshot   # one task; may be given again
```

It builds Base with the lab account and boots a new copy of its disk, as the
desktop check does. It unlocks, installs Claude Code by its recipe, so the
guest needs the network, waits for the person's keyring to unlock, and writes
Lever's settings: Claude Code on, OpenCode off, and new threads on Claude
Fable 5.2 in Ask first. Then it types each task into a new thread from the
Agent's surface, summoned afresh so it has the keyboard whatever window the
task's setup opened. It says yes to every
request, share, and ask, as the person who asked would, one at a time as the
drawer shows them, and picks the first option of each question from the
keyboard, since the shell records no control for one. It follows
the turn to its end, puts the drawer away, and looks for what the task should
have left behind.

**The sign-in comes from the runner's environment.** A person makes a token
once, outside the repo, with `claude setup-token`, and sets it in
`CROWBAROS_LAB_CLAUDE_CODE_OAUTH_TOKEN`. Claude Code reads such a token from
`CLAUDE_CODE_OAUTH_TOKEN`, though not under `--bare`. Version 2.1.337 kept
that variable out of the commands and tool servers it started, but it is
still in Claude Code's own process environment, which any process of the
person's can read. That is why the run searches all it keeps for it. Claude
Code's `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` is not used: it puts every session
back in its default mode. The lab has a variable of its
own, so a person's own token on the runner is never taken by mistake. The run
sends the token to the guest on standard input alone. There it is stored in
the person's keyring as the instance's sensitive value
([ADR 0062](../../docs/adr/0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md)),
and Lever's settings name the variable and never its value. When the run
ends, it clears the keyring item and deletes the guest's disk, killing the
guest first if it will not stop. The lab account's password is published, so
a disk that held the token is never kept. The run's log redacts the token. At
the end, every file in the run's directory is searched for it, and any file
it was in is named in the findings, with the token taken out. No shot is kept
while the drawer's text holds it, the last capture of a run included, nor
while the drawer cannot be read.

Lever reads the token from the keyring as it starts Claude Code (#631). The
keyring item's attributes are `KEYRING_ATTRIBUTES` in `exploratory_run.py`,
and a test holds them to the ones Lever looks a sensitive value up by, in
`lever/src/keyring.rs`. The run goes on to its tasks once Lever reports the
instance signed in. **Lever's probe does not yet see a token held in the
keyring (#663)**, so it reports the instance `not-signed-in` though it finds
the token, and the drawer then offers no composer for a new thread. Until
that is fixed, the run says so and stops before the first task, with its
findings saying why. It stops the same way while Lever holds the instance
locked or does not find the token. No run has yet stored the token this way
in a guest.

### Tasks

`exploratory_tasks.json` holds the tasks. Each has:

- `id`: the task's name, for `--only` and the findings.
- `ask`: what the person types. QEMU types it, so it holds letters, digits,
  spaces, and the punctuation `desktop_session.qmp_keys_for_text` knows.
- `leaves`: what the task should leave behind, each one of
  - `{"kind": "answer", "contains": TEXT}`: the thread's answer says it,
    whatever its case.
  - `{"kind": "file", "path": PATH, "contains": TEXT}`: a file, `~` for the
    person's home, holds the text, if one is given.
  - `{"kind": "window", "app_id": ID, "in_agent_workspace": true}`: a window
    of that app is open, and, if asked, it is this thread's and on the
    Agent's workspace, workspace 0. A thread's window moved to one of the
    person's workspaces is not.
  - `{"kind": "snapshot", "label": LABEL}`: `crowbar snapshots list` lists
    a snapshot of that label.
  - `{"kind": "command", "run": COMMAND}`: the command exits 0, as root.
- `setup` and `teardown`: steps run before and after, each
  `{"as": "root" | "person" | "app", "run": COMMAND}`. An `app` step starts
  the command through `crowbar-launcher as-app`, as an app the person starts,
  and names the app ID of the window it opens in `"window"`. The run waits for
  that window before it summons the drawer. A `pkill -f` pattern must not
  match the step's own text, or it kills the shell running it: write
  `'[a]pp-id x'`, not `'app-id x'`.
- `person`: what the person gives, for whoever reads the task.
- `minutes`: how long the turn is followed, 10 by default.

### Findings

A run writes into its own directory under `.lab/void-exploratory-runs/`:
`run.log`, the shots under `shots/`, the guest's logs as the desktop check
keeps them, and the findings, as `findings.json` and as `findings.md` for a
person. `findings.json` is:

```json
{
  "format": "crowbaros-exploratory-findings/1",
  "run": {
    "kind": "exploratory", "scored": false,
    "revision": "<commit>", "dirty": false, "built": true,
    "harness": "Claude Code", "harness_version": "<claude --version>",
    "model": "claude-fable-5-2",
    "sign_in": "<what the sign-in took, never whose account it is>",
    "stopped": "<why the run stopped early, when it did>",
    "token_found_in": ["<files the token was taken out of>"]
  },
  "tasks": [
    {
      "id": "...", "asked": "...",
      "should_leave": [{"kind": "..."}],
      "found": [{"expected": {"kind": "..."}, "seen": true, "found": "<what was there>"}],
      "thread": "<thread ID>", "model": "<the Model the thread reported>",
      "answer": "<the thread's last answer>",
      "turn_end": "done | failed | stopped | interrupted | timed out",
      "requests": [{"kind": "...", "detail": "...", "answered": "once | the first option of each question | null"}],
      "asks": 0,
      "shots": ["shots/<id>-01-asked.png"], "shots_withheld": [],
      "error": null, "seconds": 0
    }
  ]
}
```

`requests` holds each request, question, and share the person answered.
A share's `detail` is its label, and a request that offered no answer has
`answered` null. `seen` says whether one thing a task should leave was there. It is a finding
for whoever files from it, and the run adds none of them up. A task that
broke has its `error`, and the run goes on to the next. A turn that runs
out of its task's minutes is stopped through Lever before the task's
teardown, so it cannot go on changing the guest under the next task; one
that does not stop says so in the task's `error` and ends the run there,
with `stopped` naming the task. A task that breaks while its turn runs has
the turn stopped the same way. A run whose guest
disk could not be deleted says so in `stopped`, and exits 1. `--no-build`
makes `built` false: the run then booted the image the last build left.
