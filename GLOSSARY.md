# CrowbarOS glossary

The words this project uses, and the ones it avoids. When a term is missing or
wrong, change it here first.

## The system

**CrowbarOS**:
The operating system: Base, the compositor, the shell, the default apps, and the Agent.
_Avoid_: "agent-first OS"

**Base**:
The Void Linux system underneath everything else: the kernel, runit, xbps, and the packages CrowbarOS installs.
_Avoid_: Distro, host

**Compositor**:
The CrowbarOS Wayland compositor. It draws every surface, delivers all input, and owns the summon gesture.
_Avoid_: Window manager

**Fulcrum**:
The name of the CrowbarOS compositor, the way Mutter or KWin names theirs. Its code is in `compositor/`.

**Shell**:
The bar, launcher, dock, and wallpaper the person works in, and the Agent's surface and the mark, drawn as layer surfaces.
_Avoid_: Desktop environment

**App**:
A program the person runs on the desktop. Every app runs as the person's account, at the compositor's one socket for apps, and may do what a program may on any desktop: share the clipboard, take the keyboard when it opens, use the GPU.
_Avoid_: Compartment, principal, Tool

**Command Launcher**:
The shell's search menu. Super+Space opens it to pending Agent requests and recent choices. The person can search for apps, commands and projects, or type a calculation. It also offers apps of the catalog that are not installed.

**Applications**:
The shell's grid of every installed app, from A to Z, with **Get more apps** at its end. The dock's and the bar's Applications buttons open it, and so does the Applications row in the Command Launcher.
_Avoid_: App menu, app drawer, start menu

**Launcher service**:
The Base service that starts apps as the person and handles requests from the shell that need access to the person's account.

**Default apps**:
The handful of apps CrowbarOS installs. Studio Settings is the first, and Files, the file manager, the second.

**Software**:
The app that finds, installs, opens, updates and removes apps, and lists every Void package. Its links begin with `crowbar-packages://`.
_Avoid_: Packages, app store

**Catalog**:
The apps Software offers, each described by a recipe: those CrowbarOS ships, and the person's own.
_Avoid_: Store, repository

**Vendor app**:
A program the person installs from its vendor's own release and not from Void's packages, even where Void has it too. It may have a window, or be a tool with none.
_Avoid_: Third-party app, external app

**Web app**:
A website the person installs as an app, with its own window, icon and launcher entry. It opens in their default browser when that is built on Chromium, and otherwise in Chromium. The browser holds its sign-in and data. The catalog has some, and any `https` address can be one.
_Avoid_: PWA, site shortcut, webapp

**Void app**:
An app from Void's packages that the catalog has, with the setup that makes it ready to use, such as a service turned on. XBPS installs it, as root, and updates it with the system. Its setup is unfinished while any of it is missing or no longer holds, whoever installed the packages.
_Avoid_: System app, native app

**Recipe**:
The file that describes one app of the catalog. For a web app it is what people see of it and its address. For a Void app, which only CrowbarOS ships, it is what people see of it, its packages, the services to turn on and any root commands that set it up, all behind one ask, and the step left to the person. For a vendor app it is what people see of it, where its releases come from, which file to take, how the download is checked, what the app keeps in the home, and any optional root acts to run through Base's root helper behind one ask, once the download is checked.
_Avoid_: Manifest, formula, package

**System files**:
The files of a vendor app that root puts in a folder of its own under `/opt`, where no program of the person's can change them, for an app that needs that to work. They are the files of the one release CrowbarOS lists, and the ask names each.
_Avoid_: Privileged files, system install

**Update snapshot**:
The read-only snapshot of the system that an update of everything takes before it changes anything, labelled `update-` and the date and time. The last 3 are kept, and an older one goes with the next update. The person's own snapshots are never removed.
_Avoid_: Backup, restore point

**Job**:
A change to this machine's software, an update of everything or one app or package installed, updated or removed, that runs in a process of its own, so that it goes on when the window or the call that began it is gone. One runs at a time, and any program of the person's can follow it.
_Avoid_: Task, transaction

