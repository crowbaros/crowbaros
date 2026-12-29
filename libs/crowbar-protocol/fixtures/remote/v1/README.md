# Remote access v1

These JSON files hold examples for the Rust and TypeScript codecs. Send
one object at a time. The file names, grouping keys and arrays of examples
are for the tests. Compare decoded JSON values, ignoring whitespace and
object key order. Rust readers use `remote::decode` at the message boundary.
Reject unknown operations and unknown request fields.

| Method and route | Request | Success | Authority |
| --- | --- | --- | --- |
| POST `/api/v1/auth/exchange` | `exchange_request` | `session` | One-time grant and exchange proof |
| POST `/api/v1/auth/renew` | Empty | `session` | Current session |
| POST `/api/v1/auth/negotiate` | `negotiate` | `capabilities` or `unsupported` | Current session |
| GET `/api/v1/auth/devices` | Empty | `device_list` | `remote:manage` |
| POST `/api/v1/auth/revoke` | `revoke_request` | 204, empty | `remote:manage` |
| POST `/api/v1/auth/ticket` | Empty | `ticket` | `lever:read` |
| POST `/api/v1/lever/request` | One request | One reply | The request's scope |
| GET `/ws/v1` | Upgrade with a one-time ticket | Event stream | `lever:read` |

The `/api/v1/system/` prefix and both `os:` scopes are reserved. No v1
operation uses them. The service checks authorization on each request.

## Pairing and capabilities

[auth.json](auth.json) includes the grant shared during local pairing.
The values for credentials, keys and hashes are placeholders. Exchange
uses the `DPoP` header with a signed proof containing `proof_header` and
`exchange_proof_claims`. Subsequent HTTP requests carry
`Authorization: DPoP <access_token>` and a fresh signed proof with
`proof_claims`, including the token hash `ath`. Times are Unix seconds.
For the socket upgrade use `Authorization: DPoP <ticket>` and a fresh
proof from the same key with `ath` bound to that single-use ticket
(`upgrade_proof_claims`). The URL carries no credentials. This v1 upgrade requires a native client
that can set WebSocket handshake headers.
Keep grants, tokens, tickets and private answers out of logs and transcripts.

[protocol.json](protocol.json) offers versions and scopes. The server
selects a common version and returns the intersection of requested,
granted and active scopes. An empty set grants nothing. A client receiving
`unsupported` stops. Scope names are exact and distinct. Writers emit
`lever:read`, `lever:operate`, `lever:secrets`, `remote:manage`, `os:read`,
`os:operate` in that order, omitting absent scopes.

### Features

A feature adds fields or events to v1 records. List the ones your decoder
reads in `features` when you negotiate, as in [features.json](features.json).
The host ignores names it does not know and answers with the ones both ends
know. They stay with the session until it negotiates again, also after the
host restarts. A live stream keeps the features it had at its upgrade, so
negotiate before you ask for the ticket.

Keep the agreed features beside a saved view. When the answer names other
features than the view was built with, drop its cursor and `subscribe` for a
fresh snapshot. A resume sends only what changed since, so records you already
hold would stay without the new fields.

Without `features` a session receives v1 records alone and the answer has no
`features`. A host from before features answers the field with 400. Negotiate
again without it. An event that a session cannot read arrives as a `threads`
event with nothing in it, so the sequence has no gap.

Each feature has a file of examples in the form of `lever.json`:

| Feature | Adds |
| --- | --- |
| [`details`](details.json) | `details` on a thread: whether it is `finished`, and whether a Model is writing its title (`titling`) |

Key client state by `machine.id`, a generated 128-bit value written as
32 lowercase hexadecimal digits. The bridge persists it across restarts.
The display name defaults to the hostname and may change independently.

## Lever

[lever.json](lever.json) groups requests by required scope. HTTP pairs
each reply with its request. Use `send` with a new target to start a thread
or a thread target to reply or steer. Turn IDs are unsigned 64-bit decimal
strings. Text offsets and row positions count UTF-8 bytes. Page back with
`before` and continue reading text at `next_offset` until it is null.

Each read reply includes the cursor through which that result is current.
Buffer events during a read. For the records it covers, apply only events
after its cursor. Keep newer cached records over a stale reply. A partial
read never advances the whole stream's cursor or skips unrelated events.
Resync on an epoch mismatch.

Show newest threads first. Compare `updated` (Unix seconds), then `order`,
both in descending numeric order with null last. Both are signed decimal
strings. A `queued` reply means Lever holds the message. Show its state
from the turn's queue without sending it again. The `cut` list names
truncated texts available through `read_text`. Preserve subagent item
order and count only messages for a subagent message index.

Image IDs refer to records in the named thread. The bridge checks membership
and bounds the response before returning base64 data. Only pending harness
prompts accept answers. The bridge checks the prompt's type and thread.
Desktop waits have no answer ID. Changes to pending prompts, unread state
and desktop waits travel with the updated thread.

## Reconnecting

After upgrade send `subscribe` for a snapshot or `resume` with the last
applied cursor. Each epoch has a fresh 128-bit ID. Sequence numbers are
canonical unsigned 64-bit decimal strings, so a JavaScript client can use
`BigInt` without rounding. A snapshot may start at zero. Apply only the
next event in the same epoch. A gap calls for resync. The server sends
`resync` when history is missing, the cursor is ahead or the epoch changed,
including after a Lever restart or counter exhaustion. Replace the cached
view and cursor together. Never replay a mutation on reconnect.

A projects event replaces the project list. A threads event replaces the
listed records and removes the IDs in `removed`. A turn event replaces a
single turn. An answer delta appends text, and a turn changes event replaces
the change summary.
