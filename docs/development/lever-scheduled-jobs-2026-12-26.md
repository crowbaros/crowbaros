# What happened to jobs after Lever stopped an idle harness

On December 26, 2026, **Claude Code 2.1.354** and **OpenCode 2.6.4** ran
under Lever with scripted Models on loopback. Each check used a temporary
home, project and settings, made-up keys and no signed-in account.
The programs handled their own tool calls, clocks and sessions. No hosted
Model ran. Lever's normal idle limit was 120 seconds. Neither thread was
held open by the drawer.

## Before the change

At `d67667f9ec`, the checks started work due after the idle limit, let
the first turn finish, then checked the thread's waits, the log of the
harness stopping and the turns recorded in the thread.

- **Claude Code, `/loop`.** The person sent `/loop 5m Make the calls`.
  Claude Code expanded its loop instructions and `ToolSearch` offered
  `CronCreate` and `CronList`. The Model chose minutes five apart with the
  first run after the idle limit. Both tools reported the same recurring,
  session-only job. Claude Code gave it 30 days to live. Lever listed no
  wait and stopped the idle process. By 305 seconds, past the reported
  time, neither the original thread nor its neighbor had a second turn.
- **Claude Code, `ScheduleWakeup`.** The Model called this tool directly
  with `delaySeconds` 137, a `reason` and a `prompt` to read the next draft.
  Claude Code scheduled it for 191 seconds later. Lever listed no wait.
  At 125 seconds the process was gone. Neither thread had another turn
  by 214 seconds.
- **OpenCode.** A search in Code Mode offered `automation.create`,
  `delete`, `list`, `pause`, `resume` and `update`. Through `execute` the
  Model created a prompt for the current session with an `at` trigger
  142 seconds away. The reply gave its ID and due time. Lever listed no
  wait and stopped that thread's idle process. Two fresh sessions listed
  the same active automation, 16 and 22 seconds overdue, with zero runs.
  The original thread still had one turn after 169 seconds. These checks
  saw a missed deadline. They did not see delivery to another thread.

## What a restart restores

Killing Claude Code ended the process. A new `CronList` after `--resume`
could still find the same session job, even with `--fork-session`.
A resumed session ran the job again. A different thread in the same
project did not list that job. A direct wakeup checked separately through
its deadline did not return on resume.

A successful response to `stop_task` left the cron job on the next
`CronList`. Lever therefore offers one Stop for the process's jobs.
For a session with a pending `CronCreate`, Lever records the session ID
and its owner before the tool runs. Stopping or losing the process leaves
the old session out of resume. The next message gets the normal thread
handoff, up to 64 KiB. The old transcript remains available for deletion
with the thread. Opening it outside Lever can still restore the job.

An explicit `CronCreate` with `durable: true` wrote a project schedule
without asking, and a second thread in that project listed the job.
Lever declines this request before it runs and points to `set_wait`.
With an existing project schedule the independent job stayed visible to
`CronList`, the file stayed byte for byte the same and neither thread
claimed the job.

## Checks with the change

- The [Claude Code checks](../../lever/tests/suite/codex/real_claude/scheduled.rs)
  ran `/loop` and `ScheduleWakeup` separately. After disconnecting and
  returning at 125 seconds, the same job was still listed. The neighboring
  thread's harness had stopped. Each job started a second turn in its own
  thread and the scripted Model answered “The next draft is ready.”
  The live message and the saved turn identified Claude Code as the
  scheduler. The wakeup ended. The loop stayed listed with a later time
  from Claude Code's `Stop` hook. The check follows Claude Code's reported
  time because it can move a run away from the requested minute.
- With two jobs, a saved reminder and a running command, the terminal
  listed the jobs and warned about restart. Ending their group was
  refused until the command finished. Then the process ended, an old
  Stop could not be reused and a fresh `CronList` was empty. The saved
  reminder kept its ID. The checks also covered thread Stop, normal
  shutdown and an abrupt exit. Thread Stop held the reminder until the
  next message from the person.
- Claude Code listed a direct wakeup as a session-only one-shot. Deleting
  the listed ID with `CronDelete` removed it from both `CronList` and
  Lever. The same check passed for a recurring job. After either deletion
  or the delivery of the last one-shot, Lever restarted and resumed the
  same Claude Code session. A new `CronList` call and its matching result
  showed no jobs.
- The [OpenCode check](../../lever/tests/suite/codex/real_opencode.rs)
  created an independent automation with `opencode run` in the temporary
  profile. The profile, project and inline rules permitted changes.
  In Full access, Ask first and Plan, only listing was offered. Calls
  to all five tools that change automations returned “Unknown tool”.
  The original automation was still active and unchanged.
- Both programs received “Remind me to read the draft in eight minutes.”
  The [scripted Model](../../lever/tests/suite/codex/model_stub.py)
  required the offered `set_wait` description to mention reminders and
  restart before calling it. Each returned the ID of a saved wait for
  the correct thread with the note and a 480-second delay. This checks
  the tool presented to a Model and the resulting wait. It does not
  predict which tool a live Model would choose.

The real-program tests are ignored by default. Use the
[Lever test setup](../../lever/README.md) and run `real_claude_loop_past_idle`
and `real_claude_wakeup_past_idle` separately. The
[scripted harness checks](../../lever/tests/suite/claude_code/scheduled.rs)
exercise ownership, stale controls, failure and cancellation without
waiting for a real clock. They also check that a private prompt stays
out of the person's list, the live wait event and the Agent's `list_waits`
reply. The inputs included a credential, hidden control text, an embedded
image and excerpts of the clipboard and selection without their markup.
