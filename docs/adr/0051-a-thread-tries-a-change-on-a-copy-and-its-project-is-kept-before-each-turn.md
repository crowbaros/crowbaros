# A thread tries a change on a copy, and its project is kept before each turn

**Status:** accepted on December 3, 2026, by Jim Martin. It follows from [ADR 0048](0048-the-agent-is-a-user-of-the-os-in-its-own-right.md), and it settles the vision's question of how a thread is taken back. [ADR 0054](0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md) adds a per-thread root allowance alongside system copies, changing the option turned down below.

The Agent cannot try. A change to the system is made for real or not at all, behind an ask each time. The vision says a person can take a thread back to before any of its turns, and nothing is built that does it.

These are the facts as read on `main` on December 3, 2026.

- **Base can snapshot the system.** Its root is Btrfs. `crowbar-snapshots` makes a read-only snapshot of the system, and a restore makes a writable copy of one and selects it for the next boot ([ADR 0045](0045-base-keeps-home-outside-system-snapshots.md)).
- **The person's home is outside those snapshots**, in a subvolume of its own.
- **Changing a snapshot takes the person's password and a line typed at a terminal.**
- **A snapshot of a subvolume is made at once.** A copy of a plain folder shares its blocks with the original, and takes longer the more files it has.
- **An undo is each harness's own**, where it has one, and git covers only what a repository tracks.

## The decision

### Taking a thread back

- **Lever keeps a thread's project as it was before each turn.** It needs no git. Lever makes a project a subvolume where it can, so that keeping it costs nothing.
- **Taking a thread back to before a turn puts its project back** as it was then. The harness starts a new session and is given the thread up to that turn, as when a thread changes harness.
- **Taking back is the person's act.** What the person changed in the project since goes too, and they are told before it is done.
- **A system snapshot is taken before a turn's first act as root.** Putting the system back is a restore at the next boot, as ADR 0045 has it.
- **What is not kept is said.** A file a thread changed outside its project, and anything that left the machine, cannot be taken back. The thread's record says which of a turn's acts those were.
- **What is kept is bounded**, and the oldest goes first.

### A copy to try on

- **A thread can make a copy of its project and work there**, and several side by side, to try more than one way and keep the best. Bringing a copy's result into the project is the thread's ordinary work.
- **A thread can make a copy of the system**: a writable snapshot of the running system, entered as a container, with the thread's project inside it. It is made at once. It shares the running kernel and starts no services.
- **Making a copy raises no ask.** It changes nothing.
- **In a copy the thread acts as root with no ask.** Root inside the copy holds no power outside it.
- **A copy is the thread's.** It is thrown away when the thread says, or when the thread ends. A thread's copies are bounded in number and in size.
- **One ask brings a change to the real system.** Lever records each act a thread makes as root in a copy. When the thread asks to make the change for real, Fulcrum shows the person those acts in one ask. On a yes a system snapshot is taken, and the root helper runs the acts in order. It stops at the first that fails and says which.
- **Later, a copy can be booted in a virtual machine**, for a change that has to boot: a kernel, a driver, or a service.
- **It is room to try, not a wall.** A copy holds against a mistake, as a share does.

## Considered Options

- **A virtual machine for every copy.** Anything could be tried. Rejected as the first step: seconds to boot and real memory for each try, when most tries need neither.
- **A container and never a virtual machine.** Rejected: a change that has to boot could not be tried, and would stay an ask on the real system.
- **The copy becomes the system at the next boot**, as a restore does. What ran is exactly what the person gets. Rejected: it needs a reboot, and whatever changed on the real system since the copy was made is lost.
- **Root with no ask on the real system, for one thread.** The fastest. Rejected: putting it back takes a reboot.
- **A snapshot of the whole home before each turn.** Everything a thread touched would be kept. Rejected: putting it back would undo the person's own work and every other thread's.
- **Each harness's own undo, and git.** Nothing to build. Rejected: uneven between harnesses, nothing for a thread with no repository, and nothing for what git ignores.

## Consequences

- Lever gains the keeping of a project before each turn, the take-back, the copies of a project, and the record of acts as root in a copy.
- Base gains a way to make a copy of the system and enter it. The root helper, still to be built, gains the running of a list of acts behind one ask.
- Fulcrum's ask shows a list of acts, not one.
- An act run again on the real system may not do what it did on the copy. The snapshot taken first is what puts that right.
- A thread with no project has nothing kept.
- The vision's question of how a thread is taken back is answered. What can never be taken back is still open.
- Left for the spec: how a copy is entered so that root inside holds no power outside, what of the network a copy has, how many turns are kept, and how a copy's size is bounded.
