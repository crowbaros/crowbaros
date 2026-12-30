# Following and controlling one subagent

The checks for [#1784](https://github.com/crowbaros/crowbaros/issues/1784)
used synthetic threads on December 30, 2026 UTC. The branch started
at `06ff11fb402c31e0b3658791b329f2fc2ae58ef3` on `main`. The final shell
checks included `main` at `ee2cf5d4a8c9cabb767922a2bd55c21f828f5d5c`.
See the [versioned harness checks](lever-subagent-controls-2026-12-30.md) and
the separate [live workflow check](lever-workflow-live-2026-12-30.md).

## Permission requests and resuming a workflow

Claude Code 2.1.358 ran a two-reader Survey with a scripted Model.
Each run used a disposable home and a network with only loopback.
The two files were synthetic. No account or hosted Model was involved.

A Read request arrived before the first progress report. Holding both
permission responses for 2.5 seconds still let progress through. The
requests’ `agent_id` values matched the readers’ `agentId` values.

An explicit resume used a new task ID and the same journal. Which
readers returned depended on where the workflow stopped.

| Before resume | After resume |
| --- | --- |
| Interrupted the whole workflow while both readers waited for permission | Both reader IDs returned. The new Read requests arrived before the first resumed progress report. |
| Stopped one reader and let the other finish | The completed reader returned a cached result. The replacement for the skipped reader had a new ID. |
| Let both finish | Both results came from the cache. |

## Regression checks

The tests exercised these failures before the fixes.

- A two-reader workflow could appear as one row named after its last
  reader. Import could lose both readers. The checks compare the two
  readers’ titles, messages, Read acts, states and parent links while
  the workflow runs, after restarting Lever and on import.
- A journal result could hide a reader’s last Read result, and a partial
  line could hold its sibling open. The tests finish one split line,
  leave another incomplete and exit the harness at completion. They
  check the final text, actions and state after restarting Lever.
- Two launches could follow the same journal. Import could lose a
  whole thread when a reader’s tool IDs exhausted the shared budget.
  The import checks keep the parent and the smaller readers and give
  a shared journal to its last explicit resume.
- A permission request could appear under the parent. The checks send
  requests before and after progress, cancel one and reuse reader IDs.
  Stopping red withdraws red’s request and leaves blue’s open.
- A helper waking after its parent started a new turn could follow
  the later turn’s Stop. The check stops each turn separately and
  checks the owner and the cancellation.
- A stopping helper could still use tools. A refused Stop could prevent
  later commands. The tests check both paths and the end of the
  harness. A waking ACP helper must have a fresh target for Stop.
- A parent finishing could lose a Codex message confirmation. The
  scripted server checks the child and expected turn, delays its reply,
  and verifies the message and its author after restart. A refusal
  withdraws the unsupported control.
- The terminal could split words and thread links, print control
  characters from request headings, or put an act after the text it
  preceded. The checks open saved work and continue the same answer
  across a split code fence, a partial link and a new message.
- A reader could appear below an unrelated workflow. The ordering
  check varies the available row positions. The keyboard check verifies
  that Escape after Stop returns to the thread with the sibling working.

## Keyboard and layout

The scripted command was `lab/void/project_gallery.py --subagent-controls`.
Each run built the shell and used fixed records and replies, with no
harness. Both themes covered a 360-pixel drawer at default and large
text and a 1,024-pixel window at large text. The first pass at
`9d7efae1b0184f81e8c084bfc5c2302549bf58ff` showed an unrelated warning
about a missing Codex instance in the wide fixture.

At `74cc8a80e510144bb2d27fb697c622331ca624e0`, the corrected fixture
produced 66 captures, 11 per layout and theme. All were inspected
in order. The wide message scene opened without the warning.

- Shift+Tab twice focused the first volume under **Review both indexes**.
  Enter opened its prompt, Read and answer. The pane explained why
  Claude Code did not offer a message box.
- Shift+Tab once in the drawer or three times in the window reached
  the reader’s **Stop**. Enter changed its state to **Stopped** and
  removed the control. Escape returned to the thread. The workflow,
  second reader and thread kept working.
- In the Codex scene, Shift+Tab twice in the drawer or four times
  in the window focused **Message this subagent**. Typing “Check the
  maps too.” enabled **Send**. Enter cleared the box, kept focus there
  and showed the message under **You**. The parent’s box stayed empty.
- The OpenCode pane explained why neither control was available.
  The reason wrapped within the drawer. At large text, the narrow
  layout shortened long titles and previews with ellipses. The focus
  outlines, controls, status and explanations stayed visible.

The fresh build at `d4e43e5d9803acdc29672d07e55e1ef0b766fc8e`
produced 72 captures. Inspection in order showed the same keyboard
paths, separate drafts and states in the matching scenes. When the
reader pane shared a window with the thread list and parent, a preview
in the parent column sometimes had room for only a dot. Opening the
reader showed the full answer.

The extra capture in each layout showed the first reader waiting for
permission to read `Volume one.txt`. Frames 12 and 48 showed its timer
beside **Waiting for you** at default text size. In frames 24 and 60,
with large text at 360 pixels, **2h 00m 45s** wrapped under the indented
title. The badge, seconds and dot were all visible. In frames 36 and
72 at 1,024 pixels, the title, badge, preview and timer shared a line.
The second reader kept its own timer in all six frames. The permission
choices stayed visible. The gallery did not answer the request.

The desktop checks used no live harness. The separate live check used
the surface socket and terminal at an earlier revision. Delivery to a
Codex helper was checked with scripted replies.

## Automated results

- At `f560a080bc0658e4dbea61cb828718b32ddd17ee` the shell, protocol and
  terminal packages passed 4,159 tests with five ignored. Formatting,
  both Clippy checks, documentation and architecture checks passed.
- At `74cc8a80e510144bb2d27fb697c622331ca624e0` all 113 terminal package
  tests and the 12 focused terminal integration checks passed. Seven
  workflow tests ran 30 times each, 210 passes with no failures.
- The full Lever check at the same revision passed 6,559 tests with
  109 ignored. It ran 2,205 library tests, 2,032 in-process tests,
  1,781 tests in the integration suite, 349 protocol tests and 192 terminal
  tests. Formatting, both Clippy checks and workspace checks passed.
- At `d4e43e5d9803acdc29672d07e55e1ef0b766fc8e`, the shell passed 3,703
  tests with five ignored. Formatting, both Clippy checks and workspace
  checks passed. The 13 focused cases included the two-hour waiting
  reader. On the earlier layout it showed “2h 00m” at 360 pixels.
  With the shared timer layout it showed seconds. The check measured
  the reader’s inset, the badge and the width of the timer at both
  360 and 1,024 pixels with large text.
- The same revision passed 43 focused Lever tests with the merged
  Claude Code fixture. These covered the subagent controls, background
  reports during settings changes and documented socket messages.
  The merge left the Lever, protocol and terminal implementations
  unchanged from `74cc8a80e510144bb2d27fb697c622331ca624e0`.
- The protocol’s 30 Kani proofs passed. The Python check and all 48
  drawer driver tests passed.
