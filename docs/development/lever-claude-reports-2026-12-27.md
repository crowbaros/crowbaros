# A Claude Code report that carries on a request

On December 27, 2026 UTC, **Claude Code 2.1.358** started a group of
delegates and read both answers in a turn it began when background work
reported back. The person sent one message. The
[scripted Model](../../lever/tests/suite/codex/model_stub.py) ran on
loopback. Each test had a temporary home, made-up credentials and an
isolated network. No hosted Model or signed-in account was used.

The CLIs matched the [pinned versions](../../.github/workflows/harness_releases.json).
The installed packages passed their file integrity checks. The vendor
archives were not downloaded or checked independently.

## What identified the report

The [caller check](../../lever/src/claude/caller/reports.rs) relies on
Claude Code's event stream and hook callbacks. The Model can choose tool
arguments and write text. Neither proves what started a turn.

1. Claude Code started the command UUID Lever sent for the person's
   message. The main `UserPromptSubmit` hook gave the prompt ID. The
   session's `init` named just that command in `user_message_uuids`.
2. A main assistant message gave a fresh tool use ID for `Bash` or
   `Agent`. Claude Code's `task_started` named the call, task and run.
   It identified a local command or a first-level local subagent.
   The CLI marked it `is_backgrounded` there or in a `task_updated`
   for that run. It can background an Agent without an explicit tool
   argument.
3. The CLI's `Stop` hook for the prompt listed the task as running in
   `background_tasks`. This hook runs at the end of a response. A Stop
   from the person cancels the link. A successful `result` named the
   command UUID.
4. A `task_notification` in that session identified the task, run, call,
   output file and status. The next main `UserPromptSubmit` gave a fresh
   prompt ID and a notification whose header matched that event. The
   session sent `init` without a user message. The summary and output
   are untrusted. Another completion can join that prompt, once, when
   it has its own matching evidence from the same request.
5. The [main caller checks](lever-claude-caller-2026-12-13.md) still
   apply to every tool call, with the new prompt ID. The report has
   its own turn in Lever. A different session or permission mode fails
   the check.

The report's `result.origin` identified a `task-notification` from
`session-task` with the original `runId`. It arrived **after** the tool
calls. Lever checks it before carrying any remaining work into another
report. It cannot authorize a call that has already been made.

## What ran

The [Claude Code tests](../../lever/tests/suite/codex/real_claude/background.rs)
hold the work until the person's turn ends. They cover a background
command, a long command the CLI moved to the background, a native
subagent and two native subagents finishing together. On the report
the main session called `delegate_targets`, gave the group two tasks
and used `task_result` to read each child's answer. The native helper
could not look up targets itself. A
[scheduled wakeup](../../lever/tests/suite/codex/real_claude/scheduled.rs)
also got a refusal explaining how to continue.

[OpenCode 2.6.7](../../lever/tests/suite/codex/real_opencode.rs) also
resumed its main session when a helper finished. Its ACP updates did
not establish the link to the earlier request. Lever refused the lookup
and gave the next step. The [Codex adapter](../../lever/src/codex/events.rs)
interrupts a main turn that starts without a turn from Lever. Codex
0.180.0 passed the native helper and ordered delegation checks.

The [service check](../../lever/tests/in_process/service_in_process/bridge_reviews.rs)
supplied a main session ID without evidence of the report for each
harness kind. All refused discovery, delegation and reading a result.
For Antigravity and generic ACP the checks covered the adapter code
and a simulated harness only.
