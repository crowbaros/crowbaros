# A Model writes a thread's title, in a run of Lever's own on a harness the person has

**Status:** accepted on December 5, 2026, by Jim Martin. It follows from [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md), under which CrowbarOS holds no sign-in to a Model and Lever keeps the record of every thread, and from [ADR 0062](0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md), which gives the person Lever Settings.

The thread list shows each thread's title. A title was the first line of the thread's first message, cut at 80 characters, unless the thread's harness gave its session one. The person could not change it, and a long thread kept the title of its first line however far it went from it.

These are the facts as read on `main` on December 5, 2026:

- **OpenCode titles its own sessions.** It writes a title with a small Model of its own choosing after the first message, and says so over the Agent Client Protocol. Lever takes that title.
- **Claude Code titles no session Lever drives.** A Claude Code thread kept its first line.
- **Lever has no Model.** It calls a Model only through a harness the person has set up and signed in ([ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md)).
- **A harness can be started for one purpose and stopped.** Lever does so to read an instance's Models. Claude Code can be told to save no session.

## The decision

- **A thread's title is the person's, a Model's, or its harness's, in that order.** The person names a thread in its row. A Model writes a title when the person asks, and for a new thread's first title where its harness writes none. The harness's own title for its session stands only until one of the other two is given.
- **A Model writes a title in a run of Lever's own.** Lever starts a harness process for the one title, opens a session in it that is no thread's, gives it one prompt, and stops it when the answer is in. Nothing the run says reaches a thread's record.
- **The run is there to answer, and is given as little as its harness allows.** It is given none of CrowbarOS's tools. Claude Code is started with none of its own tools and none of the person's tool servers. Anything a run asks to do is refused, and ends it with no title. It ends after 90 seconds.
- **The run leaves no session behind where the harness allows.** Claude Code is started so that it saves none and runs none of the person's hooks. A harness that can delete a session deletes the run's. Discovery never lists a run's session as a thread.
- **The person says which harness instance and Model write titles**, in Lever Settings, and Lever keeps it in its settings file. With nothing set, the thread's own harness writes the title: on its small Model where Lever knows one, which is Claude Code's Haiku, and on the thread's own Model otherwise. When the instance the person set is off, removed, not installed, locked, or a version Lever does not support, the thread's own harness writes it. An instance that is not signed in is tried all the same, since it may still have a Model to offer. A run that starts and then fails writes no title, and Lever tries no other harness.
- **A new thread gets a first title from a Model where its harness writes none.** Claude Code titles no session Lever drives, so a Model writes the title as the thread's first message is sent. A program that speaks the Agent Client Protocol may title its own sessions, so Lever waits: when the thread's first turn ends done with the title still the first line of the message, a Model writes it. OpenCode titles its own sessions, and there a Model writes a title only when the person asks.
- **The prompt carries the thread's first message and its newest turns**, 8,000 characters at most, quoted as something to read. Lever keeps the first line of the answer, up to 80 characters.
- **Asking for a title holds nothing up.** Lever answers the request at once, and the title, or that none was written, comes after as an event. A Stop or a message sent meanwhile never waits on a Model.
- **The person hears why a title they asked for was not written.** A first title that does not come leaves the thread its first line, and Lever's log says why.

## Considered Options

- **The thread's own Model, always.** Nothing to set, and always signed in. Rejected as the only way: a title would be written by the largest Model a person uses, for every new thread.
- **A turn in the thread's own session** that asks for a title. No second process. Rejected: the question and its answer would be in the thread, the thread's harness would have to be running, and a thread at work could not be titled.
- **The harness's small Model with no setting.** Less to build. Rejected: a person with two accounts could not say which one a title is spent on.
- **A Model CrowbarOS calls itself.** One way for every harness. Rejected: CrowbarOS holds no sign-in to a Model ([ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md)).
- **A first title from a Model on every harness, with the first message.** One rule. Rejected: OpenCode would write a title and Lever a second, and so would any program that titles its own sessions.
- **No first title on a program that speaks the Agent Client Protocol**, since it may write its own. Rejected: one that writes none would keep its first line until the person asked.
- **A one-off command for each harness**, such as its print mode. Simpler for Claude Code. Rejected: each harness would need its own way in, and a program that speaks only the Agent Client Protocol has none. The run goes through the same adapter a thread does.

## Consequences

- A new Claude Code thread starts a second, short Claude Code process, and spends a few hundred of the account's tokens on its small Model. A new thread on a program that speaks the Agent Client Protocol and titles nothing does the same once, on the thread's own Model unless the person set another.
- A thread on such a program keeps its first line as its title until its first turn ends, and for good if that turn fails or is stopped, unless the person asks.
- A title's run sends the start and the newest part of a thread to the Model that writes it. When the person sets another instance for titles, that is another account, and may be another provider.
- A harness that cannot delete a session, and has no way to save none, keeps the run's session in its own history. So does one whose run is cut short when Lever stops. Lever lists neither as a thread.
- A harness that takes long to start makes a title take as long.
- A harness other than Claude Code keeps its own tools in a title's run. What it lets a session do without asking, such as reading a file, a run could do if what the thread says led the Model to. Lever refuses what the run asks for and cannot refuse what it does not ask for.
- Lever's settings file gains `titles`, and its protocol gains `rename`, `regenerate-title`, and `set-title-model`.