**Release manifest**:
A vendor's small JSON file, one for each machine, that names its latest release, the address of the release's file, and the file's checksum. A recipe may name a folder of them as its origin.
_Avoid_: Update manifest, latest.json

**Desktop**:
The compositor, the shell, and the apps running on Base: what the person sees and works in.
_Avoid_: Alpha desktop, session

**Transfer**:
The app for sending and receiving files, folders, text and links between
nearby devices. The person reviews each incoming LocalSend request unless
the sending device is trusted and proves its identity. A device with a
web browser can use Browser Drop.

**Browser Drop**:
Transfer's temporary sharing session for browsers on a trusted network.
The person starts it and shares a link or QR code.
Anyone with the link can send files and text without a separate review
and download the files the person shares. The connection uses unencrypted
HTTP. Sharing ends when the person stops it, closes the window or leaves
the session idle for five minutes.

**The person's account**:
The one account on the machine that belongs to the person. It has their home, its password unlocks the desktop, and apps run as it.
_Avoid_: `crowbar-person`, app user

**Account file**:
The file, kept out of git, that gives an image the person's account name and password hash when Base builds it.

**Zone suggestion**:
A notification that offers to switch the machine's time zone to that of the network it joined. The person can switch, keep the one they have, or turn suggestions off.

**Lab account**:
The person's account an image gets with no account file, and the one the checks use. Its name and password are both `crowbar`, published in this repository, so an image with it is for the lab alone.

## Appearance

**Theme**:
A named visual design in one tone, dark or light, that the person can
install, edit and share. It supplies a palette and may include wallpapers.
_Avoid_: Draft, skin

**Variant**:
A theme that belongs to a family of designs, such as Nullkeel Light or
Nullkeel Dark. Each is a theme of its own in the library.

**Original**:
A shipped or installed theme as its author made it. The person's edits of
it are kept apart, so resetting the theme brings the original back.

**Own wallpaper**:
A picture in the person's `Pictures/Wallpapers` folder. An added one is a
copy of a file they chose. A generated one was made by a Model and lies in
`Generated` inside that folder.

**Kept wallpaper**:
A wallpaper that stays when the theme changes, because the person turned
**Keep across theme changes** on or another program pinned a picture. The
actions and other apps call it pinned.

**Lock screen wallpaper**:
What the lock screen shows behind the sign-in controls. It follows the
desktop until the person gives it one of its own, which then stays when the
theme or the desktop's wallpaper changes.

**Hidden theme**:
A shipped or installed theme the person deleted. It is no longer offered,
and restoring it lists it again.

**Style**:
The shape, spacing and materials of the desktop. The person can combine a
style with any theme.

**Icon pack**:
A set of icons for the apps CrowbarOS does not make, shown in the launcher,
the dock and the window switcher. CrowbarOS's own icons follow the icon
style instead.

**Personalization**:
The person's own choices that hold for every theme: style, density, fonts,
text size, icons, cursor, reduced motion, the lock screen's layout, wallpaper,
clock and sign-in card settings, and a kept wallpaper.

**Display scale**:
How large one display draws everything on it, as a percentage. Each
display has its own.

**Text size**:
The size of body text in pixels, which every other text size follows in
proportion. The person has one, for every theme and display. It changes
type and leaves spacing and icons alone.
_Avoid_: font size, font scale, zoom

## The Agent

**Agent**:
The helper built into CrowbarOS, at the person's side. It is one Agent, however many threads it has and whichever harness runs each, and it acts with the person's permissions.
_Avoid_: Assistant, copilot, bot

**Thread**:
One piece of work between the person and the Agent: its messages, the Agent's acts, and how they ended. It has a harness, a Model, and a machine, and it goes on whether or not anyone is watching. Its processes, its windows, and its copies are known to the OS as its own.
_Avoid_: Conversation, chat, session

