# A thread moves to another harness between turns, and is given the thread so far

**Status:** accepted on December 5, 2026, by Jim Martin. It follows from [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md), which keeps Lever's own record so that a thread can change harness partway, and from [ADR 0062](0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md), which gives a person more than one harness instance.

[ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) says a thread can change harness, and that the new harness "starts a new session and is given the thread so far". It does not say when a thread may move, what it keeps, or what becomes of a thread whose harness is gone.

These are the facts as read on `main` on December 5, 2026:

- **A thread's Model changes between turns.** While a turn works, the change is refused, and the Agent's surface says so.
- **Lever already hands a new session the thread so far.** When a thread moves to a project folder, the new session gets the earlier turns from Lever's record as text: the opening turn and the newest ones, within a fixed size, with a line saying how many were left out.
- **Each thread has a harness process of its own** ([ADR 0050](0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md)). An idle thread's process is stopped, and Lever picks the session up from the harness's own history at the next message.
- **A change of harness sends the desktop context afresh** ([ADR 0044](0044-lever-sends-desktop-context-as-deltas-and-fulcrum-enforces-shares.md)).
- **Lever lists a session it finds in a harness's own store** as a thread, when the person started it by hand.

## The decision

- **A thread is on one harness instance at a time.** The person picks it with the Model before the first message, and it stays until the person moves the thread.
- **A thread moves only between turns.** While a turn works the move is refused, as a change of Model is. The person stops the turn first if they mean to.
- **A move is a pick.** In the Model picker the person picks a Model of another instance, and the thread's next turn runs there. Its effort is kept where the new Model has that level, and is the Model's own otherwise.
- **The new harness starts a session and is given the thread so far**, from Lever's record, as text, as when a thread moves to a project folder. The old harness's own reasoning, the state of its tools, and the rules a request answered with "always" do not move.
- **Two instances of one harness that share a config folder pick up the same session.** The session is in that folder, so nothing is handed over.
- **The mode never loosens by a move.** A thread keeps its mode where the new harness has it. Where it has not, the thread goes to that harness's mode that asks before every act.
- **What is the thread's stays:** its record, its project, its shares and allowances, its waits, and its workspace.
- **The thread shows the move** as a line of its own, and Lever keeps it in the record.
- **A thread whose instance is off or removed stays, and can be read.** Nothing starts a turn on it. Its message box says why and offers the picker, and a move brings it back to work.
- **With no instance on**, the Agent's surface says so and offers Lever Settings.

## Considered Options

- **A thread keeps its harness for life.** The least to build. Rejected: the vision says a thread can change harness partway, and a person who runs out of one Model's allowance would start again from nothing.
- **Always hand over as text**, even between two instances that share a config folder. One rule. Rejected: it throws away a session the harness can pick up whole.
- **A move during a turn stops the turn first.** One step fewer. Rejected: a Stop is the person's own act, with effects of its own on what waits, and a pick should not carry them.
- **A summary a Model writes.** It would fit more of a long thread. Rejected: it costs a turn before the person's own, and nobody can see what it left out.
- **Carrying the old harness's own history across.** Rejected: every pair of harnesses would need a converter, kept working against two programs we did not write.
- **An instance cannot be switched off while a thread is on it.** Nothing is left stranded. Rejected: the person would have to move or delete every thread before changing a setting.

## Consequences

- A long thread loses its middle at a move: the new harness sees the opening turn and the newest ones.
- The session a thread left stays in the old harness's store. Lever must not list it again as a session started by hand.
- A wait that comes due while its thread's instance is off starts no turn.
