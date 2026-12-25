# When the answers return

A task belongs to the turn that asked for it. Making a child independent
changes which work the parent's Stop can reach. The assignment still
points to the same turn.

```mermaid
stateDiagram-v2
    state "Working on the assignments" as collecting
    state "Waiting for your thread" as ready
    state "Saved for you to read" as held
    state "No automatic reply" as suppressed
    state "One reply started" as delivered
    state "Nothing left to report" as closed
    [*] --> collecting
    collecting --> ready: Last assignment ends
    ready --> ready: Your turn or queued message goes first
    ready --> delivered: Same parent available
    ready --> closed: Every answer read
    collecting --> collecting: One result reported, others still running
    collecting --> held: Restart or lost harness
    ready --> held: Restart or changed destination
    held --> held: Resume some interrupted assignments
    held --> collecting: Resume the last interrupted assignments
    held --> ready: Return results when all work has ended
    held --> held: One result reported, an interrupted one waits for you
    held --> closed: Every answer read
    collecting --> suppressed: Stop
    ready --> suppressed: Stop
    held --> suppressed: Stop
    delivered --> delivered: Restart keeps the original turn
```

The diagram shows a group. A group that reports each result also starts a
reply for the results that ended while others still run, and each task keeps
the turn that got its result. [The notice checks](notices.rs) replay every
order of up to five endings, harness answers, readings and turn ends for two
tasks. In each one a result reaches the parent exactly once, by reading or by
a report, and never again as a notice.

[The branch checks](../thread_actions/work/orders.rs) do the same for a
delegate that gave work to two others, with questions from the person in
between. Each result counts once, and the delegate's own task ends with the
answer that follows the last one.

## Run the checks

From the repository root, exercise the [service](sequences.rs) with a
scripted harness and real SQLite, and check [ownership](../../../../src/store/tests/promotion.rs)
across every subset of a five-child tree.

```sh
cargo test --locked --all-features -p crowbar-lever --test in_process review_returns::sequences
cargo test --locked --all-features -p crowbar-lever --lib store::tests::promotion
cargo build --locked --all-features -p crowbar-lever --examples
cargo test --locked --all-features -p crowbar-lever --test suite codex::groups::recovery
```

The service visits shorter event sequences first. For example, `[] then
RestartThenStop` means restart before either answer or the parent's next
turn ends, then stop the original turn. In the ownership test, the lowest
bit of the failure mask is the first edge in `EDGES`. Set bits mark
independent children.

## Explore other orders

[Returns.tla](Returns.tla) models one group that reports together, with two
assigned turns, a busy parent that reads nothing, an optional queued correction, a possible destination change,
and repeated Stop and restart. It includes manual records that never
start a reply. Claiming the reply and saving its turn form one step, as
in [the SQLite transaction](../../../../src/store/threads/delegates.rs).
A task that waits to start is one more unfinished member of the group here,
so the model needs no state for it.
A restart can occur on either side of it. This model covers automatic
transitions. The [scripted checks](../../../suite/codex/groups/recovery.rs)
exercise the person's explicit recovery decisions against Lever itself.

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
