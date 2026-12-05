# The person sets up their harnesses in Lever Settings, and may have several of one

**Status:** accepted on December 5, 2026, by Jim Martin. It follows from [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md), which made which harness answers a setting of a thread, and uses the secret store of [ADR 0041](0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md). [ADR 0063](0063-a-thread-moves-to-another-harness-between-turns-and-is-given-the-thread-so-far.md) says how a thread moves between harnesses, and [ADR 0064](0064-lever-drives-claude-code-through-the-json-it-speaks.md) how Lever drives Claude Code.

[ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) says the Agent works through the harnesses a person has, and that a thread's harness is the person's to pick. Nothing lets a person say which harnesses those are. A second harness cannot be offered until something does.

These are the facts as read on `main` on December 5, 2026:

- **Lever drives one harness, named on its command line.** Base starts Lever with OpenCode's path. A second harness on the command line is refused. A thread's record names its harness, and nothing reads the name back.
- **Nothing on screen sets up a harness.** The shell's README leaves which harnesses, providers, and Models are offered to the harness "until Studio Settings has a screen for it". Lever's own two settings, the mode a new thread starts in and whether OpenCode's free hosted Models are offered, are changed from the Agent's surface.
- **The Agent's surface remembers the last Model picked until the machine restarts**, and no longer.
- **Sign-in is the harness's.** The Agent's surface opens a terminal that runs OpenCode's own sign-in, and learns that it worked when OpenCode offers a Model.
- **"Provider" already has a meaning.** In Lever's code and READMEs it is whoever serves a Model to a harness.
- **The keyring opens at the first unlock of the desktop.** Lever starts at boot, before it. Only the unlock helper touches the keyring today.
- **Fulcrum centres a window only over its parent.** Any other new window opens near the top left of the usable area. The Agent's surface is a layer surface, so it can be no window's parent.
- **The shell runs as its own account** and cannot read the person's home ([ADR 0032](0032-fulcrum-serves-the-shell-and-the-persons-apps.md)).
- **The Agent's home is not built**, and is to be the same on every machine of the fleet.

## The decision

- **A harness instance is one harness as the person set it up on a machine.** It has a name, an accent colour, the path of its program, the harness's own config folder, arguments and environment variables for its start, and which of its Models are offered and in what order. On screen it is simply a harness.
- **A person may have several of one harness.** Each has a config folder of its own, and so a sign-in of its own: a work Claude Code beside a personal one.
- **OpenCode and Claude Code are built in.** OpenCode is on from the install. Claude Code is listed and off until the person installs it. A built-in instance can be switched off or put back as it came, and never removed. The person adds others: a second OpenCode, a second Claude Code, or any program that speaks the Agent Client Protocol, by its command line. For that last kind Lever offers what the program says it can do and promises nothing more. An added instance can be removed.
- **The person sets them up in Lever Settings**, an app of its own with three pages. Harnesses lists the instances and shows one in full. Threads holds where a new thread starts. General holds where the Agent's surface opens and how wide, and what version Lever is. It opens from a gear at the foot of the thread list, from `/settings`, and from the foot of the Model picker. Studio Settings stays the app for the OS.
- **Lever Settings is a window, and Fulcrum opens it centred.** It is a client of Lever on the person socket, and changes nothing behind Lever's back.
- **The page is called Harnesses.** A provider is whoever serves a Model to a harness, as it was.
- **Lever keeps the instances in a file in the person's home**, under `~/.config/crowbaros/`, and watches it. A change made in Lever Settings, by hand, or by the Agent applies without a restart. A change to how an instance starts takes effect the next time Lever starts a process for it, and stops no turn at work.
- **A value marked sensitive is kept in the keyring.** The file holds the variable's name alone. Lever reads the value when it starts the harness. While the keyring is locked, the instance says so and starts no thread.
- **CrowbarOS still holds no sign-in.** Each instance has a Sign in button, which opens a terminal that runs the harness's own sign-in against that instance's config folder.
- **Each instance says what it is ready for:** off, not installed, not signed in, signed in and as whom where the harness says, locked, or a version Lever does not support. Lever looks when it starts, when Lever Settings opens, after an install or a sign-in, and when the person asks. It does not look on a timer, and it updates no harness.
- **Installing a harness from Lever Settings is the install action.** The Claude Code instance has an Install button, which calls the action that carries out its recipe ([ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md), [ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)) once the person confirms in the window. Installing it switches it on. An install as the person raises no ask.
- **A new thread starts where the person said.** The Threads page holds a harness instance, a Model, an effort, and a mode for new threads. With none set, a new thread starts on what was picked last, which Lever now keeps through a restart. The picker still changes any of them before the first message.
- **First run points to Lever Settings.** With no harness ready, the Agent's surface says so and opens Lever Settings at Harnesses. OpenCode's free hosted Models are a setting of the OpenCode instance, and stay off until the person turns them on.
- **The settings are one machine's, for every project.** A program's path and a sign-in belong to a machine, so harness instances are not part of the Agent's home and do not travel with it.

## Considered Options

- **A page in Studio Settings**, as the shell's README expected. Rejected: Studio Settings is for the OS, the Agent's settings will outgrow one page, and the person reaches for them from the Agent's surface.
- **A page inside the drawer.** Nothing new on the display. Rejected: a list beside one instance in full does not fit a narrow column.
- **A dimmed overlay, as the launcher is.** Rejected: it covers the terminal a sign-in opens, and nothing else can be used while it shows.
- **The shell draws the window**, as it draws the popped-out drawer. No new app to ship. Rejected: a crash in it would take the Agent's surface down, and the shell cannot read the person's home.
- **One row for each harness, and no instances.** Less to build. Rejected: a person with two accounts at one provider would sign out and in to change between them.
- **The instances in Lever's database.** One place for Lever's state. Rejected: neither the person nor the Agent could read or change them by hand, and a file can be kept, copied, and compared.
- **The instances in the Agent's home.** Rejected: that folder is the same on every machine, and a program's path and a sign-in are not.
- **Sensitive values in a file only the person can read.** It would work before the first unlock and over SSH. Rejected: [ADR 0041](0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md) made the keyring the secret store, and a second store is a second thing to guard.
- **Sign-in inside the window.** No terminal. Rejected: each harness's sign-in would be ours to write and keep working, and [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) leaves it to the harness.
- **Looking on a timer, and buttons that update a harness.** Rejected: Base pins OpenCode, Claude Code updates itself, and a look that nobody asked for starts a program for nothing.
- **Calling the page Providers.** Rejected: the word already means whoever serves a Model, and a harness signs in to several.
- **Naming the app for the Agent.** Rejected: what it holds is Lever's: which harnesses it drives and how it starts a thread.
- **A switch for each project.** Rejected for now: nothing else of Lever's is set by project, and no one has asked for it.

## Consequences

- Lever's name is on screen for the first time.
- Lever takes its harnesses from the file and no longer from its command line. With no file it behaves as on a fresh install: OpenCode at Base's path and on, Claude Code off.
- A thread's record names its harness instance, and Lever's protocol carries it. The thread list shows each thread's harness.
- Lever gains a client of the keyring. An instance with a sensitive value starts no thread before the first unlock, nor over SSH on a machine nobody has unlocked.
- Fulcrum gains its first rule that places a window by what it is, after the Agent's own window.
- Any program running as the person can change the file, and so change how a harness starts. It could already change each harness's own settings ([ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md)).
- Base ships one more app.
