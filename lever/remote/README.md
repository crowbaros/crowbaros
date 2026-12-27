# Remote authentication

`crowbar-remote` is the host side of the [v1 wire contract](../../libs/crowbar-protocol/fixtures/remote/v1/README.md).
This library opens no listener. The [bridge](../../docs/development/remote-access.md)
owns HTTP, WebSocket and the local person-only control socket.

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