**Action**:
A named act the OS or an app offers, with typed arguments and a typed answer: change a setting, install software, save a file. The person's interface and the Agent call the same one.
_Avoid_: API, endpoint, tool call

**Copy**:
A writable copy of a project, or of the whole system, that belongs to one thread, where the Agent tries a change and can throw it away. In a copy of the system the Agent acts as root with no ask.
_Avoid_: Sandbox, container, scratch space

**Recovery point**:
The files of a project, or of its copy, as they were before one turn, kept so that the person can put back what the turn changed.
_Avoid_: Snapshot, checkpoint, backup

**Wait**:
A thread's standing by for something that happens on the machine: a window opens, a process ends, a service starts or fails, a notification comes, a file in its project changes, or a time comes. It ends a pause in a turn, or starts the thread's next one. A schedule is a wait on the clock. Stopping a thread holds its saved waits until the person's next message. Waits held for a stopped goal stay held even after the person resumes it.
_Avoid_: Trigger, hook, subscription

**Subagent**:
A helper that a thread's harness starts for part of the thread's work. It belongs to the thread, and the person reaches it through the thread.

**Turn**:
One stretch of work in a thread. The person's message, the harness or a wait can start one. A task starts a turn in the child. Results can start one in the parent.

**Delegation**:
One thread handing part of its work to another through Lever. The thread giving the work is the parent. The thread taking it is the child. A child has its own harness session, record and access, and works in the parent's folder or in a copy of the project. A subagent works within its thread.

**Task**:
One assignment from a parent to a child. It names the turn that gave the work and the work the child did for it. A later assignment to the same child is another task. A task can wait for other tasks given in the same request or for a place in its project. While waiting it has no child and takes a place among the delegates of its parent and branch.

**Delegate**:
A child thread at work on a task from its parent. The brief says what the work is. It has the parent's access and never more. When the parent asks for less, or Lever can't match the two harnesses, it can only read. It can give part of its work to others.

**Originating thread**:
The thread at the top of a branch of delegates. The limits on levels and on delegates at once count from it. A child made independent becomes one.

**Overlap**:
A file that a child and another thread changed, or may change, while both worked. A warning names the file, the other thread and how Lever knows. It stops nothing.

**Result**:
How a task ended, with the child's answer or the reason it could not finish, and links to the work behind it.

**Task group**:
Tasks a parent gives out together for one purpose, such as three delegates checking the same change.

**Notice**:
What Lever tells a parent in the middle of its turn when a task it gave has ended. It names the task and its outcome, and carries no answer. It comes from Lever, not the person.

**Role**:
Instructions for one kind of work, such as reviewing a change. Different harnesses and Models can take the same role.

**Team**:
A named set of roles and the choices of harness and Model for them, kept for reuse. Each time a team takes work it gets new tasks.

**Project**:
A named place for work with the Agent. It has a primary folder and can include other folders. A thread belongs to one project or none. A project can have many threads and lasts even when it has none.

**Project conversation**

The ordinary thread a person opens by project name in the drawer, launcher or terminal. Its first message starts it. Each local project has at most one.

**Goal**

A result the person wants in a project conversation. One message can be the source of several goals. Each keeps its identity, wording, optional completion and stopping conditions, and who changed it at each revision. It grants no access.

A goal starts **open**. The Agent can record separate goals from one request and assign work for each. A turn sent for one goal and the work still attached to it belong to that goal. The source message alone gives a goal no control over work.

A **correction** replaces a goal's instructions, stops earlier work on that goal and marks earlier results for review. A wording edit keeps the work going. Only the person can mark a goal **finished** or reopen a finished goal, when the conversation is idle.

**Stopped** means the goal accepts no more work. The person can resume it for new work. Earlier waits and reports stay held. **Awaiting review** means a result needs a decision. Neither counts as finished. A turn ending or a thread being marked finished leaves the goal alone.

**Project notes**:
Facts, decisions, questions and sources the person keeps for work across a project's threads. They are available to consult, and the Agent can suggest one for the person to keep. Project instructions are the directions the person wants followed.

