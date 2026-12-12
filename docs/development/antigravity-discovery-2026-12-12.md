# Antigravity terminal sessions in Lever

On December 12, 2026 UTC, the official Antigravity CLI 1.5.28 and
1.5.29 saved conversations started with `agy --print`. Lever found
them without an explicit watch path. Each run used synthetic prompts,
temporary projects and the [existing sign-in](antigravity-authenticated-2026-12-12.md).
All Model calls went through the CLI.

## Finding a session

The CLI wrote conversation files under `antigravity-cli/conversations`
in its settings folder. An empty session could have a file there even
though `session/list` returned no sessions. After a terminal exchange,
the list included the session ID, working directory, title and update
time. Loading it with `session/load` replayed the person's message and
the answer. Lever watches the directory and asks the CLI what to show.

## Continuing a thread

| Check | Result |
| --- | --- |
| A conversation saved before Lever started (1.5.28) or while it ran (1.5.29) | One idle thread appeared in the project folder in Ask first. Opening the thread showed both sides of the exchange. |
| A follow-up through Lever | Turn two returned the code given in the terminal, without the follow-up supplying it. |
| A terminal conversation in a second project | A second thread appeared with its own message and answer. |
| Restart Lever | Both thread IDs stayed the same. Their records contained two turns and one turn respectively. |

With 1.5.29, two instances used **the same project** and different
settings folders. One conversation started through `agy --print`, the
other through `agy acp --gemini-dir`. Each appeared once, under its own
instance. Each recalled only its own code and kept both turns after a
restart. The folders shared the desktop sign-in.

The checks ended the terminal exchange before opening the thread.
They did not exercise simultaneous edits to one conversation, separate
accounts, the graphical guest or native Swarm workers.
