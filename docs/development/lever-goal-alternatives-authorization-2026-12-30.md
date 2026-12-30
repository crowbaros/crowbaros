# Keeping the chosen versions through a project write

These checks on December 30, 2026 UTC follow the [first walkthrough](lever-goal-alternatives-2026-12-30.md)
for [issue #2028](https://github.com/crowbaros/crowbaros/issues/2028).
The base on main was `06ff11fb402c31e0b3658791b329f2fc2ae58ef3`.
The first two checks reproduced failures with the production code
at `4e297b660`.

## Clear during Apply

The [service fixture](../../lever/tests/in_process/service_in_process/thread_actions/work/order/waiting/goal_returns/alternatives/applying.rs)
started two versions of a chapter. The person chose one edit from each,
previewed the combination and requested Apply. The test waited for the
recovery point to link to the goal, then for the worker to request
permission to write. Before answering, it asked to clear the choice
from another client and waited for the file review to finish. The
original chapter was still there.

On the next wake the service authorized the worker and processed the
completed review. At `ccc072738` Clear succeeded and the worker then
applied the old pair.

At `073fb0368` Lever checked for an active application when saving
the choice. Clear returned an error explaining that Lever was applying
the changes. The worker applied both edits. The saved pair stayed on
record. The person could clear it after Apply finished. All 20 one-core
trials passed.

At `b84508976` a second case tried to replace the pair with one copy on
the same wake as the write authorization after the full file scan.
Lever refused to change the choice. Both cases passed together in 20
one-core trials.

## Returning to an earlier group

The [keyboard check](../../apps/shell/src/drawer/render/tests/projects/goals/integration/alternatives.rs)
used a 360-pixel drawer with the unsent message “Keep my draft”.
Eight newer assignments filled the task list. Ctrl+Shift+G and A opened
the earlier comparison. From its two identically named endings the
test used **Open thread** for the second copy, then Alt+Left.

At `491ee697f` the draft survived, but the accessibility tree placed
focus on the goal heading. At `a3895524c` focus returned to
**Compare versions**. Enter opened the same group. At `7eb63bc6b`
another group arrived during the visit, on the same turn. The link
to the original group moved to second place. It retained focus and
Enter opened that same comparison again.

## Stop and new instructions during the file scan

After the first write authorization, Lever still had to scan the
working files in every chosen copy. The service test included a
1 MiB file named `z-figure` in one copy. It selected only the chapter edits.
It released the worker to scan and sent Stop before the next service
wake. The reply acknowledged revision 2. The chapter was still the
original at that point.

At `9dd3a41fd` the worker subsequently reported `applied` with `text`
in the list of written files. Correcting the goal at the same point to
“Keep the whole chapter as it is.” gave the same failure.

At `a609e105f` the worker rechecked authority after the full scan and
checked the selected inputs and destination before writing. Stop,
Correct and Edit each left the original file intact with an `unchanged`
receipt and no written files. The three service tests for changing a
choice, stopping a goal and revising its instructions passed together
in 20 one-core runs, 60 test executions in all. Worker readiness and
the service event loop set the order of the two clients’ requests.

## The desktop and terminal

A fresh build from the clean revision
`b845089766ba6de09c6e7ee6e3c044cfee2d0fbf` repeated the
[three endings](lever-goal-alternatives-2026-12-30.md#on-the-desktop)
exercise. Both `desktop.log` and `results.json` recorded 62 passes
and zero failures. All 24 numbered captures were inspected in order.

| Frames | Input and visible result |
| --- | --- |
| 01–07 | Visit and Back showed a different ending in each Editor. The parent kept “Keep the map”. Tab and Enter opened Quiet. “Mention the tide” changed that ending alone. Space focused **Deselect** and enabled **Save choice**. Saving offered **Compare changes**. |
| 08–10 | Closing another Editor and restarting Lever kept Quiet’s second turn in the terminal and drawer. Declining discard kept all three copies. Confirming on a fresh review removed only Inviting. At text size 20 in the light theme the controls wrapped above the footer. A terminal correction left the earlier choice on record and blocked comparison. |
| 11 | Alt+Left from Quiet returned to the corrected goal. The focus ring surrounded **done · Quiet**. The draft stayed intact. |
| 12–18 | Saving Quiet turn 2 and Practical turn 1 kept the same file versions through preview, Apply, the saved result and the goal. Only the tide ending and the separate ticket note reached the project. The result said **Applied · no project check**. Enter on **Run check** ran **Check the guide** at the destination. The goal and terminal then showed **Verified in project** for revision 2. The goal stayed open. |
| 19–24 | At 360 pixels the focused button and footer remained visible. The child retained its follow-up from 744 to 1,032 pixels and warned in yellow that the original turn might be stale. The Agent window kept the same choice. After docking, typing “s” and pressing Backspace edited the original draft without sending it. |

At the scroll boundary some unfocused content continued below the
visible area. The focused actions, file versions and footer remained
readable. The desktop route used three assignments. The keyboard test
covered an older group beyond the eight visible tasks. The service
tests controlled the timing of changes during Apply. These checks used
synthetic projects and scripted harnesses. They did not exercise a live
Model, physical displays, screen readers, animation timing or a large
collection of projects.

## Full checks

The same clean revision passed formatting, builds, both Clippy
configurations and the architecture checks for each set of crates.

| Crates | Passed | Failed | Ignored |
| --- | ---: | ---: | ---: |
| Lever, the terminal client and the protocol | 6,535 | 0 | 109 |
| Shell | 3,699 | 0 | 5 |

## Repeating the checks

Run the [crate checks](../architecture.md#running-the-checks) for Lever,
the protocol, the terminal client and the shell. The filter
`goal_returns::alternatives::applying::` selects the concurrent requests
in Lever’s `in_process` test. The drawer test is
`goal_alternatives_a_group_beyond_the_latest_tasks_is_reachable_from_the_keyboard`.
The [desktop route](../../lab/void/README.md#compare-versions) uses a
disposable guest and scripted harnesses.
