# CrowbarOS: vision

**Status:** accepted on November 24, 2026, by Jim Martin and Jason Alexander.
Proposed on November 23 by Jim Martin. It changes the vision they accepted on
November 18, 2026: what the Agent is made of, the milestones after the second,
and the open questions. That vision replaced the [substrate vision](archive/substrate-vision/README.md),
which replaced the [Fedora blueprint](archive/fedora-blueprint/README.md). The
decisions are [ADR 0030](adr/0030-crowbaros-starts-again-with-an-agent-at-the-persons-side.md)
and [ADR 0036](adr/0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md).
Jim Martin changed it on December 3, 2026: the Agent is a user of the OS in
its own right ([ADR 0048](adr/0048-the-agent-is-a-user-of-the-os-in-its-own-right.md)),
and what the rest is built on comes first. He changed it on December 5,
2026: the person sets up their harnesses in Lever Settings
([ADR 0062](adr/0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md)).
Terms are in the [glossary](../GLOSSARY.md).

## What CrowbarOS is

CrowbarOS is a small operating system on Void Linux with an agent built into it.

A person installs it and gets a bare desktop: our own compositor, a shell, a
handful of default apps, and the Agent. The Agent is not an app on the
desktop. It is part of the OS, the way the shell and the compositor are.

The Agent is a partner at the person's side. The person can reach it from
anywhere, at any time, with one gesture, and ask it for help with anything the
OS can do. Until they do, it stays out of the way.

CrowbarOS does not build the program that runs a model. The Agent works
through the harnesses a person already has, such as OpenCode, Codex, Claude
Code, and Pi. CrowbarOS gives every one of them the OS to work with: its
windows, its settings, its software, a pointer and a keyboard of the Agent's
own, and the person's other machines. The OS is the Agent's home, whichever
harness is at work.

The Agent is a user of the OS in its own right, as the person is. Whatever
the person can do on CrowbarOS the Agent can do, through the same action
underneath, and it has room of its own to try things. It has full power where
what it does can be undone, and waits for the person's yes where it cannot.

From there each person grows CrowbarOS into what they need, with the Agent's
help or by hand.

## What a person gets at install

| Part | What it is |
| --- | --- |
| Base | Void Linux, with runit and xbps, kept small, with everyday CLI tools (`git`, `gh`, `rg`, `fd`, `jq`, `curl`, `python3`, and standard archive/file utilities) and debugging tools ready for the person and the Agent |
| Compositor | Ours: a Wayland compositor named [Fulcrum](../compositor/README.md), written from the ground up with Smithay as its reference ([ADR 0015](adr/0015-our-own-compositor-on-smithay.md), [ADR 0028](adr/0028-the-compositor-is-written-from-the-ground-up.md), [ADR 0031](adr/0031-the-compositor-is-built-in-this-repository-again.md)) |
| Shell | The bar, launcher, dock, and wallpaper, from Jason Alexander's [design system](../DESIGN.md) and [shell](../apps/shell/README.md) |
| CrowbarOS apps | [Studio Settings](../apps/studio-settings/README.md) configures the desktop and hardware. [Files](../apps/files/README.md) manages files and archives, [Editor](../apps/editor/README.md) edits text, and [Viewer](../apps/viewer/README.md) opens images and PDFs. [Monitor](../apps/monitor/README.md) shows resource use, processes, and services. [Calculator](../apps/calc/README.md) does arithmetic, [Packages](../apps/software/README.md) manages Void software, and [Theme Studio](../apps/theme-studio/README.md) creates and switches themes |
| Upstream apps | Chromium browses the web, `foot` opens a terminal, and `mpv` plays video and audio |
| The Agent | Running from boot, one gesture away: Lever, the service that drives the harnesses, Lever Settings, where the person sets them up, a read-only `crowbaros` OS skill linked into each harness, and one harness, OpenCode, so the Agent works before the person installs another |

Nothing else is installed.

## The Agent

1. **Always reachable.** One gesture, Super+Space, brings the Agent up over
   whatever is on screen, in any app, on any workspace, and the same gesture
   puts it away. The compositor owns that gesture, so no app can take it or
   block it.
2. **Part of the OS.** Lever runs as a system service from boot, not in an
   app's window. The shell draws the Agent's surface, and the compositor draws
   every ask, above everything else.
   The person can also talk with the Agent from any terminal, at a console or
   over SSH: the terminal is a client of the same service, with the same
   threads.
   The Agent can do what the OS can do: open and arrange windows, change
   settings, install and remove software, work with the person's files, and
   run commands. Each of these is an action with a name. The shell, the
   default apps, and the person at a terminal call the same ones
   ([ADR 0049](adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)).
