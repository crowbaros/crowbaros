# The shell's window with the Agent's app ID is the Agent's surface

**Status:** accepted on December 1, 2026, by Jim Martin. Proposed on November 30 by Jim Martin. It adds to [ADR 0032](0032-fulcrum-serves-the-shell-and-the-persons-apps.md).

[ADR 0032](0032-fulcrum-serves-the-shell-and-the-persons-apps.md) settled what Fulcrum offers the shell. Part of that is the Agent's surface: the shell draws it as a layer surface, the drawer, on its trusted socket. Fulcrum takes the summon gesture and tells the shell, gives the surface the keyboard when the shell asks with `focus_agent`, and leaves the surface out of the desktop context a turn is sent.

The [vision](../VISION.md) now says the person can pop the drawer out into a window of its own, so a long answer or a diff has the room a window has, and the surface can sit among the person's windows. A window is not a layer surface. Fulcrum has to know which window is the Agent's surface, or the gesture, the keyboard, and the desktop context all treat it as one more app.

## The decision

- **A window is the Agent's surface when the shell's own client made it and its app ID is `com.crowbaros.Agent`.** Both must hold. The shell is the client on the trusted socket of ADR 0032, so Fulcrum knows it by its connection, not by anything the client says of itself.
- **An app's window with that app ID is an app's window.** The app ID alone gives nothing: the gesture does not take such a window for the Agent's surface, `focus_agent` does not give it the keyboard, and the desktop context lists it like any other.
- **As a window, the Agent's surface is laid out with the person's others.** Fulcrum tiles it, moves it between workspaces, and closes it as it does any window. It is no longer above every window, and it does not cover a fullscreen one.
- **The summon gesture and `focus_agent` work on the window as they do on the drawer.** The gesture tells the shell whether the surface has the keyboard. `focus_agent` shows the window's workspace, raises it, and gives it the keyboard. `unfocus_agent` gives the keyboard back to the window that had it.
- **The desktop context leaves the Agent's window out.** The snapshot does not list it, and names as active the window that had the keyboard before it, as it does for the drawer.
- **There is one Agent's surface at a time:** the drawer, or the window. The shell puts one away before it shows the other.

## Considered Options

- **Keep the surface a layer surface and let it float and resize.** Nothing new for Fulcrum to recognise. Rejected: a layer surface is not laid out with the person's windows, cannot be tiled or sent to a workspace, and would need its own moving and sizing, which windows already have.
- **A request on the shell's control channel that names the window.** The shell would say "this window is the Agent's surface". Rejected for now: the window does not exist until the shell makes it, so the request and the window would have to be matched up afterwards, and the app ID on the shell's own connection says the same with no second step.
- **Take any window with the app ID.** Simplest. Rejected: any app could then take the summon gesture's keyboard and hide itself from the desktop context by naming its window.

## Consequences

- Fulcrum's choice of which surface is the Agent's has two cases. Its tests cover the shell's window, an app's window with the same app ID, and the desktop context with the window up.
- Popped out, the surface can be covered by other windows or sit on a workspace that does not show. The gesture brings it forward.
- A fullscreen window is not covered by the Agent's window, so the shell still shows the mark over a fullscreen window while the surface is a window.
- If the shell is ever split into more than one client, the client that draws the Agent's surface must be the one on the trusted socket.
