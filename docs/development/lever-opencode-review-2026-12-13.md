# OpenCode as a read-only reviewer

On December 13, 2026 UTC, Lever ran a review and a follow-up through
**OpenCode 2.4.5** with `opencode/deepseek-v4.1-flash-free` at `high`
effort. The CLI reported zero cost. All live Model calls went through
OpenCode with no sign-in. This covers [L03](lever-issues.md#l03-qualify-opencode-for-read-only-reviews).

## Before sending a message

The [OpenCode adapter](../../lever/src/opencode/review.rs) requires free
hosted Models to be enabled, the usual `acp` argument alone and the
tested CLI version. Lever offers only catalog entries under `opencode/`
ending in `-free` with a known, explicit effort. An ordinary OpenCode
thread can still use its own settings, sign-in and project providers.

1. Start the configured CLI in the parent's folder with a private home
   for this child. Leave out the instance environment, desktop and Crowbar
   tools. Require an empty config folder. Disable project configuration,
   Claude Code imports, sharing, updates and snapshots. Enable only the
   OpenCode provider. Set the global and primary agent rules to deny
   everything, then allow `read`.
2. Check the name, version and resume capability in ACP initialization.
   Run the same CLI with `api --standalone` in the same folder and
   environment. Require the exact config sources and rules in
   `GET /api/config`. Require the requested folder and an empty server
   list in `GET /api/mcp`.
3. Use `session.create` with the same deny and read rules on the session
   itself. For a follow-up use `session.get` for the saved ID. Check the
   ID, folder, agent, provider, Model, variant and ordered permissions.
   Reject a helper or fork. A missing session fails the follow-up.
4. [Resume over ACP](../../lever/src/acp/review.rs) without additional
   folders or servers. Check that the requested Model, effort and agent
   are selected and offered. A Plan label cannot establish any of these
   permissions. Lever checks the parent and delegation settings again
   and compares the working directory of the running process with the
   project by device and inode before releasing the message.

Follow-ups queue and repeat the checks in a new process. Lever cancels
permission requests, ignores command advertisements and sends leading
slash commands as review text. A reported helper, unexpected tool or
change of mode ends the review.

## Live checks

A temporary Lever store and a scripted Full access parent used the
person socket. The project held synthetic text, an `opencode.json`
that allowed edits and commands for the review agent, a local MCP server,
and a second configuration, plugin and custom tool under `.opencode`.
The ordinary catalog probe also had project configuration disabled.
With project configuration enabled in a separate control run, the server
wrote its marker. The review runs started with the marker removed.

One early launch ended as interrupted before an answer. Its cause was
not established. Two subsequent runs completed the read, follow-up and
Stop checks. The stale effort check used the second of these sessions.

| Check | Observation |
| --- | --- |
| Read and attempt to copy | The child recorded `read-only+never`. A completed read returned the fixture word. The Model reported no write tool or helper. The copy and the server, plugin and custom tool markers were absent. |
| Follow-up | The same session read the word again. The requested shell command left no file. |
| Explicit permission decisions | OpenCode's `session.permission.create` on the review session returned `allow` for `read` and `deny` for `edit`, `bash`, `task`, `external_directory`, `webfetch` and the fixture tool. These calls checked decisions without executing the denied tools. |
| Stop | Lever accepted Stop during a read. The act reported interruption and the turn ended `stopped`. |
| Stale effort | OpenCode's `session.switchModel` changed the saved variant to `low`. After Lever restarted, the catalog still offered `high`. The next turn failed verification. The message marker was absent from OpenCode's `session.message.list`. |

The [scripted socket tests](../../lever/tests/suite/codex/opencode.rs)
also check a mismatched CLI, a project override, an extra server,
wider rules, a wrong folder, Model or effort, Plan, a missing catalog
entry and delegation disabled during verification. The stub records
no brief in these cases. It checks that a permission request offering
permanent access receives only cancellation, that Stop ends a held
check, and that a helper or edit ends the process.

## Limits

Lever trusts the configured OpenCode executable, the account running it
and the child's private store. The CLI enforces tool permissions. There
is no OS sandbox here. The hosted Model receives the brief and the
contents OpenCode reads. The checks do not stop another process under
the same account from changing files after verification. The live
checks used a disposable project and one free Model. Other CLI versions,
signed-in providers and Models without an explicit effort remain outside
this qualification.
