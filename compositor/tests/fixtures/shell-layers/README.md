# The shell's layers Fulcrum knows by name

The shell draws each of its surfaces as a layer, and names each one. Fulcrum
treats six of those names apart from every other layer: the Agent's surface,
the mark, the lock screen, the screenshot capture, the global Quote popover,
and the global Quote landing pill. Which display each one goes on, what it may
cover, and what the lock leaves drawn all follow from the name.

[`namespaces.json`](namespaces.json) is those six names, written once. Each
key is the surface and each value is the layer's namespace. Fulcrum's tests
hold its constants to this file, and the shell's tests hold the names it opens
those layers with to the same file, so a name changed on one side alone fails
a test.