**Project action**:
A named operation such as **Build PDF** or **Run tests**. The person can define it or ask the Agent to prepare it. Lever keeps the command and the project folder it runs in. The person can trust an exact setup command for a particular copy.

**Side**:
A thread the person opens alongside another thread, for a question or something they want done. It works in the parent's folder with no more access than the parent, can message the parent when the person asks and can't give work to other threads. It stays attached to its parent and returns nothing automatically. The person can bring an answer back or make the Side thread independent.

**Fork**:
Start an independent thread with the history through the latest completed reply. The original thread continues on its own. The person chooses separately whether to work in the same files or a copy.

**Branch from here**:
Fork at a message the person chooses. Later messages stay in the original thread.

**Finished thread**:
A thread the person has put aside as complete for now. It stays searchable and becomes active again on a new message. A turn ending does not finish a thread.

**Archived project or thread**:
Work put away until the person restores it. Its record remains readable. Restoring it starts no work.

**Harness**:
A program that runs a Model for the Agent: it holds a session, calls the Model, and carries out acts as the person. OpenCode, Codex, Claude Code, and Pi are harnesses. CrowbarOS builds none.

**Bundled harness**:
The one harness Base installs, so the Agent works before the person installs another. It is OpenCode.

**Harness instance**:
One harness as the person set it up on a machine: its name, where its program is, the harness's own config folder, and how it starts. A person may have several of one harness, each with a sign-in of its own, and a thread is on one of them. On screen it is called a harness.
_Avoid_: Provider, account, profile

**Lever**:
The CrowbarOS service that drives the harnesses and keeps the record of every thread. One runs on each machine, from boot, as the person's account.
_Avoid_: Daemon, orchestrator, control surface

**Model**:
A language or specialized model called by a harness or, for a Lever capability, by Lever directly. It is not part of what CrowbarOS trusts.

**Provider**:
Whoever serves a Model—either to a harness, or directly to Lever through a configured cloud or local endpoint for specialized capabilities. A harness may have several. It is never a harness.
_Avoid_: Vendor, backend

**Capability**:
A specialized operation Lever offers to every harness, app and CLI client through one interface—starting with image generation—satisfied by either an eligible harness instance or a configured Provider and Model.

**Summon**:
Bringing the Agent up with one gesture, from anywhere. The same gesture puts it away.
_Avoid_: Launch, open

**Summon gesture**:
Super+L. The compositor takes it before any app hears it. With the Agent's surface up and the keyboard in a window, it returns the keyboard to the surface; with the keyboard in the surface, it puts the surface away.

**Agent's surface**:
Where the person and the Agent talk: a drawer on the right of the display the pointer was on at the summon, above every window, with the list of threads and the thread in front. The person can drag it wider or narrower, and pop it out into a window of its own, laid out with their other windows. Pinned, it stays, and the windows are laid out beside it. Putting it away hides it and stops nothing the Agent is doing.
_Avoid_: Agent window, chat window, panel

**Agent's client**:
A program the person runs to talk with the Agent, as themselves. It relays what the person says and shows the answers; the threads stay with Lever. The first is `crowbar-agent`, in a terminal.
_Avoid_: Frontend, chat app

**Lever Settings**:
The app where the person sets up the Agent, including harness instances, specialized Providers and Capabilities, project preferences, where a new thread starts, which Model writes a thread's title and where the Agent's surface opens. It opens from the Agent's surface. Studio Settings is for the OS.
_Avoid_: Agent settings, preferences

**Person socket**:
Where the Agent's clients reach Lever. It serves the person's account and no other.

**Recording**:
A video of a display, a window or a region, with desktop sound, the microphone and the camera bubble where the person wants them, which they start with Super+Print, Record Screen in the Command Launcher or `crowbar record`. The Agent can make one of a window or a display for its thread, for ten minutes at most, with a share of what it shows, another of the desktop's sound, and a yes for the microphone, and never with the camera. One runs at a time, whoever makes it. It holds what the display shows, less asks, notification cards, Screenshot's controls, the countdown and the recording mark, and it ends and is saved when the desktop locks. A paused one stands still, and Discard moves its file to the Trash.
_Avoid_: Screencast, capture (which is one picture)

