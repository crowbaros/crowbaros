# The next message after a network change

On December 29, 2026, Claude Code 2.1.358 and Codex CLI 0.180.0 each
waited at least 150 seconds for an answer over an idle TCP connection
that had lost its address or route. With Lever checking the connection
before sending, both answered in about the time of a normal start.
These are times to a [scripted Model](../../lab/void/network_timing.py).

## Method

The same script drove Lever before the fix at `5c058ac3f7` and after
it at `6076c3f15a`. Both were debug builds with all features. Each
trial used the real program, a new Lever with its process-group fallback,
an empty home and a throwaway project. Two virtual links joined private
Linux network namespaces. There was no outside route, account,
inference service or graphical desktop.

After Lever discovered the Models, the check sent “First question.” on
its person socket. **Start** runs from that send through `done`, including
the new thread's harness launch. After two idle seconds the check
changed the network and timed “Second question.” through `done` on the
same thread. The Model counted each question by matching the last user
message in a request. The check read both turns back from Lever. On a
new connection it also required the Model to see the first answer in
the history.

- **Idle** left the network alone.
- **Survives** moved the default route to the other link. A rule kept
  packets from the old address on the first link.
- **Address** moved the default route and removed the old address.
- **Route** moved the default route and discarded packets from the old
  address with a blackhole rule.

A fresh HTTP request checked which link worked before the second send.
The server checked whether the first TCP connection was still established.
Claude Code kept its HTTP connection and Codex kept its WebSocket. With
WebSockets disabled, Codex closed the first HTTP connection itself.

## Times

Each row gives medians in milliseconds. The last four columns each cover
three trials. Start covers the first sends for that program and network
without a command or scheduled job. A dash means all three trials reached
the 20-second limit without an answer.

| Program | Network | Lever | Start | Idle | Survives | Address | Route |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Claude Code | IPv4 | Before | 115 | 17 | 23 | — | — |
| Claude Code | IPv4 | After | 115 | 24 | 18 | 116 | 130 |
| Claude Code | IPv6 | Before | 114 | 18 | 22 | — | — |
| Claude Code | IPv6 | After | 133 | 23 | 16 | 122 | 112 |
| Codex WebSocket | IPv4 | Before | 185 | 37 | 39 | — | — |
| Codex WebSocket | IPv4 | After | 180 | 42 | 42 | 208 | 213 |
| Codex WebSocket | IPv6 | Before | 178 | 37 | 41 | — | — |
| Codex WebSocket | IPv6 | After | 183 | 31 | 41 | 211 | 214 |
| Codex HTTP | IPv4 | Before | 106 | 45 | 41 | 39 | 40 |
| Codex HTTP | IPv4 | After | 104 | 36 | 40 | 47 | 40 |
| Codex HTTP | IPv6 | Before | 100 | 36 | 39 | 44 | 38 |
| Codex HTTP | IPv6 | After | 112 | 37 | 36 | 44 | 41 |

Before the fix, all 24 trials that broke a persistent connection timed
out. After the fix, Lever started one replacement harness in each of
those trials. Claude Code answered in 106–138 ms against starts of
100–149 ms. Codex over WebSocket answered in 193–220 ms against starts
of 167–206 ms. None of the other 84 trials restarted a harness. All 108
trials after the fix delivered each question once, in order, and saved
both answers on the same thread.

In a further IPv4 run after 30 idle seconds, both programs still held
the original connection. After address and route loss respectively,
Claude Code answered in 119 and 121 ms. Codex over WebSocket answered
in 204 and 210 ms. Codex over HTTP opened new connections itself and
answered in 55 and 54 ms. Each question reached the Model once.

In a separate IPv4 run before the fix, each program with a persistent
connection reached a 150-second limit for both address and route loss.
The Model never got the second question in those four trials.

In the 20-second trials, removing the IPv6 address still let the second
question reach the Model in two of three Claude Code trials and all
three Codex WebSocket trials. None of those answers got back.
Resending on a timeout could have delivered the same question twice.

## When Lever kept the harness

With both routes available, the persistent clients kept the original
connection on every change of default route. In six more trials only
the spare Codex WebSocket lost its route. The first WebSocket carried
the answer in 30–50 ms.

For a complete outage, the check took away even the replacement route.
For work still running, it blocked just the old route. In both cases
the check restored the old route 750 ms after Lever accepted the send.
Both programs waited for the same connection. The answers took
1.49–1.55 seconds including the outage.

The work trials left a background command sleeping in each program
and, separately, a job pending in Claude Code through `ScheduleWakeup`.
All 12 commands had the same live process and act after the answer.
All six jobs kept the same session wait. The check ended before the
jobs were due.

## Limits

The [slot checks](../../lever/src/service/slots.rs) cover pending and
running work. The [connection checks](../../lever/src/service/slots/processes/connection.rs)
also cover an unknown route, a surviving path, a new socket and a reused
descriptor. Lever leaves the harness running when it cannot identify a
single peer or verify a changed source and the loss of all old paths.
The check is limited to the harness process's own TCP sockets. It skips
more than eight established non-loopback connections or more than 256
file descriptors. These trials do not cover a real VPN, sleep, Wi-Fi,
a failure invisible to the kernel's routes or time spent on inference.

## To repeat

Build Lever at each revision and keep both executables.

```sh
python3 base/capacity.py run -- cargo build --locked --all-features -p crowbar-lever --bin crowbar-lever
```

Use the [private network check](../../lab/void/README.md#time-a-message-after-a-network-change)
with the same native Claude Code and Codex executables. Set `LEVER` to
each build in turn. Use the script from the revision with the check
for both. The older build should fail 12 trials in each command.

```sh
lab/void/network_timing.py --lever "$LEVER" --claude "$CROWBAR_CLAUDE" --codex "$CROWBAR_CODEX" --runs 3 --limit 20
lab/void/network_timing.py --lever "$LEVER" --claude "$CROWBAR_CLAUDE" --codex "$CROWBAR_CODEX" --runs 3 --limit 20 --ipv6
```

For the longer IPv4 checks replace `--runs 3 --limit 20` in the first
command with `--case address --case route`. Add `--limit 150` on the
older build or `--idle 30` on the newer one.
