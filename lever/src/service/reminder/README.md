# A queued reminder for a teammate

These are the observable expectations for one ordinary, one-shot reminder
from a local assignment. The recipient is the child of the task that set
the wait. Count calls at the scripted harness, including calls made after
reopening the same database. A call says nothing about what a provider did.

| What happens | What to observe |
| --- | --- |
| Setting the wait skips either the wait or its assignment link | Return an error. Save neither record. No turn or prompt appears after restart. |
| The reminder comes due | A pending wait survives a slow or timed-out admission check and a failed claim. Only that occurrence can start a turn. |
| The assignment disappears or changes during admission | Hold the occurrence with the reason `assignment-changed`. The drawer and terminal explain why the reminder will not be sent. A later message cannot lift that hold. A skipped hold write leaves the wait pending for retry. Even if Lever restarts before the reply or fails to save the hold, two restarts leave no reminder turn or prompt. |
| A personal message releases a usable wait from a finished, stopped assignment | Clear the task ID and assignment link together. If the write fails, retain both until it succeeds. The released wait can start an ordinary turn after restart. |
| The group pauses and resumes during admission | A reply from before Pause can neither claim the wait nor hold it for a folder change. Require a fresh check even if the same folder is back. |
| Group Stop cannot save the hold for a finished member | The wait stays pending and no turn starts. Once the write succeeds the same wait stays held through two restarts. |
| The claim commits | The wait is gone. One working turn keeps the original task, input and message. It is still safe to check again. |
| The parent starts another turn, including a personal message | With the same assignment and current access, finish checking the current folders and send once to the original child. |
| The person makes the teammate independent during admission or after claim | Discard the old check. Keep the wait or the same turn only for the matching promotion. Verify the child's own access and the promotion's folder before sending once, even after restart. |
| The assignment changes, an attached ancestor is retried or replaced, or access is withdrawn | Refuse the original attempt with a reason. No child receives it. The replacement keeps its own retry. |
| The person switches an independent teammate to another harness | Keep the reminder with that child. A pending move uses the handoff path only after checking the promotion’s folder. A different folder at the same path leaves the wait held, even outside a project. If the folder or promotion changes after the admission check, fail the claimed turn without a prompt. After a completed move, check the new session and the original promotion. Send once on the selected harness and retain the receipt across two restarts. The teammate can still read its own completed task results after the harness acknowledges the handoff. |
| The harness starts its own turn during a check | Discard that check. When the harness finishes, require a fresh reply before sending once. |
| All folder workers are busy, or Lever cannot read the reserved folders or a note’s access | Keep the same turn unsent. Once the check can run, verify again and deliver once. |
| Lever cannot read the session during a folder check or restart | Keep the unsent turn. Verify it again and deliver once when the record is readable. |
| The saved and live sessions disagree, or the harness cannot confirm access or Model | Preserve the reason and send nothing. |
| Codex withdraws access during startup or a live folder check | For an attached or independent teammate, record `choose-access`. Duplicate replies cannot send the reminder. A message without a new choice is refused, including after two restarts. |
| The harness is switched off during recovery | Explain the delay once on that turn. Leave it unsent until the harness is available and the checks pass. |
| SQLite skips or rejects a withdrawal | Block continuation while saving. Show `choose-access` and retry the write. After a crash before the harness reports failure, finish any pending withdrawal before restoring work. An old thread mode cannot override the reminder’s withdrawal. Even behind a scheduled turn, no reminder goes out. A fresh read-only choice must work after recovery. |
| The person chooses access while a withdrawal is pending | The drawer cannot confirm a mode change or switch harnesses until the withdrawal is saved. Switching away and back after recovery cannot restore the withdrawn choice. A question that still waits stays open on a storage error. Once storage recovers, a new choice survives two restarts. The original reminder needs live confirmation of the chosen mode before delivery. |
| A check arrives late or twice, even during another check on the same turn | It cannot release, cancel or consume the new check. |
| The assignment pauses | Wait for resume and fresh checks. A retry already due wakes the service on resume. Missing evidence, a timeout and a failed write each have their own reason. None permits a send. |
| Stop covers this run | Block delivery even while saving Stop. Acknowledge only a saved Stop. While a history or thread read is pending on restart, Stop and Stop All can still end the saved turn and withdraw its access choice. A failed or skipped write cannot release the prompt on retry. Retain the stopped reason. Stop for an earlier run leaves this one alone. |
| A reminder needs an access choice | If the request or its binding cannot be saved, fail the turn. A skipped mode change keeps the original question open. The person can answer again after restart. |
| Restart after the person chooses access | Before confirmation, ask the harness for that turn’s exact choice again. Reject a missing or superseded answer, a stale session or a wider mode. On either side of confirmation, send once after fresh checks for an attached or independent teammate. |
| Stop and its fallback marker both fail while access is undecided | Return a storage error and block the prompt. SQLite keeps the question waiting until Stop is saved. A crash before that retry leaves the original choice waiting. Verify Stop and Stop All with and without a pending history read. |
| A harness turn runs ahead of a reminder waiting for access | Stop for an earlier turn leaves both working. Stopping the reminder withdraws its choice and leaves the harness turn alone. Stopping the thread or all work also withdraws the choice. If both Stop writes fail, live history shows the withdrawal while SQLite retains the question for restart. |
| A final guard defers or refuses, or saving intent fails | No prompt, no receipt and no new event baseline for the turn. Context usage stays fresh. If SQLite skips the write on an eligible turn, check again before sending. |
| Restart before intent | Recheck the same unsent turn. With successful checks and writes it reaches the original teammate once. |
| A scheduled job retires the session after claim | Keep the original turn for the attached or independent teammate. Require fresh checks and history on the same harness, even after another restart. Roll back an incomplete retirement. Retry a failed history read even while the person chooses access. A changed or cleared handoff cannot release the prompt. |
| Restart after intent, before or after the call, without a receipt | Show that delivery is uncertain, even if the turn was stopped. Never send it again automatically. |
| SQLite skips an ending, an uncertainty note or an access withdrawal during restart | Opening the store fails and rolls back the recovery writes. Once writes succeed, show the stopped or interrupted turn with the correct note and request state. No prompt is sent. |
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

