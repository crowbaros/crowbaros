# A thread's Chromium has a profile of its own, kept until the thread is deleted

**Status:** accepted on December 5, 2026, by Jim Martin. It says how [ADR 0047](0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md) gives a Chromium a thread starts the flag that puts its pages in its tree, and keeps the person's own Chromium without it.

ADR 0047 decided that a Chromium the Agent starts has its pages in its tree, and the person's own does not. Chromium puts a page's content in its tree only when started with `--force-renderer-accessibility`, which slows every page. Base's Chromium wrapper was to add the flag only when a thread started it. What a second start does while the person's Chromium runs had been read, not tried.

These are the facts as seen on December 5, 2026, in a lab guest on Base's image, with Chromium 158 and Fulcrum serving two thread sockets.

- **A start with a profile already in use is handed to the process that holds it.** A thread's Chromium started on its own socket, with the flag, and with the person's profile, printed "Opening in existing browser session." and exited. Its page opened as a window of the person's process, on the person's socket and workspace, and that process still ran without the flag.
- **A start with a profile of its own is a process of its own.** On a thread's socket, its window is the thread's, in its Agent's workspace, and the thread reads the page's document, heading, and button in its tree with no share.
- **A profile shared by two threads hands one thread's windows to the other.** A second thread's start with the first thread's profile opened as a window of the first thread's process, and so was the first thread's.
- **One profile is never in two processes.** With the person's Chromium stopped so that it could not answer, a thread's start with the person's profile waited, then ended the person's browser and took the profile.
- **Lever sets `CROWBAR_THREAD_ID`** on each thread's harness and on everything that harness starts, beside the thread's `WAYLAND_DISPLAY`. `crowbar` and the root helper read it already.
- **A thread ID is `t-` and hex digits**, a plain name for a directory.

## The decision

- **A thread's Chromium has a profile of its own**, one for each thread, at `~/.local/state/crowbaros/threads/<thread>/chromium`, made the person's alone.
- **It is kept while the thread is.** It lasts across turns and restarts, so a sign-in the person makes in the Agent's window stays with that thread. Archiving a thread keeps it. **Lever removes `~/.local/state/crowbaros/threads/<thread>` when the thread is deleted**, after its processes have ended.
- **It holds none of the person's sign-ins.** It starts empty. Where the Agent is stuck at a sign-in, the person signs in in its window, and that sign-in is the thread's alone.
- **Base's wrapper tells a thread's start by `CROWBAR_THREAD_ID`.** With it set, the wrapper starts Chromium with the thread's profile and `--force-renderer-accessibility`. Without it, the person's Chromium starts as before, with neither. An ID that is not a plain name starts nothing.

## Considered Options

- **The person's profile, with the flag.** Rejected: the start is handed to the person's running Chromium, so the page lands on the person's desktop and has no tree.
- **One profile for every thread.** Rejected: two threads at once would hand one's windows to the other.
- **A profile in the person's runtime directory, gone at reboot.** Nothing to clean up. Rejected: it costs memory while it lasts, and a sign-in is lost at each reboot.
- **A profile thrown away when that Chromium exits.** Rejected: nothing a thread or the person did in its browser would last from one start to the next.
- **A copy of the person's sign-ins.** The Agent would be signed in everywhere the person is, without being asked. Rejected: it hands over every account at once, Chromium encrypts those sign-ins with a key in the person's keyring, and the files are copied while the person's Chromium writes them.
- **The thread's socket as the sign**, a `WAYLAND_DISPLAY` in Fulcrum's thread directory. The flag would follow where the window lands. Rejected: the wrapper would name Base's directory, and the profile still needs the thread's ID, since a thread's socket is made anew.
- **The thread's control group as the sign**, which Fulcrum and the root helper take as authoritative. Rejected: a thread whose processes Lever could not place in a group would count as the person's, and it tells the wrapper no more than the ID it would read anyway.

## Consequences

- Every thread that starts Chromium keeps a profile on disk until it is deleted, with what Chromium caches.
- Chromium encrypts a thread's sign-ins with a key it keeps in the person's keyring, as it does the person's.
- A thread that somehow has no socket of its own starts its Chromium, with the flag, on the person's socket, as any window it opens would be.
- `CROWBAR_THREAD_ID` is no wall. A program of a thread can clear it, and a program of the person's can set it. A thread that names a profile of its own choosing with `--user-data-dir` gets that one, as Chromium takes the last it is given. What a share holds against is unchanged: an Agent that is mistaken, not a program set on getting round it.
- A Chromium a thread starts never ends the person's: they never share a profile.
- Lever gains `--thread-files`, a directory with one directory for each thread's own files.
