# Reading an independent answer after group Stop

The [independent review check](lever-group-stop-independent-2026-12-21.md)
overstates what the terminal displayed at frame 07. The drawer showed
“Finding 1” and the saved child contained that answer. In the terminal,
`crowbar-agent tasks PARENT` listed the completed assignment and its child
ID. Reading the text requires opening the child.

On 2026-12-21 I ran `lab/void/desktop_check.py --only group-stop` on a
fresh build of `beb762ac3` over `ffb3c9e5c` on main with the scripted
harness. All 24 checks passed. I inspected the seven captures in order.

In frames 01 to 04 I stopped one of two groups. Its finished answer stayed
available, its active reviewer stopped and the sibling group returned
“Finding 3” once. Restarting Lever and repeating Stop preserved the results.

In frames 05 to 07 I made the only reviewer independent and clicked
**Stop group** while **Return pending** was visible. The reviewer’s timer
kept advancing under **Group stopped**. When the reviewer finished, I used
the child ID from `tasks` with `crowbar-agent --resume CHILD </dev/null`.
The terminal printed “Finding 1” once, matching the drawer. The parent kept
its single turn. The drawer retained keyboard focus and the controls fit.
This run did not exercise late approvals or use a live Model.
