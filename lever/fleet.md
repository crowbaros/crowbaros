# Pair machines and answer a question

Each machine runs Lever and keeps its own record. A person can open a
temporary route for ordinary questions from one thread, including a
thread on a machine without a display. Work continues on the owner if the
other terminal leaves. There is no relay or automatic destination.

To [see threads across machines or move one](paired-threads.md), open
a thread route. It is read only unless the person explicitly accepts
moves on the destination.

To [link an existing project](linked-projects.md) and work on its
machine, open a separate project route for the paired machine. To
[give read-only assignments](fleet-tasks.md), use the address from
`fleet accept` for the chosen thread. To let the Agent propose work
for that destination, open [handoffs](fleet-tasks.md#let-the-agent-hand-off-a-task)
in the parent. An ordinary question route carries no permission to start work.

To [review definitions from the Agent's home](fleet-home.md), choose the
saved paths with `fleet share-home`. Only that route serves those files.
Pairing and project links transfer no definitions.

## Pair once

1. On the owner, run `crowbar-agent fleet offer NAME IP:PORT`. Choose
   a local address the other machine can reach. Port `0` selects a free
   port. The terminal shows the actual address and a private one-time code.
2. On the other machine, run `crowbar-agent fleet pair NAME IP:PORT` with
   that machine's own name and the address from the offer. Enter the code
   at the hidden prompt. Keep it out of messages, command arguments and
   logs. Transfer it privately between the two terminals.
3. Check **This machine** and **Destination** at both ends. Each public
   ID must match the one on the other terminal, with the two roles
   reversed. Type `yes` at each prompt only if both match. Any other
   response cancels. Ctrl+C closes the local connection.

The first offer or join gives that Lever its persistent name and public
ID, even if pairing ends early. Choose up to 48 ASCII letters, digits,
spaces, dots, hyphens or underscores. Start with a letter or digit and
leave off trailing spaces. Use that name on later offers and joins.
`crowbar-agent fleet list` shows the local identity and saved peers.
Different machines can have the same name. Always select the full public
ID of the other machine.

A code has 256 random bits, encoded as 43 unpadded base64url characters.
It is meant for private transfer, and expires after five minutes including
the time spent confirming. The first incoming connection consumes the
offer even if verification fails. If a code expires, a connection drops
or the IDs disagree, check both machines before making a fresh offer.
A lost final acknowledgement can leave a record on one side. Inspect
both lists and remove any unmatched record before pairing again.

## Verify a destination

On the owner, `crowbar-agent fleet listen ID IP:PORT` lets the chosen
peer verify its identity without exposing a thread. At the other
terminal run `crowbar-agent fleet check ID IP:PORT` with the owner's ID
and the address the owner displayed. A check also works against a route.
A stale address, another machine answering there or a removed pairing
fails the check. No contact falls back to a local thread or another peer.

## Answer one question

1. On the owner use `crowbar-agent --list` to identify the thread. Run
   `crowbar-agent fleet route ID THREAD IP:PORT` with the answering
   machine's ID. Leave that terminal connected while the route is open.
2. At the answering terminal run `crowbar-agent fleet answer ID IP:PORT`
   with the owner's ID and the route's address. This reads one waiting
   question. Check the verified origin, thread, turn, request and any
   subagent before answering. An idle route returns immediately.
3. Choose an option by number, enter numbers separated by commas for a
   multiple choice, or type an ordinary answer. The owner records it in
   the originating thread. Keep credentials out of answers. Use
   `/decline` when offered to decline the whole request. Use `/cancel`
   or Ctrl+D on an empty line to leave it waiting without sending any
   answers. If you have started typing, use Ctrl+C to cancel. Wait for
   each prompt before typing. Only Enter submits an answer.

A receipt confirms that the owner accepted that request. If an answer
might have gone out and its receipt is missing, check the original
thread before trying again. A second delivery cannot settle it twice.
To reconnect, use the same ID and the address of the current route.
Opening a new route requires reading the question again. Other open
routes keep their own tickets until the question ends or the pairing
changes. When a peer answers, a terminal on the owner discards any
unfinished answer before showing the next prompt.

Ctrl+C on the owner closes its listener. `crowbar-agent fleet remove ID`
lists any [unconfirmed moves](paired-threads.md#when-a-move-stops-partway)
to that peer and asks for confirmation. Removing trust closes those
routes and discards the pending deliveries. Either end can prevent further contacts. The other end
keeps its own record until removed there. Pairing those same machines
again creates a distinct pairing.

## Contract for Lever clients

The [shared types](../libs/crowbar-protocol/src/lever/fleet.rs) are in
`crowbar_protocol::lever`. The [version 1 person socket](README.md#channels-and-framing)
takes `ClientRequest::Fleet(Box<FleetRequest>)` and gives
`Reply::Fleet(Box<FleetReply>)` or an ordinary error. A successful
`ApplyHome` returns the local `AgentHome` save receipt. Surface, tool,
thread and unattributed callers cannot manage fleet connections.

| Person request | Result and next step |
| --- | --- |
| `List` | `List { local, pairs }` gives public identities. Before the first offer or join, `local` is absent or null. |
| `Offer { name, listen }` | `Offered { local, address, code, seconds }` then `Wait` on that connection for `Review`. |
| `Join { name, address, code }` | `Review { pair }` on the joining connection. |
| `Confirm { pair }` | Echo the exact reviewed pair at each end. Send both confirmations before waiting for `Paired`. |
| `Cancel` | `Cancelled` while the worker is waiting for a local choice. Close the socket to interrupt an outstanding `Wait`. |
| `Listen { pair, listen }` | `Listening { pair, address }` then `Wait` to serve identity checks. |
| `ShareHome { pair, listen, selection }` | `SharingHome { offer, address }` then `Wait` for the selected [definitions](fleet-home.md#person-socket). |
| `ReviewHome`, `ApplyHome` | Compare one file, then use its confirmation on the same local connection to save that change. |
| `ShareThreads { pair, listen, accept_moves }` | `SharingThreads` with the pair, bound address and choice, then `Wait` for [paired thread requests](paired-threads.md#client-contract). |
| `ShareProject { pair, project, listen }` | `SharingProject { pair, project, address }` then `Wait` for [project visits](linked-projects.md#client-contract). |
| `AcceptTasks { pair, thread, listen }` | `AcceptingTasks { pair, thread, address }` then `Wait` for [assignments](fleet-tasks.md#person-socket). |
| `TaskTargets`, `Assign`, `SyncTask`, `TaskQuestion`, `AnswerTask`, `CloseTask` | [Choose, save and follow assignments](fleet-tasks.md#person-socket) from their parent thread. |
| `Route { pair, thread, listen }` | `Routing { pair, thread, address }` then `Wait` to serve the chosen peer for that thread. |
| `Contact { destination, operation }` | `Received { destination, response }` after a fresh authenticated exchange with the selected peer. |
| `Revoke { pair, abandon_moves }` | `Revoked { pair }` after removal from the local record. Confirm the exact sorted source thread IDs of pending moves to this peer. Omit the list if empty. |

### Initial list exchange

```json
{"op":"fleet","action":"list"}
```

```json
{"reply":"fleet","result":"list","local":null,"pairs":[]}
```

Keep the complete `FleetPair { local, peer, pairing }` returned here.
`MachineId` is a public key. `pairing` identifies the confirmed exchange
between these two keys. The peer's view is `pair.reversed()`. A
`FleetDestination { pair, address }` adds a numeric socket address for
one operation. A host name, display name or local thread ID cannot
recover a destination. Check the echoed destination and use
`operation.accepts(&destination.pair, &response)` to match the report
to its call. This comparison relies on the authenticated transport.

### Network operations

| `FleetCall` | `FleetReport` |
| --- | --- |
| `Verify` | `Verified` after checking both pinned keys and the pairing. |
| `Pending` | `Question` with a ticket and public prompts, `Idle` for no pending request, `LocalOnly` for a protected decision, or `VerificationOnly` when no thread was offered. |
| `Home` | Only a home route can return the offer, a selected text chunk or a recorded removal. |
| `Threads` | Only a thread route serves the list and read operations. Receiving a move also requires the destination's explicit choice. |
| `Project` | Only a project route can serve a project offer or visit. Clients use [linked project requests](linked-projects.md#client-contract). |
| `Task` | An assignment route returns `Task` with targets or a receipt for the selected work. Use the [assignment requests](fleet-tasks.md#person-socket) on the origin. |
| `Answer { ticket, answer }` | `Answered { ticket }` echoes the accepted ticket, `Invalid` rejects unsuitable answers and `Stale` refuses a request that no longer matches. |

A `FleetTicket` names the origin, destination, pairing, route, thread,
turn, request and optional subagent. Preserve every field. On the
answering machine `ticket.comes_from(&destination.pair)` checks the two
IDs and pairing. The owner checks the issued ticket and compares it with
the current live request. Only it maps `FleetAnswer::Reply` strings, in
question order, to the harness's private question IDs. Repeated prompts
stay local because a harness can use the prompt itself as the answer
key. Choices whose labels would resolve to different text stay local.
The owner refuses a reply that would change meaning when interpreted as a private
option ID. `Decline` works only when offered. Each open route issues
its own ticket. Opening another route leaves the first one active.
A ticket works only on the issuing route and pairing. Closing that route,
revoking the pairing, stopping the turn, withdrawing the question or
answering it anywhere invalidates the ticket.

The person opens separate, temporary routes for [definitions](fleet-home.md),
[paired threads](paired-threads.md), [assignments](fleet-tasks.md) and
[project links](linked-projects.md). Each accepts only operations for
its purpose. Keep the full pairing and owning machine ID with each
local record ID. Check the pairing at the chosen address on each contact.
A successful identity check says nothing about folders, harnesses,
access or work already started. An answer ticket can only settle the
offered question.

## Protocol and limits

[Workers](src/fleet/worker.rs) open direct TCP connections on specific
addresses chosen by the person. There is no background listener. The
[transport](src/fleet/transport.rs) uses Snow's
`Noise_XXpsk0_25519_ChaChaPoly_SHA256` with the one-time code as the
pre-shared key. Each end checks that the advertised public ID equals the
authenticated static key. Both ends exchange the exact confirmed pair
and acknowledge saving it. Later contacts use
`Noise_KK_25519_ChaChaPoly_SHA256` with both pinned keys and the original
handshake hash in the versioned prologue. A connection carries one
operation and its report. A move can also carry a ready response and
framed history before the receipt. Each Noise message has a two-byte big-endian
length. Handshake messages are limited to 512 bytes and application
plaintext to 48 KiB. Lever limits the projected question or outgoing
call to 40 KiB before framing. The ordinary exchange deadline is ten
seconds. After a destination accepts a move, each complete history frame
except the last receives an authenticated byte count. The last receives
the move receipt. Each step has ten seconds, with two minutes for the
whole transfer. Cancelling or removing the pairing still stops contact.

Each Lever keeps its own static private key and confirmed pairings in
the private, atomically replaced `fleet-v1.json` under its state
directory. Do not copy this file to another machine. Codes and addresses
are never saved there. Removing a peer ends its routes and contacts on
that Lever. It cannot recall an answer the owner already accepted.

On a question route the [owner](src/service/dispatch/fleet.rs) sends only the question
title, public prompts, options, decline availability and ticket. It
checks the current request and turn, including subagent ownership and
Stop, before answering through its own harness. Credentials and private
file references recognized by Lever, attachments, previews, history,
Shares, command approvals, command trust and root allowances stay local.
Free text can still contain sensitive information. Share a route only
with a machine trusted to read and answer ordinary questions on that
thread until the route closes.

See the [loopback evidence](../docs/development/lever-fleet-2026-12-27.md)
and [scripted scenarios](tests/suite/codex/fleet.rs).
