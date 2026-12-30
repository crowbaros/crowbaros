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
For an Agent handoff, the parent can use `cancel_task` with the task or
group ID. This stops the one-member group and suppresses its pending
report, even if the answer is already here. You can still read the answer.
For a terminal assignment, the Agent can stop its group. Only the
person can stop just one member of a terminal group.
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
