# Lever drives Claude Code through the JSON it speaks

**Status:** accepted on December 5, 2026, by Jim Martin. It follows from [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md), which puts an adapter for Claude Code's own protocol after the first, and from [ADR 0062](0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md), which lets a person set a second harness up.

[ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) decided that Claude Code is driven through its own protocol and not through the Agent Client Protocol. This record says what that adapter promises the person, and how it is shown to work.

These are the facts as read at their sources on December 5, 2026:

- **The protocol can be read in Claude Code's own library.** The [Python library](https://github.com/anthropics/claude-agent-sdk-python) starts `claude` with `--output-format stream-json`, `--input-format stream-json`, and `--verbose`, and the two exchange one JSON object on each line. A session starts under an ID given with `--session-id` and is picked up with `--resume`. The Model, the effort, the mode, and the tool servers are flags too.
- **Beside the messages run control lines.** Claude Code sends `can_use_tool` before an act its mode asks about, with the tool's name, its input, and rules it suggests keeping. The answer allows the act, with rules to keep or none, or refuses it with a message. The other side sends `initialize`, `interrupt`, `set_permission_mode`, and `set_model`. [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) found these undocumented, and they are still read from the library's source.
- **Claude Code has six modes of its own:** `default`, `acceptEdits`, `auto`, `plan`, `bypassPermissions`, and `dontAsk`.
- **The library names an oldest version it works with**, and turns some features on only from later ones.
- **Claude Code installs as one program under the person's home** and updates itself ([ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md)). It needs no Node.js. It keeps each session as a file of JSON lines under its config folder.
- **Lever's contract with a harness has no place for who is signed in**, and none for a question a harness puts to the person that is not about an act.
- **Lever has three modes for every harness today:** Ask first, Plan, and Full access. The glossary says each harness has its own.
- **The lab's stub Model speaks one provider's format**, and it is not the one Claude Code calls.

## The decision

- **Lever starts `claude` itself and speaks those lines.** The adapter is Rust, in Lever, behind the same contract as the first. Base gains no Node.js, and Lever does not run Claude Code's library.
- **A thread on Claude Code does what a thread on OpenCode does:** its answer as it comes, its acts, its requests, a Stop, a message steered into a turn, a change of Model, effort, or mode, picking up after a restart, its subagents, its slash commands, images, CrowbarOS's tools, and the desktop context.
- **Claude Code's questions and its plans are requests.** When it asks the person something, or offers a plan to approve, the Agent's surface shows a request and the turn waits for the answer.
- **A Claude Code thread has five modes:** Ask first, Accept edits, Auto, Plan, and Full access. They are Claude Code's `default`, `acceptEdits`, `auto`, `plan`, and `bypassPermissions`. The picker shows the modes of the thread's harness. A new thread still starts in Ask first or Full access, as the person set. An act as root raises an ask in every one of them.
- **A request has three answers:** allow once, always allow, which keeps the rule Claude Code suggested, and refuse.
- **CrowbarOS's tools reach Claude Code for that process alone.** Lever gives them at its start, writes nothing into the person's Claude Code settings, and keeps the tool server's secret off the command line. The person's own Claude Code settings, skills, and tool servers apply as they do in a terminal.
- **The adapter says who is signed in**, where Claude Code says, so an instance can show it ([ADR 0062](0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md)).
- **A session started by hand is a thread**, as [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) says. Lever finds the sessions under each Claude Code instance's config folder, lists them, and loads one with its history.
- **Lever names the oldest Claude Code it supports.** An older one shows as a version Lever does not support and is offered for no thread. A newer one runs.
- **Three things show that it works.** Lever's tests run in CI against a stub `claude` that speaks the protocol. A lab check installs the real Claude Code by its recipe and runs a turn against a stub Model, with no sign-in. A signed-in run on real hardware, through the desktop, is reported in the pull request with the version of Claude Code. The last two are run by hand before the adapter merges and when the oldest supported version changes.

## Considered Options

- **The Agent Client Protocol, through an adapter others keep.** Sooner. Rejected in [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md): it needs Node.js on Base and loses what that protocol does not carry.
- **Claude Code's own library, run beside Lever.** Its makers keep it working. Rejected: it puts a second runtime and a second process between Lever and every thread.
- **Lever's three modes alone.** The picker would never change shape. Rejected: modes are the harness's own, and a person who uses Claude Code works in Accept edits and Auto.
- **Leaving Auto out**, since Claude Code judges each act by a rule Lever cannot see. Rejected: CrowbarOS no longer judges which of a harness's acts need a request ([ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md)).
- **Turning down its questions and plans.** Less to build. Rejected: the turn would go on without what the person would have said.
- **Showing how much of the person's allowance is used.** Rejected for now: a turn that reaches the limit fails with Claude Code's own message.
- **Sessions started by hand in a later record.** Rejected: [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) makes them threads for every harness.
- **The real Claude Code in CI.** Rejected: Base never carries it, and CI cannot sign in.

## Consequences

- This is still the adapter most likely to break. Claude Code updates itself, and a release can change lines no document describes.
- Lever's contract with a harness gains who is signed in, and a question to the person.
- The mode picker differs from one harness to the next.
- Lever gains a stub `claude`, and the lab's stub Model learns the format Claude Code calls.
- A session Lever started is in Claude Code's own store too. Lever must not list it a second time as started by hand.
