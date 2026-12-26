# Which schedules belong to a Lever thread

The [idle checks](lever-scheduled-jobs-2026-12-26.md) found that a
Claude Code job could disappear with its process and an OpenCode
automation could run late. These follow-up checks on December 26, 2026
used scripted Models on loopback, temporary settings and no signed-in
account. They exercised each program's own scheduler.

## OpenCode

The idle checks used a rule that left the list tool available. A project
can give a helper its own permissions. In OpenCode 2.4.5 and 2.6.4, a
project helper with permission to use every tool created an automation
even when the main Agent could only list jobs.

The [OpenCode checks](../../lever/tests/suite/codex/real_opencode.rs)
ran on `e24f0c1bb5` with 2.6.4. Lever left out the plugin that supplies
all six automation tools. It left the scheduler running.

- The profile, project and inline settings allowed the tools. In Full
  access, Ask first and Plan, a search found none. Calls to list, create,
  pause, resume, update and delete returned “Unknown tool”.
- Helpers defined in a project file, a JSONC file and a nested Markdown
  file with a quoted name could neither find the tools nor create a job.
- A separate OpenCode process set a reminder for 45 seconds later.
  Another listed the same active reminder, unchanged. Both exited.
  The prompt reached the scripted Model with only Lever's OpenCode
  processes running.

## Claude Code

Claude Code 2.1.354 and 2.1.358 both reported that a general-purpose
helper could not use `CronCreate`. The main session listed no job.
The [hook checks](../../lever/src/claude/tests/schedule.rs) also sent
a request attributed to a helper. Lever declined it.

Two desktop checks used Claude Code 2.1.358.

- A bare `/loop` scheduled a wakeup with a placeholder. Claude Code
  expanded it into instructions at delivery. On `715f2108ca`, the
  drawer showed **Self-paced loop**. When the scheduled turn began,
  the row disappeared and the draft kept focus.
- A recurring job had a final run after its 30-day limit. The check moved
  the disposable guest's clock near the limit, then let it run normally.
  On `715f2108ca`, Claude Code appended a notice to the final prompt.
  Its Stop hook reported no remaining jobs, but Lever still showed
  **due now**. On `e24f0c1bb5`, six seconds past the limit, Lever and
  `CronList` both showed the last run pending. After the scheduled
  answer, the drawer, terminal and `CronList` all showed no jobs.