3. **One Agent, many threads.** A thread is one piece of work. Each has a
   harness and a Model, which the person picks as they pick anything else
   about it, and many threads work at once. The OS knows what is each
   thread's: its processes, its windows, and its copies
   ([ADR 0050](adr/0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md)). A thread needs no project: it
   starts as talk, and becomes a project when the work needs a place, with a
   folder or a git repository the Agent sets up.
   The Agent's surface is a drawer. It lists the threads and shows the one in
   front, and where a thread has subagents the person can look into each.
   Pinned, the drawer stays, and the windows are laid out beside it.
   The person can drag the drawer wider or narrower, and pop it out into a
   window of its own, laid out with their other windows.
   A person starts a thread from the drawer, from a terminal, from a
   schedule, or from a thing on the desktop: a window, a file, or a
   selection.
4. **The harnesses a person has.** Lever drives each harness through that
   harness's own protocol, and offers the person what it can do and no more.
   The harnesses bring their own tools, modes, subagents, and sign-ins, and
   CrowbarOS builds none of these again. A session the person starts by hand,
   by running a harness in a terminal, shows up as a thread too.
   Lever keeps its own record of every thread, so the person can read one
   whose harness is not running, and a thread can change harness partway.
   The person sets their harnesses up in Lever Settings: which are on, how
   each starts, and where a new thread begins. They may have several of one
   harness, each with its own sign-in
   ([ADR 0062](adr/0062-the-person-sets-up-their-harnesses-in-lever-settings-and-may-have-several-of-one.md)).
5. **Not intrusive.** The Agent's surface never comes up on its own. The
   Agent may work unseen on what the person set up: a long thread, a
   schedule, or a wait on something that happens on the machine
   ([ADR 0052](adr/0052-a-thread-waits-on-what-happens-on-the-machine.md)). A mark shows whenever it is working, looking, or waiting for the
   person, and that is how the person finds out.
   It does not look at the person's windows unless the person asks. A message
   sent from the drawer carries the desktop context: the windows' titles and
   apps and where they are, never what they hold. The person asks the Agent
   to look with a share, of the clipboard or a capture, for once or as an
   allowance for one thread.
6. **The person stays in charge.** The Agent acts with the person's
   permissions. Each thread works in a mode of its harness's own, as the
   person set it, from one that asks before every act to full access, which
   asks nothing for what the person's account can do. A harness's request is
   answered in the Agent's surface.
   What the OS guards is not the harness's to ask about. Before the Agent
   acts as root, in any mode, CrowbarOS makes it show what it will do and
   wait for the person's yes. A yes comes from the person's own hand, and the
   compositor can tell it apart from input an app or the Agent made. A person
   may give one thread a root allowance, or turn on one switch for the whole
   machine, YOLO mode, to let acts as root through without an ask and `sudo`
   take no password, for a time or until turned off; only a yes turns either
   on
   ([ADR 0054](adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md),
   [ADR 0073](adr/0073-yolo-mode-grants-passwordless-sudo-for-a-time-or-until-turned-off.md)).
   A person can take a thread back to before any of its turns. Lever keeps
   the thread's project as it was before each one
   ([ADR 0051](adr/0051-a-thread-tries-a-change-on-a-copy-and-its-project-is-kept-before-each-turn.md)).
7. **Hands of its own.** The Agent can use any app, as a person does. A
   thread that opens a window gets a workspace of its own, and a pointer and
   a keyboard of its own to work there, so the Agent and the person never
   reach for the same one. The Agent sees its own workspace without a share.
   The person can go there at any time, watch, and work in it beside the
   Agent: to sign in where the Agent is stuck, or to show it the way.
   The Agent sees and uses the person's own windows only when the person
   asks, under a share. To be seen and to be used are two shares, and the
   person's own hand in a window comes before the Agent's. Where an app can
   say what it shows, as a terminal's text or the tree of its controls, the
   Agent reads that and not a picture
   ([ADR 0046](adr/0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md)).
   The compositor holds that tree for each window, and every app of ours
   gives one
   ([ADR 0047](adr/0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md)).
   Where an app offers its acts by name, the Agent may take one in a window
   it has the use of, and the person sees its pointer go there
   ([ADR 0049](adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)).
   An Agent's workspace needs no display, so the Agent has hands on a
   machine with no monitor
   ([ADR 0053](adr/0053-an-agents-workspace-needs-no-display.md)).
8. **One home.** What the person has given the Agent is kept once, in the
   Agent's home: their instructions, its skills, and its tool servers, sorted
   by where they apply, which is everywhere, one machine, one harness, or one
   project. Lever hands each harness what applies to it, in the form that
   harness reads, with a guide to the machine it is on. Secrets are kept
   apart from the folder. The Agent's home is the same on every machine the
   person has paired, and it is a git repository too, for its history and for
   a machine that can pull but cannot pair.
