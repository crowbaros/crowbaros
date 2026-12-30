# Following a goal across two paired machines

Checked 2026-12-30 for [#2029](https://github.com/crowbaros/crowbaros/issues/2029)
on `e44718ef13cb1a1c31327a165fec66e9979c1d5b` over
`06ff11fb402c31e0b3658791b329f2fc2ae58ef3`.

## Setup

The [service and terminal tests](../../lever/tests/suite/codex/fleet/tasks/goals/linked.rs)
ran two Lever processes with separate temporary homes, stores and keys,
connected over loopback. The fixtures used ordinary project folders and
a managed copy of a Git repository. The terminal used the person socket.
The drawer tests used the surface socket or supplied synthetic events to
the shell. A scripted Codex harness supplied answers, command events and
approval requests. The command events simulate a test run.

## What the services and terminal recorded

- With an open goal called “Check references”, inspecting the linked
  destination listed the machine, folder, thread, read-only choices and
  available places. Both task lists remained empty. Changing the target,
  goal revision, folder identity or access invalidated the selection.
  Replacing a directory at the same path started no child.
- The terminal used `fleet goal-targets`, `fleet assign-goal` and
  `project LOCAL --status`. The assigned child received “Check assigned
  folder”. Its check and answer appeared under revision 1, attributed
  to the assigned machine. The local project had no check from that
  assignment and the goal stayed open. A failing command in a managed
  copy identified that copy. The original file stayed unchanged.
- After the first acknowledgment was lost, a local sibling finished
  while the other machine was unreachable. Restarting the origin and
  contacting the owner twice produced one child and one answer. A local
  thread with the child's ID stayed empty. Deleting a finished child
  replaced its answer and check with a deletion notice on the next contact.
  Both `fleet sync` and project status showed the deletion.
- In the [recovery checks](../../lever/tests/suite/codex/fleet/tasks/goals/linked/recovery.rs),
  a person created a second goal from a message sent for the first goal.
  Assignments for the second goal started before and after stopping the
  first. Only Stop on the second goal reached those two children.
- The [ownership checks](../../lever/tests/suite/codex/fleet/tasks/goals/linked/ownership.rs)
  also returned the second goal's answer after a declined request or a
  Stop on the first goal's message. The Agent received “Finding 1”
  on turn 4. The store attributed that turn to the second goal. In the
  failing runs, the return was held for the other goal's denial or
  interruption.
- The first goal also received one answer when the person declined a
  request on an ordinary message and then created the goal from that
  message. We checked a failed prompt separately. The scripted first
  message fails without setting the store's prompt flag. We set that
  flag on the failed fixture to cover a failure after a recorded prompt.
  Stopping the conversation blocked an assignment until the person
  sent another message. The subsequent answer returned on turn 3.
- When a person made a running child independent before Stop reached
  the owner, the pending Stop cleared and the child kept working.
  The originating goal and terminal identified that child as independent.
  Promotion after completion kept the original answer and check visible.
  An independent child still owed an open goal its result. Project status
  offered `fleet receipt` and the drawer offered **Check result**. After
  collecting “Finding 1”, the original conversation received one report
  and the goal no longer had work pending. With eight newer completed
  assignments and a pending independent result, the eight visible
  receipts included the pending one first. The terminal could still
  collect it.
- A repeated `assign-goal` using the same key returned the original task
  after it filled the destination's last place. A 50 KiB brief was refused.
  A 40 KiB serialized assignment fit. One extra byte prevented a save.
  Rechecking an oversized saved operation left the contact count at zero
  and Stop ended it locally.
- With the first contact lost, editing the goal or removing its link
  left delivery unconfirmed. The assigned machine had no child.
  Project status offered `stop-group`. Following it with `fleet sync`
  confirmed Stop without starting a child. Cancelling a saved assignment
  left it listed on its open goal.
- An edit before first contact kept the stale brief local. A new assignment
  named revision 2. Stopping one of two goals from the same message stopped
  only its child. A late answer remained visible on a stopped goal without
  restarting it.
- With the route closed, Stop remained unconfirmed. Revoking and pairing
  the same machines again left the old Stop outstanding. The terminal
  identified the original machine and the need to check there.
- A question restricted to the assigned machine stayed there. The
  originating terminal showed where to answer without displaying the
  question or offering `fleet decide`. A protected command approval in
  the goal's own conversation accepted a decline from its drawer. The
  other service could not answer it. This request came after assignment
  and belonged to the selected goal. The assigned machine finished its
  work. The conversation held the report without starting a new turn.
  The goal and terminal showed “You declined a request.” with “Finding 1”.
  A drawer fixture also checked the notice's accessible name.
- A private Side could not assign from the goal. Its message appeared in
  neither the assigned child's input nor the guidance sent to its harness.

## Drawer

In the [drawer tests](../../apps/shell/src/drawer/render/tests/projects/goals/recovery/paired.rs),
**Ctrl+Shift+G** and **L** opened the machine list from a project
conversation with a draft. The address, destination and brief had
separate steps. Typing the brief, receiving a goal update and pressing
**Ctrl+Enter** sent only the brief and the reviewed assignment. Returning
to the conversation kept its draft.

At 360 × 720 in both light and dark themes, with the text size set to
20, **Tab** and **Enter** reached the linked machine, the read-only
choice and **Send assignment**. With a long copy path, the focused brief
was inside the scroll area before the first keystroke. The first address
typed after choosing a long folder reached the selected machine's lookup.
An incomplete paste blocked sending. Pasting 50 KiB over the selected
brief preserved the earlier text and disabled sending. After a disconnect,
reopening a draft and sending again kept the task's submission key.

Replacing an address during inspection made the old offer unusable.
The next lookup used the address in the field. Disconnecting during
machine selection allowed a new lookup after reconnect. A late reply
from the first lookup could not select a machine. A failed lookup with
Lever still connected also allowed a retry from the selected goal.
After a lost acknowledgment, the address field's **Enter** key asked
only for the receipt. **Tab** reached **Retry contact** separately.
Removing the link while the address field was open hid that action.
With its link removed, the task still offered **Check assignment**.
Restoring the link from a second client with the form open left that
action limited to reading the receipt. The owner reported no receipt
and started no child. The terminal's `fleet receipt` also left the task
unconfirmed. Choosing to send the saved assignment then started one child.

The drawer showed **Follow up Stop** for a pending remote Stop. The
keyboard opened the address field, and **Enter** submitted just the saved
parent and task to the new address. The keyboard hint read **Enter send
Stop**. For a task saved without any contact, it read **Enter send**.
Editing before first contact left the earlier assignment visible with
no **Send saved task** action. The terminal offered a way to cancel that
assignment without suggesting a retry.

## Disposable desktop

The [scripted desktop check](../../lab/void/scenarios/linked_goals.py)
used `lab/void/desktop_check.py --only linked-goals` with a fresh build.
The first run on `ef26c1ed6413dd075f3142888d745fc0b19dba14` reached
the offline Stop. Four numbered captures and the terminal confirmed
the completed check and pending Stop. QEMU refused the driver's page
key on the return to the assigned machine. The lab driver uses QEMU's
`pgdn` key to reach the follow-up control.

The fresh run on `380a51b7a1705dccd2674a243bdb8125ce80bfc4` passed
all 11 checks. Five captures showed the offer, the brief, the remote
result, the unconfirmed Stop and its confirmation.

The expanded run on `e44718ef13` closed the route before delivery
of the second assignment and again before Stop. All 14 checks
in `results.json` passed. The shell, Fulcrum, Lever, terminal client
and launcher service matched the build. We inspected the six numbered
`drawer-linked-goal` captures in order and checked `desktop.log`.

1. **Offer.** From “Check references”, **L** led to Stories on Writer.
   The offer named Reader as the goal owner. It showed the project
   folder, no copy, an offered thread, three free places, branch and
   project limits, and a read-only choice with offline commands. No
   work had started.
2. **Brief.** The outlined field showed “Check assigned folder” with
   the caret at its end. **Send assignment** was the single primary
   action. **Ctrl+Enter** sent the brief. The read-only child's input
   contained neither the goal text nor the conversation draft.
3. **Result.** “Read the findings” and “Test command finished” both
   named Writer. The drawer distinguished the local goal result from
   this check, and the terminal agreed. Full machine and assignment
   IDs made this view dense. Long lines wrapped within the drawer.
4. **Receipt.** The route closed before **Ctrl+Enter** on “wait”.
   The terminal offered `fleet receipt` and warned that retrying
   delivery could start the task. We offered the same thread again
   and entered its new address. The drawer showed a focused address,
   **Check assignment** as the primary action and **Retry contact**
   beside it. Both explanations were visible. **Enter** left the
   delivery unconfirmed. Writer still had only the first task.
5. **Pending Stop.** **Retry contact** started the saved task once.
   After closing the route again and pressing **S**, the goal showed
   “Stop pending”. Its task said “Stop requested” and offered
   **Follow up Stop**. Contacting the closed address left the terminal
   showing “Stop unconfirmed” and the second child working.
6. **Confirmed.** Following up with the new address changed the
   second assignment to “Stopped”. The pending warning went away.
   The last text from the child, “waiting”, remained visible.
   The earlier “Done” row remained below it, with more detail reached
   by scrolling. The terminal still reported the first check. **Esc**
   returned to the original conversation with its draft intact.

No focused control or selected task heading was clipped. The scroll
area showed part of the following row above the fixed footer. The
independent child's **Check result** and execution of the terminal's
`fleet receipt` were exercised in the deterministic tests only.

## Checks and limits

The fleet goal tests passed all 38 cases. The focused shell and transport
run passed all 23 cases. The continuation and goal account tests passed
all 41 cases, including the holds for a decline and a Stop on the same
goal. Ten runs of the ten ownership checks and the protected approval
case passed all 110 executions using one core per run.

The shell and terminal client passed 3,828 tests with five ignored
at `942ad2edb6`. The remote crate passed 193 tests with 15 ignored at
`8234014e83`. The code for each of these clients and their protocol was
identical on the final service revision. Both runs passed formatting,
both Clippy configurations, documentation and workspace checks.

The full Lever check at `e44718ef13` passed formatting, the build,
both Clippy configurations and workspace checks. It reported 6,554
tests passed and 109 ignored. These totals include 349 protocol tests,
187 terminal tests, 205 Claude cases, 860 Codex cases, 716 other
integration cases, 2,032 in-process tests and 2,205 library tests.
The client and focused runs above overlap these totals.

The Python lab suite passed 524 tests with the driver in
`5c46bf20fe`. Kani verified the 30 existing protocol harnesses and the
remote crate's one harness at `8234014e83`. The tests above cover the
paired assignment path itself.

The protocol property test changed individual project, revision, folder
and copy fields across generated IDs and revisions. Each mismatch
invalidated the receipt. A running task and a withheld answer could
not report a finished command.

The negative checks caught a target ID reused with a different thread,
an earlier database filename reused for the new format, an address and
a brief outside the visible drawer, and a busy draft after disconnection.
They also caught an unconfirmed assignment counted as delivered, stale
destinations after an address edit and a suggestion to start work after
its goal changed. A complete operation one byte over the limit had been
counted as contacted even though it never left the originating machine.

The store tests opened a saved binding without a goal or check, replayed
its receipt and checked that opening the new database left the earlier
file intact.

No live Model, harness account, real machine pairing or external network
was used in the scenarios. These checks establish routing and reported
state for the fixtures. They do not establish native harness behavior,
test-suite success in the assigned folder, real network reliability or
interaction speed. We did not measure motion, contrast ratios or large
project lists. We did not exercise a pinned or separate window, phone
controls or moving a whole thread.
