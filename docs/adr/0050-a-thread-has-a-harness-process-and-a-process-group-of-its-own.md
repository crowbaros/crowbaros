# A thread has a harness process and a process group of its own

**Status:** accepted on December 3, 2026, by Jim Martin. It follows from [ADR 0048](0048-the-agent-is-a-user-of-the-os-in-its-own-right.md), and it is what the socket for each thread in [ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md) and [ADR 0047](0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md) rests on.

A thread has a record, and is to have a Wayland socket and a workspace. The OS cannot say which processes are a thread's.

These are the facts as read on `main` on December 3, 2026.

- **Lever runs every thread on one harness process.** Its README says so. A command any thread runs is a child of that one process.
- **A socket for each thread cannot work that way.** ADR 0046 has Lever set a thread's socket for the thread's harness and what it starts. A setting of one process cannot differ for each thread it serves.
- **Nothing groups processes.** No part of the repository uses the kernel's control groups. A harness that exits leaves its children running ([#427](https://github.com/crowbaros/crowbaros/issues/427)).
- **Lever's service starts as root** and then becomes the person, so it can make what the person cannot.

## The decision

- **Lever starts a harness process for each thread.** Everything the thread starts is that process's child, for every harness, with nothing asked of the harness.
- **Each thread's processes are in a control group of their own**, under one that Lever's service makes at boot and hands to the person's account.
- **An idle thread's process is stopped.** Lever picks the session up again when the next message comes, from the harness's own history, as ADR 0036 already allows.
- **The OS then knows what is a thread's**: its processes, the windows opened on its socket, and its copies ([ADR 0051](0051-a-thread-tries-a-change-on-a-copy-and-its-project-is-kept-before-each-turn.md)).
- **The person can see it and end it.** Monitor shows what each thread runs and what it uses. Ending a thread ends its processes. The person can end them sooner, from Monitor or the Agent's surface.
- **A thread can be given limits** on memory and processor.
- **It is the person's account still.** The group says whose a process is. It does not stop a process that is set on leaving it.
- **A session the person starts by hand is a thread with no group.** Lever did not start it.

## Considered Options

- **A process of its own only when a thread needs one.** Cheaper for a thread that only talks. Rejected: what it started before the move would not be its own, and a thread would change process partway.
- **One shared process, as today.** Rejected: no process group, nothing for Monitor to show, a stop that cannot be sure, and a program a thread starts could not find the thread's socket.
- **A wrapper around each command a harness runs.** Rejected: the wrapper is not told which thread ran it.
- **POSIX sessions and process groups alone.** Nothing to set up at boot. Rejected: a process leaves one by asking, and they carry no limits and no account of what was used.
- **An account for each thread.** Rejected in ADR 0048.

## Consequences

- Lever no longer runs many threads on one harness process. Each thread at work costs a harness's memory and its start-up.
- Lever's service makes a control group and hands it over before it becomes the person.
- [#531](https://github.com/crowbaros/crowbaros/issues/531) depends on this: a thread's socket is set on the thread's own process.
- #427 is answered by ending the group, not by finding each child.
- Monitor gains a view by thread.
- A thread that moves to another harness gets a new process in the same group.
- To check first on Base: that the kernel's unified hierarchy is mounted and a part of it can be handed to the person's account, and what one OpenCode process costs for each thread.
- Left for the spec: how long a thread is idle before its process stops, and the limits a thread starts with, if any.
