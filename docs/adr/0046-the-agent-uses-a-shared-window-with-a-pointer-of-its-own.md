# The Agent uses a shared window with a pointer of its own, and reads it as text where it can

**Status:** accepted on December 2, 2026, by Jim Martin. It settles how Fulcrum gives the Agent a pointer, a keyboard, and workspaces, which [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) left to a later record. It changes rule 1 of [ADR 0015](0015-our-own-compositor-on-smithay.md) for a thread's programs, one line of [ADR 0044](0044-lever-sends-desktop-context-as-deltas-and-fulcrum-enforces-shares.md), and adds a bus to what [ADR 0041](0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md) gives every app. [ADR 0047](0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md) puts both doors on one Wayland wire, and has Fulcrum hold the tree. [ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md) lets the Agent take an app's action through the tree, and [ADR 0050](0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md) gives each thread the harness process its socket is set on.

A person shares a window with the Agent and the Agent can look at it. It cannot act in it. A person with a terminal open, in a directory, signed in to another machine, with a program running, cannot hand that terminal to the Agent. The [glossary](../../GLOSSARY.md) already counts the use of a window among what a share gives, and the [vision](../VISION.md) promises the Agent hands of its own. Neither is built. Fulcrum has one keyboard and one pointer, and no way for Lever to send input.

The question was whether computer use, a picture in and a pointer and keys out, is the way to give the Agent a window, or whether something better exists.

These are the facts as read on December 2, 2026. What is said of other programs comes from reading their source at that date. None of it was run against Fulcrum.

- **Computer use is the only way that works on every window.** Any other way needs the app's help, and most apps give none.
- **No harness does it on Linux** ([ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md)). The tools have to be Lever's.
- **Reading a picture is the weak half.** Keys typed into a terminal arrive exactly. What the terminal answers comes back as a picture of text, which costs more with every look and shows no scrollback.
- **Apps do not take a second seat.** GPUI, which every first-party app is built on, keeps only the last seat it is told of, so a second one would stop the person's own keyboard reaching our apps. Chromium listens to the first seat alone. foot and GTK 4 take every seat.
- **Apps do take input through their one seat while another window is active.** GPUI, foot, GTK 4, Qt 6, and Chromium act on which window has the keyboard, not on which the compositor calls active.
- **One process holds the keyboard in one window.** Each of those apps keeps a single keyboard focus for a seat. Two windows of one process cannot be typed in at once by two hands.
- **The standard input protocols say less than we need.** The virtual keyboard and virtual pointer protocols, and libei, deliver to whatever the seat has focused. None can name a window, say that an event was refused, say when the app has drawn its answer, or take plain text.
- **foot hands over its text.** Its `pipe-visible` and `pipe-scrollback` key bindings write the screen or the scrollback as plain text to a command the configuration names. It has no other way to read it, and the command is not told which window it came from.
- **The accessibility bus is one step away.** `at-spi2-core` is already in the image, brought in by Chromium and the portal's GTK backend, and nothing starts it. GTK and Qt apps offer the tree of their controls once it runs. GPUI gained a tree upstream in May 2026, and our copy is older.

## The decision

Computer use is the floor. Reading is done better wherever an app allows it. Acting is always done by the Agent's pointer.

### The use share

- **A use share is its own share, and the stronger one.** A window shared to be seen is never typed in. A use share gives the Agent's pointer that window, and gives captures of it and the tree of its controls as well.
- **For once is one turn.** A use share sent with a message lasts until that turn ends. As an allowance it lasts for the thread, and ends as a capture allowance does.
- **The share is the yes.** Under a live use share the Agent's input raises no request and no ask, in any mode. That includes what it types into the person's own shell. Fulcrum is the one gate, as it is for captures.
- **The use of a display is the use of every app's window on it**, those there now and those that open or move there later, on the workspace that was showing when the share was granted. It is never the bar, the Agent's surface, an ask, or the lock screen.
- **YOLO mode gives the use of any app's window without a share**, as it gives captures and the clipboard, and with the same limits.
- **One thread at a time has its hands in a window.** A second thread is refused until the first lets go.

