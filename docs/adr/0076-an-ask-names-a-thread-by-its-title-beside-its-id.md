# An ask names a thread by its title beside its ID

**Status:** accepted on December 10, 2026, by Jim Martin. It amends [ADR 0074](0074-the-root-helper-sends-an-act-in-its-own-words-and-every-ask-says-what-it-is.md), whose fixed words named a thread by its ID alone. It came up during the ask card's design, [#720](https://github.com/crowbaros/crowbaros/issues/720).

These are the facts as read on `main` at `815035fb`.

- **An ask names a thread by its ID.** The line beneath the title of a thread's ask reads "Asked for by the Agent, in thread t-5c1a2e7b9d04", and a root allowance's title reads "Let thread t-5c1a2e7b9d04 act as root". The root helper learns the ID from the control group the caller runs in.
- **The person knows a thread by its title.** A Model writes each thread's title (`lever/src/service/titles.rs`, at most 80 characters), a person may rename a thread with up to 200, and the shell's thread list shows each thread by its title.
- **Fulcrum knows no thread's title.** The shell holds the thread list, and its control channel carries nothing of titles.

## The decision

- **An ask names a thread by its title and its ID**: "Asked for by the Agent, in thread “Set up the printer” · t-5c1a2e7b9d04". The title is in curly quotes and the sans face, and the ID follows in monospace. A thread with no title yet is named by its ID alone, as before.
- **A root allowance's title names the thread by its title**: "Let thread “Set up the printer” act as root". Its sentence keeps the ID: "While it is on, thread t-5c1a2e7b9d04 acts as root with no ask."
- **The shell tells Fulcrum a thread's title** over its control channel, with `thread_title`: for each thread whose ask waits, again when one of those titles changes, and before it asks for a thread's root allowance. An empty title says the thread has none.
- **Fulcrum takes a title of at most 200 characters**, the most Lever takes, makes each run of white space one space and each curly double quote straight, so the only curly quotes on the card are its own, and draws it escaped like every other text on the card. It keeps the last 64 titles it is told.
- **A title that changes while its ask shows sets the card again**, and the half-second wait starts afresh, as for any change to what the card shows.

The rest of ADR 0074 stays. The title is the one text on the card that is neither a fixed phrase nor a value the root helper sends, and it never takes the ID's place.

## Considered Options

- **Keep the ID alone.** Rejected: the person knows a thread by its title, and an ID alone does not tell them which thread asks.
- **The title alone, with no ID.** Rejected: a Model writes the title from the thread's conversation, and what the Agent reads can steer it, so two threads can share a title and one thread's title can pose as another's. The ID is the name the root helper vouches for.
- **The root helper sends the title with the act.** Rejected: the root helper knows a thread only by its control group, and Lever, which holds the titles, runs as the person, so the title would still be the person's account's word. The shell already holds the thread list and talks to Fulcrum.

## Consequences

- **The shell** sends `thread_title` (`apps/shell/src/agent/controller/fulcrum.rs`), and its tests check when.
- **Fulcrum** takes `thread_title` (`compositor/src/ask/authority.rs`), and the shell's control channel gains the message in [`compositor/tests/fixtures/shell-control/`](../../compositor/tests/fixtures/shell-control/README.md), which the tests at both ends read.
- **A steered title can mislead**, within its quotes: it can say anything in 80 characters. The ID beside it, in monospace, is the name to trust, and the act itself is in the rows.
- **The [glossary](../../GLOSSARY.md)'s ask** says the line beneath names a thread by its title beside its ID.
