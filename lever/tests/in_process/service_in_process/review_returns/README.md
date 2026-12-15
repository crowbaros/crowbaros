# When the answers return

A review belongs to the turn that asked for it. Making a child independent
changes which work the parent's Stop can reach. The assignment still
points to the same turn.

```mermaid
stateDiagram-v2
    state "Working on the assignments" as collecting
    state "Waiting for your thread" as ready
    state "Saved for you to read" as held
    state "No automatic reply" as suppressed
    state "One reply started" as delivered
    [*] --> collecting
    collecting --> ready: Last assignment ends
    ready --> ready: Your turn or queued message goes first
    ready --> delivered: Same parent available
    collecting --> held: Restart
    ready --> held: Restart or changed destination
    collecting --> suppressed: Stop
    ready --> suppressed: Stop
    held --> suppressed: Stop
    delivered --> delivered: Restart keeps the original turn
```

## Run the checks

From the repository root, exercise the [service](sequences.rs) with a
scripted harness and real SQLite, and check [ownership](../../../../src/store/tests/promotion.rs)
across every subset of a five-child tree.

```sh
cargo test --locked --all-features -p crowbar-lever --test in_process review_returns::sequences
cargo test --locked --all-features -p crowbar-lever --lib store::tests::promotion
```

The service visits shorter event sequences first. For example, `[] then
RestartThenStop` means restart before either answer or the parent's next
turn ends, then stop the original turn. In the ownership test, the lowest
bit of the failure mask is the first edge in `EDGES`. Set bits mark
independent children.

## Explore other orders

[Returns.tla](Returns.tla) models one group with two assigned turns, a
busy parent, an optional queued correction, a possible destination change,
and repeated Stop and restart. It includes manual records that never
start a reply. Claiming the reply and saving its turn form one step, as
in [the SQLite transaction](../../../../src/store/threads/reviews.rs).
A restart can occur on either side of it.

To explore the model locally, point `TLA2TOOLS` at the
[TLA+ tools jar](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4)
and run with Java 17 from this directory.

```sh
java -cp "$TLA2TOOLS" tlc2.TLC -workers 1 -metadir "$(mktemp -d)" -config Returns.cfg Returns.tla
```

The model checks safety under these bounds. It abstracts the provider,
the contents of messages, storage errors and scheduling delays. A clean
run establishes no deadline for an answer. Replay a counterexample
against the Rust code before treating it as a product defect.
