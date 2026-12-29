# Local project workflow acceptance

Issue #2025 has a deterministic cross-client check in the in-process Lever
suite. Run it from the repository root with the capacity wrapper so builds
share the machine safely.

On a fresh checkout, prepare the pinned GPUI source before the first Cargo
command.

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
```

```sh
python3 base/capacity.py run -- cargo test --locked -p crowbar-lever --test in_process -- \
  service_in_process::conversations::goals::workflow::
```

The check creates a disposable Git project and an ordinary manuscript project.
It starts six requests in the first project from the drawer and terminal. Those
requests include one independent thread and five overlapping or queued goal
requests. It corrects one goal, stops another and sends a seventh request from
the terminal in the manuscript project. The check drives all three scripted
sessions, answers a real decision on the first thread while the independent
thread is progressing, rejects an answer addressed to the wrong thread,
observes a file change after restart, disconnects after receipts, restarts
Lever and replays accepted, refused and dropped receipts. It verifies exact
prompts, stopped and interrupted turns, goal revisions, the file-change
summary, project folders, the manuscript receipt and absence of duplicate
work. The harness is scripted, so this check proves routing, persistence and
ownership without inference or provider access.

Lever does not store the text of an unsent drawer draft. The in-process check
therefore verifies the receipt identity and the returned thread. The desktop
draft route verifies text, destination and staged material across restart.

## Desktop route

Run these checks one at a time on a fresh build of the same revision.

```sh
python3 lab/void/desktop_check.py --only project-desktop
python3 lab/void/desktop_check.py --only project-capacity
python3 lab/void/desktop_check.py --only assignment-recovery
python3 lab/void/desktop_check.py --only drafts
python3 lab/void/desktop_check.py --only drawer
python3 lab/void/project_gallery.py
```

The project desktop route covers the drawer and terminal project paths,
keyboard focus, project drafts and return to the source window. Project
capacity covers overlapping goals, correction, Stop and terminal status.
Assignment recovery covers a held result and reconnect. The drafts route
covers text, destination and staged material across restart. The drawer route
covers the default drawer on one display, including keyboard navigation and
focus retention when incoming work arrives. The project gallery covers the
project list at narrow and wide layouts, larger text and Dark and Light themes.
These routes use the local scripted Model or fixed records. They are plumbing
and presentation checks, not live Model evidence. The in-process check owns
deterministic routing and persistence. The project desktop and draft routes own
the ordinary-folder workflow, keyboard paths and unsent drawer draft text. The
project gallery owns layout sizes, text size and themes. It was unavailable in
this validation environment because its Wayland prerequisites were missing.

`project_gallery.py` needs `sway`, `swaymsg`, `wtype` and `grim` on `PATH` for
its headless Wayland display. The issue #2025 validation could not run this
route where `sway` was unavailable, so it has no gallery captures to claim.

Build the Lever examples before running the terminal client project checks.

```sh
python3 base/capacity.py run -- cargo build --locked -p crowbar-lever --examples
python3 base/capacity.py run -- cargo test --locked -p crowbar-lever --test terminal_client -- project::
```

For the same independent-thread workload, record manual switches,
interruptions, misplaced requests and unverified completions alongside the
project-conversation results. The deterministic harness proves routing and
persistence. Live Model behavior, cost and timing remain unknown unless they
are measured with the same workload on the designated CrowbarOS machine.
Record live observations separately from scripted results and include the
input, observed result and any state that could not be reached.

## Scripted validation record

On 2026-12-28, revision `9c2e80bb81` was tested against base
`cf04e440a1`. The in-process workflow command above passed once and then five
repeated runs. The held assignment-result workflow passed once and then five
repeated runs. The terminal project suite passed 44 tests. The scripted run
used the fake harness, a disposable Git project, a separate manuscript folder,
six first-project requests and a seventh manuscript request. It observed zero
manual harness switches, two interrupted project turns, one rejected
misdirected answer and no unverified completions. No live provider answered
these scripted turns.

The dependency case uses queue order as its deterministic stand-in. The
independent-thread workload observed zero manual harness switches, two
interrupted project turns, one rejected misdirected answer and no unverified
completions. A same-workload baseline was not measured, so differences in
manual switches, interruptions, misplaced requests or unverified completions
remain unknown.

### Scripted desktop record

On 2026-12-28 at revision `e4e0372e35`, the fresh desktop routes for
project-desktop, assignment-recovery and drafts passed with 60, 25 and 27
checks. They used fixed scripted Models, so they verified the drawer, terminal,
drafts, recovery and presentation plumbing. The project-capacity selector was
unavailable in that validation checkout. The project gallery was unavailable
because `sway`, `swaymsg`, `wtype` and `grim` were missing. No live Model cost or
timing claim was measured, and no live-model bug was found or fixed in this
scripted run.

## Live validation record

On 2026-12-28 at revision `e4e0372e35`, a live Model run on synthetic projects
read `chapter.md`, completed a follow-up checklist, created an independent
thread, added, corrected and stopped goals, restarted Lever, resumed the first
project, replayed a duplicate-key request without new work and returned to a
separate manuscript project after restart. All observed replies and folder
identities matched the requested destinations, and no live-model bug was found.
A later live drawer input check opened a synthetic project folder and returned
the exact `DRAWER_OK` response from `chapter.md` without editing the file.
Drawer focus retention during incoming updates, the project gallery's themes
and sizes, the project-capacity scenario, held assignment recovery and live
cost or timing remain unmeasured. The final council review found no remaining
blockers.
