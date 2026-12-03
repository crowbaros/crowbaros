# A thread waits on what happens on the machine

**Status:** accepted on December 3, 2026, by Jim Martin. It follows from [ADR 0048](0048-the-agent-is-a-user-of-the-os-in-its-own-right.md), and it settles part of the vision's question of what starts a thread.

To iterate, the Agent acts, waits for what comes of it, and looks. It has no way to wait. It can sleep and look again, which costs a Model's turn each time and misses what happened in between.

These are the facts as read on `main` on December 3, 2026.

- **Fulcrum tells the shell what changes on the desktop**, over the shell's control channel. Nothing tells Lever, apart from what a snapshot shows when Lever asks.
- **Base runs a notification service**, and runit knows when a service starts or fails.
- **A harness is not sent anything between turns.** It hears from Lever when a turn starts.
- **A schedule is decided in the vision and not built.**

## The decision

- **Lever is where a thread hears of an event.** It gathers them: from Fulcrum, a window that opens, closes, or draws; from the thread's own processes, one that ends, and how ([ADR 0050](0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md)); from Base, a service that starts or fails, and a notification that arrives; a file that changes in the thread's project; and the clock.
- **A thread can wait in a turn.** A tool returns when the event comes or the time runs out.
- **A thread can wait between turns.** Its next turn starts when the event comes, and the turn is told which.
- **An event says no more than the desktop context would.** That a window opened, never what it holds. That a notification came and from which app, never its text.
- **A wait that outlasts its turn is an act the harness asks about**, by the thread's mode, as any tool that changes something is.
- **The person sees every wait.** Each is listed in the Agent's surface with its thread, and the person can end it there. A turn it starts shows in the mark as any turn does.
- **A wait cannot spin.** A thread's waits are bounded in number, and in how often one may start a turn.
- **An event starts a new thread only where the person set that up**, as they set up a schedule.

## Considered Options

- **Sleep and look again.** Nothing to build. Rejected: each look is a Model's turn, and what happened between two looks is lost.
- **The session bus, read by the harness.** Rejected: it carries what apps say to each other, with nothing to bound it and nothing to hold back a window's contents.
- **Events pushed to the harness as its tool protocol allows.** Rejected: harnesses differ in what they take, and none starts a turn on one.
- **A wait that outlasts its turn with nothing asked.** Rejected: it is the Agent setting itself to work later, with nobody there, and the person should know.

## Consequences

- Lever gains the gathering of events, the wait tool, the waits kept with each thread, and the starting of a turn from one.
- Fulcrum sends Lever what changes, on the wire [ADR 0047](0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md) decided.
- The Agent's surface gains the list of waits.
- A schedule is a wait on the clock, and is built with the rest.
- The vision's question of what starts a thread is narrowed: something that happens on the machine does. A call from outside it is still open.
- Left for the spec: the events' names, the bounds, and whether a notification's text may be heard under a share.
