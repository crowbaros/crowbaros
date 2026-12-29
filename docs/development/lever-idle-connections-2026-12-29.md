# Which idle connections need a new harness?

On December 29, 2026, we repeated the [network change check](lever-network-changes-2026-12-29.md)
with more than one peer, split routes and another assignment to the same
child. The [lab](../../lab/void/README.md#time-a-message-after-a-network-change)
used Claude Code 2.1.358 and Codex CLI 0.180.0 against a scripted Model.
Each trial used a fresh home and private network namespaces for the
client and Model, with no outside route, account or inference. Unless
stated otherwise, the clients were idle for two seconds.

## Before the change

At `d4fed4fa8d`, five of 16 new IPv4 trials and nine of 16 IPv6 trials
failed. Twelve sends reached the five-second limit.

- Both clients stalled on the second assignment when the child's route
  disappeared. Both reused the connection when the route survived.
- Codex stalled when both peers lost their routes and when the extra
  peer had closed before the change. It kept the harness when a peer
  survived. In two trials an unconnected socket inherited at launch
  connected to the second peer over the new link while the thread was
  idle. Its descriptor and inode stayed the same. Lever replaced the
  harness despite the healthy connection.
- After the check removed the IPv6 address, Linux could still route
  packets from it to the Model. A lookup of the old address either
  found no route or preferred a different source than the route to the
  Model. Both clients stalled in both cases. The Model received the
  second question in both Codex WebSocket trials. A retry could have
  delivered it twice.

## After the change

At `870ba44cfc`, all 204 trials passed across three runs of the 68
cases. The Model received each question once, in order. Lever started
one replacement harness in 72 trials. The clients reused a surviving
connection in 96. In the other 36, Codex over HTTP opened a fresh
connection itself.

Each number below is the median time in milliseconds to the answer in
six trials. A child's time runs from assignment through its saved
answer. The split row combines both IPv6 split routes. The others
combine IPv4 and IPv6.

| Second message | Claude Code | Codex WebSocket |
| --- | ---: | ---: |
| Same child, lost route | 188 | 277 |
| Same child, surviving route | 62 | 69 |
| Removed IPv6 address, split routes | 188 | 256 |
| Policy hid the old address | 33 | 49 |

With two lost peers or the second peer closed, Codex answered in
218–276 ms. When the second connection survived or joined while idle,
Codex waited for the original route to return. Those answers took
1.52–1.57 seconds including the 750 ms outage.

All 68 cases passed again at `bc4f884cc7` after a test fixture moved.
After 30 idle seconds on IPv4, the second assignment after route loss
took 163 ms with Claude Code and 237 ms with Codex. Codex answered in
242 ms after both peers lost their routes. All three trials started one
replacement and delivered each question once.

## Limits

Lever [checks](../../lever/src/service/slots/processes/connection.rs)
the same process, descriptors, sockets, addresses and ports again when
a route appears lost. It leaves the harness running if it finds more
than 256 descriptors or more than eight established remote connections.
It limits each TCP table to 256 KiB and checks a shared 15 ms deadline
between rows. When Linux still has a route from the old IPv6 address,
Lever also needs the address list (up to 16 KiB) to show that the old
address is gone and the new one is assigned.

The policy control hid the old address from local route queries while
leaving it assigned. Packets from the Model still got through. In the
IPv4 control a rule kept the original source on the first link. A VPN
or split route that silently drops packets beyond the machine can still
leave a connection looking usable to Linux.

A separate [service test](../../lever/tests/in_process/service_in_process/compaction.rs)
armed idle compaction with a scripted command list and usage report.
On a simulated lost connection the service emitted two events before
the guard. With it, the service sent no prompt and recorded neither a
turn nor an attempt. With a healthy connection the real Claude Code
fixture reported 820,000 tokens used and listed `/compact`, but idle
compaction did not start in 35 seconds. The service test covers the
decision to skip compaction once it is due.

## Repeat the checks

Use the [same build steps](lever-network-changes-2026-12-29.md#to-repeat)
for the revisions above. Use the newer script with each executable.
Run the first command for the new cases and the second for all cases.
Repeat each with `--ipv6`. For the last pass omit `--runs 3`. For the
longer IPv4 run replace `--runs 3` in the second command with
`--case child-route --case peers --idle 30`.

```sh
lab/void/network_timing.py --lever "$LEVER" --claude "$CROWBAR_CLAUDE" --codex "$CROWBAR_CODEX" \
    --case split --case split-source --case child-route --case child-survives \
    --case peers --case joined --case closed --case mixed --case policy --limit 5
lab/void/network_timing.py --lever "$LEVER" --claude "$CROWBAR_CLAUDE" --codex "$CROWBAR_CODEX" \
    --runs 3 --limit 5
```
