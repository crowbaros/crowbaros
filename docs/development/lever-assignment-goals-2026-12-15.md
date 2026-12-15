# Assignment goals through a move and restart

On December 15, 2026 UTC, the [L47 checks](lever-issues.md#l47-keep-the-goal-through-a-handoff-or-restart)
ran with temporary stores, the terminal client and scripted harnesses.
They checked what Lever sent, saved and withheld. No live Model or
graphical guest ran. How a Model judges a result remains unmeasured.

## What each thread received

The [socket checks](../../lever/tests/suite/codex/groups/handoff.rs)
gave a research child a brief, a completion condition, a stopping point
and selected text. The child received those words once in a read-only
session. The parent’s question stayed out. When the person changed
harness and corrected the work, the verified destination saw the
original question, both conditions and the correction last. The child’s
private brief and selected text stayed out of the handoff.

In a group of three reviews, the third child finished while the first
worked and the second waited for a decision. Only the third entry carried
its completion condition. The group stayed open. The person answered
in the second child and stopped the first. One ordered report returned
the same condition with the third answer.

## Access and recovery

- A claim of permission in the brief still required the person’s
  confirmation. Approval kept the assignment read-only. Stop withdrew
  a pending confirmation. A late answer launched no child. A loss of
  access withheld the handoff and blocked a separate result lookup.
- Restart during the research task left it interrupted and held the
  report. An identical retry returned the original receipt. Changing
  either condition with the same key failed. A verified `task_result`
  read returned the saved conditions without repeating the child turn.
- On [reuse](../../lever/tests/suite/codex/research.rs), the first task
  kept its plain brief and the second kept its own condition. Deleting
  the child removed the condition from subsequent result reads. An
  [older store fixture](../../lever/src/store/tests.rs) reopened without
  conditions and kept the original request hash.
- The [decoder](../../lever/src/service/decode.rs) accepted a 64 KiB
  plain brief and a 64 KiB formatted message. An extra character failed.
  Each condition allowed 4 KiB measured in UTF-8. A bridge confirmation
  accepted 16 KiB of arguments and refused one byte more.

## Repeat the checks

All 1,358 Lever tests, 49 terminal client tests and 110 protocol tests
passed. Formatting, strict Clippy and the 157 `xtask` checks passed.

```sh
export RUST_TEST_THREADS=5
cargo build --locked --all-features -p crowbar-lever --examples
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -p crowbar-protocol -p crowbar-agent -p crowbar-lever -- -D warnings
cargo test --locked --all-features -p crowbar-protocol -p crowbar-agent -p crowbar-lever
cargo test --locked -p xtask
```
