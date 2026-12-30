# Keeping a project write tied to the chosen turn

These checks for [issue #2028](https://github.com/crowbaros/crowbaros/issues/2028)
ran on December 30, 2026 UTC. The base on main was
`c273cd69a7632daca542c7316f561e7f3dbee93d`. They extend the
[permission checks](lever-goal-alternatives-permissions-2026-12-30.md)
to changes after the service approved the write and during the last
destination reads. All messages and files were synthetic.

## A chosen thread changes

The [service tests](../../lever/tests/in_process/service_in_process/thread_actions/work/order/waiting/goal_returns/alternatives/applying.rs)
chose two versions and previewed one change from each in the same file.
They held the last approval before delivering it to the worker. The
project still contained the original five lines. Each of these actions
then let the worker write `text` and report `applied`.

| Revision under test | Action while the approval was held |
| --- | --- |
| `9bb1bd615` | Make a chosen child independent, or finish a new turn in it without editing its copy |
| `f9012b7df` | Archive or delete a chosen child |
| `ad1dbf826` | Give the same child another assignment and finish it without editing its copy |

At `2ebb4f5ba49e9f36e00e5d8a97d1f02998694127`, each case left
`text` unchanged. The receipt said `unchanged`, listed no writes and
left `text` to apply. The promotion and direct message cases checked
each chosen child separately. Archiving the parent had the same
effect. Making the unchosen third child independent still let the
person apply the two chosen changes.

## The last file reads and shutdown

At `05fdbec23` the [four-file test](../../lever/src/project/recovery/integration/tests/alternatives.rs)
withdrew permission between reading the staged replacement and reading
the original. Lever wrote `chapter`, left three files and reported
`interrupted`. A separate service test delivered the held approval
during shutdown. After reopening the store, history showed `applied`
and a write to `text`.

At `2ebb4f5ba` the four-file case left every file to apply and kept
only the original chapter in the project. The restart case kept the
original text. Both receipts said `unchanged` and listed no writes.
The worker checks for withdrawal immediately before each forward
rename. The check and the file system operation are separate. These
tests do not establish that a withdrawal can reverse a rename already
in progress.

## Repeating the checks

At `2ebb4f5ba` Lever’s library filter
`recovery::integration::tests::alternatives::` and in-process filter
`goal_returns::alternatives::applying::` passed all 360 executions
across 20 one-core runs per binary. Formatting, the architecture
checks and both Lever Clippy configurations passed.

At `f4375e5a261d4d1ed2bc286130aba6c561cc39ef`, with the same code
and updated documentation, the wider selection passed all 339 tests.
It covered goal returns, copy comparisons, application and recovery,
the server, the terminal client and the store. These checks used
scripted harnesses. They did not measure drawer latency or run a guest.
