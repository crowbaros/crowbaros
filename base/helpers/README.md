# The desktop's helpers

The programs at the desktop's security boundaries, in one Rust
binary, `crowbar-helpers`. Base installs it in `/usr/local/bin` with a link
for each helper, and the binary takes the helper from the name it runs by:

| Command | Runs as | What it does |
| --- | --- | --- |
| `crowbar-snapshots` | root via sudo | Lists read-only system snapshots. For `create LABEL` or `rollback LABEL`, the helper names the target and reads confirmation from the controlling terminal. It verifies the permanent home and confines writes to Base’s private Btrfs store. |
| `crowbar-unlock` | root | The compositor's unlock authority ([ADR 0032](../../docs/adr/0032-fulcrum-serves-the-shell-and-the-persons-apps.md)). It takes the person's password from the shell's user ID alone, checks it against `/etc/shadow` through libcrypt, and only then tells the compositor to unlock. A wrong password costs a pause, and it hears one attempt at a time. Once it has answered, the password that matched unlocks the person's keyring ([ADR 0041](../../docs/adr/0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md)): `gnome-keyring-daemon --replace --unlock`, run as the person in the apps' environment, gets it on its standard input alone, and the helper logs whether the keyring unlocked, never the password. That runs on a thread of its own, one at a time, so the next unlock is answered at once; one that comes while the keyring is still being unlocked skips it. Locking leaves the keyring as it is. `crowbar-unlock lock` locks, as zzz's suspend hook does; `crowbar-unlock hash PASSWORD` prints a hash for `/etc/shadow`, as the image build sets the lab's password |
| `crowbar-launcher` | root, then the person | Binds the launcher's socket, becomes the person's account with its groups, starts the person's session bus at `/run/user/1003/bus` and starts it again whenever it exits or stops answering, and starts the desktop entries the shell asks for with `gio launch`. Reads the person's saved appearance, Input, and Power preferences for the shell from fixed filenames, with bounded size and ownership checks, and reads and saves where the person left the Agent's surface (`drawer.json`: the drawer's width as a part of its display's, and whether the surface is a window, the only two values the shell may say), and the person's launcher entries with the icons launcher entries name, drawn into bounded pixels. Takes requests from the shell's user ID alone. `crowbar-launcher as-app PROGRAM [ARGS]` runs a program as the launcher starts an app, with the same environment and in the person's home; it changes no account, and only the person's may run it. Every app, and the bus itself, gets the bus's address |
| `crowbar-shell-connect` | the shell's account | Connects the shell to the compositor's sockets, checks the compositor's account serves them, and becomes the shell with both connections |
| `crowbar-ctrl-alt-del` | root | Takes `ctrl-alt-del` from the compositor's account alone, and sends init the SIGINT the kernel would |

`crowbar-helpers <helper> [ARGS]` runs a helper by name.

The socket helpers check their peers with `SO_PEERCRED`. Their runit services are in
[`../desktop/`](../desktop/).

