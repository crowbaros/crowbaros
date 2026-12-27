# Remote access to Lever

`crowbar-remote` serves the [v1 wire contract](../../libs/crowbar-protocol/fixtures/remote/v1/README.md)
on IPv4 loopback. Base installs [the runit service](../../base/desktop/remote-run)
under `/etc/sv/crowbar-remote` and leaves it disabled. It runs as the person
in the launcher's app environment, independently of the drawer and screen lock.

## Host settings

The service requires `~/.config/crowbaros/remote.json`. For example, a Serve
route from `https://desktop.example.org` to `http://127.0.0.1:8371` takes
these settings.

```json
{"origin":"https://desktop.example.org","port":8371,"name":"Desktop"}
```

Set `origin` to the actual external HTTPS origin, including any non-default
HTTPS port. The required `port` is the local TCP port. The bind address is
fixed. The name defaults to the hostname. The service keeps credentials
and machine identity in `~/.local/state/crowbaros/remote`.
[Stage 3](../../docs/development/remote-access-issues.md#3-cli-and-tailscale)
covers configuring Tailscale Serve and issuing grants through the local
person-only command. The network API has no way to enable the service or
mint a pairing grant.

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
recent turns for watched threads. Fetch history with `turns`. Group threads
by their project IDs and use the [wire ordering rules](../../libs/crowbar-protocol/fixtures/remote/v1/README.md#lever).

One worker owns the persistent person connection, checks the peer UID,
watches project and thread lists, and follows active turns. Up to two model
lookups can use separate checked connections so a slow harness leaves
Stop available. A lookup divides its time among the remaining harnesses.
If one times out, the reply includes the models and efforts that arrived.

The worker groups thought, command output and subagent text fragments
for up to 250 ms. A turn ending triggers an immediate refresh. A write
times out after ten seconds without progress.

The worker refreshes pending prompts and desktop waits at least once a
second while idle and rechecks the prompt before forwarding an answer.
Only harness prompts and third-party secret requests have answer IDs.
Show a desktop wait as **Waiting on desktop**.
The bridge never accepts a file path. A read must match an image in the
named thread and turn. Sent attachments are PNGs up to 2 MiB. Generated
and viewed images use Lever's stored PNG previews.

If Lever goes away, the host discards outstanding work, returns HTTP 503
for unavailable operations and rebuilds its view on a new connection.
Existing streams receive a resync in a new epoch. A lost reply can mean
that Lever already acted. Check the new view before deciding whether to
send the request again.

## Calling the engine

Open one `Auth` with an absolute path in the person's private state, the
canonical public HTTPS origin configured for Tailscale Serve, and the
display name. The machine ID survives renames and restarts. Pass the
host's Unix time in seconds to each call.

Only the local person-only path may call `pair`, `devices` or `revoke`
directly. Pair with `Scopes::PAIRING` or `Scopes::READ_ONLY`. A grant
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
