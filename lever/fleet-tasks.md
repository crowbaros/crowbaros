# Give work to a paired machine

Start with a [verified pairing](fleet.md). Choose an existing thread with
at least one turn on each machine. Neither needs a project. The originating
thread is the parent. The thread chosen on the destination supplies the
working folder and local limits for new children. Its history stays there.

## Let the Agent hand off a task

1. On the destination, run `crowbar-agent fleet accept ID THREAD IP:PORT`.
   Choose the parent machine's full public ID, an existing local thread
   and a specific local address. Port 0 chooses a free port. Leave it open.
2. On the parent machine, run
   `crowbar-agent fleet handoffs PARENT ID IP:PORT THREAD`. Use the local
   parent thread, the destination's full public ID, the address printed
   by `accept` and the exact thread you chose there. Check both IDs and
   the read-only targets. Keep both commands open.
3. In the parent, ask the Agent to give that machine a specific check.
   On **Send to another machine?**, review the destination ID,
   thread, harness, Model, effort, access and complete brief. Review any
   conditions too. The card quotes each line of the brief and conditions.
   It shows control characters and hidden text direction marks as escapes.
   Only the labels outside the quotes identify fields. The group purpose
   and project goal marked **on this machine** stay here.
   **Allow once** sends this assignment. **Decline**
   leaves it here. Each new handoff needs a separate decision on the
   parent machine, even in Auto or Full access.
4. Follow the assignment in the parent drawer or with
   `crowbar-agent tasks PARENT`. The destination owns the new read-only
   child. Its assigned answer comes back to the parent with the machine,
   thread and task IDs. A remote child ID never opens a local thread.

Pairing or linking a project never offers a target or sends a task.
Opening handoffs lets this parent's main session see the selected
machine, thread and available targets. It does not start new work.
The person still decides whether the brief may leave. Keep private
details out of the brief and conditions. A Model there can receive them
and files it reads on that machine. The parent's history, files, folder
and permissions stay here.

Ctrl+C on the parent machine withdraws the offer, dismisses its pending
approvals and stops following results. Already accepted work can continue.
To resume, reopen both routes as needed with the same pairing, parent
and destination thread. The address can change. Even if there are no
new targets, the route can still follow existing work. Reopen it to
refresh the target list after changing settings.

When the destination reports that its thread, branch or project is
full, the Agent cannot propose new work there. Approving a pending
handoff then sends nothing. A later receipt can show that a place
has opened. The destination needs a read-only target of its own,
even if it can hand work to another machine.

Lever checks previously contacted handoffs and sends outstanding Stops.
If a status check times out or either machine is busy, Lever marks that
task unconfirmed and retries the check. Losing contact while sending a
brief or checking a task pauses new handoffs on that route. Pending
cards stay open. Choosing **Allow once** during the pause closes the
card without saving or sending that proposal. Ask the Agent to propose
it again when the destination is reachable and offers work. If there
are no more tasks to check, reopen the route to refresh the offer.

If the owner has no record of a task, Lever waits for you to sync it
or request Stop. Other tasks continue on the route. Lever never resends
a brief on its own. Check the owner first. An explicit `fleet sync` can
send the brief and start the saved task, including when the destination
was too busy to check it. Use the same task ID.

