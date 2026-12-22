# Stopping one group in the drawer and terminal

On 2026-12-21, `lab/void/desktop_check.py --only group-stop` built
`5f45d607a` on `main` at `38de2f5c4` and ran it in a fresh guest.
All 15 checks passed. The parent and children used a scripted harness.
No live Model was involved.

## Two groups in one thread

The first capture showed two separate **Stop group** buttons and the
composer's **Stop all** control. In **Review the draft**, one reviewer
had finished with “Independent answer” and another was working. A third
reviewer was working in the other group.

Clicking **Stop group** beside **Review the draft** removed only that
button. The second capture showed **Group stopped**, the finished answer,
the other review marked **Stopped** and **Read partial result**. The
sibling group was still running. The terminal's `tasks` output agreed
with the drawer on each group and task state.

Releasing the sibling produced “Finding 3” once in **Review results**.
The third capture showed the completed sibling, the stopped group and
the same partial result. After restarting Lever and repeating the group
Stop, the fourth capture showed the same outcomes. The saved thread had
one return, from the sibling. The terminal and drawer still agreed.

The drawer kept keyboard focus in all four captures. The group labels,
controls and results were readable without clipping. The script's raw
acceptance reply appeared in the parent transcript. The run did not
exercise a live parent, a late approval or a promoted child.
