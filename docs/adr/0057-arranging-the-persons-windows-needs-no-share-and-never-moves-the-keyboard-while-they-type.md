# Arranging the person's windows needs no share, and never moves the keyboard while they type

**Status:** accepted on December 4, 2026, by Jim Martin. It records three decisions the [Milestone 4 spec](https://github.com/crowbaros/crowbaros/issues/548) made for the actions on windows and workspaces, which no record held. It settles what [ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md) left for the spec: what a thread may do to the person's windows with no share.

The person can ask the Agent for anything the OS can do, and arranging windows is one of those things: show a workspace, move a window to one, give a window the keyboard, close one. The Agent can do none of it except by pressing the person's keys in a window it has the use of. ADR 0049 makes each of these an action, which the person and the Agent call alike. It does not say what guards them.

These are the facts as read on `main` on December 4, 2026.

- **Only the shell and the person's own keys arrange windows.** The shell asks Fulcrum over its control channel to show a workspace or give a window the keyboard. The person has Super+1 to 9, Super+Shift+1 to 9, and Super+W. The bridge the shell serves Studio Settings refuses every op on windows and workspaces.
- **The Agent already knows the windows without a share.** The desktop context gives every window's ID, app, title, workspace, and display, and never what a window holds ([ADR 0044](0044-lever-sends-desktop-context-as-deltas-and-fulcrum-enforces-shares.md)).
- **A share gives what a window holds.** A capture share gives its pixels and its tree. A use share gives its input ([ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md)).
- **The use of a display covers every app's window there**, on the workspace that showed when the share was granted, those there now and those that move there later (ADR 0046). Fulcrum checks a window's display and workspace at each op.
- **The keyboard goes where Fulcrum puts it.** A window shown, raised, and given the keyboard takes the person's next key. Showing another workspace takes the keyboard from the window that had it. Closing the window with the keyboard gives it to the one before.
- **Fulcrum already tells the person's keys from the Agent's.** It holds the Agent's input in a window for two seconds after the person presses a key or a button there (ADR 0046).

## The decision

- **Arranging needs no share.** Listing windows, showing a workspace, moving a window to one, giving a window the keyboard, and asking a window to close use nothing a window holds. A thread may do them to any app's window without a share. Listing changes nothing. The rest are changes, so the thread's mode judges them, as it judges any act that changes something ([ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md)).
- **Closing is asking.** A close is the window's own close, as Super+W sends it. The app may ask the person to save, or refuse.
- **No action moves the person's keyboard while the person types.** Fulcrum refuses an action from a thread that would change where the person's keys go while the person is typing, and says that is why. An action that leaves the keyboard where it is goes ahead. Fulcrum says what counts as typing, in its README.
- **A window brought onto a used display is under that use share**, as any window there is. Where a thread's action shows a window, or moves one, onto a display that thread has the use of, on the workspace the share is pinned to, the thread may use it. Nothing is added for this: it is the use of a display as ADR 0046 wrote it.
- **The shell's surfaces are out of reach.** No action reaches the bar, the Agent's surface, whether a drawer or a window, an ask, or the lock screen. They are not listed, and an action that names one is refused.
- **Locked, they are refused.** While the desktop is locked every action on windows and workspaces is refused, listing too.

## Considered Options

- **A use share to arrange a window.** Rejected: the Agent already sees where every window is, and moving one shows it nothing more. The person would grant a share to have the Agent tidy a workspace.
- **A share of its own for arranging.** Rejected: a third switch for an act the thread's mode already judges.
- **An ask for each act.** Rejected: an ask is for what the OS guards, an act as root ([ADR 0054](0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md)). Moving a window can be undone by moving it back.
- **Hold the action until the person stops typing.** Rejected: the thread waits for an answer it cannot predict, and the keyboard moves later, when the person may have started again.
- **Move the window but leave the keyboard.** Rejected: showing a workspace without its window taking the keyboard leaves the person's keys going to a window they cannot see.
- **Leave a window moved onto a used display out of the use share** until the person shares it again. Rejected: the use of a display would mean less for a window the Agent moved than for one the person did, and Fulcrum would have to remember who moved each.

## Consequences

- Fulcrum gains window and workspace actions for a caller that is not the shell, and a note of when the person last typed.
- The `crowbar` command gains `windows list`, `workspaces show`, `windows move`, `windows focus`, and `windows close`, and Lever makes a tool of each with no code of its own.
- A thread with the use of a display can move any of the person's windows there and then use it. In a mode that asks before a change, the person is asked first. In full access, nothing is asked: the use of a display then reaches as far as the windows the thread chooses to bring to it.
- A thread may close the person's windows. The app's own close guards unsaved work, where the app has one.
- The shell keeps its control channel. Its bar and its keys are the person's own hand, and nothing the shell does needs a thread's rules.
- A window an app opens takes the keyboard, as on any desktop, and an app a thread starts is no different. Whether a thread's `apps start` waits for the person to stop typing is left to a later slice.