**Recording mark**:
The red sign in the bar, or floating over a fullscreen window, that a recording is running, with its elapsed time, Stop, and a menu for the rest. It shows when the recording is paused and when the microphone hears or the camera is on, and names the thread when the Agent records. It is apart from the Agent's mark.
_Avoid_: Recording indicator

**Camera bubble**:
The person's own picture from their camera, round, in a recording and on the desktop while they record. They move and resize it, and it stays inside what is recorded. It is mirrored on the desktop and not in the video. The camera is never the Agent's.
_Avoid_: Webcam overlay, facecam, picture in picture

**Result card**:
The small card above the dock that shows what a capture made, with what can be done with it. A screenshot's and a finished recording's are the same card. It takes no keyboard focus and leaves on its own.
_Avoid_: Toast, preview window, notification card (which an app sends)

**Trim**:
Cutting the start and end off a video in Viewer, with a handle at each end of what is kept. **Save** makes a new file beside the original. **Replace original** gives the new file its name and moves the original to the Trash.
_Avoid_: Crop (which cuts the edges off a picture), clip, edit

**Mark**:
The small sign of what the Agent is doing, across every thread: working, using a window, done, waiting for the person, or looking. It is in the bar, and over a fullscreen window while the Agent works, uses a window, finishes, looks, or waits. The Agent's surface never comes up on its own; the mark is how the person knows.
_Avoid_: Notification, indicator, badge

**Desktop context**:
What the Agent gets only when it explicitly asks: the title and app ID of the window with the keyboard, every window by workspace, and the displays. Never what a window or the clipboard holds.

**Share**:
The person's act, in the Agent's surface, that gives the Agent the clipboard or primary selection, a capture of one of the person's windows or displays, what the desktop plays in a recording, or the use of a window or display. A share is for once, or it is an allowance.
_Avoid_: Attach, grant

**Use share**:
A share that gives the Agent the use of one of the person's windows, or of every app's window on a display: the Agent's pointer may work there, and the Agent may see what it works in. It is apart from a share to be seen, and for once it lasts one turn.
_Avoid_: Control, remote control, takeover

**Allowance**:
A standing allowance that lasts for one thread: either a share — letting the Agent take the clipboard, primary selection, or captures and recordings of the pinned window or display, or the desktop's sound in a recording, again without asking, or go on using it — or a root allowance, turned on only by a yes, letting that thread act as root without per-act asks. A share allowance ends with the thread, when the person switches it off, when a pinned window closes, or when Fulcrum, Lever, or the machine restarts, and nothing of the person's is taken or used while the desktop is locked. A root allowance ends with the thread, when the person switches it off, or when Fulcrum, Lever, or the machine restarts, continues while the desktop is locked, and shows in the thread's header and in the mark. Each take shows in the mark, in an outline the compositor draws around what was captured, and in the thread. A window in use keeps its outline for as long as the Agent's pointer is at work in it. A window or display the Agent is watching, frame after frame, keeps its outline for as long as it watches.
_Avoid_: Permission, consent

**Tree**:
What an app says of the controls in one of its windows: each control's name, role, state, text, and place. The compositor holds it, and the Agent reads it under any share that lets it see the window.
_Avoid_: Accessibility tree, UI tree, semantic tree, intent graph

**Agent's workspace**:
A workspace that belongs to one thread, where the windows that thread opens live. The Agent sees and works in it without a share, and the person can go there, watch, and work in it too. It needs no display, and has a size of its own. Windows left there are asked to close once the thread has long been idle. A window the thread opened stays the thread's to use wherever the person moves it.
_Avoid_: Sandbox, virtual desktop

