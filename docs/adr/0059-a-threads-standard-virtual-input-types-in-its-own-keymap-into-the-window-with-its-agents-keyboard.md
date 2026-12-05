# A thread's standard virtual input types in its own keymap into the window with its Agent's keyboard

**Status:** accepted on December 5, 2026, by Jim Martin. It settles what [ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md) and [ADR 0047](0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md) left for the slice ([#541](https://github.com/crowbaros/crowbaros/issues/541)): which standard protocols are offered on a thread's socket, and the way to give a window the Agent's keyboard. The shares, the Agent's pointer, and every rule that holds it stay as those records wrote them.

ADR 0046 opens a second door onto the Agent's pointer for the programs a thread runs that were not written for CrowbarOS: the standard virtual keyboard and virtual pointer, a list of windows, and a way to give one of them the Agent's keyboard. The question was which protocols those are, and what a key and a point mean when the Agent's pointer is always in one window.

These are the facts as read on December 5, 2026. What is said of Fulcrum was read in its code on `main`. What is said of other programs was read in their source, and not run against Fulcrum.

- **The standard protocols.** Tools that type and point on Wayland speak `zwp_virtual_keyboard_v1`, which wlroots carries outside wayland-protocols, and `zwlr_virtual_pointer_v1`, from wlr-protocols. Smithay, which Fulcrum studies and does not use ([ADR 0028](0028-the-compositor-is-written-from-the-ground-up.md)), implements both.
- **No standard protocol gives a listed window the keyboard.** `ext_foreign_toplevel_list_v1`, which a thread's socket already offers, has no request at all. `zwlr_foreign_toplevel_manager_v1` is a second list of windows whose handles can be activated, and tools such as `wlrctl` use it to focus a window. Its `activate` means the person's focus.
- **A virtual keyboard brings its own keymap.** It must send one before its first key. Tools such as `wtype` make a keymap of their own for each run, with the keysyms they need at keycodes of their choosing, so they can type a character no layout of the person's has.
- **A virtual pointer is placed on an output.** Its absolute motion spans the output it was made with, or the whole layout when it was made with none.
- **The Agent's pointer is always in one window.** Every op names a window and a place in that window's own coordinates. The windows a thread opens live in the Agent's workspace, on no display ([ADR 0053](0053-an-agents-workspace-needs-no-display.md)).

## The decision

- **A thread's socket alone is offered** `zwp_virtual_keyboard_manager_v1`, `zwlr_virtual_pointer_manager_v1`, and `zwlr_foreign_toplevel_manager_v1`. The shell, the person's apps, Lever's manager connection, and the person's actions socket are refused all three.
- **Two ways give a window the thread's Agent's keyboard, and one core call does it.** `crowbar_agent_ops_v1` gains `give_keyboard`, for a window the thread's lists name, and answers done or refused with the reasons the input ops give. A handle's `activate` on `zwlr_foreign_toplevel_manager_v1` does the same and cannot refuse aloud. A virtual pointer's press in a window gives it the keyboard too, as a click gives the person's. None of them moves the person's keyboard.
- **The wlr list is the thread's list.** It holds the windows `ext_foreign_toplevel_list_v1` holds, and a handle shows `activated` while its window has the thread's Agent's keyboard. Its other requests, to maximize, minimize, make fullscreen, close, or set a rectangle, are dropped. Arranging is the `crowbar` command's ([ADR 0057](0057-arranging-the-persons-windows-needs-no-share-and-never-moves-the-keyboard-while-they-type.md)).
- **A virtual keyboard's keys go to the window with the thread's Agent's keyboard, read in the keymap the virtual keyboard gave.** Fulcrum compiles that keymap with libxkbcommon and sends the app the text the library writes, never the bytes it was given. The app is sent the person's keymap again before the person's keyboard reaches it, and before a key from Lever's ops.
- **Where a virtual pointer goes depends on how it was made.** One made with an output maps its motion onto that output, and its events go to the app's window under it on the workspace showing there. One made with no output moves within the window that has the thread's Agent's keyboard, at that window's own size, wherever that window is.
- **The keyboard follows the thread's order.** `give_keyboard` and `activate` wait their turn behind the keys the thread sent before them. A key held down where the keyboard was is let go there. The keyboard leaves a window when the thread's use of it ends, and stays through a hold, a stop, or the lock, since the Agent goes on there after them.
- **Every event goes through Lever's ops.** A thread's events run in one queue, in the order they came, each as a call on the same code as Lever's ops: the use share, one thread to a window, the Agent's own clipboard, the pace, the hold when the person steps in, the lock, and the stop. A rule added there later binds both. In a window on screen a glide finishes before the click after it, and keys are spaced at the `text` op's rate. A refused event is dropped, as is one past the queue's bound, and touches no window. A release is never dropped: it only undoes what was given.
- **libei stays out.** Fulcrum's test that keeps it out of the binary stands.

## Considered Options

- **The wlr list alone.** Tools written for wlroots would work unchanged. Rejected: a program that asks would never learn why it was refused, and the thread's own wire would have no way to say it.
- **Our request alone.** No second list of windows. Rejected: no tool not written for CrowbarOS could ever choose where its keys go.
- **Read every key in the person's keymap.** Fulcrum would turn each keysym into a key of the person's layout, as the `text` op does. Rejected: a tool that types a character the layout lacks would type nothing, and every key would need a keysym the tool never meant.
- **Pass the client's keymap to the app as it came.** Rejected: a thread's program could hand the person's app a file it later changes or shrinks, and the app would read text Fulcrum never checked.
- **A virtual pointer maps onto the layout alone**, as wlroots does. Rejected: the windows a thread opens are on no display and could not be pointed at, and a program that captured one window could not click where it saw.
- **A virtual pointer always moves within the given window.** Rejected: a tool that reads a display would click in the wrong place.

## Consequences

- Fulcrum speaks three more protocols, and `crowbar_agent_ops_v1` goes to version 2. Lever's client, which binds version 1, is unchanged.
- An app's keyboard may be sent a keymap that is not the person's, for as long as a thread's virtual keyboard types there. The person's comes back before their next key reaches it.
- A thread's program can type any character its keymap holds into a window it has the use of. That is no more than the use share gave.
- A key a virtual keyboard holds down is let go wherever the Agent's input is: at the stop, the hold, the lock, the end of the use, when the keyboard moves to another window, when the device goes, and when the thread's socket closes. No app is left repeating it.
- A virtual keyboard's keymap must be in a file in memory, a memfd or one in `XDG_RUNTIME_DIR`, as the tools that make one use, so no file system can keep Fulcrum waiting.
- What a program learns from the standard protocols is still less than from ours. Only `give_keyboard` says why it was refused.
- An app the person starts still gets no virtual input. Whether the person's own scripts may send it is still a later record, as ADR 0046 left it.
