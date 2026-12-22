# The app IDs Fulcrum knows by name

Fulcrum treats the windows of these app IDs apart from every other window. A
window of the shell's with the Agent's app ID is the Agent's surface, popped
out of the drawer. The rules for where a window opens apply to it as to an
app's window. A window with Lever Settings' app ID opens centred on the
display the pointer is on, in the room the Agent's drawer leaves beside it.

[`app-ids.json`](app-ids.json) lists the app IDs, written once. Each key is
the app and each value is its app ID. Fulcrum's tests hold its constants to
this file. The shell's tests hold the app ID it gives the Agent's window,
which Studio Settings shares, and the desktop entry it launches Lever Settings
from, to the same file. Lever Settings' tests hold the app ID it gives its
window, and its desktop entry, to it too. An app ID changed on one side alone
fails a test.

The placement guide has a dedicated ID. The actions library appends a
period and the exact target app ID for a per-app guide. Fulcrum uses that
suffix to open the guide at the right rectangle. A guide never occupies
a stagger slot or appears in a placement picker. Both ends check the
`placement-guide` entry.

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
