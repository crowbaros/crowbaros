# Find a thread or move it to a paired machine

Press **Alt+T** in the Agent drawer or choose **Paired threads** next to
the thread filter. The same list is available in a terminal with
`crowbar-agent fleet all`. It includes this machine, every [paired
machine](fleet.md#pair-once) and threads under **No project**. A thread
ID belongs to one machine. Check the public ID as well as the name when
two machines look alike.

## Share with one peer

Get the other machine's full public ID from `crowbar-agent fleet list`.
On the machine whose threads you want to see, run

```sh
crowbar-agent fleet share-threads ID IP:PORT
```

Use a specific local IP address. Port 0 chooses a free port. Keep that
terminal open. This lets the selected machine read thread titles,
project names, status and ordinary messages, including archived threads.
Free text can contain sensitive information. Only share with a machine
you trust to read it. Ctrl+C closes the route.

On the visiting machine choose **Connect…** under the owner and enter
the displayed address. Or run `crowbar-agent fleet connect ID IP:PORT`
with the owner's public ID and the displayed address. Lever checks the
pairing before remembering the address. **Change address** and `fleet
connect` repeat the check if the route moves. Pairing alone starts no
listener. Each direction needs its own route.

## Find and read

Search the list by machine, title, project or thread ID. **Show more**
continues a long section. **Open here** opens a local thread.
**Read** shows a remote conversation on its owner. Use **Earlier** for
older messages and **Latest** to return. The terminal equivalent is
`crowbar-agent fleet read ID THREAD [BEFORE]`. Neither path resumes the
thread locally or answers a request. Use the owner's normal controls
for protected decisions.

A machine without a reachable thread route stays in the list with an
**Offline** label. Where available, the list shows the last rows saved
for that pairing. Those rows may be out of date. The visitor keeps no
offline transcript. Use **Refresh** or `fleet all` to check again.
Removing the pairing here drops its saved address and rows. If Lever
stops during removal, it finishes discarding them the next time it
starts and can read the pairing record. A new pairing has a new binding
even if both public IDs are unchanged.

Read attached work, Side, forks and sessions awaiting history on their
own machine. Other reads show up to eight turns at a time. While a turn
or one of its subagents works, the visitor sees the status. The message
and answer wait until that work ends.

Turns with attachments, Shares, steering, requests, private inputs,
goal notes or another sender stay on the owner. The same applies to
private files, root requests and Lever's desktop tools, including the
tools to list windows and switch workspaces. This holds after a file
is erased, a request is answered or Lever restarts. Lever checks the
whole message and answer for Share blocks and encoded images before
shortening them for reading. A read with missing turns says so.

Shell commands can reach the desktop directly. If an Agent quotes shell
output in an ordinary answer, including window titles from
`crowbar windows list`, that text can be read or moved with the thread.
Review the conversation before sharing it.

A local title stays visible here. The visitor cannot see it if the first
turn is withheld. A title written by a Model or harness also stays on
the owner if it could summarize another withheld turn or Lever cannot
tell what it came from. That includes titles an Agent gives a new
thread and names found on external sessions. Rewriting one of those
titles keeps it local. An earlier ordinary title stays visible when
later work is private, even if the Model repeats the same title.
With an ordinary first turn you can name the thread yourself to give
it a title the visitor can see.

## Move an existing thread

1. On the destination, run `crowbar-agent fleet share-threads ID IP:PORT
   --accept-moves` for the source machine. This also shares the
   destination's thread list and ordinary messages with that peer.
2. On the source, connect to that address. Finish work and settle
   outstanding requests on the source. Choose **Move…** on the local
   row, then **Review move** under the destination. In a terminal use
   `crowbar-agent fleet move THREAD ID` with the local thread ID and
   the destination machine's public ID.
3. Check both machines, the thread, the destination harness and the
   counts of ordinary and withheld turns. After the move, you can't use
   **Undo** on this thread's past file changes. **Cancel** or Escape
   leaves the thread here. Choose **Move thread** or type `yes` at the
   terminal prompt to authorize that move. A piped or queued answer cannot
   confirm it. Opening, pairing and [linking folders](linked-projects.md)
   never move a thread.
4. Open the received thread under **No project** on the destination.
   It has its own local ID even if the original ID was free. It has the
   ordinary messages and replies in order. If the reviewed harness is
   still enabled, Lever keeps that choice even when the default changes.
   Otherwise it uses the destination's enabled default. Choose access
   there before continuing. Nothing runs on arrival. On the first
   message Lever gives the new harness session a bounded history,
   identified as context from another machine. Prior approvals grant no
   access. Choose a local folder separately if needed.

The source keeps a read-only archive. In **Archived**, choose **Paired
threads** to check the move. Files, folder associations, project
copies, jobs, waits, linked goals, harness sessions, settings, command
trust, credentials, permissions and decisions stay on the machine that
owns them. An idle, independent conversation needs at least one
ordinary turn. Resolve active work, open windows and attached tasks
first. A thread in a copy, a fork or one holding a goal stays on its
owner. Lever refuses a transfer larger than 8 MiB of encoded history or
16,384 ordinary turns. No transfer uses the shorter reading preview.
Acts stay local, so retrying a failed or interrupted turn on the
destination warns that work may be repeated.

## When a move stops partway

Finish any pending move before changing Lever versions on either machine.
Each end needs the [database it used for the move](README.md#which-databases-lever-opens).
A build that first supports paired moves starts with a fresh database.
Earlier thread and project lists stay in their original database. Lever
leaves that file and all work folders untouched. A session a harness
still lists can return as a new thread without its earlier project or access.

Check **Paired threads** on the original machine. A thread still open
there can be reviewed again. If the row says **Move not confirmed**,
the source has retired the thread. The destination may already have
it. Keep the pairing, reopen the receiving route on the same machine,
update its address if needed and choose **Check move**. Review the same
destination and choose **Finish move**. Repeating `fleet move THREAD ID`
also checks the receipt. A retry can finish delivery or return the
recorded destination ID. It cannot create a second thread or restore a
deleted destination thread. If there is no enabled harness, enable one on
the destination and retry. A transfer can take up to two minutes while
[frames keep arriving](fleet.md#protocol-and-limits).

While delivery is pending, the archive cannot be deleted or reopened
for writing. When the destination confirms, the source discards the
pending delivery and keeps the destination ID with the archive.

If the destination is lost, `crowbar-agent fleet remove ID` lists the
unconfirmed moves to that machine. Check what arrived there if you can.
Removing the pairing discards the pending deliveries and ends retries.
It cannot recall a thread that already arrived. The original archive
stays read only. To delete it locally, choose **Delete archive…** in
**Paired threads** or run `crowbar-agent --delete THREAD` and confirm
in a terminal. Pairing the same machines again never restarts delivery.

## Client contract

The [wire types](../libs/crowbar-protocol/src/lever/fleet/threads.rs)
separate the person's `paired-threads` requests on the person or surface
socket from the peer's network operations. Only a person using the person
socket can open a sharing route. Direct `FleetRequest::Contact` calls
cannot issue thread operations.

| Request | What the client checks |
| --- | --- |
| `Owners` | The local public ID and every confirmed pair, including peers without addresses |
| `List` | No owner selects local rows and move records. An exact pair selects only that pairing's saved rows. |
| `Refresh` | A verified destination and an ordered page of up to 24 rows. Pass the last page's `next` as `after` until absent. |
| `Open` | The selected destination and its own thread ID on every page. Pass `before` for older turns. |
| `Review` | A source thread, destination pair, receiving instance, history revision and source revision. Review alone never releases the thread. |
| `Move` | Send the reviewed fields together. Match the entire transfer on the receipt before showing the received ID. |

Each transfer binds both public IDs, the confirmed pairing, the source
thread, the destination instance and a digest of the permitted history.
The source revision covers the whole transfer and the source thread's
settings. A different thread, harness or pairing requires a new review.
An address change still requires the same verified peer. The destination
checks for a saved receipt before accepting data. A ready response alone
cannot complete a move. Lever rechecks the source
after that response and commits its retirement and pending history
together before sending the history. The destination checks the history
and commits the new thread and receipt together. Lever uses SQLite’s
`FULL` sync setting for retirement, arrival and receipt confirmation
before the other machine can rely on each change. A retry after a crash
or a lost receipt uses that same transfer.

The [loopback checks](tests/suite/codex/fleet/threads.rs) exercise both
processes and cut the connection around those commits. The
[terminal checks](tests/terminal_client/fleet/threads.rs) use a
pseudoterminal. The [drawer check](../lab/void/README.md#review-paired-threads)
uses a disposable guest and scripted harnesses.
