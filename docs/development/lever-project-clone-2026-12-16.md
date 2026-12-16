# Cloning a repository from Add project

[Delivery 6c](https://github.com/crowbaros/crowbaros/issues/1338) · 2026-12-16 UTC

I ran the [drawer walkthrough](../../lab/void/README.md#review-a-drawer-change)
with a fresh guest built from `9dd9bdcd86c858c1917863ed0d03eef6109889b0`.
Its base on main was `785104a5acf7ae20d19e804fa9583006056d45c5`.
The guest checked that the shell, Fulcrum, Lever and the launcher
matched the build. All 52 checks passed in `results.json`.
I inspected the 21 numbered captures in order.

## What the drawer showed

- In 01 through 01f, I opened a local repository, two Manuscript
  folders and a new project. The picker showed both Manuscript paths.
  The first project kept its additional folder after opening an alias.
  The drawer offered **Clone a Git repository** before Model setup.
- In 01f1, I backed out of review, confirmed a second time and
  cancelled while Git was reading the fixture. The drawer showed
  the cancellation and kept both fields editable. No project or
  checkout appeared.
- In 01f2 and 01f3, an occupied destination and a missing source
  gave different messages. The focus ring and the end of the edited
  path were visible. The input scrolled horizontally for long paths.
  The existing files stayed in place. The failed clone left no
  staging folder.
- In 01f4, review showed the complete local remote and destination
  above **Clone and open**. Correcting the remote and confirming
  opened Reading in 01f5. Its primary folder matched the review.
  The launcher ran Git as the person. The checkout belonged to that
  account with mode `0700`, contained the committed files and had
  no marker from the supplied setup action.
- In 01g, after a Lever restart, all five project IDs and folders
  matched the saved list. Lever had started no harness and the
  scripted Model had received no prompt. In 02 through 09, I entered
  a two-line question, put the drawer away and returned to the
  draft. Only Enter sent it. I reopened the same answer and closed
  the drawer with focus back in the terminal.

## Recovery and limits

The [socket tests](../../lever/tests/suite/projects/folders.rs)
moved a completed checkout out of the way and put a different folder
at the same path. Registration refused the substitute. Restoring the
original let the same request succeed and survive a restart without
creating any thread. The [drawer tests](../../apps/shell/src/drawer/render/tests/projects/clone.rs)
checked keyboard access and retry at 360 × 480. The recovery shortcut
appeared only when Lever could open the folder.

Across the affected crates 3,833 Rust tests passed and seven were
ignored. The harness shutdown test ran separately under an isolated
user ID. Formatting, both Clippy runs, workspace guardrails, 159 xtask
tests, 218 desktop lab tests, Python and shell lint and 90 workflow
tests passed.

The guest used the pinned drawer on a 1280 × 960 Dark desktop and
local Git fixtures. The checkout replacement check ran at the socket.
No remote sign-in, live HTTPS or SSH transfer, hosted Model, light
theme or popped-out layout was exercised. These checks establish no
network or input latency measurements.
