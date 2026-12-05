# A Stop holds every wait until the person's next message, and the waits are kept

**Status:** accepted on December 4, 2026, by Jim Martin. It follows from [ADR 0052](0052-a-thread-waits-on-what-happens-on-the-machine.md), and keeps a Stop what [ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md) made it.

A thread can set a wait that outlasts its turn: its next turn starts when the event comes ([ADR 0052](0052-a-thread-waits-on-what-happens-on-the-machine.md)). A schedule is a wait on the clock. Without a rule, a wait set before a Stop would start a turn after it, with nobody having asked for one.

These are the facts as read on `main` on December 4, 2026.

- **A Stop ends a thread's turn and holds what comes after it.** Lever stops the turn, withdraws its requests, and drops the messages that wait behind it. A turn the harness begins by itself after a Stop is stopped as it begins, until the person's next message.
- **The global Stop holds the Agent's hands.** The mark's Stop and Super+Escape stop every thread, and Fulcrum refuses the Agent's input everywhere until the person's next message. The shares and allowances are kept, so that message carries on with no new share.
- **A wait within a turn ends with its turn**, and a Stop ends it at once.
- **Any program the person runs can reach Lever's person socket**, a thread's own processes too. A terminal is a client of the same threads as the Agent's surface.

## The decision

- **A Stop holds the waits of every thread it stops.** A Stop of one thread holds that thread's waits. The global Stop holds every thread's.
- **A held wait starts no turn.** An event that comes while it is held, and a time that passes, start none later either: nothing runs after the person said stop.
- **The person's next message to a thread lifts the hold on that thread's waits**, and only that thread's. It may come from the Agent's surface or from a terminal. A message sent from inside a thread's control group lifts no hold, so a thread cannot undo the person's Stop.
- **The waits are kept**, as the shares are. A Stop ends none. The Agent's surface lists each as held, and the person ends one there.
- **A hold outlasts a restart** of Lever or the machine. Lever keeps it in the thread's record with the waits.

## Considered Options

- **A Stop ends every wait.** Rejected: the person stopped a turn, not the work they set up. Setting each wait again takes a turn of the Model, and in Ask first a yes for each.
- **A Stop holds nothing.** Rejected: the Agent would start work again after the person told it to stop, with nobody there.
- **A held wait keeps what came, and starts a turn for it when the hold lifts.** Rejected: the person's message is the next turn. Turns for old events would follow it, which nobody asked for.
- **Any message lifts every thread's hold**, as any message from the Agent's surface gives the hands back. Rejected: a message to one thread says nothing of another's waits.
- **Only a message from the Agent's surface lifts the hold**, as only the surface gives the hands back. Rejected: the terminal is the person's too, and a turn it sends would run with the thread's waits still held for no reason the person can see there.
- **Any message on the person socket lifts the hold.** Rejected: a thread's background process could send one, and undo the Stop.

## Consequences

- Lever keeps a hold with each thread's waits, and its record says when one was held and lifted.
- Lever reads the control group of the process that sent a message, as the root helper does for an act ([ADR 0050](0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md)).
- The Agent's surface shows a held wait as held.
- A wait ends only when the person ends it, the Agent ends it, it was for once and its turn started, or its thread is archived or deleted.
