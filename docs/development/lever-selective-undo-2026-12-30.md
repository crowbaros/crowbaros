# Checking selective undo

On December 30, 2026 UTC, the [recovery checks](../../lever/README.md#preview-recovery-point-and-restore-recovery-point)
for [one contribution](lever-issues.md#l36-undo-just-the-changes-attributable-to-one-task)
and [groups and threads](lever-issues.md#l37-preview-and-undo-a-group-or-thread)
used temporary projects and a scripted harness. The base on main was
`06ff11fb4`. No live Model ran or external service received a request.

## Attribution and preview time

The [folder link case](../../lever/tests/in_process/service_in_process/changes.rs)
uses a report supplied by hand. It does not establish that a live harness
sends this sequence. The test edited a page through a folder link,
redirected the link and changed the page at its new target separately.
It reported the path, the link and a separate chapter edit in one batch.
On the base revision the new target appeared among the files to put back.
The same check also used a second link to a subfolder of the moved link.
After restart, all four pages stayed in conflict. Only the chapter went
back. Both edits at the new target remained. The
[store checks](../../lever/src/store/tests/recovery.rs) covered either
report order, a trailing slash on the moved link and an independent link
to the same subfolder. Among those links, only the independent one
still proved ownership.

The [timing check](../../lever/src/project/recovery/tests.rs) changed
10,000 small files in one subfolder and restarted the keeper. It timed
the production preview after setup, including reading the saved history,
checking current files and building the reply. The fixture supplied the
set of reported edits in memory. The first pass had an
empty ignore file. The second had 499 unrelated patterns and one that
matched the first file. Each preview counted 10,000 candidates and
showed 1,000 eligible files. The first displayed path moved from
`part/00000` to `part/00001` with the rules present.

| Code under test | No patterns | 500 patterns |
| --- | ---: | ---: |
| Base `06ff11fb4` with the test | 316 ms | 19,729 ms |
| Turn preview with the folder rules reused, `1600565ba` | 265 ms | 281 ms |
| Shared preview for all selections, `e663609be` | 453 ms | 473 ms |

These are individual test-build measurements on one worker with the
same input. Each row ran without rules first. They cover file review,
excluding the socket, drawing and writing. Both passes must finish
inside the five-second preview limit. The timing tests are opt-in. Run
`preview_ten_thousand_changes_with_five_hundred_ignore_rules` in the
Lever library tests with `--ignored --nocapture`.

A separate run on `a1c5b33f3` measured the two opt-in checks one at a
time. The [service timing check](../../lever/tests/in_process/service_in_process/changes.rs)
submitted a single edit report for 9,216 changed files, saved the
comparison and restarted Lever. It timed each request through the
service, including opening the edit reports in the store and building
the response. Each returned 1,000 eligible files and counted 8,216 more.
The first path changed with the ignore rules in the same way as in the
larger test.

| Check on `a1c5b33f3` | No patterns | 500 patterns |
| --- | ---: | ---: |
| Service with 9,216 reported edits | 466 ms | 581 ms |
| Keeper with 10,000 changed files | 466 ms | 483 ms |

Both checks finished inside the five-second limit on each pass. Run
`service_previews_more_than_nine_thousand_reported_edits_with_five_hundred_ignore_rules`
in the Lever `in_process` tests with `--ignored --nocapture` for the
individual times.

## What went back

The focused run passed 109 checks, including both timing tests. It
covered the recovery store, file swaps, service, scripted session and
terminal. A separate run of the recovery and integration cases passed
183 checks with a timing case left out.

- In the [task and group checks](../../lever/tests/in_process/service_in_process/thread_actions/work/undo.rs),
  two tasks updated the opening and closing of one file with the
  person's edit between them. Even with reports in the same second,
  undoing the first task after restart preserved the middle and the
  closing. Taking the undo back after a second restart returned exactly
  the reviewed text. The checks also gave the same child two different
  tasks and reviewed their changes independently.
- Two child assignments in separate copies changed the same relative
  path. The group preview and its receipt distinguished both paths.
  The same check covered one copy and one original project folder.
  Removing or replacing one copy left the other task available. The
  partial preview refused the earlier digest and marked the missing
  work. The same held for an archived or deleted child and a child
  that had left the project.
- The [file checks](../../lever/src/project/recovery/tests.rs)
  exercised all 256 combinations of a missing file or one of three
  single-line texts at the start, after each of two turns and after
  a later edit. A later deletion stayed deleted even if the selected
  turns had deleted and recreated the file. A person's choice of an
  intermediate draft stayed in conflict, even when another line or
  the permissions had changed between turns. A separate later line
  survived the undo.
- A directory seen with permissions `0755`, then made private and
  removed with its file, came back with `0700`. Taking back a group
  undo restored the permissions for each copy separately. A late edit
  saved beside a file was listed under its actual copy and folder.
- The [thread checks](../../lever/tests/in_process/service_in_process/changes.rs)
  rejected a digest for a different selection and one from before a new
  turn. A database trigger stopped a restore after a swap. On restart
  Lever reported the written part as interrupted. Taking that part back
  preserved the files that had never been swapped. The same test
  found the interrupted receipt after 32 newer turns. Other checks
  stopped the first scan early and verified that unfinished turns
  looking at the same folders used that one result.
- In the [scripted Codex session](../../lever/tests/suite/codex/groups/recovery.rs),
  two children sent file reports through the app-server protocol.
  One also reported a tool named **Send proof**. The fixture sent no
  message. Lever listed the tool, rejected a stale preview and left the
  conflicting key in place. After a restart the receipt took back only
  the chapter undo. This check covers ordinary file reports. It does
  not simulate the moved link.
- The [terminal check](../../lever/tests/terminal_client.rs) ran the
  command against Lever through a temporary socket. It rejected a stale
  digest, kept the conflicting file and a later line, and used the saved
  receipt to take the undo back.

## Keyboard and desktop

Five focused shell checks passed on `3b23c4e00`.
The [controller checks](../../apps/shell/src/agent/controller_tests/changes.rs)
confirmed that a late reply could not reopen a canceled selection.
Duplicate confirmations sent only one request. Back and Cancel kept the
pending result in view while Lever was writing. Choosing one edit required
a line listed for that file. A [socket check](../../apps/shell/src/agent/transport/project_actions.rs)
accepted a restore receipt beyond the preview deadline. A tool used
during a continuation carried the title of the assignment it belonged to.

The [drawer test](../../apps/shell/src/drawer/render/tests/changes.rs)
used a 360-pixel window. From the draft, Shift+Tab reached **Changes**.
Enter opened the comparison. In **Preview undo**, focus started on
**Cancel**. Tab moved through the turn and whole thread to **All 2 tasks**.
After Enter, Tab reached the only safe undo. Confirming a stale selection
brought focus back to **Cancel**, displayed both conflicts and offered
no action to change files. Enter returned to **Preview undo** in the
comparison and Escape to the unmodified draft.

The first [desktop run](../../lab/void/README.md#undo-selected-changes)
on `7bab15f0a` passed all 16 checks. Reading the seven captures in order
revealed two issues outside those assertions. The comparison had no
visible focus ring after Escape. The take-back review also offered a
link to review the very receipt it showed.

A fresh build of `60e58652e` passed all 17 checks in a disposable guest.
The run recorded a clean source tree. The Shell, Fulcrum, Lever, terminal
client and launcher service matched the build. The [scenario](../../lab/void/scenarios/selective_undo.py)
compared the terminal and drawer, then read the files after each action.
The seven captures were checked in order against the first run. The
labels, warnings, controls and focus rings fit without clipping.

| Capture | Input and result |
| --- | --- |
| 01, choices | Opened **Changes** and **Preview undo**. The chooser showed the turn, whole thread, group and both tasks. **Cancel** had focus. |
| 02, group | Three Tabs and Enter selected **All 2 tasks**. The chapter could go back with its later line intact. The key could go back too. The drawer named **Update the crossing · Send proof** and warned about effects outside the files. |
| 03, cancel | Escape left all three files alone and returned the focus ring to **Preview undo**. Enter reopened the chooser. |
| 04, conflict | After another edit to the key, confirmation wrote nothing and returned focus to **Cancel**. The new preview and terminal agreed on the conflict and the one file that could go back. |
| 05, result | Tab and Enter put back only the chapter. Its later line, the conflicting key and an unrelated file stayed intact. **Done** had focus. |
| 06, take back | Tab and Enter opened the saved restore. Only the chapter was listed. **Cancel** had focus. There was no link to open the same receipt again. |
| 07, returned | Tab and Enter returned the chapter to its exact contents before undo. The key and unrelated file still matched the later edits. **Done** had focus. |

The desktop route exercised a two-task group. The service checks covered
an interruption during a swap, missing work and a restart. The desktop
route did not force those conditions.

## Limits

An edit report names a file. It cannot distinguish every edit a person makes
while a harness edits that same file in the same turn. Lever normally
keeps up to 32 turn points per project. Earlier history can expire.
Recovery lists the retained work, identifies known gaps and leaves
inseparable changes in place. A preview shows up to 1,000 files, 64
starting lines for a file and eight examples of commands or tools.
It orders safe changes first and limits the restore to the files shown.
