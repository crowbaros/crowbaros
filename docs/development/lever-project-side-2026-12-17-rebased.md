# Asking in Side after review fixes

The [Side checks](lever-project-issues.md#4-related-threads) ran again on
`8d9007994` over `a76cbea9f` on main. This revision titles a Side from
its question, names a read-only session in refusals, shows an unsent
Side's own settings in search and keeps the parent's harness when a new
thread uses another. The [earlier record](lever-project-side-2026-12-17.md)
describes `1ac8da2f9`.

## Inputs

Both desktop runs used a fresh image built from the tested revision and
booted in the disposable guest. `lab/void/desktop_check.py --only side`
drove the shell and Lever against the
[scripted Codex app server](../../lever/tests/suite/codex_stub.py).
`lab/void/desktop_check.py --only drawer` drove the ordinary drawer on
the local scripted Model. Neither run used a sign-in, a live Model or
network access. Both ran in the dark theme at the scenario's own sizes.

## Side frames

The Side run reported 25 passed and 0 failed.

| Frame | What it showed |
| --- | --- |
| 01 quote | After `/side`, `/btw Why`, clearing and Back, the Side draft held only the selected passage. It read **Read-only required** with the parent's folder. No empty thread remained. |
| 02 native | The sent Side was titled **Which day**, the question typed after the quote, with **Read-only** and a native copy through parent turn 1. The quoted link appeared in the message as its Markdown text. |
| 03 parent | The parent kept **Keep these notes** and the added quote, unsent, with **1 Side thread**. |
| 04 back | The narrow drawer showed Back, **Switch Side (1)**, Stop and a handoff of recent parent text through turn 2. |
| 05 beside | At two columns the parent and Side each had a column. The parent offered Stop all and **Continue draft in parent**. The Side had its own Stop. |
| 06 three columns | The list joined them and showed the parent working with its own Stop. |
| 07 confirm | **Make independent** explained what keeps working and that the thread stays read-only, with Cancel beside it. |
| 08 restored | After a restart the parent showed both attached questions under **Hide Side threads**. The parent draft and quote were intact. The promoted thread appeared in the list. |
| 09 search | Searching `wait` found two threads with that title, including the promoted thread. Both attached questions stayed under the parent. |
| 10 refused | A start against a writable session failed visibly with “Codex did not confirm the requested read-only session.” The script confirmed that the adapter received neither the question nor its handoff. |

## Drawer frames

The drawer run reported 100 passed and 0 failed. Its 42 frames showed
the setup prompt, adding, creating and cloning projects with their
cancelled, occupied and failed states, and a restored project. They also
covered a draft kept through a terminal switch, a Markdown answer, the
grouped list, a reopened thread and a closed drawer. The checkout and
project frames, an unavailable Model and a missing folder followed.
Work in two projects, expanded details with harness, Model, effort and
folder, and a thread outside projects came next. The request frames ran
from the waiting count to a chosen, selected, withdrawn and returned
request. The run ended with the stopped list and the drawer put away
with focus back in the terminal. No frame showed a clipped control or
focus in the wrong place.

## Tests

The [service cases](../../lever/tests/suite/codex/side.rs) now include a
Side titled from its typed question, from quoted words with link labels
in place of their Markdown, and from a code block. Another case checks
the read-only refusal text. The
[controller cases](../../apps/shell/src/agent/controller_tests/side.rs)
check that Side keeps its parent's harness over a different default and
over an explicit new-thread pick. They also check that an unsent Side
from `/side` or **Ask in Side** in a project shows the parent's harness,
Model, effort, folder and project in search. Each new case failed
without its change.

The crate tests passed: 126 for the protocol, 1,799 for Lever, 1,415
for the shell with three ignored, and 61 for the command-line client.
Formatting, both Clippy modes, the `xtask` checks and 159 `xtask` tests
passed. The 271 lab unit tests passed.

## Limits

Neither desktop run searched for an unsent Side draft, so its row and
details were checked only in controller tests. The light theme, the
separate window, larger text, timing, a screen reader, live inference
and physical hardware were not part of this run. The scripted responses
check the protocol and what the adapter sent. They cannot establish the
behavior of an installed harness.
