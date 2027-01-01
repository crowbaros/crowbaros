# CrowbarOS: vision

**Status:** accepted on November 24, 2026, by Jim Martin and Jason Alexander.
Proposed on November 23 by Jim Martin. It changes the vision they accepted on
November 18, 2026: what the Agent is made of, the milestones after the second,
and the open questions.
Jim Martin changed it on December 3, 2026: the Agent is a user of the OS in
its own right,
and what the rest is built on comes first. He changed it on December 5,
2026: the person sets up their harnesses in Lever Settings.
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

## Progressive disclosure

CrowbarOS shows the person what they need for the work in front of them.
Where they do the work, they can look closer and take more control.

A person can ask the Agent for help without knowing what a harness is or
how the Agent divides the work. From the same thread they can see who did
what, follow any part of the work, and step in.

The person can always tell when the Agent is working or needs their
attention. Inside a thread, settled work folds into interleaved summaries
alongside inline agent rows, while an active turn keeps its live reasoning,
current action, compaction state, and waiting commands or durable waits in
compact rows at the bottom that expand in place for full traces, live output
tails, or per-wait details. The person can stop an active wait, child, or
turn without opening the details.

## Appearance

The person can try a theme on the desktop, keep it or go back. They can
create, edit and share a theme in Theme Studio, and every theme, including
the ones CrowbarOS ships, is edited the same way. Fonts, style, icons and
cursors hold across themes, and so does a wallpaper the person keeps. Any
wallpaper goes with any theme, and the Agent can make a new one. One text size,
separate from display scale and from the theme, sets how large type is on
every surface, and Quick Settings changes it in a step. Studio Settings
and the shell offer the same choices where the person uses them.

The Agent uses the same actions. Asked for alternatives, it can prepare
themes without changing the saved desktop. One Undo reverses the last
change to the desktop, whoever made it. A theme cannot change how the
desktop behaves, the person's text size and reduced motion or how Fulcrum
asks for a yes.

The [Appearance plan](appearance/README.md) describes the work in stages.

## What a person gets at install