9. **Every machine the person owns.** Each machine runs its own Lever and
   keeps its own threads. The person pairs two machines with a one-time code,
   and they reach each other directly, with no server of ours between them.
   From any one of them the person sees every thread on every machine,
   answers it, and starts a thread elsewhere. A thread can hand work to a
   thread on another machine, and the person can move a thread to another
   machine. An ask raised on a machine with no display can be answered at the
   machine the person is sitting at.
   The fleet is CrowbarOS machines first. Nothing in it may rule out another
   Linux desktop, then macOS, then Windows.
10. **Room to try.** A thread can make a copy of its project, or of the
    whole system, and work there. In a copy of the system it acts as root
    with no ask, and one ask brings what it did to the real system
    ([ADR 0051](adr/0051-a-thread-tries-a-change-on-a-copy-and-its-project-is-kept-before-each-turn.md)).

## What we build first

Each milestone ends in something a person can use.

| Milestone | Scope |
| --- | --- |
| **1. Base boots** | Plain Void Linux, built without root, boots under UEFI. Jason Alexander started this in [`base/`](../base/) |
| **2. A desktop** | Our compositor runs the shell and Studio Settings on Base, in the VM and on real hardware |
| **3. The Agent at hand** | The person summons the Agent from anywhere, starts a thread, and it answers and acts as the person. Lever, the drawer with its list of threads, and OpenCode, driven through the Agent Client Protocol. A session started in a terminal shows up as a thread |
| **4. The Agent acts on the OS** | Every act has a name: the actions for windows and workspaces, apps, settings, software, and services, with the `crowbar` command, and acts as root behind an ask. The shell and Studio Settings call them, and every harness gets them as tools. Our apps offer their own actions. A thread waits on what happens on the machine. Codex and Claude Code are driven through their own protocols. The Agent's home. A thread starts from a schedule, or from a window, a file, or a selection |
| **5. Installable** | An image a person installs on their own machine, with the default apps. The release process is written down before it is published |
| **6. Hands of its own** | The use share, the Agent's pointer and keyboard, a terminal's text and the tree of an app's controls, and a workspace for each thread that needs one. Built ahead of its number, beside Milestone 3 ([ADR 0046](adr/0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md)) |
| **7. The fleet** | Pairing, every machine's threads in one list, handing work to another machine, and moving a thread |
| **8. Room to try** | A harness process and a process group for each thread. A thread's project kept before each turn, and taken back. A copy of a project, and a copy of the system entered as a container, with one ask to bring its acts to the real system. An Agent's workspace with no display. Later, a copy booted in a virtual machine |

The milestones are built in this order: 3 and 6 together, then 4, 8, 5, and
7. What the rest is built on comes first, from whichever milestone holds it.
Milestone 6 starts with a harness process and a Wayland socket for each
thread, and the Agent's ops on that socket. Beside them go two parts of
Milestone 4: one action end to end, with the library, the `crowbar` command,
a tool Lever makes from it, and Studio Settings' appearance page calling it;
and the record for the ask, the yes, YOLO mode, and the root helper
([ADR 0054](adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md)). From
then on, a feature of the shell or an app uses an action where one exists.
The rest of Milestone 6 follows, and beside it the root helper and the ask,
since every act as root, and YOLO mode for the use share, wait on them.

The substrate vision's security architecture, with its broker, gate, labels,
and compartments, is not part of this plan. It stays in the archive. If the
Agent's reach makes a real risk, a new record decides what to do about it.

## Open questions

- **Voice.** Whether the person can summon the Agent and speak to it by voice.
- **Models.** Whether CrowbarOS helps a person run a model on the machine
  itself, and on what hardware. The rest is decided: each harness reaches the
  Models its person signed it in to, and CrowbarOS holds no sign-in
  ([ADR 0036](adr/0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md)).
- **Life without a model.** What does the desktop do when no model is
  reachable?
- **What the Agent remembers.** Whether one memory serves every harness,
  where it lives, and who may read it.
- **The accessibility interface.** Base runs the accessibility bus, and the
  Agent reads the tree of a window it may see
  ([ADR 0046](adr/0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md)).
  Our own apps must each give a tree
  ([ADR 0047](adr/0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md)).
  The Agent may act through one in a window it has the use of
  ([ADR 0049](adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)).
  When does CrowbarOS have a screen reader?
- **Taking it back.** A thread's project is kept before each turn, and the
  system before a turn's first act as root
  ([ADR 0051](adr/0051-a-thread-tries-a-change-on-a-copy-and-its-project-is-kept-before-each-turn.md)).
  What can never be taken back?
- **What starts a thread.** A schedule, a thing on the desktop, and
  something that happens on the machine are decided
  ([ADR 0052](adr/0052-a-thread-waits-on-what-happens-on-the-machine.md)).
  A call from outside it?
- **Away from the desk.** Whether the person can watch and answer threads
  from a phone or a browser.
- **What leaves the machine.** Where threads and the Agent's memory live,
  and what each harness sends to a model provider.