**Agent's pointer**:
The pointer, keyboard, and clipboard the compositor gives a thread to work in apps with, apart from the person's. It reaches the thread's own windows and the windows under a use share and no others, and never those of an app that keeps the person's secrets, such as 1Password. The compositor draws it, and the person's own input in a window comes before it. Its input is never the person's, so it can answer no ask.
_Avoid_: Synthetic input, fake input

**Mode**:
What a thread's harness can do and when it asks first. New threads start in Auto with Claude Code, Codex and Antigravity, Full access with OpenCode and Ask first with other ACP programs. A choice for the thread, project or harness instance, a saved setting or explicit Codex settings can change that. In Codex, Read only can run commands and planning is a separate choice. A thread keeps its last effective access until the person chooses more or the harness restricts it further. No mode lets an act as root go without an ask.
_Avoid_: Permission mode

**Full access**:
A mode in which the harness asks nothing for what the person's account can do.

**Effort**:
How hard a thread's Model is asked to think, where the Model has levels of it. The levels are the harness's own, as its modes are, and each thread keeps the one the person picked.
_Avoid_: Reasoning level, thinking budget

**Switch**:
A setting of a thread's Model that is on or off, apart from its effort, as Codex Fast and Claude Code's Ultracode are. The harness says which switches a Model has, and each says what it costs. Each thread keeps the person's choice. Only the person turns one on.
_Avoid_: Toggle, flag, speed tier

**Slash command**:
What the person types where they type a message, beginning with `/`, to ask something of the thread by name: one of the Agent's surface's own, as `/model`, or one the thread's harness offers. It is not a command the Agent runs, which a request asks about.
_Avoid_: Shortcut, macro

**Steer**:
To send a message into a thread's turn while it works, for the harness to take into the work under way rather than wait for the turn to end. Where the harness cannot take it, or does not, the message is queued.
_Avoid_: Interject

**Queued message**:
A message the person sent while a thread works that its harness did not take into the turn. It waits in the thread and goes as its own turn once the turns before it end. The person can take it back before it goes. Stopping the thread drops every queued message. Stopping a goal drops only that goal's messages.
_Avoid_: Draft, pending message

**Draft**:
An unsent message with its words, quotes and attachments, kept in a thread or waiting in the list for its first send. Each new draft keeps its own project choice and starting preferences.
_Avoid_: Queued message

**Quote**:
An excerpt or image the person selected from a thread or any window (`Super+Q`) and staged in a thread's message box with an optional comment, so several excerpts can be reviewed and sent together.
_Avoid_: Citation, snippet, add to chat

**Note**:
Something in a thread that is neither the Agent's words nor an act: an update from the harness Lever has no other way to show, or Lever's own word on the thread, as when its harness began a new session or exited.
_Avoid_: Notice, message, event

**Request**:
A harness's own question to the person before an act, by the rules of the thread's mode. The person answers it in the Agent's surface.
_Avoid_: Approval, permission prompt

**Ask**:
A request for a yes to an act CrowbarOS guards — an act as root on the real system, an ordered list of them, a thread's root allowance, turning YOLO mode on, or the person's microphone in a recording the Agent makes — drawn by the compositor itself with the exact act it will carry out. Its title names the act, the line beneath says who asked, naming a thread by its title beside its ID, and an act as root shows the sentence and rows the root helper words it in; a batch is titled by its count, with each act numbered. A thread's ask draws over the Agent's surface, waits through a restart, never brings the surface up, and shows in the mark; the person's own act as root on the desktop draws at once as a centered overlay and dims every display. One ask shows at a time, and it says how many wait behind it. One yes answers one ask. What the Agent types into a shell under a use share raises no ask.
_Avoid_: Prompt, approval, confirmation dialog

**Yes**:
The person's answer that lets an ask's act run: the confirm chord, or a click on the ask's Yes button that the compositor saw come from a real pointer. It counts only after the ask has been shown, unchanged and uncovered, for half a second, wherever a long act is scrolled to. Escape or the ask's No button is a no. Nothing an app or the Agent's pointer does counts.
_Avoid_: Approval, consent

