# The app IDs Fulcrum knows by name

Fulcrum treats the windows of two app IDs apart from every other window. A
window of the shell's with the Agent's app ID is the Agent's surface, popped
out of the drawer. A window with Lever Settings' app ID opens centred on the
display the pointer is on, in the room the Agent's drawer leaves beside it.

[`app-ids.json`](app-ids.json) is those two app IDs, written once. Each key is
the app and each value is its app ID. Fulcrum's tests hold its constants to
this file. The shell's tests hold the app ID it gives the Agent's window, and
the desktop entry it launches Lever Settings from, to the same file. Lever
Settings' tests hold the app ID it gives its window, and its desktop entry, to
it too. An app ID changed on one side alone fails a test.

## Window symbols

[`window-icons.json`](window-icons.json) pairs the app IDs that the shell
and Fulcrum share with their symbol names. The shell looks up desktop IDs
with the `.desktop` suffix. Fulcrum uses the window app ID itself.
Tests at both ends hold these names together. The [mask exporter](../../../../libs/crowbar-ui/examples/frame_icons.rs)
uses the same list to render all three treatments for each window symbol
and the generic application fallback. The Agent's mark stays separate.

The `chromium-browser` window ID also matches the `chromium.desktop`
entry and uses the browser symbol. For `mpv`, Fulcrum draws the Viewer
symbol until the shell supplies the player's own launcher artwork.
