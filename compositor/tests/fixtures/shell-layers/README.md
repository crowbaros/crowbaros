# The shell's layers Fulcrum knows by name

The shell draws each of its surfaces as a layer, and names each one. Fulcrum
recognizes the Agent's surface, the launcher, the mark, the lock screen, the screenshot
capture, its preview, standalone status and pinned cards, the global Quote
popover, and the global Quote landing pill. Which display each one goes on,
what it may cover, and what the lock leaves drawn all follow from the name.

When the launcher opens the drawer on the same display, Fulcrum keeps
the incoming drawer and its asks out of view until the launcher releases
the keyboard. Opening the launcher over an existing drawer leaves that
drawer in place.

[`namespaces.json`](namespaces.json) lists those names once. Each
key is the surface and each value is the layer's namespace. Fulcrum's tests
hold its constants to this file, and the shell's tests hold the names it opens
those layers with to the same file, so a name changed on one side alone fails
a test.
