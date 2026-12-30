# Following an open delegate across assignments

On December 30, 2026, the [open delegate checks](lever-open-delegates-2026-12-30.md)
for [#1781](https://github.com/crowbaros/crowbaros/issues/1781) and
[#1780](https://github.com/crowbaros/crowbaros/issues/1780) also covered
older assignments, retries, restoration and short windows. The revisions
below were based on `b7dd00d7a7a9` on `main`. The checks used scripted
harnesses, temporary files and fixed records. No live Model, signed-in
session or real approval was involved.

## The right assignment

The [service check](../../lever/tests/in_process/service_in_process/thread_actions/work/overlaps.rs)
had two children edit `chapter.md`. The parent received the first child’s
result. The check put that assignment outside the latest 64 turns.
On `95e0801f545e`, the parent’s task history still showed the overlap
but the open child’s snapshot omitted the assignment. In the final
check, the snapshot contained one matching row with the same warning.
Opening the parent on its own kept its usual history limit.

The [terminal checks](../../lever/tests/terminal_client.rs) found no
warning when sending a message with `--resume` or using `retry` on
`95e0801f545e`. The terminal also showed an old warning when the parent
continued an assignment before the terminal began following it. In the
final checks, the terminal found the latest assignment whether it was
on the same page or on a newer one. The warning appeared while a message
waited and cleared when Lever removed it. The parent’s unrelated requests
and replies stayed out of the child’s output.

## Leaving and stopping work

On `1fbf47c2ab20`, pressing Ctrl-C while the terminal waited for task
history closed the connection without stopping an accepted turn or
taking back a queued message. In the final check, the terminal sent
`stop` for the accepted turn or `unqueue` for the queued message. Even
when the late history reply was an error, a successful withdrawal said
“Taken back.” Both cancellations exited with status 130.

The [connection check](../../lever/client/src/connection.rs) on
`4418920a38c9` issued two requests and supplied just one reply.
The check failed while the second request waited for its own reply.
On `22018e9265a5`, the check supplied a late error for the first request
and an acknowledgment for the second. The second request got the
acknowledgment. All 15 connection checks passed.

While `--resume CHILD` was still loading the assignment on
`22018e9265a5`, Ctrl-C sent Stop for a working child. For an idle child,
it printed the history and exited with status 0. On `49d1517582f7`,
both cases exited with status 130 without another request or any
conversation output.

A second check on `22018e9265a5` interrupted a lookup after Lever
accepted a message. The terminal printed “There is no such thread.”
just before “Stopped.” On `49d1517582f7`, the terminal ignored the
late error from the interrupted lookup. A connection check supplied
three errors in order, one each for an earlier command, the interrupted
lookup and Stop. The terminal connection delivered the first and last.
All 16 connection checks passed.

When the parent was restored during a turn, Ctrl-C while looking up
the assignment stopped the child. On `22018e9265a5`, the next message
went out without asking for the parent’s tasks. On
`49d1517582f7`, the terminal checked the assignment again before
returning to the prompt. On the next turn it showed the warning for
`current.md`. It never repeated the older warning for `outdated.md`.

In an independent child on `49d1517582f7`, the check held back both the
parent’s task history and the reply to Stop. A second Ctrl-C started
another lookup. On `020443120c64`, the terminal finished the child’s
partial line and returned to the prompt. Closing input ended the session
with status 0 while both replies were still outstanding. The connection
closed without another request.

In a separate check, deferring that lookup left fresh warnings hidden
at the prompt. On `020443120c64`, a new task update after restoration
showed `current.md` once, without waiting for the next message. Without
an update, sending the next message checked for warnings again. In
both cases the terminal ignored the late reply’s `archived.md`.

With the first byte of the parent’s reply already in the terminal,
`020443120c64` still waited after input closed. The socket check timed
out after five seconds. On `66095ea589bb`, closing input ended the
session in both cases, with no reply bytes or with a partial header.
In a separate check the terminal received an event in two pieces while
“a draft” waited on input. With and without an interrupted request, the
event came first. The draft stayed unread until the event was complete.

On `66095ea589bb`, the 15 `following_a_delegate` checks ran 30 times
each with one core per run and up to 20 runs at once. All 450 passed.

## Archiving and restoring the parent

On `1fbf47c2ab20`, reopening a child in the terminal after archiving
its parent showed an old warning. The
[drawer](../../apps/shell/src/agent/controller_tests/nested.rs)
could miss the restoration altogether after reconnecting. When it did
see the restoration, it asked for the assignment but left the child’s
evidence empty.

In the final checks, the service marked the archived parent’s task history.
Both `tasks CHILD` and `--resume CHILD` hid the old warning. The terminal
ignored a task update during the archive and showed the current file
after restoration. The drawer asked for the assignment and the idle
child’s evidence when it received a restoration event. After a reconnect,
a full thread list or a list update on its own also triggered both
requests. A repeated list update after the snapshot caused no extra requests.

## Keyboard and space

In the [drawer checks](../../apps/shell/src/drawer/render/tests/delegates.rs),
work started with keyboard focus on a different mode from the selected
one. The choices disappeared and the picker stayed open. In the final
check, the picker closed, the draft kept its text and regained focus, and
no mode request went out. With the harness disabled, `/mode` explained
where to turn it on. The toolbar kept space between
**Insert file paths only** and **Send message**.

At 360 × 700 px with large text, the explanation of **Files only** was
missing. In a separate check with three warnings and a nine-option
question, only 31 of 43 px of **Submit answer** were visible. At
360 × 560 px the first option disappeared. With the fix, **Stop**,
the warning area, the first option and the full button fit on attached
and independent children at seven heights from 540 through 760 px
and in a 760 × 800 px split view. Enter sent the answer to the child.
The 420 × 480 px evidence check also kept **Jump to answer** in view.

With a long command approval and three warnings at 360 × 689 px on
`1fbf47c2ab20`, only 41 of 56 physical pixels of **Send message** were
visible. On attached and independent children, the full message box,
all three approval choices, **Stop** and the warning area fit at eight
heights from 560 through 960 px with large text.

With six expected overlaps on `6277c7debfa7`, Tab from **Stop** and End
put keyboard focus at the bottom of the warning list. Clearing the list
left the draft without focus. On `c5e8a3059d86`, focus returned to the
draft and “Keep typing” stayed in it. The checks inspected the AccessKit
tree and exercised keyboard input. No screen reader ran.

## Captures

A fresh [open delegate gallery](../../lab/void/README.md#review-an-open-delegate)
on `4418920a38c9` produced 96 frames. The review followed capture
order, first Dark and then Light. Each theme covered the 360 px drawer
with default and large text, the 760 px split view with large text and
the 1024 × 760 px window with large text. The approval scenes used
700 px tall drawers.

- In both working children the warning named `worker/store.rs` and the
  other editor. In split view it agreed with the selected row in the
  parent. **Stop** stayed visible above it. The **Files only** child
  showed the restriction and had no mode control.
- Tab outlined **Full access**. Enter opened the picker. Shift+Tab
  outlined **Ask first** while the check mark stayed on **Full access**.
  Enter sent the choice. After the scripted reply the header and
  message box both showed **Ask first**. Typing put “Check the count
  again” in the focused draft.
- A separate refusal scene showed the whole reason with **Ask first**
  still selected. The independent child offered **Ask first**,
  **Full access** and **Plan** and explained that the parent’s limit
  had lifted.
- The coverage question showed **Stop**, the warning, the first option,
  a custom answer and the whole **Submit answer** button. In the
  separate window, little of the conversation fit above this question.
  At 360 px with large text the brief in the **Files only** child was
  partly above the scrolling area’s upper edge.
- With three warnings and a long command, **Stop**, **Allow once**,
  **Always allow**, **Reject** and the full message box fit. At large
  text, the warnings and the command had separate scrollbars. The
  gallery showed a fixed record and did not run the example command.

## Checks

On `66095ea589bb`, the package checks for `crowbar-protocol`,
`crowbaros-shell` and `crowbar-agent` passed. They reported 4,174 tests
passed and five ignored. Formatting, both Clippy configurations,
documentation and the workspace guardrails passed.

The full Lever run on the same revision reported 6,536 tests passed
and 109 ignored. It included 203 terminal tests and 2,036 in-process
service tests. Both runs included the protocol tests.

The 48 drawer driver tests and the repository’s Python checks passed.
Kani verified all 30 existing harnesses in `crowbar-protocol` and the
one in `crowbar-remote`.