If a handoff for a goal is unconfirmed and no child is known,
`crowbar-agent tasks PARENT` and `crowbar-agent project LOCAL --status`
warn you before offering a retry. Only [assignments you send to a linked
project](#send-part-of-a-project-goal) support `fleet receipt`.

If verification fails, the listener no longer accepts work for this
thread or you remove the pairing on the parent machine, the route
closes. A failed `fleet sync` to a different address leaves the open
route alone. Removing the pairing on the destination closes its
listener. The parent learns that it cannot reach the destination on
its next contact, just as if the destination went offline. It keeps
trying to check outstanding work. Close the route with Ctrl+C. A new
pairing cannot take over the old assignments.

## Give one assignment from the terminal

1. On the machine that will do the work, run
   `crowbar-agent fleet accept ID THREAD IP:PORT`. Use the parent's machine
   ID from `fleet list`, a local thread and a specific local address. Port
   0 chooses a free port. Keep this command open. It lets this peer start
   read-only assignments in that context, read their results, answer their
   ordinary questions and request Stop. A question route cannot accept work.
2. On the parent machine, run `crowbar-agent fleet targets ID IP:PORT` with
   the destination's full public ID and the address it printed. Check the
   destination thread, available places, instance, Model, effort and access.
   Choose only a combination it offers. A place can be taken before work
   starts. The destination checks again when accepting.
3. Run
   `crowbar-agent fleet assign PARENT TURN KEY ID IP:PORT THREAD INSTANCE MODEL EFFORT ACCESS BRIEF`.
   Choose an existing parent turn and a key for this group. Quote the brief
   as one argument. Record the printed group and task IDs. The same key on
   the same turn refers to the same choices. A change needs a new key.
4. Run `crowbar-agent fleet sync PARENT TASK IP:PORT` to collect the current
   status, decision or result. Use the task ID printed by the parent, even
   when the child has the same thread ID as a local thread. The drawer
   shows the machine, status and result excerpt in the parent. The terminal
   also prints the public IDs, child and current limits.

Read-only access can mean files only (`files-only`), offline read-only
commands (`commands`) or offline commands with private temporary files
(`commands-with-scratch`). A target must support the exact choice. The
source checks the parent’s access, branch and project limits before
showing a handoff for approval and again before sending it. A source
folder restricted to named local harnesses cannot send paired assignments.
The destination checks its own delegation settings, folder, capacity,
harness, Model, effort and access. It creates a separate child with no
further delegation. There is no local substitute or transfer of a session,
command approval, Share, root allowance, credential or executable trust.
Keep private information out of free text, including briefs and answers.
The result is text from the assigned turn, limited to 16 KiB plus a notice
for longer answers. Read the complete record on its own machine.
If the answer cannot be shared, you’ll see “The answer is available only
on the assigned machine.” Later contacts keep that choice. If the owner
deletes the finished child, the next contact returns its identity and
final state with a deletion notice. This replaces the result excerpt.
The Agent in the parent can read the saved answer in pages with
`task_result`. After a deletion notice, the same request returns the
notice. Reports already delivered to the parent stay in its conversation.

The machine is part of your choice. If the work fails and the Agent
proposes a local replacement, Lever asks even when the instance, Model
and effort have the same names. Check the proposed access on the card.
Declining leaves your choice and other assignments in place.

## Send part of a project goal

[Link the projects](linked-projects.md#choose-the-folders) first. Keep the
goal in its project conversation. On the machine that will do the work,
open `crowbar-agent fleet accept ID THREAD IP:PORT` for the originating
machine and a thread in the linked folder or one of its managed copies.
Use the address this command prints. A project sharing route does not
accept assignments. Pairing, linking and checking a destination start no
work. An open [Agent handoff route](#let-the-agent-hand-off-a-task)
can use the same destination. It follows only the Agent’s handoffs.
Check the linked assignment and follow up its Stop from the goal or
the terminal.

In the originating conversation press **Ctrl+Shift+G**, select the open
goal and choose **Send to machine** (**L**). Choose the linked machine.
Enter the address and press **Enter**. Check the machine, project folder,
copy if any, thread and available places. Choose a harness, Model, effort
and read-only access together. Write just the brief the other machine
needs. Keep it within 24 KiB. The complete assignment, including its
identifiers, paths and JSON escaping, must fit in 40 KiB. Shorten the
brief if Lever says the whole assignment is too large. **Enter** inserts
a new line. **Ctrl+Enter** sends. **Back to goals** puts an unfinished
brief aside. Resume it from the same conversation.

In the terminal on the originating machine use the local project ID for
`LOCAL` and the other machine's full ID for `ID`.

1. Run `crowbar-agent project LOCAL --status` for the goal ID and revision.
2. Run `crowbar-agent fleet goal-targets LOCAL ID IP:PORT`. Check the same
   choices as in the drawer. Copy the value printed beside **Target**.
   It identifies the reviewed pairing, thread, project folder and copy.
3. Run
   `crowbar-agent fleet assign-goal LOCAL ID IP:PORT TARGET GOAL REV KEY INSTANCE MODEL EFFORT ACCESS BRIEF`.
   Use the reviewed target, current goal revision and one offered combination.
   Use a fresh key for new work and quote the brief as one argument.
   Keep the printed parent, group and task IDs. If contact fails, use
   the printed `fleet receipt` command to check delivery first. If you
   missed the IDs, look for them in `project LOCAL --status`.

Lever saves the assignment on the originating machine before sending it.
The selected goal owns the assignment and receives its result.
A decline or failure that happened before you assigned this work
cannot hold up its report. You can also send new work after resuming a
stopped goal. If you stopped the whole conversation, send a new message
there first. Stopping another goal leaves this one alone, even if both
came from the same message.

The other machine receives the brief, choices and identifying information.
The goal text, conversation history, Side questions, files, secrets,
shares and root allowances stay where they are. Keep private information
out of the brief. The receiving machine checks the folder and copy again
and runs the child under its own limits.

Read the goal in the drawer or repeat `crowbar-agent project LOCAL --status`.
The originating machine keeps the goal, revision and receipt. The assigned
machine owns the child, its decisions and its answer. A test command shown
with the assignment was observed on that child's turn in the named folder
or copy. **Test command finished** records the command's completion.
It cannot establish that every test passed or that anything was checked in
the local project. No files are copied back. The person decides whether
the result meets the goal.

The assigned machine can finish even when the conversation cannot take
its report. For example, you might decline a request for this goal
after you assign the work. That includes a request already waiting
when you made the assignment, even if a helper asked on a turn that
has ended. If a message led to several goals, declining a proposal
for one of them holds only that goal's report.
An interruption after assignment can also hold the report,
even when a newer turn finished first. Look for **Report on hold**
beside the answer and check the reason. Open the original conversation or run
`crowbar-agent tasks PARENT` for [recovery choices](README.md#recover-tasks).

After a lost acknowledgment, choose **Reconnect** and enter the current
address from `fleet accept`. Press **Enter** for **Check assignment** or
run `crowbar-agent fleet receipt PARENT TASK IP:PORT`. Both actions only
ask for a receipt. They cannot start or stop work, even if someone
restores the link while the form is open.

If delivery is still uncertain and you want to send the same assignment
again, choose **Retry contact** or run
`crowbar-agent fleet sync PARENT TASK IP:PORT`. These may start the saved
assignment if it never arrived. They keep the original task ID.
Repeating `assign-goal` with the same choices and key can also start
work. It recovers the original task ID even when that task took the
destination's last place.

`crowbar-agent tasks PARENT` shows the receipt command before the retry
and explains what retrying can start. If the task already has a child,
the link is missing or the goal changed, check the receipt. A saved
task that never left this machine has no remote receipt.

A saved brief cannot start after a goal edit or while its link is missing.
Without a receipt, delivery stays unconfirmed. Use **Stop group** in the
conversation or `crowbar-agent stop-group PARENT GROUP` to cancel just
this assignment. After any contact attempt, reconnect to confirm Stop.
Answer earlier requests on the assigned machine after changing the goal
or link. A protected request always needs the person on the machine
that issued it.

To stop this goal, press **S** on the selected goal or run
`crowbar-agent project LOCAL --stop-goal GOAL --expect REV`. Unsent work
ends here. For a task that may have arrived, choose **Follow up Stop**
or run `fleet sync` with the original parent and task. The goal stays
stopped even if an answer arrives first. Until the owner confirms the
outcome, work may still be running. After revocation, check the assigned
machine directly. A new pairing cannot take over the old task.

If the person on the assigned machine makes the child independent,
the next contact marks it **Independent** on the goal. The receipt
keeps the owner, child and any returned answer and check. Stop on the
goal no longer controls that thread. Follow it on its own machine.
If the original assignment still owes a result, choose **Check result**
or run `fleet receipt` with the same parent and task IDs. This checks
only the original assignment. While the goal is waiting for the result,
both views keep it ahead of completed assignments. The goal shows
up to eight tasks. Active linked assignments you can still control
come before independent ones. Run `crowbar-agent tasks PARENT` for
the full list in this conversation.

## Reconnect, answer or stop

Reconnect uses each machine's saved assignments. Before switching to a
Lever that [opens a different database](README.md#which-databases-lever-opens),
collect the results or confirm Stop. The old records and work folders
stay where they are. The new database starts empty, even if the pairing
is still present.

Closing a route leaves accepted work running. Open `fleet accept` again
with the same paired peer and destination thread. Use the address it
prints with `fleet sync`. Each contact checks the original pairing. A
lost acknowledgment leaves the task unconfirmed. Repeating the contact
uses the same member ID and original work. The destination returns its
saved receipt, including the same child, for work it already accepted.
Removing the pairing or pairing the same machines again cannot redirect
old work. Check the child on its owner if that pairing is gone.

On a terminal attached to the parent machine, run
`crowbar-agent fleet decide PARENT TASK IP:PORT`. This checks for a question
without starting or retrying the assignment. Check the machine, current
limits and question before answering. This works when the destination
has no display. A changed limit, ticket or route leaves the question for
another check. A protected request stays on the owning machine. If an
answer has no receipt, check the request again before trying to answer.

Use `crowbar-agent fleet stop PARENT TASK IP:PORT` for just that assignment.
If the terminal loses contact while requesting Stop, repeat `fleet stop`
with the same parent and task on the same machine. Check
`crowbar-agent tasks PARENT`. Use `fleet sync` to follow up a Stop only
when the task says **Stop requested**. Otherwise Sync could send the
assignment for the first time.

For an Agent handoff, the parent can use `cancel_task` with the task or
group ID. This stops the one-member group and suppresses its pending
report, even if the answer is already here. You can still read the answer.
For an assignment you made in the drawer or terminal, the Agent
can stop its group. Only you can stop just one member of that group.
Stop a whole group in the drawer or with
`crowbar-agent stop-group PARENT GROUP`. Stopping the parent also suppresses
the automatic report. Stop ends any unsent members in scope locally, even
if the pairing is gone. The open handoff route carries Stop automatically.
For other members, or if the route closed, run `fleet sync` for each
remaining attached member to send its Stop and check the outcome. Lever
keeps the request until the destination confirms what happened. A result
may have arrived first. A child made independent on its own machine
keeps working. Control that thread there.

If a local delegate has paired work of its own, the outer task shows when
a confirmed question or decision needs you. Stop can end that delegate
before its paired work ends. Check `crowbar-agent tasks` for the parent
thread named in the Stop message. Keep handoffs open for the Agent’s tasks.
Otherwise run `fleet sync` for each pending assignment there.
**Stopping group** means a Stop still needs confirmation.
**Stop unconfirmed** means a local wait ended without it. That warning
survives deletion of the local delegate. Stopping the whole thread can
also reach paired work on an attached child's follow-up after the
original task finished. Check the thread named in the Stop message.

If the pairing is gone, the destination thread was deleted or the machine
is unreachable, check the task on that machine if you can. To give up
waiting for an unconfirmed member, run `crowbar-agent fleet close PARENT TASK`
on the parent machine. **This only ends the local wait.** It sends no Stop.
Work may still be running on the assigned machine. The parent records
“Outcome unknown” and frees the place. Closing is final. Lever cannot
start, sync, answer or stop that member again from the parent.

Before deleting the parent, stop any unsent assignment you want to cancel.
The first `fleet sync` would send it. For work already sent, wait for an
outcome or close the local wait. A child made independent on its own
machine keeps the name of the sending machine and the assignment it came
from even if you later delete the destination thread.

## A group across machines

Give one to three sets of the eight member arguments after the key in a
single `fleet assign`. Each set names its own destination and thread. The
parent saves the complete ordered group before sending briefs. To collect
results, run `fleet sync` for each task when its owner is reachable. You can
see a partial result while another member is offline. The original parent
can receive one automatic report when all members have ended. It includes
the available results and identifies any unknown outcomes. Reading a result
or repeating a contact cannot schedule a second copy. The usual recovery
rules hold reports after an interruption. Check the parent before releasing
a held report. A stopped group never restarts itself.

## Project goal requests

On the surface or person socket, `op` `linked-project` with `action`
`goal-task` takes an `operation` and returns a `fleet` reply. Its `kind`
selects one step.

- `targets` takes the saved `link` and current assignment `address`. The
  destination returns a `linked` target with its ID, verified project
  place and optional copy alongside the available read-only choices.
- `assign` takes the goal conversation's `thread`, original `turn`, a
  submission `key` and one `assignment`. Its `goal` carries the local
  `project`, `goal` ID, `revision`, destination `place` and optional
  `copy`. The origin checks the pairing, link, conversation and revision.
  This step only saves the member.
- `status` takes the originating `thread`, saved `task` and current
  `address`. It asks only for Status and requires a prior contact attempt.
- `sync` takes the same fields. The service chooses Start, Status or Stop
  from the record.
  The receipt must match the immutable member including its goal binding.

The project goal's task has a `paired` entry with its origin, assigned
revision, target, access and last confirmed view. The `unlinked` flag
indicates that the original project and pairing no longer match a saved
link on this machine. The remote child is inside that view. It cannot
be opened as a local thread. A returned `check` belongs to the assigned
child alone. Withheld or deleted answers carry no check. Older members
without a goal binding keep their identity. A task's `waiting` field
can explain why the conversation has held the report after the
assignment ended.

See the [scripted checks](../docs/development/lever-linked-goals-2026-12-30.md)
for the drawer and terminal paths through an uncertain delivery, a retry
and an offline Stop. The [report and handoff checks](../docs/development/lever-linked-goal-reports-2026-12-30.md)
cover held answers, late decisions and a Stop on a shared route.

## Person socket

Use the [fleet exchange](fleet.md#contract-for-lever-clients) for pairing.
These synthetic examples abbreviate public IDs and the pairing. Use the
complete values from each machine’s list. The owner opens a route and
sends `Wait` on that connection after checking `AcceptingTasks`.

```json
{"op":"fleet","action":"accept-tasks","pair":{"local":{"id":"b","name":"Desk"},"peer":{"id":"a","name":"Book"},"pairing":"p"},"thread":"t-b","listen":"127.0.0.1:0"}
```

```json
{"reply":"fleet","result":"accepting-tasks","pair":{"local":{"id":"b","name":"Desk"},"peer":{"id":"a","name":"Book"},"pairing":"p"},"thread":"t-b","address":"127.0.0.1:4200"}
```

For an Agent handoff, the person on the origin opens `Handoffs`.

```json
{"op":"fleet","action":"handoffs","parent":"t-a","destination":{"pair":{"local":{"id":"a","name":"Book"},"peer":{"id":"b","name":"Desk"},"pairing":"p"},"address":"127.0.0.1:4200"},"thread":"t-b"}
```

Check the destination and thread in the returned `Received` targets.
Send `Wait` on this connection to offer that route to the parent, or
`Cancel` to discard it. Keep the connection open while following work.
Only the [Agent's task tools](README.md#the-agents-task-tools) can
choose the temporary offer. The Agent receives no address, pairing
binding, decision ticket or permission to open routes.

For a terminal assignment the origin checks `TaskTargets` before choosing a member. It saves the
fixed group with `Assign`. A socket client sends the first `SyncTask` for
each member to start it. The terminal does this as part of `fleet assign`.

```json
{"op":"fleet","action":"task-targets","destination":{"pair":{"local":{"id":"a","name":"Book"},"peer":{"id":"b","name":"Desk"},"pairing":"p"},"address":"127.0.0.1:4200"}}
```

```json
{"op":"fleet","action":"assign","thread":"t-a","turn":1,"key":"citations","purpose":"Verify references","assignments":[{"pair":{"local":{"id":"a","name":"Book"},"peer":{"id":"b","name":"Desk"},"pairing":"p"},"thread":"t-b","work":{"instance":"review","model":"example","effort":"high","access":"commands","brief":"Check the references.","purpose":"Review citations","done_when":"Each source is checked.","stop_when":"A source is missing."}}]}
```

```json
{"reply":"fleet","result":"assigned","thread":"t-a","turn":1,"key":"citations","group":"group-1","tasks":["task-1"]}
```

```json
{"op":"fleet","action":"sync-task","thread":"t-a","task":"task-1","address":"127.0.0.1:4200","stop":false}
```

To check for a question without sending an assignment, use `TaskQuestion`.
It refuses a member that has never been sent. After an unconfirmed contact
it requests status only, even if the destination has no receipt.

```json
{"op":"fleet","action":"task-question","thread":"t-a","task":"task-1","address":"127.0.0.1:4200"}
```

`Received` echoes the selected destination and contains a task report.
`Targets` gives the thread, capacity and offers. A `Receipt` identifies
both machines, pairing, parent turn, group, position, task and destination
thread. It can include the child, current limits, decision and result.
Set `stop` to true to request Stop. For an ordinary question echo the
complete offered ticket and limits. Only a receipt with the matching
`answered` ticket confirms an answer.

```json
{"op":"fleet","action":"answer-task","thread":"t-a","task":"task-1","address":"127.0.0.1:4200","ticket":{"origin":"b","destination":"a","pairing":"p","route":"open","thread":"t-child","turn":1,"request":"r-1"},"answer":{"choice":"reply","answers":["Second"]},"limits":{"status":"available","capacity":{"limit":3,"active":1,"available":2}}}
```

A receipt with `notice` set to `withheld` or `deleted` carries the fixed
notice in `result`. For a member stopped before its first contact, the
origin replies locally with `StoppedBeforeSending`.

```json
{"reply":"fleet","result":"stopped-before-sending","pair":{"local":{"id":"a","name":"Book"},"peer":{"id":"b","name":"Desk"},"pairing":"p"},"receipt":{"id":{"origin":"a","destination":"b","pairing":"p","parent":"t-a","turn":1,"group":"group-1","task":"task-1","position":0,"thread":"t-b"},"state":"stopped","limits":{"status":"unverified"},"independent":false}}
```

Only the origin handles `CloseTask`. It requires a member whose outcome
is unconfirmed. Repeating it after closure returns the same reply.

```json
{"op":"fleet","action":"close-task","thread":"t-a","task":"task-1"}
```

```json
{"reply":"fleet","result":"closed-task","thread":"t-a","task":"task-1"}
```

The service constructs typed network operations from the saved assignment.
A person socket cannot send a raw task operation through `Contact`. The
destination accepts them only on an assignment route for that pairing
and local thread.
