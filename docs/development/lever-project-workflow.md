# Local project workflow acceptance

Issue #2025 has a deterministic cross-client check in the in-process Lever
suite. Run it from the repository root with the capacity wrapper so builds
share the machine safely.

```sh
python3 base/capacity.py run -- cargo test --locked -p crowbar-lever --test in_process -- \
  service_in_process::conversations::goals::workflow::g9_cross_client_project_workflow_keeps_requests_goals_and_drafts_distinct_through_restart
```

The check creates a disposable Git project and an ordinary manuscript project.
It starts six project requests from the drawer and terminal, including an
overlap, a dependent queued request, a correction and a scoped Stop. A seventh
request starts in the manuscript project from the terminal. The check drives
both scripted sessions, answers a real decision while the dependent request is
running, rejects an answer addressed to the wrong thread, observes a file
change, disconnects after receipts, restarts Lever and replays accepted
receipts. It verifies the exact prompts, stopped turn, goal revisions, file
change summary, project folders, manuscript receipt and absence of duplicate
work. The harness is scripted, so this check proves routing, persistence and
ownership without inference or provider access.

Lever does not store the text of an unsent drawer draft. The in-process check
therefore verifies the draft receipt and project return. The desktop draft
route verifies text, destination and staged material across restart.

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
and presentation checks, not live Model evidence.

Run the terminal client project checks separately with

```sh
python3 base/capacity.py run -- cargo test --locked -p crowbar-lever --test terminal_client -- project::
```

For the same independent-thread workload, record manual switches,
interruptions, misplaced requests and unverified completions alongside the
project-conversation results. The deterministic harness proves routing and
persistence. Live Model behavior, cost and timing remain unknown unless they
are measured with the same workload on the designated CrowbarOS machine.
Record live observations separately from scripted results and include the
input, observed result and any state that could not be reached.
