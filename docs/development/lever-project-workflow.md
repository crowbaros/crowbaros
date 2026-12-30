# Local project workflow acceptance

Run the same seven requests in independent threads and in project
conversations. Compare the destinations, interruptions and verified
answers after restart. The [scripted comparison](lever-project-workflow-2026-12-30.md)
records the results for [#1046](https://github.com/crowbaros/crowbaros/issues/1046).
The earlier records below cover the [G9 walkthrough](https://github.com/crowbaros/crowbaros/issues/2025)
at the revisions they name.

## Run the deterministic check

From the repository root, prepare GPUI once on a fresh checkout. Run the
[workflow tests](../../lever/tests/in_process/service_in_process/conversations/goals/workflow.rs)
with the capacity wrapper. CI runs them in Lever's in-process suite.

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
python3 base/capacity.py run -- cargo test --locked -p crowbar-lever --test in_process -- \
  g9_ --show-output
```

The test uses Lever's service, a fresh SQLite store, the drawer and terminal
request paths and a scripted harness. It runs the
[same seven sends](../../lever/tests/in_process/service_in_process/conversations/goals/workflow/requests.rs)
twice. Each run opens a disposable Git project and a separate manuscript
folder without Git.

| Client | Send | Expected result after restart |
| --- | --- | --- |
| Drawer | Inspect the independent notes | A separate thread in the first project, with the answer from `notes.md` |
| Terminal | Check the references | The stopped attempt and the correction |
| Drawer | Prepare the ending | A completed turn matching `ending.md` |
| Terminal | Check the references again | Withdrawn when correcting the references |
| Terminal | Verify a reference and cite it in a note | An interrupted turn with its decision and two completed tasks held for review |
| Terminal | Prepare the appendix | Withdrawn as part of stopping the ending |
| Terminal | Independent manuscript notes | An interrupted turn in the second project |

With independent threads, open one thread for each subject and use it
again for follow-ups. The harness declines the two follow-ups as
busy. Take back the references follow-up, steer the correction and stop
that turn. Withdraw the appendix before the ending finishes. Then stop
the ending thread's wait.

With project conversations, record three goals from an opening turn.
Name a goal and its revision on the five related sends in one conversation.
**Correct goal** stops the running references turn, withdraws the
obsolete follow-up and marks the earlier work for review.
**Stop goal** drops the appendix and holds only the ending's wait.
The notes stay independent. The seventh send opens the manuscript
conversation.

In both runs, check for exactly one cancellation of the references
session before the harness acknowledges the stop. Stopping the ending
later must leave the citation running.

While the notes progress, try to answer the citation's decision from the
notes thread. Only the owner's answer should reach the harness.

The [citation check](../../lever/tests/in_process/service_in_process/conversations/goals/workflow/dependency.rs)
gives the active citation turn two tasks in one group. The second uses
`after: [1]`. It has no child while the lookup runs. Check that the first
task's ID and answer reach the second prompt's context together. In a
separate run the lookup supplies the same text and then fails. The
citation must have no child and send no prompt.

Disconnect both clients and restart Lever. Inspect the held results,
change `chapter.md` and reconcile the receipts. Reading the records must
start no work. Send a follow-up, edit the file again and check the
comparison for that turn. A separate recovery test interrupts a return,
reconnects the parent and explicitly returns the result once. A repeated
recovery must start nothing.

Read the two lines of counts from the seven-request test.

- A **manual thread switch** is a change in the thread ID Lever returns
  on consecutive sends from one client.
- A **target change** counts a change in the returned thread ID or the
  goal ID named in the request. Changing both counts once. Both measures
  skip each client's first send. Clicks, focus changes and time spent
  navigating are outside these counts.
- An **interruption** is a sent turn saved as `interrupted`. A deliberate
  Stop and a withdrawn message have different outcomes.
- A **misplaced request** has the wrong thread, goal, project or working
  folder, or appears in another thread's history. A rejected answer
  never reaches the harness and is counted separately.
- An **unverified completion** is a `done` turn whose answer or file
  differs from the expected result. An interrupted parent stays interrupted
  even when both child tasks are done.

Only the seven sends enter these counts. Setup, correction, Stop, the
decision, reconciliation and the later file check are controls. Lever
stores a drawer draft's receipt. The shell keeps its unsent text and
staged material.

## Desktop route

Run the following from the repository root. The five
[desktop checks](../../lab/void/README.md#check-a-desktop-change) share
one fresh build. Each boots its own disposable guest in turn. Open the
numbered captures in each run directory in order and compare them with
`desktop.log` and `results.json`.

```sh
python3 lab/void/desktop_check.py --only project-desktop,project-capacity,assignment-recovery,drafts,drawer
```

| Route | Check |
| --- | --- |
| [Project desktop](../../lab/void/README.md#review-projects-on-the-desktop) | The terminal retry reaches the drawer once. Check correction, scoped Stop, stale evidence, keyboard return and the other project's note. |
| [Project capacity](../../lab/void/README.md#review-project-capacity) | Two goals share one place with an independent parent. Compare queue positions, Stop and correction with terminal status. |
| [Assignment recovery](../../lab/void/README.md#review-assignment-recovery) | Return to a draft, resume unsent assignments, inspect the repeat warning and check the stopped group after restart. |
| [Drafts](../../lab/void/README.md#review-draft-recovery) | Check the exact text, project, quote and attachment through restarts and the next keystroke. |
| [Drawer](../../lab/void/README.md#review-a-drawer-change) | Check that arriving requests leave the keyboard with the current window and that the decision opens in its own thread. |

Run the [project gallery](../../lab/void/README.md#review-the-project-list-in-both-themes)
separately to check narrow and wide layouts, larger text and Dark and
Light themes. It needs `sway`, `swaymsg`, `wtype` and `grim`. [#2122](https://github.com/crowbaros/crowbaros/issues/2122)
covers the prerequisites. [#2123](https://github.com/crowbaros/crowbaros/pull/2123)
records the separate gallery run.

```sh
python3 lab/void/project_gallery.py --check-tools
python3 lab/void/project_gallery.py
```

For the terminal project suite, build the examples first.

```sh
python3 base/capacity.py run -- cargo build --locked -p crowbar-lever --examples
python3 base/capacity.py run -- cargo test --locked -p crowbar-lever --test terminal_client -- project::
```

These checks use synthetic projects and scripted replies. Record live
focus during incoming updates, capacity, recovery, cost and timing as
unmeasured until a separate live check measures them.

## Scripted validation record

On 2026-12-28, revision `e9d6c97b44` was tested against base
`cf04e440a1`. The cross-client project workflow test passed 30 of 30
repetitions. The held assignment-result workflow test passed 6 of 6
repetitions.
The terminal project suite passed 44 tests. The scripted run
used the fake harness, a disposable Git project, a separate manuscript folder,
six first-project requests and a seventh manuscript request. It observed zero
manual harness switches, two interrupted project turns, one rejected
misdirected answer and no unverified completions. No live provider answered
these scripted turns.

The dependency case uses queue order as its deterministic stand-in. A same-
workload independent-thread baseline was not measured, so differences in
manual switches, interruptions, misplaced requests or unverified completions
remain unknown.

### Scripted desktop record

On 2026-12-28 at revision `e4e0372e35`, the fresh desktop routes for
project-desktop, assignment-recovery and drafts passed with 60, 25 and 27
checks. They used fixed scripted Models, so they verified the drawer, terminal,
drafts, recovery and presentation plumbing. The project-capacity and drawer
routes were not included in that validation run. The project gallery was unavailable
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
cost or timing remain unmeasured.
