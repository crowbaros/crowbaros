# Ask first with a blanket OpenCode rule

On December 15, 2026 UTC, the [permission checks](lever-action-permissions-2026-12-15.md)
ran with OpenCode 2.4.5 and a scripted provider on isolated loopback.
The [fixture](../../lever/tests/suite/os_actions/large_catalog.py) varied
the number of sensor reads. Each run used a fresh store and project.

A blanket `crowbar_*` rule gave `allow` either directly or through an
environment variable. The provider requested a package search and a
change to the desktop appearance. The fixture rejected the change at
the ask.

| Actions | Source of the rule | Intact input schemas | Asks to change appearance |
| --- | --- | --- | --- |
| 5 | Literal | 5 | 1 |
| 5 | Variable | 5 | 1 |
| 2,048 | Literal | 2,048 | 1 |
| 2,048 | Variable | 2,048 | 1 |

In all four runs the search finished without an ask. The record showed
the search as `done` and the declined change as `failed`. The turn
stopped. No request reached the fake root helper. No live Model chose
a tool, and no desktop setting changed.

The [configuration tests](../../lever/src/opencode/tests.rs) reproduced
a variable that gave a non-root change `allow` where the literal gave
`ask`. They compare the complete rules for both the primary agent and
General. They also check the 128 KiB limit on the inline settings during
launch and discovery. A [launch test](../../lever/src/harness_process.rs)
used 70 entries of 98,000 bytes each. Linux refused the combined
environment. The error named what to shorten and omitted the values.