The fixture advances the service's wait clock to one second before the
deadline and then to the deadline. It holds the actual folder result,
changes the assignment or its parent, and supplies the result twice. The
tests drive retries and timeouts directly. Their deadlines only catch a
stalled test. They use disposable SQLite files and scripted sessions.

The trace test starts at a pending wait. It checks the required state and
effect after each step of a delivery, with or without a fresh check. It
tries 512 schedules with up to 32 extra completions in arbitrary order.
The guard cases also exercise refusal, Stop, retry and resume. They assume
one service loop, unique check numbers for its lifetime, atomic SQLite
writes and truthful observations from the session and folder checks.
These bounded tests make no claim about a provider acting on a call.

Run `python3 .github/workflows/verify.py -p crowbar-lever` to check the
two single-step [Kani contracts](proofs.rs). They cover the full identity
width and every fact. A mismatched folder completion has no effect, a
matching current reply advances, and exactly a successful matching intent
completion authorizes a send. The proofs stop at the decision function.
The service cases check how Lever supplies the facts and executes effects.

The default seed is 2248. On failure use the printed command with
`PROPTEST_RNG_SEED` set. Compare the first difference on the minimized
trace before trying a longer run. Preserve a new failure as a regression.

To check the checks, use a disposable checkout. Run the focused command
with each of these temporary edits to [the decision](../reminder.rs)
separately. Undo each edit before the next run.

1. In the `Checked` arm compare only `expected.run == check.run`. The
   earlier reply must fail the trace and the same-turn pause scenario.
2. Return `(Ended, Ignore)` for a current prompt check with a run. The
   valid trace and the service's delivery to the original child must fail.

With both edits gone, run the same command again and require both test
programs to pass.
