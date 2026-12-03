# Every act has a name, and the person and the Agent call the same one

**Status:** accepted on December 3, 2026, by Jim Martin. It follows from [ADR 0048](0048-the-agent-is-a-user-of-the-os-in-its-own-right.md). It changes [ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md), which kept the tree for reading, and it settles where the tools of [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) come from.

The Agent can type a command and click a button. It cannot ask the OS to change a setting, and it cannot ask an app to save a file. Where it wants either, it has to find the control in a picture or a tree and click it.

These are the facts as read on `main` on December 3, 2026.

- **Studio Settings writes its files itself**: appearance, input, power, and default apps, each in code of its own.
- **The shell asks Fulcrum over its control channel**, to focus a window, show a workspace, or set up a display. Only the shell may use it.
- **Base already has commands of this kind.** `crowbar-install` installs a vendor app. `crowbar-snapshots` lists, makes, and restores system snapshots. `crowbar-agent` talks with the Agent. Each works at a console and over SSH.
- **Lever's tools are written in Lever**, one at a time.
- **Every app of ours already names its commands.** Each declares GPUI actions, as Studio Settings declares Save, Undo, and Reload. Nothing outside the app can call one.
- **A tree can carry acts.** AccessKit's vocabulary, which [ADR 0047](0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md) took for the tree, says which acts a control takes, as a press or a new value.
- **The root helper the glossary names is not built.**

## The decision

### The OS's actions

- **One library holds the actions of the OS.** An action has a name, typed arguments, and a typed answer. It says whether it changes anything, and whether it needs root. The first are for windows and workspaces, apps, settings, software, and services.
- **The `crowbar` command is its face.** `crowbar <thing> <act>` runs an action, prints for a person, and prints JSON when asked. It describes every action it has, with its types.
- **Everyone calls the same action.** Studio Settings and the shell call the library. The person runs the command, at a terminal, a console, or over SSH. Lever makes a tool for each harness from the command's own description, so a new action reaches every harness with no code in Lever.
- **An action says what is, as well as changing it.** What a setting is now, which software is installed, and what a service is doing are actions too. What changes is heard as an event ([ADR 0052](0052-a-thread-waits-on-what-happens-on-the-machine.md)).
- **The guards stay where they are.** An action that changes something is the harness's to ask about, by the thread's mode. An action that needs root goes to the root helper and raises an ask, in every mode. The command holds no power of its own.
- **The commands Base has become actions** of the same library.

### An app's actions

- **An app of ours gives Fulcrum its actions with its tree**: the commands it has by name, and for each control the acts it takes.
- **The Agent may take one**, on a window it has the use of. It asks Fulcrum, and Fulcrum gives the act to the app. Nothing reaches the app by another road.
- **The person sees it.** In a window on screen, the Agent's pointer goes to the control first, at the pace a person can follow, and the window keeps its outline. A command with no control shows on the window's outline alone.
- **Every rule of the Agent's pointer holds**: the use share, one thread to a window, the hold when the person steps in, the lock, and the stop.
- **An app on the accessibility bus is reached the same way.** The thread asks Fulcrum, Fulcrum decides, and Lever's bridge carries the act to the app.
- **The pointer is still the floor.** An app that offers nothing is used as before.

## Considered Options

- **Services on the session bus.** Typed methods, live properties, and signals, in a standard anyone can inspect. Rejected: every harness would still need Lever between it and the bus, the person at a console would have nothing, and each area would be more to build and to test.
- **Lever's tools alone**, as ADR 0036 had it. The least work. Rejected in ADR 0048: each act is written twice.
- **The Model Context Protocol as the way in for everyone.** Rejected: it is how a harness is reached, and the shell and Studio Settings are not harnesses.
- **The tree stays for reading**, as ADR 0046 had it. Rejected now: that record refused an act through the tree because it would go round Fulcrum. With Fulcrum holding the tree, it goes through.
- **An act through the tree with nothing drawn.** Faster. Rejected: the person would see a window change with no hand in it.

## Consequences

- A new library and the `crowbar` command, in Base. Studio Settings and the shell move onto it, one area at a time.
- Lever's tools for the OS are made from a description and no longer written by hand. The tools that are Fulcrum's, captures and the Agent's pointer, stay as they are.
- The tree protocol of ADR 0047 carries actions as well, and Fulcrum gains the path that gives one to an app.
- ADR 0046's line that the tree is for reading no longer holds. Its line that acting is always done by the Agent's pointer holds for what the person sees: the pointer still goes there.
- The vision's question of when the Agent may act through a tree is answered: under a use share.
- An act through a tree or by name is exact where a click at a place is not. A button that moved is still pressed.
- Left for the spec: the names, how the command reaches Fulcrum for a window, what a thread may do to the person's windows with no share, whether `crowbar-install` and `crowbar-snapshots` keep their names, and how the person at a terminal answers for an action that needs root.
