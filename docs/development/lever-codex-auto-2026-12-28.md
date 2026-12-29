# Auto in a Codex thread

On December 28, 2026, the [Auto check](../../lever/tests/suite/codex/auto.rs)
ran through Lever with Codex CLI 0.177.0 and 0.180.0. Each turn used a
fresh Codex home with no account, no access settings and no project trust
entry. A [scripted Model](../../lever/tests/suite/codex/responses_stub.py)
on loopback answered both the main thread and Codex's automatic reviewer.
No hosted Model took part.

The person chose **Auto** before the first message. The Model asked
`exec_command` for permission to connect to a local TCP listener outside
the network sandbox. The check read the saved turn through Lever and
checked the listener independently.

| Review | Connection | Command in the thread | Result returned to the Model |
| --- | --- | --- | --- |
| Approved | Accepted | Done | Exit code 0 |
| Denied | None | Failed | Rejected for unacceptable risk |
| No answer within the one-second review deadline | None | Failed | The review did not finish before its deadline |

In all three cases the thread stayed in Auto, the turn finished and no
request went to the person. The scripted Model repeated the command
result in its answer. The test read the thread through the person socket
and did not open the drawer.

On `cf04e440a1`, the same send with no access settings failed before the
turn started. Lever returned `invalid-mode` and offered only Read only,
Workspace write and Full access.