**Identity check**:
A question whether it is the person at the machine, asked for one of the few apps Base knows, such as 1Password when it unlocks. The compositor draws it on a card of its own and takes the person's password, which only the unlock helper sees and checks. The person's CrowbarOS password belongs only on the compositor's own cards, an ask as root or an identity check. It allows nothing on the machine, so it is no ask: it has no yes, never wears the authority mark, and neither YOLO mode nor a root allowance answers it.
_Avoid_: Authentication prompt, polkit prompt

**Confirm chord**:
Ctrl+Alt+Enter. The compositor takes it before any app hears it. It answers the ask that is showing once ready, and with none showing it does nothing.

**YOLO mode**:
A switch for the whole machine, a shield in the bar left of the clock, apart from any thread's mode, turned on for 15 minutes, 1 hour, 1 day, or until the person turns it off. While it is on, one thing still raises an ask: a recording by the Agent with the microphone. The Agent may act as root, and may take the clipboard and captures, record what the person sees and hears of the desktop, and use any app's window without a share, except one that only the person may use, such as 1Password's. `sudo` and the root helper take no password, at a console and over SSH too, so anything running as the person has full root. A sudoers rule the root helper writes is its record. Each take and each use still shows as it does under an allowance, and the shield stays amber while it is on, and a persistent YOLO state shows over fullscreen windows, each with one-click off. Only a yes turns it on; turning it off needs none. A timed one ends at its deadline or at the next boot; one until turned off goes on through every restart, a reboot included. Either goes on through a restart of the compositor. While the desktop is locked, captures, the clipboard, and use of the person's windows are refused, while acts as root continue.

**Root helper**:
The Base service that carries out acts as root for the person's account: typed OS actions, explicit commands, or an ordered list of them, plus read-only root queries with no ask. On the desktop it acts only on the compositor's word: the person's yes to that exact act, a live root allowance for that thread, or YOLO mode being on. It sends the compositor each act in its own words, a title, a sentence, and rows of label and value, whose titles and labels are fixed phrases and never a caller's text, and a yes counts only when the compositor echoes every word back unchanged. Lever's word is never enough. The person's own change of time zone on the desktop is the one act that needs no word. Off the desktop — at a text console, over SSH, or when the compositor is absent — a non-thread caller authenticates with the person's password instead, unless YOLO mode is on. It keeps YOLO mode's record, the sudoers rule that lets `sudo` take no password.

**Agent's home**:
The folder in the person's home that holds what the person has given the Agent: their instructions, skills, roles, teams and tool servers, sorted by where they apply. That is everywhere, one machine, one harness, or one project. It is the same on every machine of the fleet.
_Avoid_: Config, dotfiles, profile

**Fleet**:
The machines of one person that are paired with each other. Each keeps its own threads, and from any of them the person reaches the threads on all.
_Avoid_: Cluster, network

**Pairing**:
Making two of the person's machines trust each other, with a one-time code and a yes. They then reach each other directly.
_Avoid_: Linking, enrolling

**Person**:
The one who uses the machine and is in charge of it.
_Avoid_: User, owner

## Hone

**Hone** is the planned research facility for testing what helps the Agent
accomplish a person's goals. It starts as a development tool.

**Research domain** means the people, work, evidence and resources governed
together for one research purpose. A person's research, a group's research
and research for CrowbarOS have separate rules.

**Case** means a problem with a starting state, a brief, a required result
and a way to check it. A **workload** selects cases. A **benchmark** is a
versioned collection of cases and the rules for evaluating them.

**Strategy** means the choices under test, such as which skills the
harness offers or when to delegate. An **experiment** says what to compare,
on which workload, under what conditions and how to judge the difference.

**Run** means one execution of an experiment. A **trial** is one attempt
at one case with one strategy in that run. A **campaign** groups experiments
that inform the same decision.

**Evaluator** means the procedure that checks the outcome against the case.
A **baseline** is a reference against which we measure a candidate.
