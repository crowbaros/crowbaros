# Remote access to Lever

`crowbar-remote` serves the [v1 wire contract](../../libs/crowbar-protocol/fixtures/remote/v1/README.md)
on IPv4 loopback. Remote access is off by default. Base starts
[the runit service](../../base/desktop/remote-run) as the person so the
local commands work before setup, independently of the drawer and screen
lock. While off, it has no TCP listener or connection to Lever.

## Use remote access

Open [Remote Access in Studio Settings](../../apps/studio-settings/README.md#remote-access)
to set up access and manage devices, or use the commands below.

Install Tailscale in Software and sign in. The phone must be on the same
tailnet. Enable MagicDNS and HTTPS certificates in the tailnet's DNS
settings. The person's account must be the Tailscale operator. The
Tailscale recipe in Software sets this up.

```sh
crowbar remote status
crowbar remote name "Writing desk"
crowbar remote enable
crowbar remote pair
crowbar remote devices
crowbar remote revoke <id>
crowbar remote disable
```

`status` shows the machine ID, display name, enabled state, active session
count, HTTPS address when configured and any setup steps. The ID survives
a rename and a restart. The name defaults to the hostname.

`enable` reserves the local port, then asks Tailscale Serve to proxy HTTPS
on port 8443 to `http://127.0.0.1:8371`. Choose another free HTTPS port
with `crowbar remote enable --port 9443`. Disable first to change ports.
An existing Serve listener on the requested port blocks setup. Leave other
Serve changes until the command finishes.

Scan the terminal QR code or copy the pairing link. For manual entry, copy
the host (the full HTTPS origin) and the code separately. The QR contains
the same `crowbar://pair?host=<encoded-origin>&code=<code>` link. Keep
all three forms private. Each code works once and expires in five minutes.

- `crowbar remote pair` offers `lever:read`, `lever:operate` and `lever:secrets`.
- `crowbar remote pair --read-only` offers only `lever:read`.
- `crowbar remote pair --scope lever:read --scope lever:operate` omits
  secret entry. Add `--scope remote:manage` only to let a device list and
  revoke devices. A client may request fewer scopes at exchange.

Use the ID from `devices` to revoke a device and disconnect its streams.
Disabling disconnects everyone and cancels unused grants and tickets.
Paired devices stay listed and can be revoked while access is off. If
Tailscale is unavailable during removal, run `crowbar remote disable`
again once it is back. The service records the route before asking Serve
to install it and retries an interrupted cleanup on restart. Only the
matching root proxy is removed.

## Local control and state

The local socket at `/run/user/<uid>/crowbar-remote/control` accepts
[one command](../../libs/crowbar-protocol/src/remote/control.rs) from
the person's account outside Lever and the buses. The network API cannot
enable remote access, change the name or mint a grant.

The private store in `~/.local/state/crowbaros/remote` holds the machine ID,
display name, paired devices and the route managed by this service. An
existing `~/.config/crowbaros/remote.json` with an HTTPS `origin`, local
`port` and optional `name` supplies the local port and default name.
A manual configuration alone never turns on remote access or gives the
service ownership of an existing Serve route.

## Connections

The host takes up to 32 simultaneous connections, including up to 16
WebSockets. It accepts one HTTP/1.1 request per connection. Send a fixed
content length for a JSON body up to 1 MiB. Headers fit in 16 KiB. The
host requires matching Host and X-Forwarded-Host, X-Forwarded-Proto set
to https and a proof for the configured public origin. It rejects duplicate
headers, transfer encodings and requests marked as coming through Funnel.
Loopback and proxy headers alone grant no access.

After the upgrade, send a text message of up to 4 KiB within ten seconds.
Send `{}` for a snapshot or `{"after":<cursor>}` to resume. The service
retains up to 512 events or 8 MiB, whichever fills first. Each reader has
its own cursor. A slow reader that falls behind gets a fresh snapshot.
The snapshot carries projects and threads, including archived ones, and
recent turns for watched threads. Fields and events of a
[feature](../../libs/crowbar-protocol/fixtures/remote/v1/README.md#features)
go only to a session that negotiated it. Fetch history with `turns`. Group threads
by their project IDs and use the [wire ordering rules](../../libs/crowbar-protocol/fixtures/remote/v1/README.md#lever).

One worker owns the persistent person connection, checks the peer UID,
watches project and thread lists, and follows active turns. Up to two model
lookups can use separate checked connections so a slow harness leaves
Stop available. A lookup divides its time among the remaining harnesses.
If one times out, the reply includes the models and efforts that arrived.
Two searches and two deletes can run beside them the same way. The host
asks Lever for a delete once and never repeats it. Lever goes on with a
delete whose reply comes too late. Delegate targets and task evidence can
wait for Lever to check a folder. Up to two of them use connections of
their own too, and so do up to two messages with attachments.

The worker watches the waits, and the tasks of each thread whose tasks a
client reads. Reading them loads no history from a harness. Ending a wait
reaches the drawer through Lever at once. The worker never contacts a
paired machine. A task there shows that machine's name and what it last
reported.

The worker groups thought, command output and subagent text fragments
for up to 250 ms. A turn ending triggers an immediate refresh. A write
times out after ten seconds without progress.

The worker refreshes pending prompts, desktop waits and the harness
instances that are on at least once a second while idle. It rechecks the
prompt before forwarding an answer.
Harness prompts and third-party secret requests have answer IDs. So do the
questions from Lever's own tools that a phone can show in full:

- send a message to another thread, or stop one
- start an independent thread, or prepare a copy for one
- search across projects
- change a project's name, icon or pin, or run a saved action
- remove a task's copies
- generate an image
- set or end a wait, or stop a task

The rest can be answered only on the desktop. Root asks and shares are
Fulcrum's. The drawer alone answers these questions from Lever's own tools.
It shows more than the phone can, or a phone may not decide the matter:

- give work to another thread, where the drawer warns what a Model receives
- start a thread whose new copy runs setup, which trusts its commands
- change a project's saved actions, or run one to check an integration
- make a project, whose folder can be hidden or outside the home
- choose a thread the Agent may read
- keep a note, which the person can edit first
- visit a child's window, bring it over, or return from it
- a system action, where the drawer hides private fields
- anything a subagent asks for except a secret, since the drawer names the
  subagent and the phone cannot

Lever decides which is which, and keeps a kind it does not know on the
desktop. Show a desktop wait as **Waiting on desktop**. A question from
Lever's own tools comes as `window_share`.

A thread's switches and suggestion come with its turns. The bridge knows
them for each thread it has read since it connected, and Lever then reports
every change. The `failure` in a turn's details holds Lever's own sentence
for a cause it recognized, never the harness's raw error or an account.
An image is named by its thread and turn, never by a path. A read must match
a record there. Sent images are PNGs up to 2 MiB. Generated
and viewed images use Lever's stored PNG previews.

`read_diff` returns the changes in one file of a turn, 32 KiB at a time. The
host asks Lever for the turn's list first, and reads a diff only when the
number and path match an entry in it. The path goes no further. Diffs hold
the contents of project files, and `lever:read` is enough to read them.
Lever leaves out files with private names such as `.env`, but a secret in
any other file shows in its diff.

Files for a message wait in `uploads` in the private store, a 0700
folder that holds nothing else. The host names them itself and ties each to
the device that sent it. It checks declared sizes, holds up to 64 MiB for a
device and 256 MiB in all, and looks for a PNG header in an image. Lever
decodes the image and detects a document's type. A document goes to Lever
as a path into this folder, and Lever copies it before it replies. The
files go once Lever replies. Without a reply Lever may still read them, so
they stay until they expire, ten minutes after they were last used, also
across a restart. Files that no message has claimed go with a revoked
device. Cleanup removes only files with names the host generates, and only
in this folder. When Lever's refusal names this folder, the phone gets a
plain message instead.

### Projects and folders

The bridge takes a folder path only to list folders, open one as a project,
add one to a project, or name the parent of a new one. All four need
`lever:operate`. Turning a thread into a project uses `Projects` in the home
under the same rules. The path starts at the home that Lever reports. The
bridge opens the folder, reads back where that led and refuses one outside
the home or below a hidden folder. Lever gets that resolved path. To open a
project it also gets the folder's identity, so a folder swapped in between
is refused. Replies name folders from the home.

Up to four project requests use connections of their own. Listing, opening
and creating folders has two more, so a network folder that never answers
holds up only other folders. Another four slots hold copies, first messages
in one, and actions. Lever ends that work when its connection closes, so the
bridge keeps the connection after the HTTP reply. A copy or a first message
that takes longer than 15 seconds answers `preparing`, and the next request
with its key learns how it went. Each action goes to Lever with a new random
`request_id`. The bridge answers with the run whose event carries it, so a run
of the same action that the desktop starts at that moment is never taken for
the phone's. The phone does not see this ID.

If Lever goes away, the host discards outstanding work, returns HTTP 503
for unavailable operations and rebuilds its view on a new connection.
Existing streams receive a resync in a new epoch. A lost reply can mean
that Lever already acted. Check the new view before deciding whether to
send the request again.

### Paths in refusals

Every `error` reply that can hold Lever's words passes `Bridge::call`, which
names folders in the home from the home. When a message may name any other
path from the root, a plain message replaces all of it, since nothing marks
where a path with spaces or quotes ends. Relative paths and web addresses
stay. A word that starts with a slash counts as a path, also when a command
such as `/fast` has that name.

## Commands and stops

The worker passes [`commands`, `unqueue`, `stop_command`, `withdraw_task` and
`stop_group`](../../libs/crowbar-protocol/fixtures/remote/v1/README.md#commands-and-single-stops)
to Lever on its own connection, since Lever answers each at once. A harness
that is missing or too old is only called unavailable.

Lever sends a thread's whole command list each time its token count changes.
The worker compares each list with the last and publishes `commands_changed`
without the list only when the client would see other commands or another
state of planning or speed.

## Calling the engine

Open one `Auth` with an absolute path in the person's private state, the
canonical public HTTPS origin configured for Tailscale Serve, and the
display name. The machine ID survives renames and restarts. Pass the
host's Unix time in seconds to each call.

Only the local person-only path may call `pair`, `devices` or `revoke`
directly. Use a nonempty set of v1 scopes. A grant
expires after five minutes. Exchange issues the nonempty intersection of
offered and requested v1 scopes. A clock correction back past issue
invalidates an outstanding grant or ticket.

For network requests call `handle` with the TCP peer, verified external
scheme and authority, exact method and unmodified request target. Accept
traffic only from the configured Serve path on 127.0.0.1. The adapter must
reject ambiguous headers and derive the scheme from trusted proxy metadata.
A client-supplied forwarding header alone cannot establish HTTPS. Never log
the request target, credentials, proofs or body. Dispatch only the returned
operation. The engine rejects queries, unknown routes, bearer tokens and
operations outside the session's scopes.

A DPoP proof signs the HTTPS URI and method with ES256. The host checks
the P-256 JWK thumbprint, accepts at most 60 seconds of clock skew in
either direction and remembers the key and proof ID through the last
valid second. The latest expiry among removed records prevents a clock
correction from reviving a proof after cleanup. After exchange, `ath`
must match the presented credential. A valid session proof is spent even
when the body is malformed or the scope is missing. Neither failure renews
the session or uses a ticket. Renewing returns the same session
and moves the 30-day inactivity deadline.

Mint a ticket over authenticated HTTP. Upgrade within 30 seconds using
the ticket and a fresh proof in the handshake headers. Each socket calls
`subscribe` for a subscribe or resume frame. Run `expire` on the service
timer even when no requests arrive. Listen for `Connection::closed` while
serving the stream and close immediately on revocation or inactivity.

## Private state

One writer locks the 0700 directory. It atomically replaces a 0600 file
with the machine ID, grant hashes, device metadata, key thumbprints,
session token hashes and replay hashes. A failed write publishes no new
credential or authorized operation. A restart drops outstanding tickets
and connections. The host never needs the client's private key.

Local revocation reports whether the device existed. A failed save still
cuts off access in memory. The service must report the storage error and
keep running the expiry timer to retry the write. Until that write succeeds,
a restart can restore the last saved session.

## Tests against a running Lever

Most tests here use a scripted Lever. The ignored tests named `real_lever`
start a built `crowbar-lever` with the stub harness, pair a phone, and
open a second person connection in the desktop's place. Each has its own
temporary home, state and sockets. They fail when `CROWBAR_LEVER` or
`CROWBAR_STUB_HARNESS` is not set. From the repository root, with GPUI
prepared, build both programs and run the tests with

```sh
python3 base/capacity.py run -- cargo build --locked --all-features --profile test -p crowbar-lever --bin crowbar-lever --example crowbar-stub-harness --example crowbar-stub-claude && CROWBAR_LEVER=$PWD/target/debug/crowbar-lever CROWBAR_STUB_HARNESS=$PWD/target/debug/examples/crowbar-stub-harness python3 base/capacity.py run -- cargo test --locked -p crowbar-remote --lib real_lever -- --ignored
```

CI runs them when Lever, this service or the protocol they share changes.
To add one, put a file under [`src/tests/real/`](src/tests/real/threads.rs)
and name it with a `mod` line in `real.rs`.
`RealLever::start` in [`real.rs`](src/tests/real.rs) takes the
[stub harness's script](../examples/crowbar-stub-harness/script.rs).
