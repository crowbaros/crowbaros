# Checking an uncertain delivery and a held result

Checked 2026-12-30 for [#2029](https://github.com/crowbaros/crowbaros/issues/2029)
on `d984d6a3666e682cd097710d6ba6c2f30306dedf` over
`06ff11fb402c31e0b3658791b329f2fc2ae58ef3`, then with
[Agent handoffs](#linked-goals-and-agent-handoffs) on the integrated
revision below. These checks extend the
[two-machine walkthrough](lever-linked-goals-2026-12-30.md).
For the failures below, the revision identifies the code under test.
The regression tests ran against that code before the corresponding fix.

## First delivery

The [terminal check](../../lever/tests/suite/codex/fleet/tasks/goals/linked/recovery.rs)
ran `fleet assign-goal` through a loopback relay. It forwarded the
inspection and closed before the saved assignment could reach the
owner. The destination had no task. At `e80f7c6afb`, the error
recommended `fleet sync` immediately. Following that advice could
start work for the first time.

In the passing run, the error and `tasks PARENT` printed the parent
and task IDs in `fleet receipt`, warned that retrying might start work
and then printed `fleet sync`. We ran both commands at the owner's
active address in that order. The receipt remained unconfirmed and
the owner's task list stayed empty. Retrying started one task.

We edited the goal and removed the link in separate runs. At
`96e6b8cab5`, the task list offered to retry in both cases. It also
offered to send a stale, unsent task and to sync a child that had
become independent. With the fix, the task list offered a receipt
check for work that might have arrived. For the stale, unsent task
it offered Stop and no send command.

A separate project had 33 goals. The task list missed the send
command at `fb559147fc`. It was reading revision history, which has
no task status. Reading the current goals through the last page
showed the command for the final goal. After a failed contact, that
task showed the receipt check and the warning before the retry.

In a [crowded goal](../../lever/tests/suite/codex/fleet/tasks/goals/linked/ownership.rs),
we saved one assignment and lost contact on another. We then started
eight newer assignments and made each child independent on the owner
while it was working. At `0990fe059f`, neither attached assignment
appeared among the eight tasks on the goal. Both `project LOCAL --status`
and `tasks PARENT` missed the send and retry instructions. With the fix,
the drawer received both attached tasks in the eight rows. Each terminal
view showed how to send the saved one and how to check the receipt
before retrying the other. The owner still had exactly eight children.

## Stop without a reply

The [terminal socket check](../../lever/tests/terminal_client/fleet.rs)
closed the read side of the person socket during the handshake.
The terminal could not submit Stop. At `96e6b8cab5`, it suggested
`fleet sync`, which could deliver the assignment for the first time.
In the passing run the terminal said “Stop unconfirmed” and printed
`fleet stop` with the original parent and task IDs.

With Lever reachable and the owner's route closed, an unconfirmed
`fleet sync` pointed to `tasks PARENT`. An unconfirmed `fleet stop`
again pointed to Stop. Repeating Stop at the owner's active address
confirmed “Stopped”. The owner had no child.

## Which turns can hold the report

In the [ownership checks](../../lever/tests/suite/codex/fleet/tasks/goals/linked/ownership.rs),
turn 1 became “Check references”. On turn 2 the person sent a message
for that goal. We tried three endings for turn 2, then gave a new
assignment to the linked project.

| Turn 2 | Goal revision at assignment | At `e80f7c6afb` | Return turn with the fix |
| --- | --- | --- | --- |
| The person declined a command request | 1 | Held for the denial | 3 |
| The scripted harness failed after accepting the prompt | 1 | Held for the interruption | 3 |
| The person stopped the goal and resumed it | 3 | Held for the interruption | 3 |

The failed turn had its prompt flag set by Lever. In each passing run,
the assigned machine's “Finding 1” reached the original conversation
once, on the selected goal.

In another run the request was still waiting when Lever saved the
assignment. The person declined it, restarted Lever and repeated
the same submission key. We also tried a helper's request on a turn
that had already ended. The person declined that request after
assigning the work. At `96e6b8cab5` the helper case opened turn 3.
With the fix both runs kept the original task ID, showed “Finding 1”
with “You declined a request.” and left the conversation at two turns.

The [store cases](../../lever/src/store/tests/goals/work/continuations/linked.rs)
exercised two more orderings that missed a hold at `96e6b8cab5`.

- A report for another goal finished on turn 4 while turn 3 was still
  working. We assigned work to turn 3's goal, then declined a request,
  failed the prompted turn, interrupted it or stopped it. After reopening
  the store and looking up the same group, the decline held the result
  as `goal-denied`. The other three endings gave `goal-interrupted`.
- A harness callback ended with a declined request. We assigned work
  and reopened the same callback. The earlier decline left the result
  free to return. A new decline held it while the callback was still
  open and after it ended. Stopping the reopened callback in a
  separate run also held the result.

## A proposal on a message with two goals

The [proposal checks](../../lever/tests/suite/codex/fleet/tasks/goals/linked/ownership/proposals.rs)
used the scripted harness to call `project_goal` on an ordinary
message, then propose a local assignment for the returned goal.
While the request waited, a person created a second goal from the
same message. The first goal showed the decision. We saved linked
work and declined the local proposal from the drawer socket.

At `0990fe059f`, returning the linked answer to the first goal
opened turn 2. Restarting Lever before delivery held the answer
under the general recovery rule, without saying which request the
person had declined. With the fix, the first goal showed “Finding 1”
and “You declined a request.” with and without the restart. Both
runs kept the conversation at one turn. Linked work assigned to
the second goal returned on turn 2. A new assignment made after
the decline on the first goal also returned on turn 2.

## Saved assignments

Before integration the [store checks](../../lever/src/store/tests/fleet.rs) created a
version 74 database without `goal_routes.linked_after_completion`
or `goal_routes.linked_prior_denials` and without `requests.proposed_goal`.
The fixture's schema matched the base. We saved a paired assignment.
Opening the current store selected a different file. The earlier file
was byte-for-byte unchanged, and its assignment still had the same ID
on reopening. A separate test read a member saved without a goal or a
check, reconciled its answer once and received no duplicate on replay.

## Desktop

The [disposable desktop run](../../lab/void/scenarios/linked_goals.py)
used `lab/void/desktop_check.py --only linked-goals` with a fresh build
on the clean revision `d984d6a366`. All 14 checks passed in
`results.json`. The shell, Fulcrum, Lever, the terminal client and
the launcher service matched the build. We checked `desktop.log` and
read the six numbered captures in order.

1. **Offer.** With a draft in the project conversation,
   **Ctrl+Shift+G** and **L** led to Stories on Writer. The drawer
   identified Reader as the goal owner and showed the folder, no
   copy, thread, three free places and a read-only harness choice.
   Neither machine had a task yet.
2. **Brief.** “Check assigned folder” appeared in the outlined field
   with the caret at the end. **Send assignment** was the only primary
   action. **Ctrl+Enter** sent the brief to a read-only child.
3. **Result.** The drawer named Writer beside “Read the findings” and
   “Test command finished”. It explained that the local project was
   still unverified. The terminal attributed the answer and check to
   the same machine.
4. **Receipt.** With the route closed before sending “wait”, the
   terminal offered a receipt check and warned about retrying. We
   entered a new address. The drawer kept that field in focus.
   **Enter** chose **Check assignment** and started no child. A
   separate **Retry contact** action started the saved task once.
5. **Pending Stop.** We closed the route and pressed **S**. The goal
   showed “Stop pending”. The task said “Stop requested” and offered
   **Follow up Stop**. The terminal reported “Stop unconfirmed”.
6. **Confirmed.** Following up at the new address cleared the pending
   warning. “Stopped” and the child's last answer, “waiting”, appeared
   above the earlier “Done” task. The goal stayed stopped. **Esc**
   returned to the original conversation with its draft intact.

The result view was dense. Long IDs wrapped and the fixed footer
left part of the next receipt visible above it. The focused fields
and selected task headings fit. The crowded task list and proposal
decline cases used the service sockets and terminal tests only.

## Checks before integration

At `1c7606d6a9` the service and terminal run passed all 62 tests.
The store and goal account run passed all 83 tests. These included
continuations, turn ordering, decision status, paired assignments
and earlier database records. Only documentation changed between
that commit and `d984d6a366`.

At `0990fe059f`, the focused service and terminal run passed 49 tests.
We repeated nine cases ten times each with one core per run.
They covered five orderings of assignments and turn endings,
a lost first delivery, an unconfirmed retry and Stop, the last
page of goals and a Stop that never reached Lever. All 90 executions passed.

On `d984d6a366` we ran the four proposal cases and both eight-receipt
cases ten times each, with one core per run. All 60 executions passed.

At `136572b645`, the terminal tests passed but the workspace check
found a dependency cycle between the fleet and conversation commands.
Both commands use the terminal renderer for the two recovery commands
and warning. At `0990fe059f` the terminal package passed 113 tests,
formatting, the build, both Clippy configurations, documentation and
workspace checks. The terminal client code stayed the same until
the integration with Agent handoffs.

On `d984d6a366` the full Lever run passed formatting, build, both
Clippy configurations and the workspace checks. The library passed
2,209 tests, the protocol 349, the terminal 188 and the in-process
tests 2,032. The three suite groups passed 873, 205 and 716 tests.
Overall 6,572 tests passed and 109 were ignored.

## Linked goals and Agent handoffs

The integrated desktop and full Lever checks used
`403d3d0c316431cfc002fe7fa18573aa13feef9d` over
`4ffe0f809377e3b129db9d0a98bb60f377eb8947`.

The [shared route check](../../lever/tests/suite/codex/fleet/tasks/goals/linked/recovery.rs)
gave the same parent and destination two assignments. We opened a
route for Agent handoffs, approved “part 1” and sent “wait” from
the linked goal. The children had different IDs. The handoff had
no linked goal, and the linked project refused a request to sync
the handoff.

We closed the route, stopped the goal and let the handoff finish.
After restarting the parent and reopening handoffs, its task showed
“Finding 1” from the original child. The linked goal still showed
“Stop requested” and its child was still working. Following up
from the goal stopped that child. Its receipt kept the original
task and child IDs. The destination still had just two tasks.

The version 75 fixture matched the schema on the integrated base.
It held a paired assignment and a handoff that had already made
contact. Opening version 76 left the earlier file byte-for-byte
unchanged. Reopening version 75 found the same assignment ID and
just the handoff on its route.

The [reply check](../../lever/src/fleet/worker.rs) paired an answer
with an unrelated offer that named a different thread. At
`c0463b3de`, Lever reported a verification failure. The passing
run kept the answer unconfirmed. A check of that offer as a
destination still refused the mismatched thread and copy.

The [conversation task check](../../apps/shell/src/drawer/render/tests/projects/goals/recovery/paired/contact.rs)
covered the note below a task outside the goal view. At `0e074402b`
the note said “Check with fleet sync” after a lost first delivery.
The passing run offered `fleet receipt` and warned that a retry
could start work. A known child needed only the receipt check.
An unsent task pointed back to the goal for review. A pending
Stop still offered `fleet sync`.

The focused store and service run at `8b2e6c7a8` passed all 352
tests. It covered the saved records, handoffs, copies, decisions,
turn order, verification and pending Stops. The fleet and terminal
run at `0f9b69153` passed all 178 tests, including the shared route
and the scripted readiness checks. The service code was unchanged
between these runs and the integrated desktop check.

At `da8e4a531` we repeated four cases ten times each, with one
core per run. The shared route, handoff Stop after restart, declined
proposal after restart and lost first delivery passed all 40 runs.

The protocol and remote package run at `da8e4a531` passed 545
tests with 15 ignored. The shell and terminal package run at
`403d3d0c31` passed 3,839 with five ignored. Both runs passed
formatting, build, both Clippy configurations, documentation tests
and workspace checks.

The full Lever run on `403d3d0c31` failed one check. All-target
Clippy flagged a redundant clone of the handoff ID in the version 75
fixture. Formatting, build, production Clippy and workspace checks
passed. Across the seven test groups, 6,643 tests passed, none
failed and 109 were ignored. The fixture at `d290e26179` borrows
the ID. All nine fleet store tests passed there. At the time of
this check, a repeat of all-target Clippy for Lever was pending.

The [terminal status check](../../lever/tests/terminal_client/project/status.rs)
supplied an unconfirmed Agent handoff with no child on an open goal.
At `0744e79554`, `project LOCAL --status` printed “No confirmation”
and a `fleet sync` command without saying that it could send the
brief. At `7c803553d87f5bf32ac9197994fc2e94d2657052` the terminal
printed the warning before the command. It read “Check the owner first.
If the brief never arrived, fleet sync can send it.” The terminal
offered no `fleet receipt`.
Only assignments sent to a linked project support that check.

The focused run on `7c803553d8` passed all 85 tests covering
project status, handoffs and goal assignments. The terminal package
passed 113 tests, formatting, build, both Clippy configurations,
documentation tests and workspace checks.

All 524 Python lab tests passed. Kani verified all 30 protocol
harnesses and the one remote harness.

### The conversation and the goal

We ran the same [desktop scenario](../../lab/void/scenarios/linked_goals.py)
from a fresh build of clean `403d3d0c31`. All 16 checks passed in
`results.json` and `desktop.log`. We read the seven captures in order.
The offer, brief and result showed the same details as the first
three captures above. The result on Writer left the local project
unverified.

In capture 4 we pressed **Esc** after losing contact on “wait”.
Both assignments appeared in the conversation. “Check with fleet
receipt · retrying may start work” fit on two lines above **Stop group**.
The caret stayed in “Keep these notes”. A separate warning said
suggested replies were unavailable with the scripted harness.
`tasks PARENT` printed the receipt command, warning and retry command
in that order.

We reopened the goal with **Ctrl+Shift+G**. Capture 5 showed the
new address in focus. **Enter** checked the receipt without starting
work. **Retry contact** started the saved assignment once. Capture 6
showed **Stop requested** and **Follow up Stop** while the route was
closed. Capture 7 showed **Stopped**, “waiting” and the earlier
**Done** task after contact resumed. The IDs wrapped in the
scrolling list. Part of the earlier task lay below the fixed footer.
The warning and focused fields were fully readable. **Esc** restored
the original conversation and draft.

The desktop run covered a linked assignment. We checked the lost
Agent handoff separately in the terminal.

## Scope

The service fixtures used two temporary stores, a scripted harness,
the terminal and the person and surface sockets. The tests did not
use a live Model, an existing account or real machine pairing.
They establish how Lever handles the recorded turns and receipts.
They do not measure real network reliability or native harness behavior.
