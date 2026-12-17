# Asking in Side while the parent works

The [Side checks](lever-project-issues.md#4-related-threads) ran on
`1ac8da2f9` over `6e6090a4f` on main. The service tests used a local
scripted Codex app server. The drawer tests used GPUI test windows.

## Sending and stopping

All eight [service cases](../../lever/tests/suite/codex/side.rs) passed.
For a completed plain-text turn, the scripted fork had its own session
and a matching copy of the parent turn. Its only new input was the
question. Restarting Lever recovered the same receipt, Side and origin.
The follow-up kept the same access. No assignment or automatic answer
appeared in the parent.

During a live turn, the separate session received earlier text and the
partial answer. It kept the parent’s folder, harness, Model and effort.
The same path worked in a project. A stale project stopped the send.
Unverified source history and an unsupported fork led to a bounded
handoff. An attached fork, a goal, unexpected tools, write access and
other mismatches each left the scripted prompt log empty. A stricter
parent policy prevented a child session from opening.

Stopping one Side left its parent and sibling running. Stopping the
parent stopped the attached sibling and left a promoted Side working.
Stopping an idle parent while the child checked its tools withheld the
question. Restarting Lever preserved the stopped records.

The three [store cases](../../lever/src/store/tests/sides.rs) checked
migration from version 30, search visibility and the handoff. The
parent’s Agent could neither list nor read the attached Side. Promotion
made it discoverable within the project. A 34-turn fixture excluded the
oldest two turns and a later edit, and omitted private context. A long
Unicode reply and follow-ups fit in 64 KiB.

## Working in the drawer

The seven [controller cases](../../apps/shell/src/agent/controller_tests/side.rs)
and four [drawer cases](../../apps/shell/src/drawer/render/tests/side.rs)
passed. **Side**, `/side` and `/btw` opened a draft. Selecting text and
choosing **Ask in Side** or **Add to conversation** staged a quote
without sending. Back kept the original text, focus and reading position.
The parent retained its Share and protected allowance. Neither appeared
in Side. After a disconnect, an empty Side and a quoted Side both kept
their destination even when Lever offered to resume the parent.

At 360 and 759 pixels the drawer offered Back. At 760 and 1,023 pixels
the parent appeared beside Side with its own Stop. At 1,024 and 1,400
pixels the list appeared too. Parent details and search reached both
attached threads. The accessibility tree distinguished required access
from verified access and reported when the switcher was open.

## Limits

The [desktop scenario](../../lab/void/README.md#review-side) has five
host tests. All passed. No guest, desktop captures, timing measurements
or live harnesses were part of this run. The scripted responses check
the protocol and what the adapter sent. They cannot establish the
behavior of an installed harness.

The Lever library test
`departing::tests::what_a_harness_writes_as_it_ends_is_read_and_thrown_away`
reported `Terminated` where it expected `Closed`. The same isolated
test failed the same way on the unmodified base.
