# Project history across folder changes and tool updates

On 2026-12-16 UTC I repeated the [project history walkthrough](lever-project-history-2026-12-16.md)
at `7aac7866eb7519e5a5a9a923a44138d2c297c2f4` on main
`e8504215c4968007ecd96d76ee16efcfe19f5edd`. The first guest stayed at
the lock screen after the scripted unlock failed. I started a fresh build
with `lab/void/desktop_check.py --only project-history`. The installed
programs matched the build and all 29 checks in `results.json` passed.

## A selected passage

I inspected four captures in order in the default Dark drawer.
The first showed the person's five threads, including two with no
project. In the second, **Chapter notes** showed a code block between
two sentences. I copied the block and pasted it into the CrowbarOS
question. Only **A blue heron** appeared at the caret in the third
capture. In the fourth, the sent line and the scripted reply fit the
drawer. The reply included **This thread is unavailable**.

OpenCode used a local scripted Model. Its requests contained the
selected line and neither surrounding sentence. A link to the source
did not grant access. The saved route in the same project was readable,
then unavailable when a second root made its ownership ambiguous.
Choosing the same project restored the read. Archive and deletion
each blocked the old reference. The deleted thread was absent from
the Agent's titles and total.

## Repeated checks

- [Service tests](../../lever/tests/in_process/service_in_process/history.rs)
  checked missing, archived and aliased thread folders, overlapping
  roots, explicit choices and a new working folder saved during
  creation. An Agent could create a similarly named sibling. It could
  not recreate a missing working folder or claim its parent. If a new
  working path appeared before registration, Lever left the thread
  in place. The person could open the created folder.
- Live and replayed ACP updates kept recognized history and assignment
  tool details out of general reads and handoffs when the display title
  changed. For older stored results whose original title was lost, the
  check cannot recover the tool name reliably.
- The five Rust packages passed 3,115 tests, including the isolated
  shutdown check. Three desktop peer tests were ignored. Both Clippy
  modes, formatting, guardrails, 158 xtask tests, 221 lab tests,
  90 workflow tests and Python and shell lint passed.

The check covers what Lever returns under the shared account. It does
not establish filesystem isolation. I used one display at default
text size and did not run live inference or measure timing. Search
and Side still need the same membership checks when they ship.
