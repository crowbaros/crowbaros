# The Agent is a user of the OS in its own right

**Status:** accepted on December 3, 2026, by Jim Martin. It changes the [vision](../VISION.md): what the Agent is to the OS, Milestone 4, a new Milestone 8, and three of the open questions. Five records hold the decisions that follow from it: [ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md), [ADR 0050](0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md), [ADR 0051](0051-a-thread-tries-a-change-on-a-copy-and-its-project-is-kept-before-each-turn.md), [ADR 0052](0052-a-thread-waits-on-what-happens-on-the-machine.md), and [ADR 0053](0053-an-agents-workspace-needs-no-display.md).

Every operating system is built for a person at a screen. An agent on one gets what is left over: a shell, and a picture of a window. The vision says the Agent is part of the OS and can do what the OS can do. It does not say the OS is built for the Agent to use, as it is built for the person.

The question was what CrowbarOS must change so that an agent can use the computer to get things done as a person does, with the power to experiment, iterate, and build, while the desktop stays one a person is glad to use.

These are the facts as read on `main` on December 3, 2026.

- **The Agent's ways in are a shell and a pointer.** A harness runs commands as the person. Lever's tool server offers a tool to make a project, the desktop context, captures, the clipboard, and the Agent's pointer. No tool changes a setting, installs software, or moves a window.
- **The person's ways in are closed to it.** Studio Settings writes its settings files with code of its own. The shell asks Fulcrum over a channel only the shell may use. The Agent could do either only by clicking.
- **Nothing lets the Agent try.** Every act as root is to raise an ask, or YOLO mode lets all of them through for the whole machine. A thread cannot make a change to the system without making it, and nothing puts a thread's work back.
- **The OS does not know a thread.** Lever runs every thread on one harness process, so no part of the OS can say which thread started a command.
- **Milestone 4 has no spec.**

## The decision

- **Parity.** Whatever the person can do on CrowbarOS, the Agent can do, through the same action underneath. The person's interface is one face of an action and the Agent's tool is another. Neither is written twice.
- **Room of its own.** The Agent has a place to try things at full speed, where a mistake costs nothing: a workspace, processes, and copies of a project and of the system that belong to a thread.
- **Full power where it can be undone, and a yes where it cannot.** In what is a thread's own, the Agent asks nothing. What reaches the real system as root, or the person's own windows, still waits for the person: an ask, or a share.
- **The person's side does not change.** Shares, the mark, the outlines, the pace a person can follow, the person's input coming first, and the stop control stay as they are. Each new power passes through them.
- **It is still one Agent, acting as the person.** A harness runs as the person's account. What makes a thread known to the OS is for knowing and stopping what it does, not for walling it in.
- **The order of work changes.** Milestones 3 and 6 go on together. Milestone 4 is next, and is now the actions. A new Milestone 8, room to try, comes before the installable image. The fleet is last.

## Considered Options

- **An account for the Agent, with a token for each thing it may touch.** The usual meaning of a first-class user. Rejected: a harness the person already has, signed in as them, with their tools and files, would have to be rebuilt to run inside it. That is the substrate vision's architecture, which the vision set aside.
- **Tools for the Agent, and the person's interface as it is.** Milestone 4 as it was written. Rejected: each act is written twice, and the two drift apart until the Agent is clicking again.
- **A door for agents outside the machine.** Rejected: the fleet is how the person's other machines reach in, and nothing here needs a stranger to.
- **Ask less.** Loosen the asks so the Agent can iterate on the real system. Rejected: the yes is what makes it safe to hand the Agent a machine. A copy gives the speed and keeps the yes.

## Consequences

- The vision gains the two principles, a tenth point on room to try, a rewritten Milestone 4, and Milestone 8. Its questions on acting through a tree, taking a thread back, and what starts a thread are narrowed to what is still open.
- Milestone 4 needs its spec, written around ADR 0049.
- [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) had Lever serve CrowbarOS's tools. It still does. They are now made from the actions, and no longer written in Lever.
- A change to the shell or to an app of ours that alters the OS with code of its own, where an action exists, departs from this record.
- The vision was accepted by Jim Martin and Jason Alexander. This change is Jim Martin's alone.
