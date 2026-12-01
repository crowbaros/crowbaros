# Packages

Packages (`crowbaros-software`, application ID `com.crowbaros.Software`)
opens the installed Void package inventory. It reads the local XBPS database
as the person's account, including when the machine is offline. The window
follows the saved CrowbarOS theme.

Choose **Manual** to see packages explicitly installed or **Dependencies** to
see packages installed automatically. Type a name, version, or description
to filter the current list. **Refresh** rereads the database. If XBPS fails,
the window shows its error and offers **Retry**. Ctrl+L focuses the filter,
Tab moves between controls, and Ctrl+Q closes the window.

**Repositories** browses the configured XBPS indexes. Enter a name or
description and press Enter to search. **Details** shows the repository
version, installed version, installed size, and license. Searches can use
the local indexes offline. When an index is missing, Packages asks XBPS to
fetch it in memory. A failed query shows its diagnostic and a Retry control.

Choose **Preview install** in Details, **Remove…** beside an installed
package, or **Check updates**. The preview lists each XBPS action and version.
For updates it compares the previous installed size with the replacement.
Remote archive bytes are an upper bound before cache hits. XBPS calculates
the final download and disk totals when it prepares the transaction.

**Continue to confirmation** opens a Foot terminal. Base's existing wheel
policy lets sudo authenticate the person there. XBPS resolves the transaction
again, displays the final list, and waits for the person's answer. Answer
`n` to cancel or `y` to apply. The terminal shows live XBPS progress.
Packages mirrors the latest output and refreshes the installed inventory
when the terminal exits, including after a partial failure.

The app combines `xbps-query -l` and `-m` for the installed inventory.
Repository search uses `xbps-query -Rs`. The update preview uses
`xbps-install -Mun` so reading current indexes needs no privileges.
Execution uses `xbps-install -Su` for updates. Recursive removal uses
`xbps-remove -R`, which includes newly unused dependencies and refuses a
removal that would break other installed packages. The GUI and terminal
companion run as the person. Only sudo's transaction command runs as root.

## Build and run on Void

From this directory with Base's GPUI build dependencies installed:

```sh
python3 ../shell/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --locked
target/release/crowbaros-software --version
target/release/crowbaros-software
```

Run the last command in the person's Wayland session. Base installs the binary
and desktop entry. The Packages scenario in the graphical guest checks the
displayed inventory loads and captures the Installed view in Dark and Light.
