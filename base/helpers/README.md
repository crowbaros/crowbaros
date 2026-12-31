# The desktop's helpers

The programs at the desktop's security boundaries, in one Rust
binary, `crowbar-helpers`. Base installs it in `/usr/local/bin` with a link
for each helper, and the binary takes the helper from the name it runs by.
It depends on [`crowbar-ipc`](../../libs/crowbar-ipc/README.md), which holds
the transport and the root helper's own wire contract, on
[`crowbar-person`](../person/README.md), which holds the person's account
and the environment their programs start with, and on no other crate of
ours, which `xtask` checks ([the layers](../../docs/architecture.md)), so
the root helper links none of the desktop's other wire contracts
([`crowbar-protocol`](../../libs/crowbar-protocol/README.md)) and none of
what the launcher needs to start apps and draw their icons. The launcher
service, `crowbar-launcher`, is a program of its own, in
[`../launcher/`](../launcher/README.md).

| Command | Runs as | What it does |
| --- | --- | --- |
| `crowbar-root-helper` | root | Base's root helper. Listens on `/run/crowbar-root-helper/socket` in a `0750` `root:<person_group>` directory, checks every caller's user ID with `SO_PEERCRED` against the person's account (`1003`) alone (refusing `crowbar-shell`, root, and every other account before reading a byte), attributes each caller to a Lever thread or the person's own program via its control group (`crowbar_ipc::cgroup`), runs read-only root queries (`snapshots list`, `system-copy applied`, `system-files installed`, `status`) with no ask, and for `software install`, `software remove`, `software update` (XBPS itself first unless it is on hold, then everything else; each act followed by `crowbar-boot-kernel`'s check), `power restart`, `power off`, `power sleep`, `snapshots create`, `snapshots restore`, `services start`, `services stop`, `services restart`, `services enable`, `services disable`, `diagnostics core`, `time-zone set`, and [`system-files install` and `system-files remove`](#system-files) acts, an explicit root command (`argv` and a working directory), and ordered lists of them, and for [`software update-everything`](#a-whole-update) and [`system-copy apply` and `system-copy undo`](#changed-files), from the person or a thread, sends the exact act in its own words, a title, a sentence, and rows, to Fulcrum's root-only ask socket (`--fulcrum-socket /run/crowbar-trusted/root-helper/compositor`) marked as the person's or that thread's, carries it out only on Fulcrum's matching `yes` (XBPS, or Void's `reboot`, `poweroff`, or `zzz`, `sv` on a service in `/var/service` and the link there that turns it on or off, the snapshot change itself, a copy of a core in `/var/log/crowbar-cores` that the person's own account writes to `~/.cache/crowbaros/cores`, the link at `/etc/localtime`, or an app's folder under `/opt`). The person's own `time-zone set` on the desktop needs no ask. It refuses to stop, restart, or turn off [a service Base keeps up](#the-services-base-keeps-up), with the reason, before any ask, and streams any output straight back to the caller. One confirmed act or batch runs at a time, so the machine never restarts partway through a package transaction. A thread's ask waits through Fulcrum's restart. The person's own act from a text console or over SSH, or with Fulcrum away, takes their password at the caller's terminal instead, checked against `/etc/shadow`, or no password while YOLO mode is on; a thread's never does. It keeps YOLO mode's record, the sudoers rule `--yolo-rule /etc/sudoers.d/90-crowbaros-yolo`, and holds a link to Fulcrum's ask socket so Fulcrum follows it. |
| `crowbar-snapshots` | root | Verifies the permanent home and reads or stages snapshots in Base's private Btrfs store. On the desktop, `crowbar-root-helper` lists, makes, and restores system snapshots with this same code, behind Fulcrum's ask for a change. At a console, `sudo crowbar-snapshots create LABEL` or `rollback LABEL` asks the person to type `yes` at the terminal first. |
| `crowbar-boot-kernel` | root | Settles which kernel the system root boots. Base's boot menu names one kernel, and a package update leaves the kernels it replaces in `/boot`. The menu moves to the newest Void kernel there, newer than the one it boots, whose initramfs is built and, while NVIDIA's driver is installed (`/var/lib/dkms/nvidia`, its source in `/usr/src/nvidia-*`, or the booted kernel's module), whose `modules.dep` lists NVIDIA's `nvidia`, `nvidia-modeset`, `nvidia-drm`, and `nvidia-uvm` with their files there. A newer kernel that is not ready is held back with a warning that names what it lacks and where DKMS's `make.log` is. It fails when the kernel the menu keeps lacks something, as after a driver update whose build failed. Void runs it as the kernel hook `/etc/kernel.d/post-install/90-crowbar-boot-menu` (`--hook`), after DKMS and dracut, on the root the hook runs in; there, before an update's new driver is built, a kernel that is not ready is only noted. `crowbar-root-helper` runs the same check after every `software` act: it writes the warning in the act's output, fails `software update` on it, and fails any act when the kernel the menu keeps is not ready, since xbps reports success when DKMS fails. |
| `crowbar-unlock` | root | The compositor's unlock authority. It takes the person's password from the shell's user ID alone, checks it against `/etc/shadow` through libcrypt, and only then tells the compositor to unlock. A wrong password costs a pause, and it hears one attempt at a time. Once it has answered, the password that matched unlocks the person's keyring: `gnome-keyring-daemon --replace --unlock`, run as the person in the apps' environment, gets it on its standard input alone, and the helper logs whether the keyring unlocked, never the password. That runs on a thread of its own, one at a time, so the next unlock is answered at once; one that comes while the keyring is still being unlocked skips it. Locking leaves the keyring as it is. `crowbar-unlock lock` locks, as zzz's suspend hook does; `crowbar-unlock hash PASSWORD` prints a hash for `/etc/shadow`, as the image build sets the lab's password. For the identity service's account alone, at a socket of its own, it has the compositor ask for the password on a card and answers whether it was the person's ([identity checks](../README.md#identity-checks)). On a thread and a connection of their own, it tells the compositor which of its clients run a program on the same list, whose windows [only the person uses](../../compositor/README.md#apps-only-the-person-uses). A process whose program it cannot read counts as one, and so does one that still runs a copy an update has replaced. A lost connection is made again after half a second |
| `crowbar-shell-connect` | the shell's account | Connects the shell to the compositor's sockets, checks the compositor's account serves them, and becomes the shell with both connections, and, on a machine with no NVIDIA display device, with what keeps NVIDIA's driver out of it (`crowbar_person::graphics_drivers`) |
| `crowbar-log-limit` | root | Stands between a desktop service and the svlogd it starts, and passes on what the service writes less the repeats of a flood. Lines that differ only in the words that hold a digit are of one kind. Each kind may come 500 at once and then one a second, and a whole log 1 MiB at once and then 16 KiB a second. A line it drops is counted, and the log says how many were like it, at once and then every ten seconds |
| `crowbar-ctrl-alt-del` | root | Takes `ctrl-alt-del` from the compositor's account alone, and sends init the SIGINT the kernel would |

`crowbar-helpers <helper> [ARGS]` runs a helper by name.

The socket helpers check their peers with `SO_PEERCRED`. Their runit services are in
[`../desktop/`](../desktop/).

On its own socket, `crowbar-unlock` takes one line of JSON and answers with
one, as the launcher does (`crowbar_ipc::line`). To the compositor,
`crowbar-unlock` speaks the compositor's framing ([`crowbar-ipc`](../../libs/crowbar-ipc/src/frames/mod.rs)):
a length and then JSON, with the version stated first, as
[the control channel](../../compositor/README.md#the-control-channel) has it.
`crowbar-root-helper` speaks the same version-1 framed JSON on its socket.

## The root helper (`crowbar-root-helper`)

The decisions settled here:

1. **Packaging: part of `crowbar-helpers`.** `crowbar-root-helper` lives inside
   `crowbar-helpers` (linked at `/usr/local/bin/crowbar-root-helper`, supervised
   by `/etc/sv/crowbar-root-helper`) alongside Base's other root services
   (`crowbar-unlock` and `crowbar-ctrl-alt-del`). It shares `snapshots.rs`'s
   Btrfs verification and inventory code directly in-process, reuses `sys.rs`,
   `crowbar-person`, and `crowbar-ipc`, and reuses `crypt.rs`'s password
   checking for the password off the desktop, without adding a separate
   binary, lockfile, or CI job.
2. **Socket message schema (`crowbar_ipc::root_helper`).** Clients connect to
   `/run/crowbar-root-helper/socket` (`CROWBAR_ROOT_HELPER_SOCKET` for tests)
   and speak [`crowbar_ipc::frames`](../../libs/crowbar-ipc/src/frames/mod.rs):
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
     verification when supported). A peer in `threads/<thread_id>` or
     `threads/.projects/<project_id>/<thread_id>` under `/crowbar-lever`
     is attributed to that thread, overriding any `thread_id` tag. A peer in
     `/crowbar-lever/lever`, or any peer when `/crowbar-lever/threads` does not
     exist, honors a valid non-empty `thread_id` tag; every other caller is
     attributed to the person's own program. That includes one that one of the
     person's buses started, in `/crowbar-bus`, though it may be a thread's, so
     it gets less than their own does, as said below under who takes which
     word. Every request records its
     attributed caller in `/var/log/crowbar-root-helper/current`, which only root reads.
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
     - `{"reply":"step","step":"...","state":"..."}` — where a
       [whole update](#a-whole-update) is. No other act sends it.
     - `{"reply":"your_turn","restart":[...],"packages":[...]}` — the caller of
       a whole update puts the apps in place, and answers with
       `{"op":"go_on","keep":[...]}`. No other act sends it.
     - `{"reply":"password","act":"...","account":"...","wrong":false}` —
       the person's own act takes their password (see "Off the desktop"
       below): `act` is the exact act in the words an ask would show, as
       lines of text (its title, its sentence, and each row as
       `Label: value`, a batch's acts numbered), `account`
       the person's account, and `wrong` whether the last password was
       wrong. The caller answers with one password frame,
       `{"op":"password","hex":"<the password's bytes as lowercase hex>"}`,
       or hangs up to cancel. Hex keeps JSON escaping, and any parser's
       scratch copy, away from the password.
   - **Fulcrum ask check (`--fulcrum-socket`):** for a system-changing
     act (`software install`, `software remove`, `software update`,
     `power restart`, `power off`, `power sleep`, `snapshots create`,
     `snapshots restore`, `services start`, `services stop`,
     `services restart`, `services enable`, `services disable`,
     `diagnostics core`, `system-files install`, `system-files remove`,
     `software update-everything`, an
     explicit command, or a batch of those that may be in one), the
     helper words the exact act: a title that names it, the
     sentence that says what it does, and rows of label and value, such as
     each exact argv it will run, in order and with no shell, a snapshot's
     label, or a core, its program, its size, and where the person's copy
     goes; a batch is titled by its count, with each act in order. An act whose
     words pass 128 KiB, that has more than 32 parts to show, or whose ask would
     pass Fulcrum's 256 KiB frame, is refused with `invalid-input` before any ask. It connects to
     Fulcrum's root-only ask socket
     (`/run/crowbar-trusted/root-helper/compositor`, or the path
     `--fulcrum-socket` names), states version 2, sends `ask` with
     `"caller":"person"` or `"caller":"thread","thread":"<thread_id>"`, and
     cancels the ask if the caller disconnects while waiting. The helper
     runs the act only if Fulcrum answers `yes` with the exact same `id` and
     an `act` whose every word is the same, byte for byte; a `no`, a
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
     the start. The person's own act takes their password instead (below). A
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
     finishes. A core's copy is ended, with nothing put in place, if its
     steps together run past 2 minutes, so a copy the person's own programs
     stall cannot keep the act lock. In a list, a Stop lets the act under way end so, and no later
     act starts. Its output is read for at most 2 seconds after it exits, so a
     child left holding its output open cannot keep the act lock.
   - **While a restore waits:** once `snapshots restore` has staged a snapshot,
     what changes on the running system is gone after the restart. So until then
     `software install`, `software remove`, `software update`,
     `software update-everything`, `services enable`, `system-files install` and
     `system-files remove`, and any list with one of them, are refused with
     `conflict` before any ask: "Your system goes back to a snapshot at the next
     restart. Restart first." A restore can be staged meanwhile, so the helper
     looks again once it has its yes, for the whole request before any of it runs.
     It also looks before each act of a list or part of an update, and before a
     clean-up, so one staged from root's own console after the look before an act
     stops only what comes after that act. A second restore and a new snapshot are
     refused with the same words. Reads, power acts, other service acts, `time-zone
     set`, `system-copy apply` and `undo`, `diagnostics core` and explicit commands
     go on, so the person can always restart. The restart
     undoes what they change on the system as well, such as a file in `/etc`. The
     root helper cannot know what a command does, so it lets one through. `crowbar
     vendor-apps` and Software know when it belongs to an app, so there an app whose
     recipe runs commands as root waits for the restart too. The
     home is no part of a snapshot, so what changes only that needs no root and
     goes on too.
     Where the store cannot be read, as on a system that keeps no snapshots,
     no restore is known to wait and nothing is refused for one. A listing or a
     change that finds the store in use waits up to 5 seconds for it.
   - **Room for the person:** threads' acts may hold at most 8 of the 16
     connections at once, waiting on their asks or running, so the person's
     own asks always have room.
   - **Current policy:** `status`, read-only `snapshots list`,
     `system-copy applied` and `system-files installed` run with
     no ask and no password (`snapshots list` using a shared flock so concurrent listings do
     not conflict with each other while conflicting with writes). Software,
     power, snapshot, service, and diagnostics acts and explicit commands run behind
     Fulcrum's ask with no password and no terminal: a thread's always, and
     the person's on the desktop. Off the desktop, the person's take their
     password. `time-zone set` alone runs with no ask and no password when it
     comes from the person's own program on the desktop, not started by one of
     their buses, and Lever's threads have control groups to be told by.
   - **Time zone:** `{"thing":"time-zone","act":"set","args":{"zone":"Europe/Paris"}}`.
     The name is one or more parts joined by `/`, each of letters, digits,
     `_`, `+` and `-` and starting with a letter, and must be a zone file in
     `/usr/share/zoneinfo`; anything else is `invalid-input` before any ask.
     The helper makes the new link beside `/etc/localtime` and renames it into
     place, so a reader finds the old zone or the new one. A caller inside
     Lever's control groups or the buses', whatever it is attributed to, waits
     for Fulcrum's ask, and a login takes the password. In a list it is asked
     about with the
     rest. The answer is `{"zone":"Europe/Paris"}`, and the log's outcome for
     the person's own is `ok:no-ask`.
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
   - **Turning a service on or off:** `services enable` and `services disable`
     take the same argument. `enable` needs a folder of root's in `/etc/sv` with
     a `run` that root owns and can run, and no `down` file, which would keep the
     service from starting with the machine. In a list it may also name a service
     that an earlier `software install` of the same list brings, and is then held
     to that when its turn comes. The helper links `/var/service/<service>` to
     `/etc/sv/<service>`, waits up to 15 seconds for runit to take the service up,
     and runs `sv start`. If the service does not start, it stays on, and the error
     says so. Anything but that link in its place is refused. A link that is there
     is left where the service's `runsv` runs in the folder it leads to. Otherwise it
     is made again: runit does not look again at one that led nowhere, and goes on
     with a package's old folder after the package was removed and came back. The
     helper first waits up to 15 seconds until every `runsv` of that name is gone,
     since it holds the lock that the next one needs. If one is still there, the
     service is left off, and the error says that it was not turned on.
     Only a process of root's that runs `/usr/bin/runsv` counts, so no program can
     pass for one by its name.
     While a `runsv` of [a service Base keeps up](#the-services-base-keeps-up) runs,
     its link is never made again, since that would stop the service. The helper
     runs only `sv start`. runit takes a package that came back up when it next looks
     at its folder: when the machine starts, or when another service is turned on or
     off.
     `disable` runs `sv stop` and then removes the link, so a service that does not
     stop stays on. It then waits up to 15 seconds for its `runsv` to go too. That
     can take longer, as when a process the service left behind holds its log open:
     the service has stopped, so the act succeeds. A service `sv` cannot reach,
     because its package is gone, only loses the link, on which runit stops what
     still runs of it. If that has not ended in time, the error says that it may
     still run. The ask shows the link that is made or
     removed and the command. The answer is that of the other acts.

3. **Off the desktop: the person's password.** The person's own act at a
   text console or over SSH, or with Fulcrum away, takes their password on the
   controlling terminal, as `sudo` does. Three things about it are settled so:
   - **How the password is checked: libcrypt against `/etc/shadow`.** The
     root helper checks it as `crowbar-unlock` checks the lock screen's
     (`crypt.rs`: `crypt::shadow_hash`, `crypt::password_matches`), against
     the account with `--person-uid`, so the desktop and the console take the
     same password the same way. A locked or empty field (`!`, `*`, or
     nothing) matches nothing. Not PAM: Base's PAM stack is `pam_unix` alone,
     so PAM would add nothing today but an `unsafe` conversation callback and
     copies of the password in PAM's buffers, which we cannot zero. PAM's
     account rules (expiry, `pam_access`, `pam_time`) are not applied, as the
     lock screen does not apply them. Only the helper knows this, so moving
     to PAM later changes no caller.
   - **How it tells a desktop terminal from a console or SSH: the caller's
     login session.** On each connection the helper reads the caller's
     `/proc/<pid>/loginuid`, checked against its pidfd as its control group
     is (`crowbar_ipc::login`). A login through PAM's `pam_loginuid` sets it:
     Base's `login` on the consoles and `sshd` (`UsePAM yes`) both go through
     `system-login`, which has it. Every process started from that login
     inherits it, through `tmux`, `setsid`, or `nohup`, and only a process
     with `CAP_AUDIT_CONTROL` changes it once set. The desktop never logs in:
     its services start from runit, and apps from the launcher, so a desktop
     terminal has none. A caller with one is off the desktop. It is the
     session a process started in that counts: a `tmux` started on the
     desktop and attached to over SSH still raises the ask on the display.
     A program on the desktop can set its own, and so mark itself as off it,
     which only costs it the person's password; one off the desktop cannot
     clear it.
     Either way, nothing runs without the password or the person's yes.
   - **How failed tries are bounded: three, two seconds apart, one at a
     time.** One act takes three passwords at most, as `sudo` does, and then
     refuses with `permission-denied` (`Wrong password, 3 times. Nothing
     ran.`). Each wrong one costs a 2 second pause, as the lock screen and
     `pam_unix` have, and only one password is checked at a time on the whole
     machine, through the pause after it, so more connections guess no
     faster: 30 guesses a minute at most. There is no lockout, since any
     program running as the person could then lock them out of root at their
     own console, and passworded `sudo` is there at the same pace anyway.
   - **Who takes which word:**
     - A thread's act always goes to Fulcrum, off the desktop too, waiting
       through Fulcrum's restart, and never takes a password. Nor does any
       caller inside Lever's control group subtree that is in no thread's
       group, such as a group a thread made beside its own, or one whose
       name is not UTF-8, nor any caller whose control group cannot be read
       as outside the subtree: it is attributed as the person's for routing,
       but it is the Agent's side. This rests on thread control groups,
       as attribution does: where `<cgroup-dir>/threads` does not exist,
       only Lever's tag tells a thread, and a process of a thread that drops
       the tag is taken for the person's own.
     - A program that one of the person's buses started never takes a password
       either, and always goes to Fulcrum's ask, which is drawn as the
       person's: the bus does not say whether the person or a thread asked for
       it. A thread can still have the launcher service start a program that is
       taken for the person's own
       ([what is not separated](../../docs/architecture.md#what-is-not-separated)).
     - The person's act from a login (a text console or SSH) takes their
       password, and raises no ask on the local display, even while the
       desktop runs there or sits locked.
     - The person's act on the desktop raises Fulcrum's ask. If Fulcrum is
       not there, or goes while the ask waits, it takes their password
       instead. A no stays a no, and Fulcrum refusing to show the ask (as
       with no system font) is not Fulcrum away.
     - Wherever the person's act would take their password, it takes none
       while YOLO mode's record says YOLO mode is on and not past its
       deadline (below). A thread's act, and a caller inside Lever's
       subtree, are as above, YOLO mode or not.
   - **The terminal:** the `crowbar` command answers the prompt
     (its `terminal` module, which it hands to
     `crowbar_actions::root_helper::set_password_source`). It opens `/dev/tty`, so a command whose
     output is piped still asks there, and holds it quiet (echo, line
     editing, and keyboard signals off) from the first prompt until the root
     helper says anything else, so echo stays off while a password is
     checked, too. Before each prompt it drops what was typed ahead, shows
     the exact act, and reads the password one byte at a time, at most 4096
     bytes, room for the 1024 characters the lock screen takes. Enter ends
     it, `Backspace` takes off a character and `Ctrl+U` all of them, and
     `Ctrl+C`, or `Ctrl+D` on an empty line, cancels. `Ctrl+C` cancels
     while the helper checks the password, too, and the act does not
     begin. It watches the root helper's socket as it reads,
     so the helper giving up ends the prompt, and its word is shown. A
     `SIGTERM`, `SIGHUP`, `SIGQUIT`, or `SIGINT` from elsewhere ends the
     prompt, or the wait for the helper's answer to a password, and then the
     program, by that signal, once the terminal is put back; the handler
     writes to a pipe every wait watches, so a signal just before a wait
     ends it too. However the prompt ends, the terminal is put back as it
     was, and what was typed and not read is dropped, so no part of a
     password reaches the shell.
     It sends the password only to a socket root serves, by `SO_PEERCRED`,
     so one `CROWBAR_ROOT_HELPER_SOCKET` names that another account serves
     is never asked. A program that never said it may ask at its terminal
     (an app, or Lever) hangs up, and nothing runs. A caller with no
     terminal, such as `ssh host crowbar …` with no `-t`, is told the act
     needs one.
   - **Where the password goes, and where it never does:** it is held only
     in a `crowbar_ipc::secret::Secret`, a buffer with all the room it will
     ever have from the start, so growing never copies it, and zeroed with
     volatile writes when dropped: the bytes read from the terminal, the
     frame sent, the frame the helper reads (straight off the socket, past
     the frame decoder's buffer), the password it decodes, and the NUL-ended
     copy and work area libcrypt is given. It never reaches the log, Fulcrum,
     Lever, or a reply.
   - **What the log says:** which word let an act run, `outcome=ok` for
     Fulcrum's yes, `outcome=ok:password` for the password, and
     `outcome=ok:yolo-mode` for YOLO mode in its place, and
     otherwise `refused:wrong_password`,
     `cancelled:caller_disconnected_at_password`,
     `cancelled:password_timed_out`, or `error:not_a_password_frame`. Wrong
     passwords before the end are counted, as in
     `ok:password:wrong=1` or `cancelled:caller_disconnected_at_password:wrong=2`,
     so guessing shows however the caller left. An act that fails after the
     password says so too, as in `error:io-error:password:wrong=1`. The person has five minutes
     to type it; past that the helper says so, and the prompt ends.

4. **YOLO mode's record.** A sudoers rule is YOLO mode's record, which the
   root helper alone writes (`root_helper/yolo.rs`):
   - **The rule:** `--yolo-rule`, `/etc/sudoers.d/90-crowbaros-yolo`, root's
     and `0440`, holds one line, `<account> ALL=(ALL:ALL) NOPASSWD: ALL`
     until the person turns it off, or
     `<account> ALL=(ALL:ALL) NOTAFTER=YYYYMMDDHHMMSSZ NOPASSWD: ALL` until a
     deadline in UTC, which `sudo` itself holds to. `<account>` is the
     person's account name, and the helper writes no rule for a name outside
     `[a-z_][a-z0-9_-]{0,31}`. With YOLO mode off there is no file.
   - **How it is written:** to `90-crowbaros-yolo.new` beside it (sudo reads
     no file with a `.` in its name), made root's and `0440`, checked with
     `visudo -c -f`, and only then renamed over the rule. A rule `visudo`
     refuses never takes effect, and the record stays as it was. A timed
     YOLO mode must end after now and within a day and five minutes of it.
   - **A file it did not write:** anything at the rule's path that is not
     exactly such a rule, owned by root with mode `0440`, is unknown, and
     sudo may still obey it. It lets no act skip the root helper's password.
     When the helper reads the record for Fulcrum, it removes an unknown file
     or symbolic link (`outcome=unknown_record:removed`) and tells Fulcrum
     YOLO mode is off. If it cannot remove it
     (`outcome=unknown_record:remove_failed`, then
     `outcome=unknown_record:still_there` saying sudo may still obey it), it
     tells Fulcrum off all the same, since only the person's yes turns YOLO
     mode on. It tries the removal again on its next connect, or when the
     person turns YOLO mode on and then off. Only the
     helper's own rule is ever told as on. What sudo does not read there, such as a directory, is logged
     and left (`outcome=unknown_record:left`). When the person turns YOLO
     mode on or off, it replaces or removes an unknown file as its own, and
     logs it once done (`outcome=unknown_record:replaced` or `:removed`), or
     that it failed (`:replace_failed` or `:remove_failed`). A file it cannot
     read, as on running out of file descriptors, is never removed for that:
     it is logged and left (`outcome=unreadable_record:left`), and YOLO mode
     is off, until the person turns it on or off. Each removal syncs the rule's
     directory, so it outlasts a crash, and a removal whose sync fails is
     taken as one that failed. The rule is read without following a
     symbolic link or waiting on a FIFO, and what it is is read from the
     open file.
   - **The link to Fulcrum** (`root_helper/yolo_link.rs`): a thread holds a
     connection open to `--fulcrum-socket`, with the same version handshake
     as an ask. On connecting, and in answer to each of Fulcrum's events, it sends
     `{"op":"yolo","state":"on"|"off","until":<Unix seconds>}` with what the
     record says. Fulcrum's `{"event":"yolo",…}`, sent when the person turns
     YOLO mode on or off, is recorded, and then what the record says is sent
     back, refused or not. At a timed rule's deadline the helper removes it
     and sends nothing: Fulcrum ends the mode itself and sends its off event,
     which the helper answers off. When Fulcrum is away or goes, it connects
     again about once a second, for as long as it runs, and on each try
     removes a timed rule past its deadline. It logs each time the link goes
     down, and a long wait for Fulcrum once. The helper sends a record on
     connecting, and once per event, in order, after it acts on it, and at no
     other time.
   - **At boot:** the runit core service `05-crowbar-yolo.sh` removes the
     rule if it carries `NOTAFTER`, and a symbolic link at its path
     whatever it names, before any service starts, so a timed YOLO mode
     never outlasts a boot. A rule until turned off stays, and the helper
     tells Fulcrum so when it connects.

### A whole update

`software update-everything` takes a snapshot, updates Void's packages,
installs the Void packages vendor apps need and cleans up, behind one ask
(`root_helper/update.rs`). It is asked for by itself and refused in a list.

```json
{"thing":"software","act":"update-everything","args":
  {"snapshot":true,"system":true,"apps":[{"name":"spotify","packages":["nss"]}],
   "clean_up":{"keep":["gtk+3"]}}}
```

**What the caller may say.** Which parts there are, and the names of apps and
Void packages. A field that carries a command, or any other the helper does not
know, is `invalid-input` before any ask, and so is a request for neither the system
nor an app, one for more than 28 apps, an app named twice, one with no packages or more than 64,
or a name that is no app's or no package's. So is a `clean_up` without
`system`, or one with more than 512 names to keep. The helper makes every act itself,
and the ask's title from them: **Update everything** when Void's packages are
updated, and **Install packages for apps** when they are not.

**What it does, in order**, holding the act lock:

1. **The snapshot.** When it cannot be made, the answer is the error and
   nothing else has run. An error in place of an answer always means that
   nothing was changed, unless the caller had gone.
2. **Older updates' snapshots** beyond the newest 3 go. The ask shows their
   labels. One that cannot be removed is a line of output.
3. **Void's packages**, as `software update` does it, with the boot menu
   settled after.
4. **Each app's packages**, one `software install` for each app.
5. **The caller's turn**, when a `clean_up` was asked for and part 3 went well.
   The helper lets go of the act lock, sends `your_turn` and waits up to two
   hours for `go_on`. A caller that goes or says anything else gets no clean-up,
   and the answer's `clean_up` says why in `problems`. `your_turn` has the unused
   packages the ask showed, so the caller need answer for no others, and the
   reasons to restart, for a caller that never hears the answer.
6. **[The clean-up](#what-an-update-cleans-up)**, with the act lock held again.

A part of 3 or 4 that fails is named in the answer, and the next still runs.
After a failed part 3 there is no clean-up: the old kernel and the downloads are
what the next try needs.
Before each part the helper looks whether its caller is still there. If it
went, the part under way finishes and no later one begins.

As a part begins and ends, the caller hears
`{"reply":"step","step":"snapshot"|"system"|"app"|"clean_up","state":"begins"|"done"|"failed"}`,
with the `app`, the snapshot's `label`, or a `message` where there is one. The
label comes as soon as the snapshot is on the disk, so a caller that writes it
down knows the way back after a power cut. No other act sends a step. The answer:

```json
{"snapshot":"update-20261225-150500","removed_snapshots":["update-20261209-184800"],
 "system":{"ok":true},"apps":[{"name":"spotify","ok":false,"message":"..."}],
 "clean_up":{"kernels":["6.18.60_1"],"packages":["libmid"],"downloads":28,"bytes":1181116006,"problems":[]},
 "restart":["kernel"]}
```

**An update's snapshots.** Their labels are `update-YYYYMMDD-HHMMSS`, in UTC, and
no other act makes one with such a label, so the helper tells them from the
person's own by it. A label that is taken gives way to the next free second. The
order is that of Btrfs's subvolume IDs, so a clock that was wrong removes no
newer snapshot. No act deletes a snapshot a caller names.

**`restart`** says why the machine should restart (`restart.rs`): `kernel`, when
the boot menu's kernel is not the running one; `graphics_driver`, when the
loaded NVIDIA module is not of the installed driver; and `core_library`, when
the C library running programs hold was replaced. It is empty when the menu's
kernel is not ready, since a restart would then lose the display.

### What an install changes

A `software install` only adds packages. With `sync` the helper loads the
repositories' lists first (`xbps-install -S`), and one that does not answer keeps
the list it had. Then XBPS says what the install would change (`xbps-install
-n`), by the lists it is about to go by. When a package that is installed would
get another version or go, or XBPS finds no way beside what is installed, the act
stops there as a `conflict` and nothing was changed. The words are
`refusal_of_an_install`'s, with what XBPS printed after them. This holds for the
packages an update of everything installs for apps too, and not for the update of
the system itself. While a restore waits, the act is refused before any list is
loaded.

XBPS calls a package installed that an install cut short left unpacked and not set
up. The ask shows `xbps-reconfigure` with the unpacked packages it will set up.
Each unfinished dependency comes before the package that needs it. A shared
dependency runs once. The helper follows dependencies through packages
already set up, even on a retry. When several packages provide a dependency
and one still needs setup, XBPS’s full dependency tree identifies which
package to use. Other unpacked packages stay as they are. A partly removed
package stops the install before the ask. The refusal names it and the
packages that depend on it.

An install that XBPS ends with success is done when every package it was asked for
and every dependency the ask named is installed and set up, even if another
repository could not be read. That is then in the output. When a package is
still unfinished, the act fails and names it. An update that did not see a
repository fails.

### What an update cleans up

The helper works this out twice (`root_helper/clean_up.rs`): when the request
comes, for the ask, and again after `go_on`. The second time it looks only at
what the ask showed, so a clean-up removes that or less.

**An unused package** goes when all of these hold:

1. XBPS says that it was installed only as a dependency and that nothing
   installed needs it (`xbps-query -O`).
2. Whatever uses it has to name it: it holds programs or libraries, and
   nothing else but manuals, licenses, translations and the like. Of any other
   package it cannot be told that nothing uses it.
3. No file under `/usr/local`, `/etc` or `/opt` names one of its programs or
   libraries, but for its own files and `/etc/ld.so.cache`, which names every
   installed library. A program or a library also goes by its alternatives'
   names, as Void's `awk` is a link to `gawk`. A link counts by the path it
   holds and by the file it leads to.
4. The caller did not name it in `keep`, in the request or in `go_on`.
5. Every package that needs it goes too.

So these always stay:

| What a package holds | How it is found |
| --- | --- |
| Nothing: `linux`, `base-minimal` | It is what keeps the packages it needs |
| `/usr/lib/firmware`, `/usr/lib/modules`, `/usr/src` | By the kernel and DKMS |
| `/usr/lib/<folder>/`: Python and Perl modules, typelibs, and the plugins of GStreamer, PipeWire, GTK, GBM, VA-API, VDPAU, PAM | By its folder |
| `/usr/share`: fonts, icons, time zones, certificates, MIME types, D-Bus and portal files, the lists of Vulkan and EGL drivers | By its folder |
| `/etc` and `/var`: settings and services | By its folder |
| `mount.*`, `umount.*`, `fsck.*`, `mkfs.*`, `git-*`, `libnss_*`, `libGLX_*` | By a name put together from parts |

The exception is a package that holds nothing but files of an old kernel that
goes, such as its image, modules or headers. It goes with that kernel, and
headers only together with the package that holds the kernel. A package of a
kernel that stays always stays: removing it would leave the kernel, but delete
its initramfs and its NVIDIA modules. The helper reads which package owns each
`/boot/vmlinuz-*` first, and when it cannot, no kernel and no package goes.

`crowbar_ipc::package_use` has these kinds, the names and the search, which
vendor apps are searched with as well. A file names a package when it holds the
first eight bytes of one of its names, or the first four when the name has fewer
than eight, since a compiler for x86-64 can write a name into a program's
instructions in pieces. Where one function has two names, it can also write only
one of them and add a number of 32 bits to get the start of the other. So a
constant of eight bytes in an instruction is a use of every name whose start is
that near to it. A name that only starts the same, or is there by chance, keeps
its package too, and one of three letters or fewer always counts as found.

These uses are not found, so a package CrowbarOS uses in such a way has to be in
[`config.json`](../README.md):

- a name a program puts together while it runs from shorter pieces
- a name in a file that is compressed
- a name a compiler makes from another in some other way, as it can for two
  names that differ in a single bit
- a name a program only compares for its order, which a compiler can write in
  reverse

When any of this cannot be read, no package goes. `xbps-remove -y -- <names>`
removes these packages and no others, and XBPS refuses the list when it would
break an installed package.

A package someone asked for by name is no dependency: after a `software
install` the helper marks what it was given as chosen (`xbps-pkgdb -m manual`),
which `xbps-install` leaves undone for a package that is already there. XBPS
calls that an error and exits with success, and so the act succeeds.
`xbps-install` takes a name that a package only provides, such as `awk`, and
`xbps-pkgdb` does not: one such name and it marks nothing it was given. So the
packages that are there are looked up before the ask and marked by their own
names (for a provided name, every installed package that provides it), and names
with no package yet are marked by a command of their own. The ask shows these
commands. If a mark fails, the install still counts as done and XBPS's words are
in the output.

**An old kernel** is one in `/boot` older than the running one, but for the
newest of those that can boot the desktop and the one the boot menu names
(`boot_kernel::kernels`). A kernel the menu held back, since its initramfs or
NVIDIA's module is missing, is no way back. When none of them can boot, the
newest stays. When the running kernel or the menu cannot be read, or the menu's
kernel is not ready, none is old. A kernel that an installed package holds stays
with it, unless that package goes too. Each goes with Void's `vkpurge rm`, which runs the kernel hooks. The
packages go first, and the boot menu is settled at the end.

**Downloads** are the package files in `/var/cache/xbps`, the installed
packages' too: going back uses snapshots, not archives. The helper removes them
itself, only from a folder that root alone writes to, and follows no link. It
holds XBPS's own lock, `/var/db/xbps/lock`, while it does. When XBPS is at work
for something else, such as a command in a terminal, the downloads stay, since
that may still need them.

`bytes` is how much all of it held. Files a snapshot still holds free their
space once that snapshot goes. What cannot be removed is in `problems` and
stops nothing else.

### Changed files

`system-copy apply` brings chosen changes from a
[copy of the system](../../libs/crowbar-actions/README.md#copies-of-the-system)
to the real files, and `system-copy undo` takes them back
(`root_helper/files/`). Each is asked for by itself and refused in a list.

```json
{"thing":"system-copy","act":"apply","args":{"changes":[
  {"path":"/etc/motd","before":{"mode":"0644","text":"welcome\n"},"after":{"mode":"0644","text":"hello\n"}}]}}
{"thing":"system-copy","act":"undo","args":{"record":"a-0123abcz"}}
{"thing":"system-copy","act":"applied","args":{}}
```

For a delegate's copy the act also names its `delegated_copy` ID. The
helper shows it and sets `require_person` on the ask. Only Fulcrum can
return the person's own yes, including when the person is using the
terminal to apply a retained copy. The helper refuses automatic approval
and never takes a password for that selection. After a yes it holds the
act lock, reserves a record ID and sends `check_selection` to the caller.
The caller must confirm the selection is still current. If writing the
initial record fails, `not-applied` confirms that no files were changed.

**What may be asked for.** The helper decides this from the request alone,
before it looks at the system. The rules are in
[`crowbar-ipc`](../../libs/crowbar-ipc/README.md), where `crowbar-actions`
reads them too.

- 1 to 16 files, each named once, with at most 32 KiB in each side and 112 KiB
  in all.
- An absolute path below `/etc`, of at most 256 bytes, with no `.`, `..` or
  empty part.
- None on the list of files for accounts, sign-in, SSH or startup, those that
  root, Fulcrum or the shell runs or loads, and CrowbarOS's own. Those are
  `permission-denied`. Every other refusal here is `invalid-input`. The list
  holds those known in what Base ships and in some common software, and cannot be
  complete. For the settings of any
  other program, which may name something it runs, the ask shows every line and is
  what the person has to go by.
- Permissions that let everyone read and root alone write, with no set-user-ID,
  set-group-ID or sticky bit.
- Text whose only control characters are line breaks and tabs.
- No character, in the path or the text, that draws nothing, draws as another
  space or reorders what is around it (`misleads`).
- At most 120 changed lines. A long line counts once for each 100 characters.

**What the real files must be.** The helper opens `/` and then each folder from
the one above it, never through a link. Each folder must be root's, writable by
nobody else, open for everyone to read and without an access list. The file
itself must be a regular file of `root:root` with one name, no extended
attributes but Btrfs's own, and exactly the permissions and bytes in `before`.
With no `before` there must be no file. All of this holds for every file before the ask, and again after the yes while the
act lock is held. Otherwise the answer is a `conflict` that names the files,
with the same words for one that is missing, unreadable or different, and says
to make a new copy if the system changed. Nothing changes. So an act that was already applied and is sent again is a conflict.

**What the ask shows.** One card, titled with the number of files. The first
section lists every file, in the order of their paths, and says whether it is
added, changed or removed. An undo then names the files it leaves alone. So all
that an act touches is at the top, and the caller cannot choose what comes last.
Then each file has a section with its path, its permissions when they are new,
and a row for each line removed or added, with its number. Fulcrum takes 16 rows
in a section, so a longer file goes on in the next one. A last line with no line
break says so. The same words go to a terminal.

A line with a tab or a space at its end is quoted as a command's word is. So is
a line or a path with a letter of a script written from right to left. Such a
letter is plain text, so the file can be changed, but it would draw the text
around it in another order: a `#` that begins the line could show at its end.
A character that misleads never comes this far, since the file is refused.

**What happens on a yes.** The helper writes a record, then takes the files in
the order shown. It writes each new file beside the old one, sees that it reaches the
disk, checks the old one again and puts the new one in its place. A new file
never replaces one that appeared meanwhile. Then it marks the file in the record.
Once this has begun it goes on, even if the caller goes.

**When it is cut short.** If a step fails, the helper stops there. The answer
says which files changed, which did not, and how to undo it. If the helper itself
is killed or the machine stops, it compares each file with the record when it
next starts, and removes its own temporary files (`.crowbar-<record>-<number>`).
It neither goes on nor takes anything back. The caller gets no answer then, so
`crowbar` points to `system-copy applied`. If the record could not be saved
when the act stopped, `system-copy applied` and `system-copy undo` compare the
files themselves, with no restart. A record is compared whatever the rules say of
its files now, but an undo is held to them for each file it changes.

**Records.** They are in `/var/lib/crowbar-root-helper/applied`, which only root
opens, one file for each act with both sides of every file and who asked. The
helper keeps 32 and drops the oldest for a new one, but never one that was cut
short with some files changed. If all 32 were, the next act is refused until one is undone. An undo
always has room, and never drops the record it takes back.
`system-copy applied` lists them without any text of the files and takes no ask.

An undo builds the way back for each file that is still as the act left it, and
goes through the same checks, ask and record. Files that something else changed
since are named on the card and in the answer, and stay as they are.

### System files

Some apps check that only root can change them, and refuse to work from a home.
`system-files install` puts the files of such an app in a folder of its own
under `/opt`, and `system-files remove` takes them away
(`root_helper/system_files/`). Either may be one act of a list, so an app's Void
packages and its files take one yes.

```json
{"thing":"system-files","act":"install","args":{"name":"1password","version":"8.12.50",
  "from":"/home/<person>/…/files","files":[
  {"path":"1password","mode":"0755","group":"root","sha256":"1197928f…"}]}}
{"thing":"system-files","act":"remove","args":{"name":"1password"}}
{"thing":"system-files","act":"installed","args":{"name":"1password"}}
```

**What may go there.** A rule that CrowbarOS ships for the app,
`/usr/share/crowbaros/system-files/<name>.json`, which root owns
(`crowbar_ipc::root_helper::SystemFilesRule`). It names the folder, the programs
that run in a group of their own, the one release allowed with its packages, how
many files there are, how many `bytes` they hold together, and `list_sha256`. That is the SHA-256 of the list of files
as `list_text` writes it: a line `<sha256>  <mode> <group> <path>` for each, in
the order of their paths. The helper writes the request's own list the same way
and refuses any other SHA-256. So a caller chooses no path, permission, group
or content. The environment that points the installer at other recipes has no
effect here. CrowbarOS ships one, for 1Password, and
[a script writes it](../../libs/crowbar-actions/recipes/README.md#listing-a-new-release)
from the maker's signed release.

- At most 256 files, with plain paths, of which 6 run in a group of their own. Permissions are `0644`, `0755`, or `2755`
  for a program the rule names, in the group the rule gives it. There is no way
  to write another, such as a setuid one.
- `from` and every folder and file in it must be the person's own. They and each
  folder on the way to `from` are reached with no link followed and are not on
  FUSE, which is seen before anything of them is opened: a FUSE server that does
  not answer would hold the act lock. A file must be a regular one. Together they
  must hold the rule's `bytes`. That is checked again as each is copied, so a file
  made larger after the ask is not copied.
- A group a program needs may be there already only if its ID is 1000 or more and
  nobody is a member. An account whose primary group it is counts as a member. So
  a group of the system's, such as `disk`, is never given to an app. One that root
  made for another app is held to the same. One that root made for this app needs
  an ID of 1000 or more too. If someone has joined it since, the ask says so and
  the act goes on.
- `/opt` must be root's as for [changed files](#changed-files), with room for the
  files. The folder must not be there, or the helper's record must say that it
  put it there. Nothing may be mounted in it. The refusal names what is, and the
  helper looks again before it removes anything, also after a restart.

All of this comes before the ask. Any of it that fails is refused with nothing
changed.

**What the ask shows.** **Install 1Password 8.12.50 for the whole machine**. First
the folder, how many files, the release it replaces, and each group it adds, uses
as it is or removes. A group that root made for the app and that has to stay is
named with the reason.
Then each program that runs in a group of its own, with that group. Then each
file in the folder that is not on the list, since it goes too. Then every other
file with its permissions, 16 to a section. A removal shows the same, and the
groups that go. In a batch each section is a part of its own, named for the app,
under a title such as **2 acts as root, in 9 parts**.

**What happens on a yes.** The helper writes a record, makes the groups that are
missing with `groupadd`, and copies the files into a new folder beside the
app's, `/opt/.crowbar-<name>`, which only root can open. It holds its copies to
the hashes with `sha256sum`, gives each file its group and permissions, sees that
all reach the disk with one `syncfs`, and swaps the two folders in one step. If
the app's folder is not the one that was there when the act began, or one is there
now where none was, something else changed it. The helper then swaps nothing,
leaves that folder alone and says so. After a swap the old folder goes. If the
folders are not swapped after 10 minutes, the act ends and the app stays as it was.
A running program keeps the files it has open, but may end by itself when it sees
its folder replaced, as 1Password does. An act that has begun goes on even if its
caller goes.

A group gets an ordinary ID from `groupadd`, of 1000 or more. 1Password turns its
own browser helper away when that runs in a group with a lower one. Nobody joins
the group. If the folder holds other files than the ask showed when the yes comes,
or another release, or the act would add, use or remove another group, it is a
`conflict` and nothing changes. An install is told as done only if the folders
were swapped. The answer's `kept_groups` names each group that the app no longer
needs and that stays, and why: its ID is now one of the system's, someone is a
member, another app uses it or may use it, or `groupdel` failed.

**When it is cut short.** The helper looks at its record when it next starts, or
before the next install of that app, which then says what was settled first:

1. It decides which release is in place. The record says which folder was there
   when the act began, and, before the two are swapped, which one is about to go
   there: its inode and when it was made.
   - The folder that was there, or no folder: the act changed nothing, and the
     record stays as it was.
   - The new folder, with its files whole: the new release is in place.
   - The new folder, with a file that is another or has another owner or
     permission: the folders are swapped back if the old release is whole beside
     it. If not, the folder goes, since no program may keep a group's permission
     in a folder that is not the listed one. An app that was there before is then
     told as gone, to be installed again or removed.
   - Any other folder: somebody made it since. It is left alone, and the record goes.

   An app that was being removed loses its folder only if it is the one that was
   there. A file that cannot be read is an error, and so is something mounted at
   the folder. Neither says what is there, so nothing is decided. Before an
   install, files that cannot be read are taken as not whole, so an app whose files
   can never be read again can still be replaced.
2. It clears the folder beside the app's.
3. It removes the groups that nothing needs.
4. It saves the record, or removes it when no release is in place.

The record says that an act is under way until the last step, so a step that
fails is tried again. Space is freed before anything is written, so a full disk
does not stop the recovery. Btrfs has a reserve that a removal can use on a full
disk, and gives the space back when the removal is written out, so the helper has
that done with `syncfs` before it saves the record. If the reserve is used up too,
the folder beside stays until the next try.
A removal does not ask which release is whole. It takes the app's folder if that is
one of those the record names, and leaves any other alone, which its answer says.
What cannot be deleted is an error, and is tried again.
Each app is settled by itself: a record that cannot be read is logged and left,
and the others are settled.

**The program an identity check belongs to.** `crowbar-unlock` reads the same
record before it has [the person asked](../README.md#identity-checks) for an app
(`root_helper::program_in_place`). The program has to be one the record lists, in the
folder it names, as a file and folders of root's with the permissions the act gave
them and no link on the way, and no act may be under way on the app.

**Records.** They are in `/var/lib/crowbar-root-helper/system-files`, one for each
app: its folder, the release and files in it, what is under way, and the groups
the helper made. A removal takes a group only if the helper made it, its ID is
1000 or more, no other app's files need it and nobody is a member. If another app's
record cannot be read, the group stays. A snapshot of the system holds the files,
the groups and the record, so a restore brings them back together.
`installed` says of the one app it is asked about which release is in its folder,
or none when the folder is gone. It reads that app's record alone, so another one
that cannot be read stops no update or removal. If the app's own cannot be read,
the answer is an error.

### The services Base keeps up

Base needs these up for the desktop to work, so the root helper refuses
`services stop`, `services restart` and `services disable` for them, from the person
or a thread, alone or in a batch. `services start` may bring one that is down back, and
turning on one that runs never stops it. The refusal is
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

## Build and test

Base's build builds it in its Void build root with the compositor and the
apps, and CI runs its tests. On a host with Rust and libxcrypt:

```sh
cargo test --locked
```

The tests need no root, and serve real sockets in the system's temporary
directory. No test starts a keyring: Base's boot checks drive the real one
in the guest.
