# Where Ask first reads a resource

On December 15, 2026 UTC, the [resource pattern fixture](lever-action-resource-patterns-2026-12-15.md)
ran with OpenCode 2.4.5 and a scripted provider on isolated loopback.
Each of three cases used both permission formats with 5 and 2,048
actions. The fixture checked the rules OpenCode read with
`opencode debug config --standalone` before running the turn.

In four runs, files beside the settings supplied a command name and a
folder. The project had different files of the same names. The primary
agent and Explore got the named command allowance. General kept its
own denial. All three got the intended folder in the command pattern.
The primary agent and General got it in the edit pattern too.

In the other eight runs, a nested reference supplied a resource for
an appearance change. Lever marked the rule as denied. With a variable
inside a file reference, OpenCode expanded the resource to `*` and hid
the action. With a variable containing a file reference, OpenCode left
the file reference in the pattern. The default ask applied and refusal
stopped the turn.

In all 12 runs, the package search completed, all visible input schemas
matched the fixture, and neither the appearance command nor the fake
root helper received a change. No live Model or graphical guest ran.
