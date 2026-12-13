# Delegation after a steer in Claude Code

These checks extend the [Claude Code caller record](lever-claude-caller-2026-12-13.md)
for [L04](lever-issues.md#l04-identify-the-claude-code-session-requesting-work).
On December 13, 2026 UTC, the installed Claude Code 2.1.345 ran in an
isolated network with scripted provider replies. No hosted Model took
part. The Lever runs used a temporary store on the L04 branch based on
`5c0d611f9`.

## Order of events

A direct CLI trace showed the initialization reply before the Crowbar
bridge received `tools/list`. The first command started before
`UserPromptSubmit`. A steer during that command produced another
`UserPromptSubmit` with the original prompt ID, then a start for the
steer's own command UUID. The calls after the steer kept the original
prompt ID. This order was observed on one CLI version.

With Lever, the Full access parent accepted a steer on turn one. Its
native task could neither submit nor cancel a review. The parent did
both, leaving one stopped task. A separate run let the reviewer finish.
The parent received one return on turn two.

## Permissions and missing evidence

With **Ask before delegating** on a Full access parent, one approval
let the review start. In another run, Stop withdrew the request. A late
approval returned `no-request` and there were no tasks.

With the parent's access set to **Ask first**, discovery reported
`incompatible-access`. Approving the Claude Code tool request left
the access check in force and no task started. Refusing the tool
request also left the task list empty.

A wrapper changed the version in the initialization reply to 2.1.344.
The CLI's tool list contained none of the four review tools. This
exercises the version check with a simulated reply. The installed
program was still 2.1.345.
