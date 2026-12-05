# The desktop's helpers

The programs at the desktop's security boundaries, in one Rust
binary, `crowbar-helpers`. Base installs it in `/usr/local/bin` with a link
for each helper, and the binary takes the helper from the name it runs by:

| Command | Runs as | What it does |
| --- | --- | --- |
| `crowbar-root-helper` | root | Base's root helper ([ADR 0054](../../docs/adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md)). Listens on `/run/crowbar-root-helper/socket` in a `0750` `root:<person_group>` directory, checks every caller's user ID with `SO_PEERCRED` against the person's account (`1003`) alone (refusing `crowbar-shell`, root, and every other account before reading a byte), attributes each caller to a Lever thread or the person's own program via its control group (`crowbar_ipc::cgroup`), runs read-only root queries (`snapshots list`, `status`) with no ask, and for `software install`, `software remove`, `software update`, `power restart`, `power off`, `power sleep`, `snapshots create`, `snapshots restore`, `services start`, `services stop`, and `services restart` acts, an explicit root command (`argv` and a working directory), and ordered lists of them, from the person or a thread, sends the exact canonical act, with what it does, to Fulcrum's root-only ask socket (`--fulcrum-socket /run/crowbar-trusted/root-helper/compositor`) marked as the person's or that thread's, carries it out only on Fulcrum's matching `yes` (XBPS, or Void's `reboot`, `poweroff`, or `zzz`, `sv` on a service in `/var/service`, or the snapshot change itself). It refuses to stop or restart [a service Base keeps up](#the-services-base-keeps-up), with the reason, before any ask, and streams any output straight back to the caller. One confirmed act or batch runs at a time, so the machine never restarts partway through a package transaction. A thread's ask waits through Fulcrum's restart. |
| `crowbar-snapshots` | root | Verifies the permanent home and reads or stages snapshots in Base's private Btrfs store. On the desktop, `crowbar-root-helper` lists, makes, and restores system snapshots with this same code, behind Fulcrum's ask for a change. At a console, `sudo crowbar-snapshots create LABEL` or `rollback LABEL` asks the person to type `yes` at the terminal first. |
| `crowbar-unlock` | root | The compositor's unlock authority ([ADR 0032](../../docs/adr/0032-fulcrum-serves-the-shell-and-the-persons-apps.md)). It takes the person's password from the shell's user ID alone, checks it against `/etc/shadow` through libcrypt, and only then tells the compositor to unlock. A wrong password costs a pause, and it hears one attempt at a time. Once it has answered, the password that matched unlocks the person's keyring ([ADR 0041](../../docs/adr/0041-base-gives-every-app-a-session-bus-a-secret-store-notifications-and-a-portal.md)): `gnome-keyring-daemon --replace --unlock`, run as the person in the apps' environment, gets it on its standard input alone, and the helper logs whether the keyring unlocked, never the password. That runs on a thread of its own, one at a time, so the next unlock is answered at once; one that comes while the keyring is still being unlocked skips it. Locking leaves the keyring as it is. `crowbar-unlock lock` locks, as zzz's suspend hook does; `crowbar-unlock hash PASSWORD` prints a hash for `/etc/shadow`, as the image build sets the lab's password |
| `crowbar-launcher` | root, then the person | Binds the shell's launcher socket (`/run/crowbar-launch/socket`), becomes the person's account with its groups, starts the person's session bus at `/run/user/1003/bus` and starts it again whenever it exits or stops answering, binds the person's private launch socket at `/run/user/1003/crowbar-launcher/socket`, and starts desktop entries with `gio launch` (with optional file or link arguments). On the shell's socket, takes requests from the shell's user ID alone: launching apps, reading the person's saved appearance, Input, and Power preferences from fixed filenames with bounded size and ownership checks, reading and saving where the person left the Agent's surface (`drawer.json`: the drawer's width as a part of its display's, and whether the surface is a window, the only two values the shell may say), quick controls (the power words `suspend`, `reboot`, and `poweroff` become `power sleep`, `power restart`, and `power off`, which it asks the root helper for as the person, on a thread of its own, so the shell stays off the root helper's socket), and the person's launcher entries with the icons launcher entries name, drawn into bounded pixels. On the person's socket (`0700` directory, `0600` socket), takes only `launch` requests from the person's user ID alone so `crowbar apps start` starts an app as the person's app outside any Lever thread's control group. `crowbar-launcher as-app PROGRAM [ARGS]` runs a program as the launcher starts an app, with the same environment and in the person's home; it changes no account, and only the person's may run it. Every app, and the bus itself, gets the bus's address |
| `crowbar-shell-connect` | the shell's account | Connects the shell to the compositor's sockets, checks the compositor's account serves them, and becomes the shell with both connections |
| `crowbar-ctrl-alt-del` | root | Takes `ctrl-alt-del` from the compositor's account alone, and sends init the SIGINT the kernel would |

`crowbar-helpers <helper> [ARGS]` runs a helper by name.

The socket helpers check their peers with `SO_PEERCRED`. Their runit services are in
[`../desktop/`](../desktop/).

On its own sockets, `crowbar-unlock` and `crowbar-launcher` take one line of
JSON and answer with one. To the compositor, `crowbar-unlock` speaks the
compositor's framing ([`crowbar-ipc`](../../libs/crowbar-ipc/src/frames.rs)):
a length and then JSON, with the version stated first, as
[the control channel](../../compositor/README.md#the-control-channel) has it.
`crowbar-root-helper` speaks the same version-1 framed JSON on its socket.

## The launcher service's `launch` request and person socket

Both sockets accept `{"op":"launch","desktop":"<abs .desktop path>","args":[...]}`
(`args` optional, defaulting to `[]`, at most 64 non-empty NUL-free file paths
or links up to 4096 bytes each). `crowbar-launcher` refuses a link that is not
a `file:` URI unless the desktop entry's `Exec=` has a `%u` or `%U` field code
(or the entry is `DBusActivatable=true`), since `gio launch` would silently
drop it. Files always pass: `gio launch` hands them to an `Exec=` with no
field code as `%f`. It passes `--` before the desktop entry path and arguments
to `gio launch` so a filename starting with `-` is never parsed as an option.

Why a second socket at `/run/user/<uid>/crowbar-launcher/socket`:
`/run/crowbar-launch/socket` stays owned by `root:crowbar-shell` (`0750`
directory, `0660` socket) and refuses every account except `crowbar-shell` so
no app can tamper with the shell's launcher channel or reach shell-only ops.
`crowbar apps start` ([ADR 0049](../../docs/adr/0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md))
runs as the person's account — at a terminal, over SSH, or inside a Lever
thread's control group ([ADR 0050](../../docs/adr/0050-a-thread-has-a-harness-process-and-a-process-group-of-its-own.md)) —
and still needs Base's launcher service to start the app in the person's clean
desktop environment and outside the thread's control group. The person socket
lives in the person's private runtime directory (`0700` directory, `0600`
socket), checks `SO_PEERCRED` against the person's UID alone, accepts up to
64 KiB per line (`crowbar_ipc::line::MAX_LAUNCH_REQUEST_BYTES`), and serves
only `launch`. When `gio launch` fails, the refusal carries the bounded line
`gio` itself wrote to the apps' log, so callers see what went wrong.

## The root helper (`crowbar-root-helper`)

Two decisions left by [ADR 0054](../../docs/adr/0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md)
are settled here:

1. **Packaging: part of `crowbar-helpers`.** `crowbar-root-helper` lives inside
   `crowbar-helpers` (linked at `/usr/local/bin/crowbar-root-helper`, supervised
   by `/etc/sv/crowbar-root-helper`) alongside Base's other root services
   (`crowbar-unlock` and `crowbar-ctrl-alt-del`). It shares `snapshots.rs`'s
   Btrfs verification and inventory code directly in-process, reuses `sys.rs`
   and `crowbar-ipc`, and will reuse `crypt.rs` and `unlock.rs`'s password
   checking for off-desktop fallback without adding a separate binary, lockfile,
   or CI job.
2. **Socket message schema (`crowbar_ipc::root_helper`).** Clients connect to
   `/run/crowbar-root-helper/socket` (`CROWBAR_ROOT_HELPER_SOCKET` for tests)
   and speak [`crowbar_ipc::frames`](../../libs/crowbar-ipc/src/frames.rs):
   4-byte big-endian length-prefixed UTF-8 JSON with the exact version-1
   handshake `{"version":1}` in both directions (request limit 256 KiB; reply
   limit 4 MiB). Framed JSON (rather than one-line RPC) keeps protocol version
   negotiation uniform with Fulcrum and Lever and lets later slices stream
   command output and interactive off-desktop password prompts before the
   terminal reply on the same connection.
   - **Peer check:** immediately on `accept`, the helper verifies
     `SO_PEERCRED` against the person's UID (`1003`) alone. Any other caller
     (including `crowbar-shell` and root) is logged and disconnected before any
     frame is read or written.
   - **Caller attribution:** the helper inspects the peer's Linux control group
     via `crowbar_ipc::cgroup::caller_for_peer_under` (preferring `SO_PEERPIDFD`
     verification when supported). A peer in `/crowbar-lever/threads/<thread_id>`
     is attributed to that thread (overriding any `thread_id` tag); a peer in
     `/crowbar-lever/lever`, or any peer when `/crowbar-lever/threads` does not
     exist, honors a valid non-empty `thread_id` tag; every other caller is
     attributed to the person's own program. Every request records its
     attributed caller in `/var/log/crowbar-root-helper.log`.
   - **Client -> helper (`RootRequest`, tagged by `"op"`, unknown fields rejected):**
     - `{"op":"status","thread_id":"..."}` — read-only liveness and attribution
       check (`thread_id` optional).
     - `{"op":"act","act":<RootAct>,"thread_id":"..."}` — one act: either a
       typed OS action `{"kind":"action","thing":"...","act":"...","args":{...}}`
       or an explicit command `{"kind":"command","argv":[...],"cwd":"..."}`
       (UTF-8 `argv` and working directory; never a shell string).
     - `{"op":"batch","acts":[<RootAct>, ...],"thread_id":"..."}` — an ordered
       list of acts behind one ask.
   - **Helper -> client (`RootReply`, tagged by `"reply"`, unknown fields rejected):**
     - `{"reply":"status","version":1,"caller":{"kind":"person"}}` (or
       `{"kind":"thread","thread_id":"..."}`).
     - `{"reply":"running"}` — sent once, after Fulcrum's `yes` and just
       before the act begins (and only if the caller is still there): the
       act no longer waits on the ask. Lever then keeps it no more, so a
       restart never asks for it again.
     - `{"reply":"output","stream":"stdout"|"stderr","text":"..."}` — zero or
       more streaming output frames emitted directly from the running root
       command to the caller before the terminal reply (never routed through
       Fulcrum).
     - `{"reply":"ok","result":<JSON>}` — typed answer of a completed act.
     - `{"reply":"error","code":"<kebab-case>","message":"..."}` — error codes
       aligned with `crowbar-actions` (`invalid-input`, `conflict`,
       `unavailable`, `permission-denied`, `corrupt-state`, `io-error`,
       `internal`).
   - **Fulcrum ask check (`--fulcrum-socket`, ADR 0054):** for a system-changing
     act (`software install`, `software remove`, `software update`,
     `power restart`, `power off`, `power sleep`, `snapshots create`,
     `snapshots restore`, `services start`, `services stop`,
     `services restart`, an explicit command, or a batch of them), the
     helper builds the exact canonical act string (the exact argv it will
     run, with no shell, or for a snapshot change its label and what it
     does), connects to Fulcrum's root-only ask socket
     (`/run/crowbar-trusted/root-helper/compositor`, or
     `CROWBAR_FULCRUM_ASK_SOCKET` in tests), sends `ask` with `"caller":"person"`
     or `"caller":"thread","thread":"<thread_id>"`, and cancels the ask if
     the caller disconnects while waiting. The helper runs the act only if
     Fulcrum answers `yes` with the exact same `id` and `act` bytes; a `no`, a
     dropped Fulcrum connection, or any mismatch runs nothing. A `no` with
     `"reason":"stopped"` (a Stop) is answered `Stopped at Fulcrum's ask`
     rather than `Refused at Fulcrum's ask`. An act confirmed while another
     runs waits for it, and runs only if its caller is still there then. Batches execute
     in order and stop at the first failure, saying which
     (`Batch failed at act 2 of 3: ...`).
   - **A thread's ask waits:** Fulcrum draws it over the Agent's surface, so
     it may wait long. If Fulcrum is not there when a thread asks, or its
     connection drops while the ask waits, the helper connects again every
     250 ms and sends the same act again, for as long as the thread's caller
     stays connected; Fulcrum shows it afresh, with its half-second wait from
     the start. The person's own ask ends instead, with `unavailable`. A
     thread's act never falls back to a password.
   - **Explicit root commands:** `argv` holds 1 to 256 words of at most
     4096 bytes, none with a NUL byte. The program is an absolute path, or a
     name found in `/usr/local/sbin`, `/usr/local/bin`, `/usr/sbin`,
     `/usr/bin`, `/sbin`, or `/bin`, and the ask shows the path it was found
     at. `cwd` is an absolute path. An absolute program or `cwd` need not be
     there before the ask, since an earlier step of a list may make it; the
     step fails if it is not there when it runs. The ask shows each word,
     quoted where it holds anything but plain characters, so the person sees
     where each argument begins and ends; a word with a control character or
     a backslash is written `$'...'` with each escaped, so no argument can
     break a line of the ask or pose as another field of it. The command runs as root in `cwd`
     with a plain environment (`PATH`, `HOME=/root`, `LANG=C.UTF-8`) and
     nothing of the caller's, in a process group of its own, and fails on a
     non-zero exit status. If its caller goes while it runs (a Stop), the
     command and all it began are ended; a software, power, snapshot, or service act
     finishes. In a list, a Stop lets the act under way end so, and no later
     act starts. Its output is read for at most 2 seconds after it exits, so a
     child left holding its output open cannot keep the act lock.
   - **Room for the person:** threads' acts may hold at most 8 of the 16
     connections at once, waiting on their asks or running, so the person's
     own asks always have room.
   - **Current policy and remaining slices:** `status` and read-only
     `snapshots list` run with no ask (using a shared flock so concurrent
     listings do not conflict with each other while conflicting with writes).
     Software, power, snapshot, and service acts and explicit commands,
     from the person or a thread, run behind Fulcrum's ask with no password
     and no terminal.
   - **Service acts:** `{"thing":"services","act":"start"|"stop"|"restart","args":{"name":"<service>"}}`.
     The name is 1 to 64 letters, digits, dots, hyphens, underscores, or
     `@`, starting with any of them but a dot or a hyphen, and must be a directory in
     `/var/service`; anything else is `invalid-input` before any ask. The
     ask shows the action, the service, what it does, and the command,
     `/usr/bin/sv <start|stop|restart> /var/service/<service>`. `sv` waits
     up to seven seconds for the service to get there and fails if it does
     not, with its own words in the error; its output streams to the caller.
     `sv` first waits, with no limit, on a service's own `check` program, so
     the helper ends `sv`'s process group, with the `check` program in it,
     once it has run for 30 seconds: no act as root waits behind one that
     hangs. A process `check` began in a group of its own may run on. The answer is
     `{"action":"stop","service":"<service>","exit_code":0}`.

### The services Base keeps up

Base needs these up for the desktop to work, so the root helper refuses
`services stop` and `services restart` for them, from the person or a thread,
alone or in a batch. `services start` may bring one that is down back. The refusal is
`permission-denied`, says what the service is, and comes before any ask; the
audit line reads `refused:kept_up`. The list is
`crowbar_ipc::root_helper::KEPT_UP_SERVICES`, which `crowbar` and Monitor read
as well.

| Service | What it is |
| --- | --- |
| `crowbar-compositor` | Fulcrum, which draws the desktop and holds every ask |
| `crowbar-shell` | The shell: the bar, the lock screen, and the Agent's surface |
| `crowbar-launcher` | The launcher service, which starts every app and keeps the person's session bus |
| `crowbar-unlock` | The unlock authority, without which the desktop cannot be unlocked |
| `crowbar-root-helper` | The root helper itself |
| `crowbar-lever` | Lever, which every thread runs in |
| `crowbar-monitor-status` | The service report that `services list` and Monitor read |
| `seatd` | The seat manager, through which Fulcrum holds the displays and input |
| `dbus` | The system bus, which Wi-Fi, Bluetooth, and the desktop's services answer on |
| `udevd` | The device manager, which brings up keyboards, pointers, and displays |

Sound (`crowbar-pipewire`), the network (`dhcpcd`, `iwd`), Bluetooth, SSH,
the system's log, the consoles' gettys, and `crowbar-ctrl-alt-del` may be
stopped and restarted behind the ask.

The guard is on the `services` actions. An explicit root command, such as
`sv stop /var/service/crowbar-compositor` sent as `argv`, is not one of them:
the ask shows it as the command it is, and it runs on a yes, as any explicit
command does. Root at a console still runs `sv` on any service.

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

Base's build builds it in its Void build root with the compositor and the
apps, and CI runs its tests. On a host with Rust and libxcrypt:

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
