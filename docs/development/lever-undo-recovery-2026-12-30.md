# Recovering an undo across turns and copies

On December 30, 2026 UTC, the [selective undo checks](lever-selective-undo-2026-12-30.md)
were extended with temporary projects, a scripted harness and real file
swaps. The base on main was `06ff11fb4`. The focused run on the code
at `213bc32fe` passed 247 checks. These included the terminal, service,
integration, and both [preview timing checks](lever-selective-undo-2026-12-30.md#attribution-and-preview-time).
Each preview finished within five seconds with both zero and 500 rules.
The [desktop results](lever-selective-undo-2026-12-30.md#keyboard-and-desktop)
cover a separate run.

## Between turns

The [file checks](../../lever/src/project/recovery/tests.rs) exercised
all 81 combinations of three possible opening lines at the start,
after each of two turns and after the person's edit. A third turn
edited a separate line. In one case the turns wrote `draft`, then
`published`, and the person chose `draft`. On `5d0604e5d` the preview
offered to overwrite that choice. On `213bc32fe` it reported
`changed-since`, left the file alone and restored a separate file.

A file the person made private between turns came back with `0600`.
A later choice of `0640` also held. A folder changed from `0700` to
`0755` in one turn and deleted in the next came back with `0700`.
The checks on `5d0604e5d` had found `0644` on the private file and
`0755` on the folder.

## After an interruption

The [service check](../../lever/tests/in_process/service_in_process/changes.rs)
stopped the database update after the first swap. The same thread
completed 32 more turns and another thread in the project completed
32 of its own. On `5d0604e5d` the preview said the files were no longer
kept. On `213bc32fe` the interrupted receipt was available after restart.
Taking it back restored only the chapter.

The [group checks](../../lever/tests/in_process/service_in_process/thread_actions/work/undo.rs)
removed each copy in turn after undoing both. On `5d0604e5d`, one
removal hid the receipt and the other blocked its review. On `213bc32fe`
the preview identified the gap, refused the earlier confirmation and
offered just the surviving file. The removed copy stayed gone.

The file checks stopped a group undo after one swap. A late edit to
the displaced file stayed under its own copy in the preview, even when
the project reached its turn or storage limit. With one copy missing,
the code at `df9b6d3ec` counted an unwritten step. Replacing the first
copy and deleting the second file by hand made the preview offer to
recreate it. On `213bc32fe` only confirmed swaps counted. The person's
deletion stood, the replacement stayed untouched, and returning the
original copy let Lever finish checking the interrupted undo.
