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

Choose **Preview install** in Details or **Remove…** beside an installed
package. The preview lists each XBPS action and version.
For a package that is installed it compares the previous installed size with the replacement.
Remote archive bytes are an upper bound before cache hits. XBPS calculates
the final download and disk totals when it prepares the transaction.

Choose **Install** or **Remove** from the preview to call
`crowbar-actions` (`software install` or `software remove`),
which asks Base's root helper (`crowbar-root-helper`). Fulcrum draws the ask
directly over the desktop with each exact XBPS command — no Foot terminal and no
`sudo` password. Press `Ctrl+Alt+Enter` or click **Yes** after the half-second
wait to run the transaction, or press `Escape` or click **No** to cancel. Live
XBPS output streams straight from the root helper into the Packages window, and
Packages refreshes the installed inventory when the transaction finishes,
including after a partial failure.

The app combines `xbps-query -l` and `-m` for the installed inventory.
Repository search and package details run through `crowbar-actions`
(`software search` and `software show`). A preview is XBPS's own dry run as
the person.
Execution runs through `crowbar-root-helper`, which executes `xbps-install -y`
(or `-Sy`) or `xbps-remove -y` as root only after Fulcrum confirms the exact
act bytes. A removal takes the named package alone. XBPS refuses one that would
break other installed packages. What only the removed one needed stays until an
update of everything cleans it up.
The GUI runs as the person and never spawns a terminal or `sudo`.

## Updates

**Updates** lists the vendor apps and Void packages that have an update, with
one button, **Update everything**. The page opens on what the last look found
and looks again when that is older than 10 minutes or from before the machine
started, or when the person chooses
**Check again**. Nothing is installed by a look. An app is named here as under
[Vendor apps](#vendor-apps), while the ask names its recipe's file.

The button calls `crowbar_actions::software::updates::start_in_background`,
the same [action](../../libs/crowbar-actions/README.md#updating-everything) the
Agent uses. There is one ask, however much the update holds, and none when only
vendor apps are updated and need no Void package. The page then promises no
snapshot, since none holds the home. Before the yes the
page offers **Cancel**. After it, the page shows each step in plain words, with
the raw output behind **Details**. The update runs in a process of its own, so
closing the window never stops it. While one runs, and until the person has left
its result, Packages opens on this page. Closing the window while it shows the
result counts as leaving it. A result that came while no window showed it is
there at the next opening. It gives way to the list once a later look has found
updates, unless something in it still needs the person: a part that failed, an
app to reopen, or a restart.

The result puts first what needs the person:

- **Restart now** or **Later**, when a new kernel, graphics driver or C library
  needs a restart. It is offered here alone, and not again after a restart or
  once the person leaves the result. When nobody answered it and the next update
  is called off, the offer stands above the list. When that update fails, stops
  partway or can make no snapshot, the offer is below what the page says of it.
- Each app, or the system's packages, that was not updated or could not be
  checked, with **Try again**. An app tried again leaves the list once it is
  updated, and the rest of the result stays.
- Each app that still runs its old version.
- What was cleaned up, and how much space it held. What could not be removed is
  under **Details**, with the names of what went.
- **Go back…**, which has the system return to the snapshot at the next restart.

When no snapshot can be made, nothing is updated. The page says why and offers
**Update without a snapshot** and **Try again**. An update that was cut short
says so, with the way back when its snapshot was made. One cut short while it
cleaned up says that the updating was done. While the system waits
to go back to a snapshot, the page offers that restart in place of an update. The snapshots of the last
3 updates are listed below the updates. The link `crowbar-packages://updates` opens this page. The
[updates icon in the bar](../shell/README.md#how-it-behaves-on-the-desktop) and the Command Launcher's **Updates** open it.

## Vendor apps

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
ask once the release is downloaded and checked and before anything changes in
home, streaming live output into the window. Removing an app also asks for the
Void packages that were installed for it and that nothing else needs.

Opening Vendor apps also runs `crowbar_vendor_apps::check`, which looks up
each installed app that does not update itself and installs nothing. An app
with a newer release shows the release and the version installed in its row,
with an **Update** button, and its details say when the app is running now,
since updating replaces its program. Packages opens straight on Vendor apps
when started with the link `crowbar-packages://vendor-apps`, which its launcher
entry passes on (`Exec=crowbaros-software %u`).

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
