# An Agent's workspace needs no display

**Status:** accepted on December 3, 2026, by Jim Martin. It follows from [ADR 0048](0048-the-agent-is-a-user-of-the-os-in-its-own-right.md), and adds to the Agent's workspace of [ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md).

An Agent's workspace is where a thread's windows live. As decided, it is one of the desktop's workspaces, and Fulcrum draws it off screen when the person is elsewhere. On a machine with no monitor there is no desktop to have one. Fulcrum's backend for no display draws with the CPU and exists for its tests.

- **Fulcrum runs with no display connected**, and goes on running when the last one is unplugged.
- **An Agent's workspace has a size of its own**, which the thread may set within bounds. It does not take the size of a display.
- **Fulcrum draws it with the GPU where the machine has one.**
- **The person can still go there.** On a machine with a display it shows as any workspace does. On one with none the person watches it from another machine of the fleet, or plugs a display in.
- **An ask raised there is answered at the machine the person is sitting at**, as the vision already says.

## Considered Options

- **A display made of nothing**, by a plug or a kernel driver. Rejected: every thread would share one size, and a machine would need setting up before the Agent could use it.
- **A compositor for each thread.** Rejected in [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md): the person could not step in beside the Agent.

## Consequences

- Fulcrum's start no longer waits for a display, and a workspace no longer takes its size from one.
- The lock, the shares, and the stop control have to hold on a machine with nobody at it.
- The person's own machine gains this too: a thread can have a workspace larger or smaller than the display.
