# Choosing changes from competing versions of one goal

The [alternatives](../../lever/README.md#versions)
and [integration](../../lever/README.md#integrate-copies) checks for
[issue #2028](https://github.com/crowbaros/crowbaros/issues/2028) ran on
December 30, 2026 UTC. The base was
`06ff11fb402c31e0b3658791b329f2fc2ae58ef3` on main. The projects and
messages were synthetic. The harnesses were scripted.

## What the base accepted

With only the [four service regressions](../../lever/tests/in_process/service_in_process/thread_actions/work/order/waiting/goal_returns/alternatives.rs)
on that base, all four failed. The test snapshot was `c1b513adf`,
formatted and committed as `bf35ad686a`.

| Input | Result on the base |
| --- | --- |
| Save a choice from the review before a correction. | Lever saved the old choice. |
| Name the new goal revision and compare the previously chosen copies. | Lever allowed the comparison. |
| Add a file to one chosen copy and restart Lever. | The old choice could still be compared. |
| Clear the choice and choose the same pair again. | Apply accepted the first preview and wrote the project. |

The same checks passed with the change. Each refused action left the
original text in place with no saved application for the goal.

In a Git project the scripted Agent received a return naming the tasks
and explaining what choosing allowed. The person revised the middle of a
chapter in one child and kept its sibling’s opening. After a correction
they chose the two turns again and restarted Lever. Choosing a different
pair or dropping a member at comparison failed. Applying the reviewed
changes preserved a later edit to the last line at the destination and a
third ending in its own copy. Each source on the receipt identified the
group, task, common start, decision, turn and file revision.

In that test the simulated control group could not start the saved
check. The failed run stayed on the receipt with the destination and goal
revision. The goal remained open and unverified. In a separate case a
failed revision left both its unfinished text and its sibling’s work
intact. Lever refused to substitute the sibling for the saved pair.

## Two document versions and Stop

The [terminal check](../../lever/tests/terminal_client/project/alternatives.rs)
ran the terminal client against a scripted OpenCode session in an ordinary
folder. Starting from one chapter, the first copy changed its opening and
the second changed its ending. `crowbar-agent project PROJECT --status`
listed one `versions` command for the group. Running that command showed
that visiting a workspace needs a display and gave `--resume` for each
child thread.

The test passed the review and two `--choose` arguments to `versions`.
The reply gave an `integrate` command naming both copies, the goal and
`--expect 1`. Two `--keep` arguments produced a preview. Correcting the
goal to “Preserve the last sentence” left the earlier choice visible
and removed the shortcut to integration. Stop left the original text
unchanged. A separate service check stopped the goal with a preview
outstanding, rejected Apply and read both copies back.

## Selection rules and older records

The [protocol checks](../../libs/crowbar-protocol/src/lever/versions/tests.rs)
varied the selected set, current and saved goal revisions, file edits,
new turns and blocked versions. A saved set is usable in full or requires
another review. Older tasks, comparisons and recovery sources decoded
and round-tripped. A choice without a goal revision could still be read
outside a goal and could never transfer to a goal.

The saved task JSON changed. Under the
[database rule](../../lever/README.md#which-databases-lever-opens), Lever
opens a fresh database. Its [startup test](../../lever/tests/suite/projects/copies.rs)
checks that the previous database, its write-ahead log, shared memory and
the work beside them stay intact, including unique files in a copy.
The threads and projects in that database do not migrate.

## A choice can change while a preview is open

The [recovery checks](../../lever/src/project/recovery/integration/tests/alternatives.rs)
exercised the write authorization callback. The [service checks](../../lever/tests/in_process/service_in_process/thread_actions/work/order/waiting/goal_returns/alternatives/ownership.rs)
used the actual assignment, restart, promotion and project operations.
The table compares the implementation at `ee34ca33a` with the corrected
one. The earlier runs used tests added on top of that revision.
The interrupted assignment needed both scripted harnesses after restart.
With both present, `f60bc6356` reproduced the refusal at Compare.

| Input | Earlier result | Result with the corrections |
| --- | --- | --- |
| Add an unrelated file to a chosen copy after the first check, just before writing the chapter. Try each copy, keeping an edit from the first alone. | Lever wrote the chapter. | The receipt said `unchanged`. The chapter and the late edit were intact. |
| Compare two groups. Keep an edit from the first and advance the second decision by two. | Apply accepted the first preview. | The old change ID and preview failed. Both changed on a fresh comparison. Only the first source appeared on the receipt. |
| Interrupt a child, resume it, finish turn 2 and choose it. | Compare gave a warning about removal. | Turn 2 could be compared and previewed. Removal stayed blocked. A new turn blocked the choice during and after the turn. |
| Make a child independent, with and without a prior choice, and edit its copy. | Comparing that copy failed. | The person could preview that copy separately or with a chosen sibling. The group withheld the independent turn. |
| Give the goal nine more assignments. | The earlier comparison disappeared. | The goal kept the group separate from the eight latest tasks. With nine groups it linked the newest eight, indicated more were available and still allowed a direct review of the first. |

## Reading choices in the drawer and terminal

The [drawer tests](../../apps/shell/src/drawer/render/tests/projects/goals/integration/alternatives.rs)
used the keyboard and inspected the accessibility tree at 360 pixels
with larger text in light and dark themes. One stale member of a pair
made the unchanged member say both **Saved choice** and **Unselected**.
The corrected row showed **Earlier choice**. Selecting it displayed
**Selected · save to keep this choice**.
Two versions with the same name had distinct buttons naming their
copies. An unavailable thread kept the comparison open with a message.
An earlier group was reachable by keyboard. The A shortcut was available
only for a single group. When two belonged to the same turn, the person
could choose which group to open.

At `ee34ca33a` the terminal asked for another review after Stop. With
the correction, the terminal test saved a pair for revision 2, stopped
the goal, resumed it and finished it. Both `--status` and `versions` showed
**Recorded choice** with the original turns on the closed goal. Neither
the prompt to choose again nor an integration command appeared in
`versions`.

## On the desktop

The [scripted route](../../lab/void/scenarios/alternatives.py) used a Git
project with a two-line guide, a fresh temporary profile and three Editor
windows. The request was “Try three endings for the guide and show each
in Editor.” The parent’s unsent draft was “Keep the map”.

Two earlier runs exposed problems in the driver. A fresh build at
`f33b5da0c3` reached the first pending selection. Its sixth frame showed
**Deselect** focused and **Save choice** visible, but the driver waited for
empty space outside the dialog. It now waits for the control. A driver
trial on that image reached the saved choice. A request to close an
Editor immediately after keyboard input did not close it. The route
waits for typing to settle and checks both the window ID in the reply
and the disappearance of that window. Neither run reached verification.

The clean build at `e46728e913b126c669c5922ada96f0f7c34189b4`
finished the entire route. Its `desktop.log` and `results.json` recorded
62 passes and no failures. The 24 numbered captures showed a wording
problem. The same copy had one **Version** in frame 12 and a different
one in frame 13. One identified the chosen files and one identified
the integration source. The receipt contained both values. A terminal
check and a drawer check at `45c558804` exposed the ambiguity, including
a receipt whose tasks were no longer listed at the goal.

A fresh image built from the clean revision
`d59b7a97b872985a02276f803ea97b68f6fd5be3` completed the same route.
Both `desktop.log` and `results.json` recorded 62 passes and no failures.
All 24 numbered captures were inspected in order. In frames 12–18 the
version beside each copy matched the chosen files through comparison,
preview, application, verification and the goal. The terminal showed the
same versions. The scroll area cut off some unfocused content at its
edge. The focused controls, chosen version labels and footer stayed
readable.

| Frames | Input and visible result |
| --- | --- |
| 01–03 | Visit and Back cycled through Quiet, Inviting and Practical. The last line in Editor was different in each. The caret stayed at the end of “Keep the map” in the parent. |
| 04–07 | Compare showed one common start and three copy IDs. Tab and Enter opened Quiet. “Mention the tide” produced its second turn. The other versions stayed the same. Space put focus on **Deselect** with **Save choice** available. Saving showed **Compare changes**. |
| 08–09 | Revisiting Quiet, closing Inviting’s Editor and restarting Lever kept the choice. The terminal showed the same turn and revision. Declining the separate discard kept three endings. Confirming it on a fresh review removed only Inviting’s copy. At text size 20 in the light theme the controls wrapped, the focused button remained visible and the footer stayed clear. |
| 10–12 | A terminal correction asked to keep the tide ending and a separate ticket note. Comparison with the earlier choice failed. Ctrl+Shift+G and A showed revision 2 and the earlier choice for revision 1. Opening Quiet and pressing Alt+Left restored its task link and the parent draft. The person chose Quiet turn 2 and Practical turn 1. |
| 13–15 | The two selected edits showed **Unselect**. The competing chapter edit still offered **Keep**. Preview showed the tide ending in `chapter.txt` and the new `tickets.txt`. Both copies and the project stayed intact until **Apply selection**. The receipt showed **Applied · no project check**. |
| 16–18 | Enter on **Run check** ran the saved **Check the guide** command in the project. It checked the two selected lines and “Bring a coat.” with `grep -Fqx`. The run exited 0. Review, the goal and terminal status showed **Verified in project**. The goal stayed open at revision 2. |
| 19–24 | At 360 pixels the first choice had a visible focus ring and **Compare changes** stayed available. The child kept its follow-up across 744, 792, 984 and 1,032 pixels. A yellow warning on its original turn said the project had changed. The separate Agent window showed the same choice. On docking, the first key reached the original draft. Reading the result started no harness. |

## Looking up a copy

The [store regression](../../lever/src/store/tests/lookups.rs) counts SQLite
virtual machine instructions for the production lookup in histories with
10 and 500 assignment groups. It covers an alternative outside a goal
and a missing copy. Each count must stay within twice the smaller case.
With the test alone on `3571dc2ba`, the first case failed with 242
instructions in the short history and 10,532 in the long one.

A separate in-memory probe used the schema and SQL from `3571dc2ba`
and `ccfdf4616`. Each group held one task with an alternative. Every
other group had an explicit goal route. A progress handler counted
instructions for the first copy with a goal, the first copy without one
and an absent copy, in that order. Each query had to return the expected
owner or no owner.

| Groups | Before indexing copies and querying the group directly | With indexed lookups and the promotion check |
| ---: | ---: | ---: |
| 10 | 298 / 292 / 70 | 104 / 93 / 27 |
| 500 | 12,058 / 12,052 / 2,030 | 104 / 93 / 27 |
| 10,000 | 240,058 / 240,052 / 40,030 | 104 / 93 / 27 |

These are instruction counts for the lookup alone. They say nothing
about the elapsed time to compare files or display the result.

## Repeating the checks

Run the [crate checks](../architecture.md#running-the-checks) for Lever,
the terminal client, the protocol and the shell. The filter
`goal_alternatives_` selects the associated protocol, recovery, service,
terminal and drawer checks. For the desktop, follow
[Compare versions](../../lab/void/README.md#compare-versions) with a
fresh image.

```sh
python3 base/capacity.py run -- python3 lab/void/desktop_check.py --only alternatives
```

| Revision | Check | Result |
| --- | --- | --- |
| `ccfdf4616` | Lever, protocol and terminal after the authorization and availability corrections | 6,532 passed, 109 ignored. Formatting, both Clippy builds and architecture checks passed. |
| `d390824ea` | Shell with the file version beside each copy | 3,699 passed, five ignored. Formatting, both Clippy builds and architecture checks passed. |
| `d390824ea` | Terminal comparison and preview | The two versions matched the full chosen file revisions. |
| `d390824ea` | Desktop driver unit tests and Python checks | 523 passed. Ruff passed. |
| `d390824ea` | Protocol verification | All 30 existing proof harnesses passed. The new selection behavior is covered by property and integration tests. |
| `d59b7a97b` | Full Lever, protocol and terminal checks with the matching version labels | 6,532 passed, 109 ignored. Formatting, build, both Clippy builds and architecture checks passed. |
| `d59b7a97b` | Fresh desktop image and the alternatives route | 62 passed, zero failures. Inspected all 24 numbered captures. |

## Scope

The service, terminal and desktop fixtures ran scripted harnesses. No
live Model judged the work. The checks used synthetic projects and a
disposable guest. The screen checks cover the shown desktop sizes,
keyboard paths, themes and captures. They do not establish motion,
input timing, screen reader behavior or performance with 30 projects
and 600 threads. Hardware displays, paired machines, streamed previews
and system copies were outside this exercise.
