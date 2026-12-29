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

A feature adds requests, or fields and events of v1 records. List the ones
your decoder reads in `features` when you negotiate, as in [features.json](features.json).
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
| [`details`](details.json) | `details` on a thread and on a turn, `outcome` on work, `compaction` rows, and `mark` and `switches` on the choices. See [Details](#details) |
| [`commands`](commands.json) | The [commands](#commands-and-single-stops) a harness offers, `commands_changed`, `background` on work, and requests to take back a message or a task and to stop one command or a group |
| [`history`](history.json) | `history` on a thread: how many `turns` it has, whether it waits for its windows to close (`closing`), and the thread and turn it was forked from (`fork_of`). Its file also shows search, delete, a new title, finish, fork and retry |
| [`delegation`](delegation.json) | `delegation` on a thread that another thread gave its work, `waits` in the snapshot, the `waits` and `task` events, and the requests under [Delegation and waits](#delegation-and-waits) |
| [`diffs`](diffs.json) | The `read_diff` request and its `diff` reply. No v1 record changes |
| [`attachments`](attachments.json) | `attachments` on a turn, a `steer` row and a queued message: the images and documents sent with it. The host also takes uploads and `quotes` on `send` |
| [`projects`](projects.json) | `details` on a project (`icon`, `pinned`, `archived`), archived projects in the list, and the `notes_changed` and `project_run` events. See [Projects](#projects) |

### Details

On a thread, `details` holds:

- `finished`, and `titling` while a Model writes the title.
- `last_turn`, the state of the newest turn, or `running` while a subagent
  still works. It is null before the first turn.
- `harness`, the harness's name, and `mark`, its program and accent color.
  Show a plain mark for a `kind` you do not know. `mark` is null when the
  instance is off or removed.
- `switches`, each switch of the thread by ID. Null means that the bridge has
  not read them, which `turns` does. Never show null as off. A switch that is
  absent has not been chosen and is off.
- `suggestion`, a message the harness offers after the named turn. Put it in
  the composer when the person picks it. It is never sent by itself.

On a turn, `details` holds `started` and `ended` in Unix seconds, and after
trouble `failure` and `retry`. Show the `reason` of a failure. A `cause` of
`other` has none, so show the turn's `error`. `sign_in` means that the person
has to sign in on the desktop. `resets_at` is when a usage limit ends. A
`retry` says that the message can be sent again: ask the `warning` first when
there is one, and show what the message `leaves_out`. `choose_model` says that
the message can go to another harness or Model instead. An interrupted turn can
have a `retry` without a `failure`. At most one turn of a thread has a `retry`.
A report that comes after it can have a higher turn number. The turn arrives
again without its `retry` when the offer ends.

`outcome` on work is what became of the permission it asked for. It is absent
when it asked for none, or while its newest request waits. A `compaction` row marks where the
harness shortened the history it sends its Model.

`switches` on a Model in the choices lists the ones it has. The field is absent
until Lever has read them. Turn one on or off with `set_switch`, at
`lever:operate`. Lever refuses it while the thread works. The new state arrives
with the thread. Choosing another Model turns every switch off.

A new thread starts with only the switches on that the target of `send` turns on
in `switches`. The defaults for new threads on the desktop do not apply.

Key client state by `machine.id`, a generated 128-bit value written as
32 lowercase hexadecimal digits. The bridge persists it across restarts.
The display name defaults to the hostname and may change independently.

## Lever

[lever.json](lever.json) groups requests by required scope. HTTP pairs
each reply with its request. Use `send` with a new target to start a thread
or a thread target to reply or steer. Turn IDs are unsigned 64-bit decimal
strings. Text offsets and row positions count UTF-8 bytes. Page back with
`before` and continue reading text at `next_offset` until it is null.

An `error` has a `message` to show the person. It names a folder in the
person's home from the home, as in `~/Projects/demo`, and never names a path
from the root of the computer.

Each read reply except `search_results` and `folders` includes the cursor
through which that result is current. Buffer events during a read. For the records it
covers, apply only events after its cursor. Keep newer cached records over
a stale reply. A partial read never advances the whole stream's cursor or
skips unrelated events. Resync on an epoch mismatch.

Show newest threads first. Compare `updated` (Unix seconds), then `order`,
both in descending numeric order with null last. Both are signed decimal
strings. A `queued` reply means Lever holds the message. Show its state
from the turn's queue without sending it again. The `cut` list names
truncated texts available through `read_text`. Preserve subagent item
order and count only messages for a subagent message index.

Image IDs refer to records in the named thread. The bridge checks membership
and bounds the response before returning base64 data. Only the prompts in
`pending` accept answers. They come from a harness or from
[Lever's own tools](../../../../../lever/remote/README.md). The bridge checks
the prompt's type and thread. Desktop waits have no answer ID. `root_ask` is
an act as root. `window_share` is a share, or a question from one of Lever's
own tools that only the drawer can answer. Changes to pending prompts, unread
state and desktop waits travel with the updated thread.

## Commands and single stops

Negotiate `commands` before you send any of these requests.

`commands` lists what a thread's harness offers in the composer. Name a
thread or, before there is one, an `instance`. With neither, Lever answers
for its default harness. Send a command with `send`, as text: `$name` for a
`skill` and `/name` for every other kind. A `slash` command takes any
arguments. The other kinds with `/` must be the whole message: `compact`,
`context` and `limits` alone, `planning` and `speed` also with `on` or `off`.
The list leaves out names that Lever keeps for the desktop, and `more` says
that it was cut at 1,024.

With `known` false the harness has yet to answer, or it answered that it has
no commands and only Lever's own is listed. Ask again once a second for at
most ten seconds, then show what the last reply listed. Asking can
start the harness, so never ask without a limit. `commands_changed` names a thread whose list is
out of date. It covers working threads and those read with `turns`. Counts of
tokens and limits in a description change without it, and so do the commands
of an instance, so ask when the menu opens. Drop a thread's list when its
`instance` or `project` changes, and every list on a resync.

| Request | ID | Takes |
| --- | --- | --- |
| `unqueue` | `id` in the turn's `queued` | A message whose state is `queued`. The turn goes on |
| `stop_command` | `id` of a work item | Work with `background` true, in the turn or in a subagent. The turn and its other work go on |
| `withdraw_task` | A task's ID | A task that waits to start. Tasks that need its result fail |
| `stop_group` | A group's ID | A group of tasks with work left to end or a result still to return |

`ok` to a stop means that Lever has asked. The work keeps `background` until
it ends, so show it as stopping until its turn says otherwise. `unqueue` and
`stop_command` answer `error` with a message when the target has already
gone, ended or been asked to stop. Read the turn again rather than show a
failure. `withdraw_task` and `stop_group` can answer `ok` again for a target
that is already stopped, and repeating `stop_group` after an error is safe.

A harness's own subagent has no stop of its own. Stop its background commands
one at a time, or `stop` the turn. A task that has started is a thread, which
`stop` takes by its own thread and turn.

### Search and thread actions

`search` finds text in messages, answers and steers of threads that are not
archived. It takes up to 512 bytes and leaves out thread titles and project
names, which the client has. A page holds up to 32 matches, newest turn
first. For the next page send the same `text` and `project` with `next` as
the `cursor`. That cursor is a place in the results. Search replies carry
no stream cursor and change no cached record. To open a match, ask for
`turns` with `before` one above its turn, and `read_text` from its `offset`
when the text is cut. A steer has its text in the turn's rows.

`delete` cannot be undone. Lever refuses it while the thread works or has
attached children. **Waiting on desktop** means the thread's windows must
close first. `closing` shows that wait, also for an archive. Sending the
thread a message ends the wait and keeps the thread. Unarchiving it does
the same for a delete, but not for an archive that a phone asked for. When
the harness takes long, the reply is an error that says Lever is still
deleting. An error that says Lever did not take the request means nothing
began. The thread is gone when its ID arrives in `removed`. Show a
`warning` to the person.

`regenerate_title` answers `ok` once Lever has accepted the request. The
title follows with the thread. If `titling` ends and the title is the same,
the Model may have failed or chosen the same words.

`finish` marks a thread finished, or active again. Send the `turns` the
person saw. Lever refuses the request when the count has changed or the
thread is already in that state.

`fork` starts a thread from one saved message. Make a new `key` of 1 to 128
bytes for each fork and send the same key again after a lost reply, which
gives the same fork. With `before` the fork leaves that message out, so the
client can put its text in the composer. A true `left_copy` means that the
source works in a copy of its project and the fork starts in the original
folder. Tell the person when the reply first comes: a repeated request
finds the same fork, but `left_copy` goes by the source as it is then,
which may have left its copy or be deleted.

`retry` sends the message of the turn that carries the offer again after it failed
or was interrupted. `confirm_retry` means nothing was sent, because work may
happen twice. Show `ask` to the person and send the request with `repeat`
only if they agree. To continue instead, `send` an ordinary message.

### Delegation and waits

A delegate is a thread like any other. Read its turns with `turns` and
follow its events. Its `delegation` names the parent's `thread` and `turn`
and the `task` it was given. The parent may be gone from the list. An
`independent` delegate no longer stops with its parent.

`tasks` lists what a thread gave to delegates, newest group first. Page back
with `before`, which names a group and never a turn. Asking also starts the
`task` events for that thread. Each one replaces the task with its `id`, or
adds it. Tasks are not in the snapshot, so ask again after a resync. A task's
`start_status` says why it has not started, or that Lever is trying again
after a failed start. Its `child` is a thread on this machine. `paired` names another
machine and the `state` that machine last reported, which can be old. A null
`state` means the work came from there.

`delegate_targets` lists the harnesses a thread could give work to. A null
`places` means that Lever could not count them. `task_evidence` takes the
delegate's own thread and tells whether the folder or settings changed since
the `assigned` answer and since the `latest` one. A recheck adds a later
answer, so `latest` shows how it went. Null `evidence` is ordinary: the
delegate changed files itself, is independent or is gone. Say that there is
nothing to compare. A null field was not compared.

A wait starts a turn in its thread later. `on` is `time`, `window_opened`,
`window_closed`, `process_exited` or `session`. Treat any other word as
something the client cannot name and show `what`. `next` is in Unix seconds.
`held` is null, `stop`, `too-often`, `passed`, or `goal` and the codes that
begin with `goal-` when a goal holds it. Show any other word as held.

The snapshot has no `waits` when Lever could not read them. The `waits`
request tries again. A `waits` event replaces the listed records and removes
the IDs in `removed`.
`end_wait` needs the wait's own thread. When `ends_session_jobs` is true it
ends every Claude Code job in that thread, so say so first. The `note` lists
the jobs.

These requests need their scope and no negotiation, because only a client
that reads the answer sends them. The feature decides what the snapshot,
events and thread records carry.

### File diffs

Send `read_diff` only to a host that answered with the `diffs` feature. Take
`file` and `path` from one entry of a `turn_changes` reply: its position,
counted from zero, and its path. The host answers with an error when the two
do not match. A path never opens a file.

- `text` is a page of a unified diff. It starts at the first `@@` line, with
  no file names. A page holds up to 32 KiB of text. Each page before the
  last ends after a line feed, or between characters when it has none.
  Continue at `next_offset` until it is null and join the pages. An empty
  `text` at offset 0 with `truncated` false means that an empty file was
  added or deleted.
- `truncated` is true on every page of a diff that Lever kept only the start
  of. The text can then stop anywhere, in the first line or before it, and
  the rest cannot be fetched.
- `[PNG image omitted]` or `[JPEG image omitted]` in `text` stands for a
  picture that the file holds as base64, and for any base64 characters
  directly after it on the line when it has no `=` padding. A picture wrapped
  over several lines has it on each of them, except that a very short first
  line and a shorter last line stay as written. Every line of the diff keeps its marker and its line
  ending. `truncated` does not count a picture, and `incomplete` in the
  summary is true.
- `binary` means that a side is not text.
- `unavailable` means that Lever could not compare the file or had no room
  for its diff.

Lever keeps up to 64 KiB for a file, 256 KiB for a turn and 128 files.
`incomplete` in the summary covers the whole turn, so it can be true when
the diff you read is whole. A renamed file is one deleted and one added.
Lever compares the files after the turn ends. From then on the list and the
diffs stay the same, and a `turn_changes` event replaces only the summary.
A running turn and an archived thread have no diffs.

### Attachments and quotes

A host that answers with `attachments` takes files ahead of the message:

1. `begin_upload` names the file, its size in bytes and whether it is an
   `image` or a `document`. The `upload` reply carries its ID.
2. `append_upload` adds the next part as Base64. `received` in the reply is
   the offset of the part after it. A part from any other offset changes
   nothing and gets the same answer, so after a lost reply send it again or
   go on from `received`.
3. `send` names complete uploads in `uploads`. The text may be empty then.
   Lever keeps images and documents apart and shows images first.

Use parts of up to 512 KiB, so that a request fits in 1 MiB, and smaller
ones on a slow link: a request has ten seconds to arrive. An image is a PNG
of up to 2 MiB. Convert and scale a photo on the phone, or send it as a
document. A document is any file of up to 25 MiB. A message carries up to
six of each. A device can have 12 files and 64 MiB waiting. A file expires
ten minutes after its last part. `cancel_upload` removes it at once.

Lever's reply uses the files up, a refusal too. A refusal from the host
itself, such as while two other messages are being sent, leaves them ready.
After an error name them again, and upload them again only if the host says
they are unavailable. After HTTP 503 or no reply at all, Lever may have the
message: look for it in the thread before you upload or send anything again.
Files of a message without a reply cannot be sent twice. Like an upload whose
first reply was lost, they count toward the device's limit until they expire.

`quotes` go above the text in order, each with its comment below it. Both are
Markdown, and a passage can be up to 64 KiB. They arrive in the turn's
`message` as blockquotes. Slash words in a message with quotes are plain text.

Read a sent image with `read_image`. Its ID changes when a queued message
becomes a turn. A document has a name, type and size, but cannot be read back.

### Projects

Projects come in Lever's order. Lever stores no other, so show pinned ones
first and keep the rest as they come. An archived project has `archived` in
its `details` and only `restore_project` acts on it. A removed project leaves
the list. Its files and threads stay.

Folder paths start at the person's home and use `/`: `Projects/demo`, or an
empty string for the home itself. A path never starts with a slash or holds an
empty part or one that starts with a dot. The host follows links and refuses a
folder that ends up outside the home or below a hidden one. `list_folders`
gives up to 64 folders and says in `more` when there may be others. Reach one
that is not listed by its path. The home itself cannot be a project.

`archive_project` takes the revision that `preview_project_archive` gave. When
the project's work has changed, preview it again. While windows on the desktop
have to close first, the answer is the error `Waiting on desktop`. The project
moves to the archived ones when they are gone.

A new thread without `place` starts where the project says. When
`project_start` has `copy_by_default`, Lever refuses that and wants a `folder`
or `copy` place. To start in a new copy:

1. Send `prepare_copy` with a new key of 32 hexadecimal digits.
2. On `preparing`, wait a second or more and send the same request again. It
   answers `copy`, or says once why the copy failed. `cancel_copy` stops it.
3. Send the first message, up to 16 KiB with its `quotes` and with no
   `uploads`, with the place
   `{"type":"copy","id":…,"key":…}` and a key of its own. This too can answer
   `preparing`. The same message with the same key starts one thread, so it is
   safe to send again after a lost reply.

`project_copies` lists the copies a project has and why a thread cannot start
in one. A copy is a separate folder that Lever manages. `setup` names actions
the desktop offers to run in a new copy. A prepared copy does not run them.
Offer the actions with `copy_setup` through `run_action` with the copy's ID.

`run_action` takes the revision that `project_actions` gave, so a command that
changed since then does not run. It answers with the run's ID once the action
starts. A `project_run` event replaces the run with that ID and comes when its
status changes. Output comes with the last one: up to 8 KiB from the end of
each stream, with `cut` when there was more. A run
names the `copy` it works in. The same action can run in several copies at once.
`project_actions` lists runs at work and the last finished run of each action in
each place, up to 64, since the host connected to Lever.

`project_notes` gives up to 100 notes at a time. Pass `before` back for the
next ones. Read them again on `notes_changed`.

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
the change summary. A `commands_changed` event changes no record.
