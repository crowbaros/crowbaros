# A queued reminder for a teammate

These are the observable expectations for one ordinary, one-shot reminder
from a local assignment. The recipient is the child of the task that set
the wait. Count calls at the scripted harness, including calls made after
reopening the same database. A call says nothing about what a provider did.

| What happens | What to observe |
| --- | --- |
| The reminder comes due | A pending wait survives an outstanding admission check or failed claim. Only that occurrence can start a turn. |
| The claim commits | The wait is gone. One working turn keeps the original task, input and message. It is still safe to check again. |
| The parent starts another turn, including a personal message | With the same assignment and current access, finish checking the current folders and send once to the original child. |
| The assignment changes or an ancestor loses access | Refuse the original attempt with a reason. No child receives it. The replacement keeps its own retry. |
| A check arrives late or twice, even during another check on the same turn | It cannot release, cancel or consume the new check. |
| The assignment pauses | Wait for resume and fresh checks. Missing evidence, a timeout and a failed write each have their own reason. None permits a send. |
| Stop covers this run | Block delivery even while saving Stop. Acknowledge only a saved Stop. Retain the stopped reason. Stop for an earlier run leaves this one alone. |
| A final guard defers or refuses, or saving intent fails | No prompt and no receipt. A temporary problem can clear without losing the reminder. |
| Restart before intent | Recheck the same unsent turn. With successful checks and writes it reaches the original teammate once. |
| Restart after intent, before or after the call, without a receipt | Show that delivery is uncertain, even if the turn was stopped. Never send it again automatically. |
| The call returns but saving the receipt fails | While running, retry the receipt alone. A recorded send stays recorded. |

Reopen twice at each boundary. The second restart must preserve the
recipient, send count, terminal reason and delivery evidence from the first.

## Replay

From the repository root at the revision under review, run

```sh
python3 base/capacity.py run -- python3 .github/workflows/lever_tests.py --reminders
```

This runs the transition tests and the in-process service scenarios.
It fails if either group has no passing tests or any test fails. The first
Lever runner in CI runs this check before its share of the full suite.
To compare build costs, start with an empty Cargo target directory and
repeat the command with the same directory and revision. The elapsed time
includes compilation.

For the restart scenario, hold the response to the child's folder check
on turn 2. Check that the harness has no reminder. Reopen the disposable
SQLite database and start the child's session. Look for “Check the chapter.”
once on that child's turn 2. With a failed receipt after the call, reopening
must show uncertainty and the new harness must receive no reminder.
