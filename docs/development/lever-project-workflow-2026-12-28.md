# Local project workflow acceptance

Issue #2025 has one deterministic cross-client check in the in-process Lever
suite. Run it from the repository root with

```sh
S=~/Code/infrastructure/services/spark-checks/spark-check.sh
"$S" "$PWD" tests --runs 1 --at-once 1 --cores 1 -p crowbar-lever --test in_process -- \
  service_in_process::conversations::goals::workflow::g9_cross_client_project_workflow_keeps_requests_goals_and_drafts_distinct_through_restart
```

The check uses a disposable repository and a plain manuscript folder. The
drawer and terminal use separate clients. It records a project conversation,
two goals, overlapping and dependent requests, an independent thread, a
correction, a scoped Stop and a real drawer decision. It disconnects the
drawer after a receipt, restarts Lever, edits the project folder and confirms
the saved goals, turns and draft key remain distinct. The harness is scripted,
so this check proves routing, persistence and ownership without inference,
provider access or copy integration.

## Desktop route

Run these checks one at a time on a fresh build of the same revision.

```sh
python3 lab/void/desktop_check.py --only project-desktop
python3 lab/void/desktop_check.py --only project-capacity
python3 lab/void/desktop_check.py --only assignment-recovery
python3 lab/void/desktop_check.py --only drawer
```

The project desktop route covers the drawer and terminal project paths,
keyboard focus, project drafts and return to the source window. Project
capacity covers overlapping goals, correction, Stop and terminal status.
Assignment recovery covers a held result and reconnect. The drawer route
covers narrow and wide layouts, keyboard navigation, light and dark themes,
larger text and focus retention when incoming work arrives. These routes use
the local scripted Model. They are plumbing and presentation checks, not live
Model evidence.

Run the terminal client project checks separately with

```sh
S=~/Code/infrastructure/services/spark-checks/spark-check.sh
"$S" "$PWD" tests --runs 1 --at-once 1 --cores 1 -p crowbar-lever --test terminal_client -- project::
```

Record live Model observations from the designated CrowbarOS machine in the
pull request evidence. Keep them separate from these scripted results and
report any state that could not be reached. Cost and timing are unknown unless
measured with the same workload.