### The Agent's pointer

- **Fulcrum holds one Agent's pointer for each thread**: a pointer, a keyboard, and a clipboard, with a place and a focus of their own, apart from the person's.
- **A use share limits where it can go.** The Agent's pointer can enter and focus the thread's own windows and the windows under a use share. Every other window is inert to it, and so is everything the shell draws.
- **It reaches an app through that app's one seat.** Fulcrum sends the Agent's input to the window as the app's own keyboard and pointer, whether or not the person has that window.
- **The person wins.** A key or a click from the person in a window the Agent is using holds the Agent's input there until the person has been quiet for a moment, and the Agent is told the person stepped in. Having the window focused to watch does not hold it. Where the person and the Agent are in two windows of one process, the rule holds for the process, and the person's window shows as unfocused while the Agent has its turn.
- **Its clipboard is its own.** What the Agent pastes into a shared window is never the person's clipboard, unless the person shared that too.
- **It works out of sight.** The Agent may keep using a shared window after the person switches workspace or covers it.
- **A lock holds it in the person's windows.** While the desktop is locked the Agent's input into the person's windows is held. In the thread's own windows it goes on.

### What the person sees, and how they stop it

- **Fulcrum draws the Agent's pointer and keeps an outline on the window in use** for as long as the Agent's input is live there. The mark shows it too.
- **On screen, the Agent moves at a pace a person can follow.** The pointer glides to its target and text arrives at a fast typist's rate. Out of sight it goes at full speed.
- **One control stops the Agent's hands everywhere.** A key binding, and a control on the mark, hold all of the Agent's input and interrupt the turn at work. The shares stay, so the next message carries on.

### One core, two doors

The limits above are written once, in Fulcrum, around the Agent's pointer. Two doors open onto it.

- **Lever's door is ours.** Its ops name a window, take a place in the pixels of the capture the Agent was given, and take plain text. Each one answers: done, or refused and why. An op can wait until the window has drawn its answer and return the capture. Lever's tools for the harness follow the shape Models already know: capture, click, double click, drag, scroll, type, key, wait, and zoom.
- **The other door is the standard protocols**, for the other programs a thread runs: the virtual keyboard and virtual pointer, a list of windows, a way to put the keyboard in one, and capture. Each is held to the same shares. They can refuse nothing aloud, so a program using them learns less than Lever does.
- **Only a thread's programs find that door.** Lever gives each thread a Wayland socket of its own. A window opened through it is that thread's, and the standard input protocols exist nowhere else. An app the person starts gets no virtual input.
- **libei waits for a harness that needs it.** It would be a third door onto the same core.

### The Agent's own windows

A window a thread opens lives in the Agent's workspace, and it stays that thread's to use, without a share, wherever it sits. The person can go there to watch, or bring the window beside their own to follow along.

### Reading better than a picture

- **A terminal is read as text.** Base binds two chords in foot's configuration to its pipe bindings, aimed at a helper that hands the text to Lever. The Agent's keyboard presses the chord in a foot window it may use. Lever knows which window it asked, since foot does not say.
- **Base starts the accessibility bus**, and Lever reads the tree of a window the Agent may see: each control's name, its role, its text, and where it sits in the window. Any share that lets the Agent see a window covers its tree.
- **The tree is for reading.** The Agent acts with its pointer, at the place the tree gives. Then the outline, the pace, the person winning, the lock, and the stop control hold in one place.

### What a share holds against

A harness runs as the person. Shares hold against an Agent that is mistaken, not against a program set on getting round them. That is the footing captures stand on already. The accessibility bus is the same: once it runs, any program the person starts can read another app's tree.

### What is built, and when

The work starts now, beside Milestone 3, in this order. Each step ends in something a person can use.