| Part | What it is |
| --- | --- |
| Base | Void Linux, with runit and xbps, kept small, with everyday CLI tools (`git`, `gh`, `rg`, `fd`, `jq`, `curl`, `python3`, and standard archive/file utilities) and debugging tools ready for the person and the Agent. The `mpv` package supplies Viewer’s `libmpv` playback runtime |
| Compositor | Ours: a Wayland compositor named [Fulcrum](../compositor/README.md), written from the ground up with Smithay as its reference |
| Shell | The bar, launcher, dock, and wallpaper, from Jason Alexander's [design system](../DESIGN.md) and [shell](../apps/shell/README.md) |
| Screensaver | [Murmuration](../base/README.md#murmuration-idle-art) plays The Fjord silently and offline on an unlocked desktop. Choose **Start Screensaver** in the launcher or let it start after two idle minutes. Studio Settings under Power controls automatic starts and mouse wake separately. Screen lock and suspend take priority. |
| CrowbarOS apps | [Studio Settings](../apps/studio-settings/README.md) configures the desktop and hardware. [Files](../apps/files/README.md) manages files and archives, [Editor](../apps/editor/README.md) edits text, and [Viewer](../apps/viewer/README.md) opens images, PDFs, video and audio. [Monitor](../apps/monitor/README.md) shows resource use, processes, and services. [Calculator](../apps/calc/README.md) does arithmetic, [Software](../apps/software/README.md) finds, installs, updates and removes apps and Void packages, [Theme Studio](../apps/theme-studio/README.md) creates and switches themes, and [Transfer](../apps/transfer/README.md) exchanges files, folders, and text with nearby devices |
| Upstream apps | Chromium browses the web and `foot` opens a terminal |
| The Agent | Running from boot, one gesture away: Lever, the service that drives the harnesses, Lever Settings, where the person sets them up, a read-only `crowbaros` OS skill linked into each harness, and one harness, OpenCode, so the Agent works before the person installs another |

Nothing else is installed.

**The machine is brought up to date with one click.** Software has one button,
**Update everything**, for Void's packages and the vendor apps together. It
takes a snapshot of the system first, asks once, and goes on when the window
is closed. The last 3 of an update's snapshots are kept, and the person can go
back to any of them. Once they choose to, no package is installed, updated or
removed until the restart, since the restart would undo it. The person's own snapshots
are never touched. Without a snapshot nothing changes, unless the person
chooses to go on without one. When
only vendor apps have updates and none needs a package of Void's, nothing of
the system changes, so there is no ask and no snapshot, which would not hold
the person's home anyway. A part that fails is named and the rest is still
updated. Behind the same yes it then removes what updates leave behind: old
kernels, packages nothing uses and downloaded package files. The running
kernel and the newest one before it that can boot always stay. When a restart
is needed, the result offers one, once. The Agent runs the same update behind
the same ask. One kind of app is left out, and the page and the result say so: an
app whose files only root can change, such as 1Password. It has an **Update** of
its own, with an ask that lists those files.

**A website can be an app.** The catalog has some, and the person can add any
other by its address, or ask the Agent to. It gets a window, an icon and a
launcher entry of its own and opens in the person's browser, with their
sign-ins. Removing it takes the entry and the icon. What the site keeps stays in
the browser.

**An app from Void's packages can come ready to use.** The catalog has
well-known ones, such as Firefox and LibreOffice, and does the setup of those that
need more than their packages. One yes installs Tailscale, turns its service on and
lets the person manage it without root, and the page that follows leads to the
sign-in, which is theirs to do. Removing it turns the service off again and says what
stays on the machine, such as its sign-in. A package or service that was there before
stays, unless it is a part of the app and needs the app's own package. Such a part goes
too, and is named before the yes. The Agent does the same through the same action. Only
CrowbarOS says which setup runs as root: a recipe the Agent or the person writes cannot.

## Applications and the Command Launcher

**Applications** in the dock and the bar shows every installed app in one
grid, from A to Z. The person can type to narrow it, and an app installed
or removed meanwhile appears or goes. The last tile leads to more apps in
Software, and an app's actions lead to its removal there.

The launcher brings pending Agent requests and recent choices together,
and its last recent row opens Applications.
It searches installed apps and their actions, windows, workspaces,
projects and their actions, active and recent threads, Settings pages
and shell commands locally.
The person can switch to an open window or workspace, start another
window, or press Tab to choose an action for a result. A Settings
result opens the page in its app's window and protects unsaved work.
A theme result previews the design on the desktop. The person can
keep it with Enter or leave the preview to restore the saved design.
An app of the catalog that is not installed comes below every good match, as
**Install** and its name, and opens its page in Software. Typed by its whole
name, it comes first unless something there has that name in its title. The
launcher itself installs and removes nothing.
The person can type a calculation and copy its answer. The launcher
learns from choices on this account without calling a Model.

The launcher also opens shell tools and shows the state of available
controls. The person can mute sound or the microphone, change wireless
connections and Transfer visibility, cycle the wallpaper or choose a
display scale or a text size. Lock takes effect immediately. Sleep, restart and shut
down go through the same power controls as Quick Settings. Restart and
shut down always need a second choice in the launcher, even in YOLO
mode. Fulcrum still decides when a power act needs an ask.

When there is no strong match, the launcher offers **Ask Agent**.
Typing stays local. Enter on that result or Ctrl+Enter on a query
sends the text in a new thread. Shift+Ctrl+Enter opens a draft first.
Asking about an app, window or Settings page prepares a draft with
its name. Sharing the screen, clipboard or controls takes a separate
choice in the Agent's surface.

## Screen recording

Super+Print records a display, a window or a region, from the picker that
Print opens for a screenshot. **Record Screen** in the launcher and
`crowbar record` do the same. A countdown gives the person time to get
ready, and a red mark shows the elapsed time and Stop until the recording
ends. The video goes to `Videos/Recordings`. A card then offers to open it,
copy the file, trim it, ask the Agent about it or move it to the Trash. Asking
shows the person what the Agent would get before anything is sent.

Trim opens the video in Viewer to cut off its start and end, frame by frame.
Viewer does the same for any other video it plays. It saves a new file beside
the original, or puts the new one in its place and the original in the Trash.
Nothing of what was cut is in the new file.

A recording has what the desktop plays unless the person turns that off. The
microphone starts off every time, and the mark shows whenever it hears. The
mark's menu pauses, turns the microphone on or off, and discards. A pause
leaves no trace in the video and lets go of the microphone. Recording changes
no device and no other program's sound.

The person can be in the video too, in a round bubble that they move and resize
on the desktop while they record. The camera starts off every time and stays
inside what is recorded. It is open only while the person sees themselves or is
about to, and the mark says so for all of that time. A pause, a lock, the switch
and the end each let go of it. A camera that goes away takes the bubble along,
and the recording goes on.

Fulcrum decides what a recording can show. Asks, the lock screen, notification
cards, Screenshot's controls and the recording's own are never in it. Locking
the desktop ends a recording and saves it. The lock screen waits for the
microphone and the camera to be let go of, but a stuck recorder holds it back
for only a moment.

The Agent can record too, a window or a display, to show the person what it
did or to look into how something moves. It needs the same share as a capture,
and one more for what the desktop plays, since a call is heard in it. The
microphone is asked for anew each time, in the compositor's own ask, and no
share, allowance or YOLO mode answers for the person. The camera is never the
Agent's, whoever starts a recording, and a display shared with a thread leaves
the bubble out. The mark names the thread, and the person can stop such a
recording as they stop their own. It lasts ten minutes at most, ends with the
turn, and stays with the thread's own files. One recording runs at a time,
and the person's comes first. Super+Print ends the Agent's. One that begins
while the person picks what to record leaves them to it, and ends and is saved
when theirs starts. A camera they chose meanwhile comes on once their own runs.
Once the person has ended a recording of the Agent's, that
thread makes no other before its next turn.

These rules hold what CrowbarOS records for the Agent. A harness that runs
programs with the person's access can reach what the person's programs reach,
and that includes the microphone.

## The time zone

When the machine joins a network in another time zone, CrowbarOS offers to
switch the clock. A notification shows the time there and the time the
machine shows, with **Switch** and **Keep**. Nothing changes unless the
person presses Switch, and Keep is remembered for that network. A VPN is
not a new place, except that an IPsec VPN with no link of its own cannot be
told from the network under it.

To know the zone, CrowbarOS asks `ipapi.co` over HTTPS, once for each new
network. The request says nothing about the person, the machine or
CrowbarOS. The service sees the public address it comes from, as any site
does. Only a lookup that fails is tried again, less and less often. This is
the one lookup of where the machine is, and CrowbarOS makes it without being
asked. Suggestions start on. With them off no lookup is made.

## The Agent

1. **Always reachable.** One gesture, Super+L, brings the Agent up over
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
   default apps, and the person at a terminal call the same ones.
3. **One Agent, many threads.** A thread is one piece of work. Each has a
   harness and a Model, which the person picks as they pick anything else
   about it, and many threads work at once. The OS knows which processes,
   windows and copies belong to each thread. A person can
   start talking at once, start a thread in a [project](#projects) or
   give a thread a project later.
   The Agent's surface is a drawer. It lists threads by project, keeps
   those without a project in reach and shows the thread in front.
   Where a thread has subagents the person can look into each.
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
   harness, each with its own sign-in.
   In Studio Settings they can share an MCP server across harnesses and
   leave any instance out. They can enter it themselves or ask to see
   what their harnesses have and choose which servers to copy. Only that
   import reads a harness's server list for sharing. It leaves the
   originals in place. The harness still loads its own servers and
   applies its own rules. Sharing never gives these tools to a delegate
   limited to reading. Changes take effect when a thread next starts.
5. **Not intrusive.** The Agent's surface never comes up on its own. The
   Agent may work unseen on what the person set up: a long thread, a
   schedule, or a wait on something that happens on the machine. A mark shows whenever it is working, looking, or waiting for the
   person, and that is how the person finds out.
   It does not look at the person's windows unless the person asks. The Agent
   gets desktop context only when it explicitly asks, and receives the
   windows' titles and apps and where they are, never what they hold. The
   person asks the Agent to look with a share, of the clipboard or a capture,
   for once or as an allowance for one thread.
6. **The person stays in charge.** The Agent acts with the person's
   permissions. The drawer shows the mode before the first message.
   With no choice made, Claude Code, Codex and Antigravity start in Auto,
   OpenCode in Full access and other ACP programs in Ask first. The person
   can choose a different starting mode or set one for a single thread.
   A project can narrow the starting access. Existing threads keep their
   mode. A harness's request is answered in the Agent's surface.
   When a thread needs a password or code for another service, the person
   can provide it privately or decline. The request stays open for up to
   an hour, even if the Agent finishes its turn. When the person answers,
   the thread gets a temporary file and can continue. The value stays out
   of the conversation. The person's CrowbarOS
   password belongs only on the compositor's own cards, an ask as root or an
   identity check, which tells an app that it is the person and allows
   nothing on the machine.
   What the OS guards is not the harness's to ask about. Before the Agent
   acts as root, in any mode, CrowbarOS makes it show what it will do and
   wait for the person's yes. A yes comes from the person's own hand, and the
   compositor can tell it apart from input an app or the Agent made. A person
   may give one thread a root allowance, or turn on one switch for the whole
   machine, YOLO mode, to let acts as root through without an ask and `sudo`
   take no password, for a time or until turned off; only a yes turns either
   on. Recording the person's microphone and applying a selection from a
   delegate's system copy take the person's own yes each time, even after
   the assignment ends. Nothing lets the Agent click or type in the windows
   of an app that keeps the person's secrets, such as 1Password.
   A person can take a thread back to before any of its turns. Lever keeps
   the thread's project as it was before each one.
7. **Hands of its own.** The Agent can use any app, as a person does. A
   thread that opens a window gets a workspace of its own, and a pointer and
   a keyboard of its own to work there, so the Agent and the person never
   reach for the same one. The Agent sees its own workspace without a share.
   The person can go there at any time, watch, and work in it beside the
   Agent: to sign in where the Agent is stuck, or to show it the way.
   When the person launches an app that already runs there, a window that
   answers the launch comes to the person's workspace, and the Agent can
   still use it. So does a window the person opens from that one.
   The Agent sees and uses the person's own windows only when the person
   asks, under a share. To be seen and to be used are two shares, and the
   person's own hand in a window comes before the Agent's. Where an app can
   say what it shows, as a terminal's text or the tree of its controls, the
   Agent reads that and not a picture.
   The compositor holds that tree for each window, and every app of ours
   gives one.
   Where an app offers its acts by name, the Agent may take one in a window
   it has the use of, and the person sees its pointer go there.
   An Agent's workspace needs no display, so the Agent has hands on a
   machine with no monitor.
   Windows nobody can see do not pile up. When a thread has long been idle,
   the windows left in its Agent's workspace are asked to close. An app may
   ask first, and a window the person brought to their own workspace stays.
8. **One home.** What the person has given the Agent is kept once, in the
   Agent's home: their instructions, skills, roles, teams and tool servers, sorted
   by where they apply, which is everywhere, one machine, one harness, or one
   project. Lever hands each harness what applies to it, in the form that
   harness reads, with a guide to the machine it is on. Secrets are kept
   apart from the folder. The person keeps the Agent's home consistent
   across paired machines by choosing the definitions to share and
   reviewing each change on the machine that will use it. Pairing machines
   or linking projects transfers no definitions on its own. Each home is a
   Git repository too, for its history and for a machine that can pull but
   cannot pair.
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
    with no ask. One protected ask shows the selection and what it will do
    before the real system takes it.
11. **Better at its work.** The Agent learns from work the person lets it
    study. It tests what helps, keeps the evidence and revisits its choices
    when the Model, the work or the person's needs change. Sometimes the
    best improvement is to retire advice the Agent no longer needs. The
    person decides what the Agent may learn, remember, change and share.
    They can see what it used, correct it and have it forget.

## Capabilities and specialized Models

Harnesses remain responsible for threads, coding tools and their own sign-ins. For specialized work that harnesses do not uniformly provide—starting with image generation—Lever offers a **Capability** backed by either an eligible harness or a configured cloud or local **Provider** and **Model**.

Every harness reaches the same capability through Lever's `crowbar` MCP bridge, and CrowbarOS apps (such as Theme Studio) and CLI clients invoke it directly over Lever's person socket without starting a thread. When a thread is already on the harness chosen for a capability, Lever defers to that harness's native tool instead of spawning a second copy of it. Provider API keys stay in the person's desktop keyring, Agent thread calls follow thread mode with explicit disclosure before anything leaves the machine, and Stop cancels in-flight work immediately.

The [capabilities plan](development/lever-capabilities.md) describes the Providers, routing rules, image-generation contract and [delivery checks](development/lever-capabilities-issues.md).

## Remote access

A person can watch, steer, start and answer Lever threads on their CrowbarOS
machine from a phone over Tailscale, with no cloud relay between them. Remote
access is off by default; turning it on serves an authenticated local bridge
over the person's own Tailscale HTTPS address, and each device pairs with a
one-time code and can be revoked individually.

A paired phone acts strictly within the person's account authority on Lever
and coexists with the desktop Agent drawer and `crowbar-agent`, including
while the desktop is locked. Fulcrum root asks and desktop window shares
remain desktop-only, and an Agent thread cannot enable remote access or pair
or revoke devices. The remote protocol reserves room for broader CrowbarOS
controls beyond Lever later.

The [remote access plan](development/remote-access.md) describes the service,
pairing, mobile client and [delivery checks](development/remote-access-issues.md).

## Projects

A project is a place to come back to. A person can open a folder, create
one or bring a thread into a project when the work needs a place. A book
can live in one folder. A software project can span several repositories.
The project lasts when the last thread is put away. Asking the Agent a
question never requires setting one up.

Choosing the project's name in the drawer or launcher opens its
conversation. The person can pick up that same conversation in a terminal
with `crowbar-agent project`. The first message starts an ordinary thread
there. Until then the person can write a draft or stage a selection from
an app. Opening a project or reading its history starts no Model.
The person sees the folder or copy and the Agent's access before sending.

One message can hold several goals. A person can record “Check the
references” and “Give me two endings” separately, then change just the
second. The drawer and terminal show what the person wants, where they
asked and how the wording changed. A reply can end while both goals stay
open. The person can finish or reopen a goal when the conversation is
idle. Keeping track of goals starts no work and grants no access.

The Agent can answer a quick question in place and divide a longer
request into independent goals without a planning step. It respects a
request to plan first. When an ambiguity changes the work or the access
it needs, it asks one focused question. It keeps the person's choices
of goal, harness, folder or copy and access. If work cannot start, the
person can see what remains open.

“Keep the second ending, but restore the last sentence” corrects just
the endings. A correction replaces those instructions, stops earlier
work on that goal and flags what was sent for review. It never repeats
an action. The person can follow links to the goal and the messages and
assignments that carried it out.

Each goal has one place in the project conversation. The drawer and
terminal put decisions first, then results to review, work underway
and waits with their reasons. Finished and stopped goals stay in reach.
The person can go from a goal to the original message, a request or
the work behind a result and return to the same place and draft.
The saved record is available even with every harness offline.

A person can give part of a goal to a linked project on a paired
machine. They choose the machine, folder or copy, harness and read-only
limits, then write the brief. The original conversation keeps the goal
and shows the assignment's revision, answer and where it was checked.
The machines keep their own files and permissions. A Stop that may not
have reached the other machine stays visible until its outcome is known.

Coming back to a project, the person can see which instructions still
apply, what the Agent did and what Lever observed. A change to an
observed file or an unavailable source is marked when they check again.
A new session can pick up the open goals without a transcript or a
saved summary of material the person removed. The person chooses
where to continue.

The Agent can end a turn while it waits for an assignment, a process
or a file. The person can see why it is waiting and what will wake it.
When the result arrives, work follows the latest instructions and
stops at the agreed point, such as review before publication. The
person sees what Lever observed in the folder or copy separately
from the Agent's answer. If delivery is uncertain, the person can
inspect the exact turn and decide what remains.

For competing answers the person can try each version in its workspace,
revise one alone and return to the goal and draft. They can choose
several versions and keep parts of each. Saving the choice leaves every
copy and the project alone. A change to the goal or the chosen work
calls for a fresh choice.

For work proposed in copies, the person can choose which changes to
bring back and see what reached the project. The drawer and terminal
show the recovery point and which check passed in the destination for
the current goal. Later edits or new instructions can leave that check
out of date. The goal stays open at the agreed stopping point. Checking
the result grants no permission to publish it or discard a copy.

A person can send work for one goal. The whole turn, the tasks it
gives out and their attached work belong to that goal. The drawer and
terminal show what **Stop goal** will reach. Stopping the references
leaves the endings, private Side work and independent threads alone.
Completed results stay available. An action may already have taken
effect. **Resume goal** allows a fresh request with the usual access
checks. It starts nothing by itself.

The arrow beside the name shows the list. **+** and **New thread** start
fresh, even while other threads work. Summoning the drawer brings back
the place and draft the person left. A link, request or search result
opens the work it names. The person can focus on one project and still
see what needs them elsewhere.

The mark and the drawer's request list lead to each decision, including
a result held by a child whose own task has ended. The terminal shows
the same reasons and where to decide. The person can tell which project,
goal and thread the work belongs to and what their answer would allow.
Each decision stays with its owner. A reply to the project cannot grant
another thread permission. Reading the list starts no work.

Renaming or putting the project away keeps its conversation. Restoring
it starts no work. Deleting the conversation or moving it out of the
project leaves the project ready for a new first message.

The person can set instructions and starting choices for a project.
The Agent can look up relevant decisions in the project's notes and
threads and point back to the source. The person
decides what to keep, correct, forget or bring across projects. Moving a
thread can change who can find its history. The person can start fresh
there with just the material they choose. Files stay where they are.

The person and the Agent can run the same named project actions. Each
can tell which machine, folder or copy will be used. A project can have a
place on several paired machines. Linking those places leaves files and
thread records on their own machines.

The [projects plan](development/lever-projects.md) describes the drawer,
the choices in Lever Settings and how to check the work in stages.

## Hone

[Hone](development/hone-plan.md) is how we plan to find out what makes
the Agent better at its work. We start with a development facility and
one question. How should the Agent review a change to CrowbarOS?

Research for CrowbarOS can run on public examples without anyone's
private experience. A person's work stays separate, as does the work of
each group they belong to. Sharing a discovery is a deliberate act.

Hone's research runs alongside the [OS milestones](#what-we-build-first).
It adds no requirement to install or use CrowbarOS. Personal learning is
a goal. What we can offer a person depends on what the experiments show.

## When threads work together

The person can ask for something on the side while a thread keeps working.
**Side** opens beside the parent when there is room. It starts with the
parent's context and access, and never has more access than the parent.
It can do what the person asks there, including reading and messaging the
parent and the other threads in its project. It can't give work to another
thread or start one. Nothing goes back to the parent unless the person
asks. The person can bring an answer back, keep it on the side or make the
thread independent. The Agent doesn't find Side threads in a general
search of the project.
**Fork** starts an independent thread from the latest completed reply.
**Branch from here** lets the person choose a particular message
instead. Both leave the original thread and its draft in place.
Starting an independent thread, even at another thread's request, gives
the originating thread no power to stop it. Within a project, a main
thread can send to or stop an independent thread through the same checks.
In Auto it can start, message or stop a thread with the same or less
access. More access needs the person's approval. Full access allows all
three and other writable modes ask first. Within a project the Agent
can wait for an independent thread to finish its turn or need the person,
then point back to that thread.

A person can ask for a second opinion without setting up a team. A harness
can use its own subagents. Through Lever, a thread can also give a task to
another thread, even one on a different harness. A task needs no project.
The parent can work on while the child works, or wait. The results come
back to the parent, which brings the answers together and says where they
disagree or what is missing. The parent can also say that a task starts only
when others given with it have succeeded. It gets their results, and the
parent doesn’t have to stay at work in between.

The parent chooses how to divide the work and checks the result against
the person's request. A child can ask the parent for missing context or
a decision within its authority. The person only needs to step in for
a choice the Agent cannot make. If work stalls or fails, the parent
gets the reason when known, keeps what finished and continues where
it can do so safely.

The person sees the work where they asked for it. They can follow a child
beside the parent when there is room, talk to it, visit its workspace, or
make it an independent thread. Stop on the parent reaches all the work
still attached to it. Stopping one child leaves its siblings working. It also
stops what that child gave to others.
The person can see what needs them across all threads without opening each.

The person can change the parent's harness or Model while the children
work, where the new choice can keep the same limits. The parent picks up
the assignments, progress, results and decisions still waiting. Changing
who is doing the work never grants more access to a child.

In Lever Settings the person decides which harnesses may take tasks, when
the Agent may delegate, how many levels deep delegates can go and how many
can work at once. By default the Agent may delegate whenever useful. They can
require a question first or limit delegation to work they ask for. A
thread's shares and root allowance stay with that thread.

Auto carries between Claude Code, Codex and Antigravity when a thread
moves or gives work to another thread. Moving to a harness without Auto
leaves the choice to the person. Giving a delegate there Full access
requires the person's permission first. Lever explains that nothing will
review the work and waits for an answer. Permission lasts while this
thread stays in Auto. It belongs to this thread alone. A fork, Side or
delegate gets no such permission.

A parent can hand any part of its work to a child. The brief says what the
work is. The child gets the parent's own access, in the same folder or in its
own copy of the project, so it can read, edit, build, test and open windows of
its own without the parent doing it for the child. Nothing the child reads can
change that access. If the parent gets less access, the child loses it too. Some
harnesses can't be held to another's access. Without permission for Full
access, a child there can only read or the work is refused. The parent can
also ask for a child that only reads. The person and the parent can see
what each child can do before the work is given and why it differs.

A child can give part of its work to other threads, within the limits the
person sets in Lever Settings: how many levels deep and how many at once.
The result goes back to the thread that gave the work. A child with
Full access from an Auto parent can't pass that extra access on.
A child can't start an independent thread. It can wait for an event,
such as a build finishing, but it can't schedule itself to run later,
once or repeatedly. The person can still ask for a reminder directly
in that thread.

When a brief says to leave the project alone, that is an instruction. Lever
tells the person and the parent which files changed and which child changed
them, or that it can't tell. When two threads change the same file, or are
expected to, it names the file and the other thread. It never holds back,
reverts or overwrites an edit, least of all the person's.

Children can work independently. Threads working together can exchange
messages and build on one another's results. The person can keep a team
for another day, continue with a thread that knows the project, or ask
for a fresh start.

Threads can share a folder and work on separate parts of a project. When
edits are likely to overlap or the person wants to try alternatives,
each child starts with its own copy of the current work. The person can
see and change that choice. What a child did in a copy stays there until the
parent or the person brings it over. They can try each version before choosing
what to keep or combine. In Auto or Full access the parent can bring
back a delegate's verified, reversible edits without asking again.
Lever checks for conflicts and saves a recovery point first. Changing
or running a saved project action and generating an image still need
the person's approval in Auto.

Before undoing a change, a turn, a task, a group or a thread, the person
can see what will go, what will stay and what cannot be taken back.
Undo keeps the work others did in between. Where Lever cannot tell the
changes apart, it shows the conflict first.

The [Lever plan](development/lever-plan.md) shows what works today and
how to check the rest.

## What we build first

Each milestone ends in something a person can use.

| Milestone | Scope |
| --- | --- |
| **1. Base boots** | Plain Void Linux, built without root, boots under UEFI. Jason Alexander started this in [`base/`](../base/) |
| **2. A desktop** | Our compositor runs the shell and Studio Settings on Base, in the VM and on real hardware |
| **3. The Agent at hand** | The person summons the Agent from anywhere, starts a thread, and it answers and acts as the person. Lever, the drawer with its list of threads, and OpenCode, driven through the Agent Client Protocol. A session started in a terminal shows up as a thread |
| **4. The Agent acts on the OS** | Every act has a name: the actions for windows and workspaces, apps, settings, software, and services, with the `crowbar` command, and acts as root behind an ask. The shell and Studio Settings call them, and every harness gets them as tools. Our apps offer their own actions. A thread waits on what happens on the machine and can give work to another thread on the same machine. Codex and Claude Code are driven through their own protocols. The Agent's home. A thread starts from a schedule, or from a window, a file, or a selection |
| **5. Installable** | An image a person installs on their own machine, with the default apps. The installer adds NVIDIA's driver only on a machine with an NVIDIA GPU. The release process is written down before it is published |
| **6. Hands of its own** | The use share, the Agent's pointer and keyboard, a terminal's text and the tree of an app's controls, and a workspace for each thread that needs one. Built ahead of its number, beside Milestone 3 |
| **7. The fleet** | Pairing, every machine's threads in one list, handing work to another machine, and moving a thread |
| **8. Room to try** | A harness process and a process group for each thread. A thread's project kept before each turn, and taken back. A copy of a project, and a copy of the system entered as a container, with one ask to bring its acts to the real system. An Agent's workspace with no display. Later, a copy booted in a virtual machine |

The milestones are built in this order: 3 and 6 together, then 4, 8, 5, and
7. What the rest is built on comes first, from whichever milestone holds it.
Milestone 6 starts with a harness process and a Wayland socket for each
thread, and the Agent's ops on that socket. Beside them go two parts of
Milestone 4: one action end to end, with the library, the `crowbar` command,
a tool Lever makes from it, and Studio Settings' appearance page calling it;
and the decisions on the ask, the yes, YOLO mode, and the root helper. From
then on, a feature of the shell or an app uses an action where one exists.
The rest of Milestone 6 follows, and beside it the root helper and the ask,
since every act as root, and YOLO mode for the use share, wait on them.

A security architecture of brokers, gates, labels and compartments is not
part of this plan. If the Agent's reach makes a real risk, an amendment to
this vision decides what to do about it.

## Open questions

- **Voice.** Whether the person can summon the Agent and speak to it by voice.
- **Models.** Whether CrowbarOS helps a person install and run a model on the
  machine itself, and on what hardware. Harnesses still own threads and
  their own sign-ins; for specialized capabilities such as image generation,
  Lever can also reach cloud or local Providers the person configures in Lever
  Settings with credentials kept in the desktop keyring.
- **Life without a model.** Beyond browsing projects, reading saved work
  and preparing drafts, what can the person do when no Model is reachable?
- **What the Agent remembers.** Beyond the project notes the person keeps,
  should one memory serve every harness? Where would it live, and who
  could read it?
- **The accessibility interface.** Base runs the accessibility bus, and the
  Agent reads the tree of a window it may see.
  Our own apps must each give a tree.
  The Agent may act through one in a window it has the use of.
  When does CrowbarOS have a screen reader?
- **Taking it back.** A thread's project is kept before each turn, and the
  system before a turn's first act as root.
  What can never be taken back?
- **What starts a thread.** A schedule, a thing on the desktop, and
  something that happens on the machine are decided.
  A call from outside it?
- **Away from the desk.** Phone access to Lever threads over Tailscale is
  decided in [Remote access](#remote-access). Whether CrowbarOS adds a
  browser client, background push alerts without a cloud relay, or remote
  approval of desktop-only acts remains open.
- **What leaves the machine.** Beyond the [time zone lookup](#the-time-zone),
  what each harness sends to a model provider
  and what the person may choose to share beyond a thread's own machine.
