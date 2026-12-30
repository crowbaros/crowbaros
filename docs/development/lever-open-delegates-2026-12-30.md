# Overlapping edits and mode choices inside a delegate

On December 30, 2026, the checks for
[#1781](https://github.com/crowbaros/crowbaros/issues/1781) and
[#1780](https://github.com/crowbaros/crowbaros/issues/1780) used scripted
harnesses, temporary files and fixed drawer records. No live Model or
signed-in session was involved.

The Lever and terminal checks and the gallery ran on `35bc4e049e4e`,
based on `06ff11fb402c` on `main`. The drawer checks ran on
`034aab05eb3b` and the two revisions below, based on `b7dd00d7a7a9`
on `main`. The Lever and terminal sources were identical throughout.

## Warnings

With the regression checks alone on `06ff11fb402c`, the drawer had no
alert or mode button and the terminal did not ask for the parent’s
tasks.

In the [Lever test](../../lever/tests/in_process/service_in_process/thread_actions/work/overlaps.rs),
two working delegates shared `chapter.md`. The drawer’s parent snapshot
and the terminal’s task history agreed about the file, the other child
and the evidence for each one. An expected edit cleared when the second
child finished. When both reported an edit, deleting the second child
cleared the warning while the first kept working.

In the [terminal check](../../lever/tests/terminal_client.rs),
`crowbar-agent --resume` found the assignment on an older page of tasks.
`worker/store.rs may also be changed by “Add a test”.` appeared once
even after a duplicate update. When the last warning cleared, the terminal
said “No current overlap warnings.” Further updates followed the child’s
next assignment. The parent’s replies and requests stayed out of the
output. A missing parent left the child’s answer readable.

The [drawer checks](../../apps/shell/src/drawer/render/tests/delegates.rs)
kept the draft and its focus through incoming warnings. AccessKit carried
the warning text as a polite alert. Disconnecting or losing the parent
cleared the warning. At 360 px with large text, Tab from **Stop** reached
the warnings. End scrolled to the last warning. Shift+Tab and Enter sent
Stop for that child. The check inspected the accessibility tree without
running a screen reader.

Three warnings arrived while the child was asking a question with nine
options. In the check on `034aab05eb3b`, **Submit answer** disappeared.
On `43d6963eeff8`, the button fit but the options had no room. On
`963849ff0120`, **Stop**, the warnings, the first option and **Submit
answer** stayed in view at 420 × 480, 360 × 540, 420 × 580 and
420 × 640 px. Enter sent the answer to the child.

## Mode choices

The [service check](../../lever/tests/in_process/service_in_process/thread_actions/work.rs)
chose **Ask first** under **Full access**. When the parent went to
**Plan**, the child went to **Plan** too. Lever refused **Full access**,
left the child in **Plan** and restored **Ask first** when the limit
lifted. After detaching, the child could use **Full access** with the
former parent still in **Ask first**.

In the drawer, **Files only**, **Read-only commands** and **Commands and
scratch space** kept their explanations and had no mode control, whether
attached or independent. The
[controller checks](../../apps/shell/src/agent/controller_tests/delegate.rs)
used an OpenCode offer. Both the message box and `/mode` offered **Ask first**
and **Full access**. An offer without an instance could not supply
the choices. An unsupported **Auto** entry was excluded.

For an independent child in a mode missing from a late offer, the
picker closed when the modes arrived on `034aab05eb3b`. On `43d6963eeff8`,
keyboard focus landed on **Ask first**. It was unchecked. Enter sent
the choice for the child and returned focus to the draft.

## Captures

The [open delegate gallery](../../lab/void/README.md#review-an-open-delegate)
built the shell and produced 60 numbered frames. In capture order the
layouts were 360 px at default text, 360 px at large text and the 760 px
split view at large text, first in Dark and then in Light.

- The two working children each named `worker/store.rs` and the other
  editor. The warning matched the selected row in the split view.
  It wrapped at large text, with **Stop** visible above it.
- **Files only** explained the limits and had no mode control. At 360 px
  with large text, the top of the brief was partly above the scrolling
  conversation’s edge. The explanation and **Stop** stayed in view.
- Tab outlined **Full access**. Enter opened the choices. Shift+Tab
  outlined **Ask first** while the check mark stayed on **Full access**.
  Enter sent the choice. After a scripted reply, the header and message
  box both showed **Ask first** and typing put “Check the count again”
  in the draft.
- Separate records showed the parent’s refusal and an independent
  child. The full reason fit above the message box with **Ask first**
  still selected. The independent child offered **Ask first**,
  **Full access** and **Plan** and explained that the parent’s limit
  no longer applied.
