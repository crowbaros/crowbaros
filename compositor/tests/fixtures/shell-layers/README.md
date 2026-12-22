# The shell's layers Fulcrum knows by name

The shell draws each of its surfaces as a layer, and names each one. Fulcrum
recognizes the Agent's surface, the launcher, the mark, the lock screen, the screenshot
capture, its preview, standalone status and pinned cards, the global Quote
popover, the global Quote landing pill, notification cards, and a
recording's countdown, menu, two marks and preview of the camera. Which display each one goes on,
what it may cover, what the lock leaves drawn, and what a recording leaves
out all follow from the name.

A recording of a display does not hold `recording_mark`,
`recording_floating_mark`, `recording_countdown`, `recording_camera`,
`recording_menu`, `notifications`, `capture` or `capture_notice`, or their
popups. The last two show a picture of the display with the others in it. The
recorder draws the camera into the video itself, so a preview in it would be
there twice. A display shared with a thread and what other apps capture leave
the preview out too, and `capture_notice`, whose thumbnail may hold it.
`recording_camera` is drawn over the bar and the windows and right under
`recording_mark` and `recording_floating_mark`, so it never hides Stop.
`capture_pins` and `capture_status` stay in a recording. Fulcrum draws `mark`
and `recording_floating_mark`, and gives them the pointer, only while their
display shows a fullscreen window. `recording_mark` is an ordinary layer in the
top band.

Only the shell can open a layer. Apps' and threads' captures leave out the
screenshot capture layer and its menus, since its picture shows which windows
are the Agent's.

When the launcher opens the drawer on the same display, Fulcrum keeps
the incoming drawer and its asks out of view until the launcher releases
the keyboard. Opening the launcher over an existing drawer leaves that
drawer in place.

[`namespaces.json`](namespaces.json) lists those names once. Each
key is the surface and each value is the layer's namespace. Fulcrum's tests
hold its constants to this file, and the shell's tests hold the names it opens
those layers with to the same file, so a name changed on one side alone fails
a test.
