# Comparing a new turn after an interrupted assignment

The [ownership test](../../lever/tests/in_process/service_in_process/thread_actions/work/order/waiting/goal_returns/alternatives/ownership.rs)
for [issue #2028](https://github.com/crowbaros/crowbaros/issues/2028)
ran on December 30, 2026 UTC. The base on main was
`06ff11fb402c31e0b3658791b329f2fc2ae58ef3`. This check extends the
[interrupted assignment exercise](lever-goal-alternatives-2026-12-30.md#a-choice-can-change-while-a-preview-is-open).

Two children finished their assignments. Restarting Lever interrupted
the third, leaving its group on hold. In the same child the person asked
to finish the ending, chose turn 2 and previewed its change. The hold
prevented removal. The person then asked for one more ending. Turn 3
finished without changing the files. The choice still named turn 2.

At `7337334f9`, comparing the copy after turn 3 and again after clearing
the choice gave the same error both times. Lever said “A task is waiting
to start. Finish or stop it before removing the copy.”

At `14014c6c522bd5bfcab2aab8e15fc546a9a09940`, the service refused
both comparisons and explained what to do next. Naming the goal
explicitly and letting Lever infer it from the copy gave the same
answers.

| Choice | Reply |
| --- | --- |
| Turn 2 after turn 3 finished | The goal, versions or your choice changed. Compare the versions again. |
| Cleared | Compare versions and save your choice for the current goal before choosing changes. |

Saving a fresh choice made the preview identify turn 3. Removal still
returned the original refusal without a confirmation. The project
retained the original text. The copy retained “Finished”.

The filter `goal_returns::alternatives::ownership::` in Lever’s
`in_process` test selected three cases. All 30 executions passed over
ten one-core runs. The service used scripted harnesses and a synthetic
project. The [desktop run](lever-goal-alternatives-rechecks-2026-12-30.md#the-two-writes-on-the-desktop)
covered a separate case with a successful first turn.

## Full checks

On the same revision, the first full run reported 6,537 passes, one
failure and 109 ignored tests. The [discovery test](../../lever/tests/suite/discovery.rs)
`a_harness_that_cannot_list_brings_no_more_passes_for_its_own_writes`
observed three harness starts for one file change. It expects one or
two. The test passed when the runner repeated it alone. It also passed
all 30 one-core trials. The test and discovery code were unchanged
from the base. These results do not establish the cause of the failure.

A second complete run from the same clean revision passed formatting,
the build, both Clippy configurations and the architecture checks.
Across Lever, the protocol and the terminal client, 6,538 tests
passed, none failed and 109 were ignored.
