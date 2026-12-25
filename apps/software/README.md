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

**Repositories** browses the configured XBPS indexes through
`crowbar_actions::software::search`. Enter a name or description and press
Enter to search. **Details** calls `crowbar_actions::software::show` and shows
the repository version, installed version, installed size, and license. Both run
as the person with no root and no ask. Searches can use the local indexes
offline. When an index is missing, `crowbar-actions` asks XBPS to fetch it in
memory. A failed query shows its diagnostic and a Retry control.

Choose **Preview install** in Details, **Remove…** beside an installed
package, or **Check updates**. The preview lists each XBPS action and version.
For updates it compares the previous installed size with the replacement.
Remote archive bytes are an upper bound before cache hits. XBPS calculates
the final download and disk totals when it prepares the transaction.

Choose **Install**, **Remove**, or **Apply updates** from the preview to call
`crowbar-actions` (`software install`, `software remove`, or `software update`),
which asks Base's root helper (`crowbar-root-helper`). Fulcrum draws the ask
directly over the desktop with each exact XBPS command — no Foot terminal and no
`sudo` password. Press `Ctrl+Alt+Enter` or click **Yes** after the half-second
wait to run the transaction, or press `Escape` or click **No** to cancel. Live
XBPS output streams straight from the root helper into the Packages window, and
Packages refreshes the installed inventory when the transaction finishes,
including after a partial failure.

The app combines `xbps-query -l` and `-m` for the installed inventory.
Repository search and package details run through `crowbar-actions`
(`software search` and `software show`), and the update preview uses
`xbps-install -Mun` so reading current indexes needs no privileges.
While XBPS itself has an update, that command lists only XBPS and what is tied
to it. The preview then asks XBPS for the rest in a temporary folder under
`/var/tmp`, whose package database says what the system's own will say once
XBPS is updated, and shows both lists as one. It names every package the update
will change. With XBPS on hold and an update for it, XBPS updates nothing else,
so the preview says how to release it.
Execution runs through `crowbar-root-helper`, which executes `xbps-install -y`
(or `-Sy`), `xbps-remove -Ry`, or `xbps-install -Suy xbps` followed by
`xbps-install -Suy` as root only after Fulcrum confirms the exact act bytes. Recursive removal includes newly unused
dependencies and refuses a removal that would break other installed packages.
The GUI runs as the person and never spawns a terminal or `sudo`.

Choose **Vendor apps** in the top bar to browse known vendor-app recipes
(CrowbarOS's shipped recipes in `/usr/share/crowbaros/recipes/` and the
person's own in `~/.config/crowbaros/recipes/`) through
`crowbar_vendor_apps::list` and `show`, and to **Install**, **Update**,
or **Remove** them through `crowbar_vendor_apps`, the vendor-app engine
([`crowbar-vendor-apps`](../../libs/crowbar-vendor-apps/README.md)).

Each app is under the name its recipe gives it. A recipe can give any name, so
an app that is not from a shipped recipe also shows its recipe's file name:
Google Chrome (fast-web). The row of a personal recipe that takes a shipped
one's place says **Replaces CrowbarOS's recipe**. When an installed app's recipe is refused, its
details say why and offer only **Remove**.

Recipes without `[root]` run completely as the person with no ask; recipes
declaring `[root]` acts send those still needed, in order, to Base's root helper behind one Fulcrum
ask before anything changes in home, streaming live output into the window.

Opening Vendor apps also runs `crowbar_vendor_apps::check`, which looks up
each installed app that does not update itself and installs nothing. An app
with a newer release shows the release and the version installed in its row,
with an **Update** button, and its details say when the app is running now,
since updating replaces its program. Packages opens straight on Vendor apps
when started with the link `crowbar-packages://vendor-apps`, which its launcher
entry passes on (`Exec=crowbaros-software %u`). That is the link Base's
[vendor-app update check](../../base/README.md#vendor-app-updates) opens when
the person clicks its notification.

## Build and run on Void

From this directory with Base's GPUI build dependencies installed:

```sh
python3 ../../third_party/gpui/packaging/prepare-gpui.py
cargo build --release --locked
cargo test --locked
../../target/release/crowbaros-software --version
../../target/release/crowbaros-software
```

Run the last command in the person's Wayland session. Base installs the binary
and desktop entry. The Packages scenario in the graphical guest checks the
displayed inventory loads and captures the Installed view in Dark and Light.
