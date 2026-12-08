# The limits on the text of a node in a window's tree

Fulcrum holds each window's accessibility tree, and Lever's bridge sends it
the nodes
([ADR 0047](../../../../docs/adr/0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md)).
Fulcrum takes no node whose name or value is longer than its limit, so Lever
cuts each to the same limit before it sends.

[`limits.json`](limits.json) is those two limits, written once. Each key is
the text of a node and each value is the most bytes of it. Fulcrum's tests
hold its constants to this file, and Lever's tests hold the lengths it cuts to
to the same file, so a limit changed on one side alone fails a test.
