# An idle visit

Fulcrum connects to the launcher's private Unix stream socket only while the
desktop may show idle art. The launcher checks the compositor's user ID on
both streams. Each invitation carries one byte and exactly one `SCM_RIGHTS`
descriptor, the client end of a new Wayland stream.

- [`1`](invite) asks for automatic playback. The person must have it enabled.
- [`M`](manual) asks for one visit from **Start Screensaver**. A missing
  preference selects the defaults for this visit. Neither kind of invitation
  can override an invalid preference, an unverified pair or a lock.

After the player greets the launcher and before it starts drawing, the
launcher can send [`K`](keyboard-only) once on the invitation stream. This
tells Fulcrum to consume mouse and touchpad input without dismissing the
picture or moving the lock or suspend deadline. Silence keeps mouse wake on.
An unexpected or repeated byte ends the visit.

Closing the invitation withdraws permission, including during startup.
A new visit needs both new streams. No path, command, input event or
account name crosses this channel.