On its own socket a helper takes one line of JSON and answers with one. To
the compositor, `crowbar-unlock` speaks the compositor's framing
([`crowbar-ipc`](../../libs/crowbar-ipc/src/frames.rs)): a length and then JSON,
with the version stated first, as
[the control channel](../../compositor/README.md#the-control-channel) has
it.

The launcher also serves Viewer's fixed `wallpaper.rgba` preference through
`wallpaper_info` (revision and dimensions) and `wallpaper_data` (pixels for
that revision). These requests retain the shell-only peer check. The helper
opens the fixed configuration directory without following symlinks, requires
a regular file owned by the person with one link, and validates dimensions
and the exact length before reading pixels. A wallpaper is at most 4096 pixels
on either side and 4,194,304 pixels total. The shared format is in
[`crowbar-theme`](../../libs/crowbar-theme/src/wallpaper.rs); the data response
is base64 so the request protocol remains one JSON line. Neither the shell
nor the helper decodes an image file or accepts a caller-supplied path.

`launcher_entries` gives the shell the person's launcher entries and the
icons launcher entries name ([ADR 0040](../../docs/adr/0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md)).
It takes no argument, and keeps the shell-only peer check. The launcher
service reads `~/.local/share/applications` through directory descriptors,
following no symlink, and reads each `.desktop` file there that is a regular
file the person owns, with one link, of at most 64 KiB of UTF-8, at most 1024
of them, by file name. One the launcher would list, an application neither
hidden nor kept from display, with a name, a way to start it, and its
`TryExec` program on the person's `PATH`, comes back with its text and its
full path, by which `launch` starts it, at most 64 of them. Any other comes
back as its ID alone, marked hidden, so it still takes the place of a system
entry of the same ID and takes none of the 64 places. A folder that is a
symlink, or is not the person's, holds none, and the system's icons still
come back.

For each `Icon=` the listed entries name, and then each that the system's
entries in `/usr/local/share/applications` and `/usr/share/applications`
name but for hidden ones, it looks for a PNG or an SVG in the person's
`~/.local/share/icons`, then `/usr/local/share/icons` and `/usr/share/icons`:
in the hicolor theme's `scalable/apps`, then each of its PNG sizes, from 48
up to 1024 and then down to 16, then as a file of its own; then in
`/usr/share/pixmaps`. Or it takes the full path `Icon=` gives, if that is in
the person's home or one of those icon folders, and nowhere else. A PNG file may
be at most 1 MiB and 1024 pixels on a side, and an SVG file at most 256 KiB.
In the system's folders, which only root may change, a symlink is followed
to a file root owns. In the person's folder and on a full path no symlink is
followed, and the file must be root's or the person's alone, with one link.
An SVG is drawn with no fonts and nothing it links to, and a compressed one
is refused. Each icon comes back drawn into 48 by 48 pixels of straight
RGBA, base64, by its `Icon=` value, at most 128 of them.

The request never holds the launcher service for long. It looks up at most
512 icon names. A name found in no icon folder is remembered, and costs no
lookup until a file is added to or removed from one of the folders it is
looked for in. Each icon file is read and drawn on a thread of its own, so a
read that stalls holds that thread and not the launcher service, and one
reply waits for reading and drawing 300 ms in all. An icon not drawn by then
is left out and counted in `deferred`; its drawing goes on, is not started
again while it runs, and records what it drew, so a later reply has it. What
is drawn is remembered for that version of its file. A file that cannot be
read or drawn, whose reading and drawing took longer than 300 ms themselves,
or whose thread ended in a panic, is remembered as such, and not tried
again. At most four drawings run on after their replies stopped waiting;
past that, none is started until one ends. A `TryExec` program is looked
for only in the person's home and the system's `/usr`, `/bin`, and `/sbin`,
which answer at once, by a path of plain names, one part at a time, following
no link. A link at the end is read, not followed, and the program it names is
looked for the same way, once; a relative name is taken from the link's own
folder, each `..` it starts with taking one part off that folder. A look that would leave those folders, by a
path elsewhere, a `..`, or a link, is not made: a full path is then taken to
be there, so its entry is listed, and a folder on the `PATH` is passed over. The
person's entries and the icon folders are still read on the launcher
service's own thread, so a home on a file system that stalls can still hold
it. The whole reply is at most 4 MiB. What does not fit is left out, and
`omitted` counts the entries left out for the reply's bounds.

## Build and test

Base's build builds and tests it in its Void build root with the compositor
and the apps. On a host with Rust and libxcrypt:

```sh
cargo test --locked
```

The tests need no root, and serve real sockets in the system's temporary
directory. One test starts a real session bus with the host's
`dbus-daemon`, kills it, and sees it started again. It runs only with
`CROWBAR_HOST_BUS_TESTS=1`, which CI sets, and otherwise prints that it
skipped. Its bus has a configuration of its own that activates nothing, and
its runtime directory is a temporary one. No test starts a
keyring: Base's boot checks drive the real one in the guest.
