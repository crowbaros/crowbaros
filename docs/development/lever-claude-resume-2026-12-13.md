# Claude Code delegation after Stop and resume

On December 13, 2026 UTC, the installed Claude Code 2.1.345 accepted
fresh work after Stop and refused a replay after Lever restarted.
The tests extended the [caller checks](lever-claude-caller-2026-12-13.md)
and [steer checks](lever-claude-steer-2026-12-13.md) on the L04 branch
based on `5c0d611f9`. They used a temporary store and scripted provider
replies inside an isolated network. No hosted Model saw a prompt.

## A new turn

The first turn stopped while a review awaited confirmation. The late
answer returned `no-request` and the task list was empty. On a second
turn, a fresh call requested its own approval and started one review.
Five consecutive runs without restarting Lever gave this result.

## A replacement process

On resume the CLI could connect the Crowbar bridge before Lever had
processed the version reply. One trace showed 49 tools in the resumed
session and all 53 in the original. The difference was the four review
tools. A separate trace showed a zero-turn result with
`origin.kind = task-notification` between the new command's queued and
started events. Treating that result as the parent's answer ended the
turn before the prompt ran.

The bridge can wait for the initialization reply. A native task
notification cannot end the parent's turn. With both checks in place,
the second turn after a Lever restart received its own approval and
started one review. A wrapper confirmed that the stored turn reference
matched the SHA-256 digest of the first prompt ID. In a separate run the
wrapper substituted the first prompt ID on the resumed session's
callbacks. The new command and tool ID were fresh. Claude Code reported
a hook denial, no approval appeared and the task list stayed empty.

## Deterministic checks

The [socket tests](../../lever/tests/suite/claude_code.rs) use a stub
that ignores an interrupt until Lever ends the process. The resumed
session cannot reuse the stopped prompt and can make a fresh call.
A separate test holds initialization open while a bridge requests its
tool list. The person socket answers while the bridge waits. Releasing
the reply exposes the review tools for 2.1.345 and hides them for
2.1.344. Both version responses in that test are simulated.