1. **Hands on a shared window.** The Agent's pointer, the use share, Lever's door and tools, in a window on the workspace the person is looking at. With it come the drawn pointer and outline, the person winning, the stop control, the pace, the Agent's clipboard, and the lock rule.
2. **Terminal text**, from foot.
3. **The tree**: the accessibility bus in Base and the tool that reads it.
4. **The standard door**: a socket for each thread, and the protocols on it.
5. **Out of sight**: Fulcrum draws what is off screen. The Agent's workspace, the windows a thread opens, and the use of a window the person has looked away from.
6. **YOLO mode for use**, when YOLO mode has its switch.

## Considered Options

- **Computer use alone.** One way for every app. Rejected: a terminal and every app full of text would be read as pictures for good.
- **Only what apps offer of themselves**, a tree or a channel, with no pointer. Rejected: foot and most apps would be out of reach.
- **The Agent takes the person's pointer and keyboard.** Rejected in [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md): the person waits while the Agent works.
- **Sharing a window always gives its use.** Fewer controls. Rejected: the person could show the Agent nothing without handing over the keys.
- **An ask, or a request, for each act.** Rejected: nobody answers one for every click. A request for each turn was rejected too: the share already says what the person gave.
- **The standard protocols alone.** Any tool written for Wayland could then drive a window. Rejected: an event Fulcrum drops would vanish, and the Agent would go on typing into nothing and read a window that had not changed.
- **Our own ops alone.** Rejected: nothing but Lever could ever drive a window, and the tools people already have would need rewriting.
- **A second seat shown to every app.** The clean way on paper. Rejected: our own apps would stop hearing the person, and Chromium would not hear the Agent.
- **Virtual input for any app, as on other desktops.** Rejected for now. A harness that ran such a tool in its own shell would type into the person's window with no share. Whether the person's own scripts may send input is a later record.
- **A program of ours between every terminal and its shell**, keeping the text. It would serve any terminal. Rejected for now: it sits in the path of every shell the person opens, and foot's own bindings give the same text.
- **Our own terminal.** The cleanest channel. Rejected for now as far more work. The default terminal is still an open question in the vision.
- **The Agent acts through the tree.** Surer than aiming at a pixel. Rejected for now: such an act goes straight into the app and round Fulcrum, so every rule above would be written a second time in Lever.
- **Hands stay Milestone 6.** Rejected: using an app is too large a part of what the Agent is for to wait behind an installable image.

## Consequences

- Fulcrum gains a second pointer and keyboard for each thread, a clipboard for each, input ops on the Agent socket, a drawn pointer, a standing outline, a socket for each thread, and four kinds of standard protocol it has never offered. With step 5 it draws workspaces that are off screen.
- [ADR 0015](0015-our-own-compositor-on-smithay.md) said the compositor offers no virtual keyboard or pointer to an app. That holds for every app the person starts. A thread's programs get them. Fulcrum's test that keeps libei out of the binary stays until a record brings libei in.
- [ADR 0044](0044-lever-sends-desktop-context-as-deltas-and-fulcrum-enforces-shares.md) left every tool that changes something on request. Lever's input tools are allowed as the capture tools are, since Fulcrum's share is the gate.
- Lever gains the input tools, a tool that reads a terminal, and a tool that reads a tree. An input tool called without a use share waits on a share card in the Agent's surface, as a capture does.
- The shell gains the use switch beside the share controls, the control on the mark, and its key binding.
- Base gains the accessibility bus in the session, the chords in foot's configuration, and the helper they call. A person who changes those chords loses terminal text.
- The person and the Agent cannot type at once in two windows of one process. Two foot windows are two processes, unless foot runs as a server.
- Terminal text has no scrollback while a full-screen program is up in foot, and no other terminal has it at all.
- Chromium keeps a page's content out of its tree unless started with a flag that slows it. That flag is not set.
- Our own apps offer no tree until their copy of GPUI is brought up to one that has it.
- The vision's Milestone 6 is built ahead of its number.
- Left for the spec: how the use switch looks, which key stops the Agent's hands, the exact pace, and what the mark calls it.
