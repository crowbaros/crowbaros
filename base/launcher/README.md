# The launcher

The launcher service, `crowbar-launcher`: one Rust binary, which Base
installs in `/usr/local/bin`. Its runit service is
[`../desktop/launcher-run`](../desktop/launcher-run). The desktop's other
helpers are in [`../helpers/`](../helpers/README.md).

It runs as root, then as the person. It binds the shell's launcher socket (`/run/crowbar-launch/socket`), becomes the person's account with its groups, starts the person's session bus at `/run/user/1003/bus` and starts it again whenever it exits or stops answering, keeps the person's accessibility bus running beside it (AT-SPI's `at-spi-bus-launcher --launch-immediately`, which runs a bus at `/run/user/1003/at-spi/bus`, started again whenever it ends, and left alone while one that D-Bus activation started answers, setting `org.a11y.Status.IsEnabled` to true on the session bus so AccessKit apps wake without setting `ScreenReaderEnabled`), both in [a control group of their own](#the-buses-control-group), binds the person's private launch socket at `/run/user/1003/crowbar-launcher/socket`, and starts desktop entries with `gio launch` (with optional file or link arguments). On the shell's socket, it takes requests from the shell's user ID alone: launching apps, reading the person's saved appearance and their Input and Power preferences with size and ownership checks, reading and saving where the person left the Agent's surface (`drawer.json`, described below), quick controls (the power words `suspend`, `reboot`, and `poweroff` become `power sleep`, `power restart`, and `power off`, which it asks the root helper for as the person, on a thread of its own, so the shell stays off the root helper's socket), and the person's launcher entries with the icons launcher entries name, drawn into bounded pixels. On the person's socket (`0700` directory, `0600` socket), it accepts requests only from the person's user ID. It serves `launch`, so `crowbar apps start` starts an app as the person's app outside any Lever thread's control group (the person's own start, or a thread's with `for: "person"`; a thread's own app starts on its own socket instead), and `save_drawer_place`, the same request as the shell's with the same checks and the same writer, so Lever Settings saves where the Agent's surface shows without writing the file itself. That socket offers no read of the place. It also serves [desktop previews](#desktop-previews) and native palette subscriptions. `crowbar-launcher as-app PROGRAM [ARGS]` runs a program as the launcher starts an app, with the same environment and in the person's home; it changes no account, and only the person's may run it. `crowbar-launcher pick-files BUS-ADDRESS single|multiple [--reference]` asks the file chooser portal on that bus and prints the chosen paths as a JSON array. With `--reference`, Files offers **Insert path**. Otherwise it offers **Attach**. The launcher runs it for the shell's `pick_files`: the launcher dropped from root without starting a new program, so the kernel keeps its `/proc` entries root's, and the portal, which identifies a caller by them, refuses it. Every app, and the bus itself, gets the bus's address, and what tells Qt and Chromium to offer the tree of their controls (`QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1`, `ACCESSIBILITY_ENABLED=1`; GTK 4 needs nothing). On a machine with no NVIDIA display device, it also gets what keeps NVIDIA's Vulkan and EGL drivers out of it (`VK_LOADER_DRIVERS_DISABLE`, `__EGL_VENDOR_LIBRARY_FILENAMES`; [`../person/`](../person/README.md)), read again at each start.

It checks peers with `SO_PEERCRED`. Each shell or person request starts with a JSON
line (`crowbar_ipc::line`). The shell's [appearance watch](#what-it-serves-the-shell),
[launcher entries watch](#what-it-serves-the-shell),
[spelling watch](#spelling), [time format watch](#time-format),
[updates watch](#updates) and native
palette watches stream updates.
Other requests receive one reply. Each listener handles up to 16 concurrent
requests. After decoding, each shell watch has a separate slot and up to
64 native watches have their own slots. Excess connections are refused. A connected trial
owner keeps an ordinary request slot until its trial ends.
Writes to the person's state or controls serialize per resource.
The environment it gives
an app is `crowbar_person::app_environment`
([`../person/`](../person/README.md)), which the unlock helper gives the
keyring's daemon too.

## The buses' control group

A bus starts a program when its name is asked for, and does not say who asked.
So that a program a thread asks for is not taken for the person's, the launcher
runs the session bus and the accessibility bus in `/sys/fs/cgroup/crowbar-bus`,
and what they start inherits the group ([`bus_group.rs`](src/bus_group.rs)).

- The launcher makes the group before it becomes the person, and leaves it
  root's. A launcher that starts again takes the one that is there.
- It opens the group's `cgroup.procs` while it is still root, and each bus writes
  itself in by that descriptor before it runs, whenever it is started. The
  descriptor closes as the bus starts, so no bus has it.
- No program of the person's can leave the group, since that needs root's word.
- If the group cannot be made, the launcher logs `The buses' control group ...
  could not be made`, and if a bus cannot enter it, `A bus could not enter its
  control group`. The bus starts all the same, and a boot check fails.

`crowbar_ipc::cgroup` names such a caller `StartedByBus`. The launcher refuses it
a look into a Viewer offer and [desktop previews](#desktop-previews), with
which `crowbar theme apply` goes too. It still
serves it `launch`, so this is
[no boundary](../../docs/architecture.md#what-is-not-separated).

## Transfer in Quick Settings

The shell asks the launcher for `transfer_status` and sends
`set_transfer_discoverable` with a boolean `discoverable` to change it.
The launcher reaches the [Transfer service](../README.md#nearby-transfers)
as the person. It refreshes the flag with `discoverability` so the service
can keep transfer history and pending requests private. The launcher
serializes writes and returns only whether the service is available and the
device is discoverable. If the service is unavailable, the shell hides the
toggle. The [Transfer app](../../apps/transfer/README.md) handles incoming
requests, trusted devices and received items.

## Idle art

The default player is [Murmuration](https://github.com/crowbaros/murmuration).
Base fetches nothing at login. With a local pair in
`/usr/local/lib/murmuration`, the launcher binds `/run/crowbar-idle/socket`
before becoming the person. A worker handles one
[invitation](../../compositor/tests/fixtures/idle-art/README.md) at a time.
It checks the compositor's user ID on both streams and accepts a single
Wayland connection for that visit. Ordinary launch requests cannot make
an invitation.

### Choosing playback

Base enables **Start Fjord when idle** and **Wake on mouse** with Automatic
playback when it creates a fresh home with the player and pack. Set both
switches in Studio Settings under **Power**. **Start Screensaver** in the
command launcher requests one visit through Fulcrum, even with the timer
off. Starting a visit leaves the saved choices alone.

- `crowbar idle-art get` reports the saved choices and whether the pair verifies.
- `crowbar idle-art set --wake-on-mouse false` selects keyboard-only dismissal
  without changing automatic starts. Use `true` to restore mouse wake.
- `crowbar idle-art disable` turns off automatic starts. Manual visits
  keep the saved playback and wake choices.
- `crowbar idle-art set --profile automatic` enables automatic starts again.

The launcher reads `~/.config/murmuration/idle.json` before launch and
again after the player greets it. The launcher starts before the person's
shell. It uses the home directory in the account record. Studio Settings
and `crowbar idle-art` use the same file under `$HOME`, even when a terminal
sets `XDG_CONFIG_HOME`.

A record can take at most 1,024 bytes. A missing file means manual only
with the default choices. An invalid or symlinked file prevents playback.
Older records without `enabled` or `wake_on_mouse` default each to true.
The optional `schema_version` defaults to 1.

```json
{"schema_version":1,"enabled":true,"wake_on_mouse":true,"profile":"automatic","fixed":false,"gentle":false,"dim":false,"natural":false}
```

Choose `eco` for a 30 fps cap or `balanced` for 60 fps. `automatic` selects
Eco on a discharging system battery and Balanced otherwise. Device
batteries do not count. The four comfort switches hold the camera, reduce motion,
dim the scene and omit spectacles. Desktop v1 specifies silent playback.
The launcher starts the player with a clean environment, no session bus
or desktop settings socket, and the PipeWire and PulseAudio server paths
pointed at `/dev/null`. The player still has the person's file permissions.
Its weather checkpoint lives under `~/.local/state/murmuration/idle`.

### The installed pair

Stage the tested `fjord` executable and its matching `Fjord.pack` together.
Keep the release revision, source records, licences and digests with the
package. The exact contents of `pair.sha256` are the output of
`sha256sum fjord Fjord.pack` in that order, from the verified release.
The directory, pins and both regular files must belong to root, with no
group or other write permissions. The player must be executable. On each
check the launcher and the settings actions open the files and check access
and size. Each process reuses a successful SHA-256 check only while the
device, inode, size, change and modification times of all three files match.
A mismatch skips that visit.

Use the [Base image build](../README.md#murmuration-idle-art) for
installation and upgrades. Keep the preceding image or system snapshot
for rollback. Without the pins the service scripts leave the feature off.

The player gets the private Wayland stream through `WAYLAND_SOCKET` and
two pipes for the [v1 session](https://github.com/crowbaros/murmuration/blob/main/studies/fjord/native/README.md#desktop-idle-session-v1).
It has two seconds to greet the launcher. The launcher sends the selected
settings only while the invitation is live. Closing either connection
ends the visit. The worker gives the child one second after closing its
input, then kills it if necessary and waits for it before another visit.
Fulcrum never waits for that work.

## The launcher service's `launch` request and person socket

Only the shell socket accepts `{"op":"launch_action","desktop":"<abs .desktop path>","action":"new-window"}`.
Base reads the entry again within the 64 KiB limit and checks visibility,
`TryExec` and membership in `Actions=`. It gives GIO an anonymous in-memory
desktop entry containing the selected action’s `Exec` and the parent’s
name, icon, window class and launch options. The generated entry also fits
within 64 KiB. The `%k` field names the original entry
as a local file URI. GIO handles quoting and the remaining field codes.
The request accepts no command or extra arguments.

Both sockets accept `{"op":"launch","desktop":"<abs .desktop path>","args":[...]}`
(`args` optional, defaulting to `[]`, at most 64 non-empty NUL-free file paths
or links up to 4096 bytes each). `crowbar-launcher` refuses a link that is not
a `file:` URI unless the desktop entry's `Exec=` has a `%u` or `%U` field code
(or the entry is `DBusActivatable=true`), since `gio launch` would silently
drop it. Files always pass: `gio launch` hands them to an `Exec=` with no
field code as `%f`. It passes `--` before the desktop entry path and arguments
to `gio launch` so a filename starting with `-` is never parsed as an option.

On the shell's socket, `launch`, `launch_action`, `open_folder`,
`open_terminal` and `open_browser` also take an optional `activation_token`: Fulcrum's one-use token for that launch, 1 to 128 ASCII
letters and digits. The launcher puts it in the app's environment as
`XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`, so an app that hands the
launch to a copy already running can hand on the token too, and Fulcrum brings
the right window to the person. A malformed token refuses the launch. The
person's socket refuses the field, since a start from there, such as an
Agent's, is not the person's own choice in the shell.

## The shell's `open_terminal` request

`{"op":"open_terminal"}`, on the shell's socket alone, starts the person's
default terminal for Super+Enter. The launcher reads the default apps for
`x-scheme-handler/terminal` from the person's `~/.config/mimeapps.list` and
then from `/etc/xdg/mimeapps.list`. Studio Settings and `crowbar` share the
[actions for default apps](../../libs/crowbar-actions/README.md#default-apps)
that save the person's choice. The launcher starts the first listed app
that appears in the shell's catalog. If none appears, it starts
`foot.desktop`, using the system copy if the person has hidden foot.
The launcher always looks under the person's home for their list, even
when `XDG_CONFIG_HOME` names another folder. As with personal launcher
entries, the file must be a regular file they own with no links along its
path. A file that fails these checks is left unread.

`{"op":"open_browser"}` opens a new window of the person's default browser for
Super+Shift+Enter. It reads the default for `x-scheme-handler/https` in the
same way, and starts that entry's `new-window` action, or the entry itself
where it has none. Base's own `mimeapps.list` names Chromium.

Why a second socket at `/run/user/<uid>/crowbar-launcher/socket`:
`/run/crowbar-launch/socket` stays owned by `root:crowbar-shell` (`0750`
directory, `0660` socket) and refuses every account except `crowbar-shell` so
no app can tamper with the shell's launcher channel or reach shell-only ops.
`crowbar apps start`
runs as the person's account — at a terminal, over SSH, or inside a Lever
thread's control group —
and still needs Base's launcher service to start the app in the person's clean
desktop environment and outside the thread's control group. The person socket
lives in the person's private runtime directory (`0700` directory, `0600`
socket), checks `SO_PEERCRED` against the person's UID alone, accepts up to
64 KiB per line (`crowbar_ipc::line::MAX_LAUNCH_REQUEST_BYTES`), and serves
`launch`, `open_folder`, `save_drawer_place`, `theme_trial` and `watch_theme_trial`.
When `gio launch` fails, the refusal carries the bounded line
`gio` itself wrote to the apps' log, so callers see what went wrong.

## Open a web link

The shell socket accepts `open_url` with a single `url` for a sign-in
or token page, or a link the person opens in an answer. The shell and launcher both check for an HTTP or HTTPS
link with a host and no credentials or control characters. The launcher
passes the whole URL as one argument to `gio open --` in the person's
desktop environment. The default browser opens it outside the Agent's
thread profile. The launcher discards standard output and error for this
handoff to keep the URL out of the apps' log and the refusal.

## Open a file link

The shell sends `open_file` with an absolute `path`. The launcher checks
the path as the person and follows symbolic links. For a regular document
it passes the resolved path as a single argument to `gio open --`. A folder
opens in Files. Files also selects an executable, a script with a shebang,
a program binary or a desktop entry. The launcher checks the name of the
link and its target and reads a bounded prefix of a regular file so a
renamed launcher still goes to Files.

The optional `show_in_files` flag defaults to false. When true, Files
selects even an ordinary document. A folder opens directly either way.
The launcher starts the installed Files desktop entry with
`CROWBAR_FILES_REVEAL=1`. Only that value makes Files treat `--open`
as a request to select the file, so an archive stays intact. Files clears
the variable when it starts another app with `xdg-open`.

A missing path or a dangling link gets the refusal `missing`. The
launcher replies `unavailable` if it cannot safely open the target or
start the app. The shell offers the requested path for copying in either
case.

## Open a folder

Both sockets accept `open_folder` with a `folder` containing `app` (`files` or `terminal`), `path`
and `identity`. The shell supplies the folder Lever saved. The launcher's
account checks the current path and directory identity before starting
anything. An unavailable or replaced folder leaves the request refused.
Files receives the path as one argument through its installed desktop
entry. The default terminal starts with the folder as its working directory
and no command. An entry that sets its own directory or delegates startup
to D-Bus cannot be used for this request.

## Window placement

Only the shell socket accepts `windows_preferences` and
`capture_window_placement`. The first reads the person's fixed
`windows.json` preference file for startup replay. The second takes
`window` and an optional `app_id` from Command Launcher. The service
checks the account and calls the [window placement action](../../libs/crowbar-actions/README.md#window-placement).
Fulcrum supplies the current frame. The shell supplies no coordinates
or file name and needs no access to the person's private directory.

## Application settings at sign-in

After switching to the person's account and starting the session bus, the
launcher [repairs application settings](../../libs/crowbar-actions/README.md#retrying-application-settings)
for the latest saved appearance. It creates no settings for an empty
account. Failure in one app leaves the desktop usable. The person can run
`crowbar appearance sync` for a report and another attempt.

## Spelling

Only the shell socket accepts `{"op":"watch_spelling"}`. The launcher
subscribes to the [person's settings](../../libs/crowbar-actions/README.md#spelling)
before the first read. It sends a complete `SpellingSnapshot` on connection
and after each change, such as `{"ok":true,"enabled":true,"words":["Northwind"]}`.
While checking is off, `words` is empty. A read failure sends a refusal.
The watch stays open for recovery. Each line is bounded by
`crowbar_protocol::launcher::MAX_SPELLING_REPLY_BYTES`.

On a separate connection `{"op":"change_spelling","edit":{"add":"Northwind"}}`
or the same request with `remove` asks for one personal word change. The
launcher calls the corresponding action as the person and returns success
or a refusal without echoing the word. The shell clears its local checker
on a refusal from the watch or a lost connection. It reconnects with
increasing delays and resumes with the latest snapshot. Drafts, checks,
suggestions and temporary ignores stay in the shell.

## Time format

Only the shell socket accepts `{"op":"watch_time_format"}`. The launcher
subscribes to the [person's choice](../../libs/crowbar-actions/README.md#time-format)
and sends a complete `TimeFormatSnapshot` on connection and after each
change, such as `{"ok":true,"format":"12-hour"}`. A read failure sends a
refusal and the watch stays open for recovery. Each line is bounded by
`crowbar_protocol::launcher::MAX_TIME_FORMAT_REPLY_BYTES`. The shell keeps
the last choice through a refusal or a lost connection, and reconnects with
increasing delays. It never changes the choice over this socket.

## Updates

Only the shell socket accepts `{"op":"watch_updates"}`. The launcher follows the
[updates that are ready](../../libs/crowbar-actions/README.md#updating-everything)
in the person's account and sends an `UpdatesSnapshot` on connection and after
each change, such as `{"ok":true,"ready":28}`. Only the number crosses to the
shell, never what the updates are. With no file, or one that cannot be read, it
is 0. Each line is bounded by `crowbar_protocol::launcher::MAX_UPDATES_REPLY_BYTES`.
The shell keeps the last number through a lost connection and reconnects with
increasing delays.

## Command Launcher history

Only the shell's socket accepts `launcher_usage` and `record_launcher_use`.
The first reads the person's recent choices. The second takes a stable
item ID of up to 255 bytes and, when available, one normalized search term
of up to 48 bytes. Base supplies the time. A selection counts once for
the item and once for its term, if any. Each count loses half its weight
every seven days.

The service serializes updates and atomically replaces
`~/.local/state/crowbaros/launcher.json` with a private file. It keeps the
96 most recent item and term records together. The shell ranks locally
and can keep using its session history while the service is unavailable.
It retries an interrupted initial read before sending up to 32 queued
choices. When the queue fills, further choices count for this session
only. Waiting threads have their own live section above recent choices.
Opening one leaves both histories untouched.
A malformed or oversized history fails the read. The next valid choice
starts a fresh history only when the old file is a regular file with one
link owned by the person. Base refuses writes through links or through
a directory under the home folder that another account owns or that
allows group or world writes. An I/O error also blocks the write.

## The Agent’s surface

The launcher alone writes `drawer.json`. The shell reads the saved place with
`drawer_place`. Both the shell and Lever Settings use `save_drawer_place` for
the outer width, a fraction of the display, and whether the surface is in a
window. A null fraction means the starting width.

Only the shell can send `save_drawer_columns`. The thread list and the review
each have a preferred width in logical pixels. An omitted width takes its
default. Resetting both removes `columns` from the file. Both kinds of save
hold the same lock while reading and replacing the file, so either leaves
the other choice in place.

## Cloning a repository

`check_clone` takes the same `args` on the shell socket and changes nothing.
The drawer sends it before its review, since the shell's account cannot
read the person's folders. The reply is a `GitClonePlan`: the
`destination` with links resolved, and `makes_parent` when a missing
`~/Projects` will be created too. A refusal is the structured error the
clone would give. Its `field` is the part of the request to change:
`remote`, `parent` or `name`.

Only the shell socket accepts `clone_repository`. Its `args` hold the
reviewed `remote` and absolute `destination`. The launcher runs the
[Git action](../../libs/crowbar-actions/README.md#clone-a-git-repository)
as the person in one ordinary request slot. While Git works, another clone
is refused and the remaining slots serve other requests. The HTTPS
credential helper gets the person's home, runtime directory and session bus.

The shell keeps the connection open while Git works. Closing its write
half requests cancellation and leaves the reply readable. Losing the
connection also cancels an unfinished clone. The action stops Git and
cleans up staging before reporting cancellation. Once it publishes the
private checkout, the reply is success even if cancellation arrives.
The launcher replies with `GitCloneReply` or a structured error with a `field`.
Neither includes the remote or Git output. The success reply carries
the identity of the private checkout. The drawer passes it to Lever
with the reviewed destination each time it asks to open the project.

## Desktop previews

Both sockets take [`theme_trial`](../../libs/crowbar-protocol/src/launcher/trial.rs)
with one command. `preview` stages a catalog ID and optional background
in memory. `current` returns the caller's own receipt, if any. A caller
without an identifiable session or Agent thread receives no receipt and
cannot start or change a preview. `cancel`
requires its ID. `apply` accepts an optional ID to require that exact
trial. It uses the [appearance actions](../../libs/crowbar-actions/README.md#desktop-previews)
and returns the saved revision and application report. The switcher's
direct writes cannot silently replace another person's active trial.

A trial of a theme shows the latest saved preferences. It ends when the saved
theme or wallpaper changes, after a reset, and when its owner cancels it or
leaves. A change of a preference alone leaves it on screen.

Only the person's socket accepts `preview_edit` from a connected
personal editor. The launcher reserves the trial before it accepts the
palette. It tells the same owner which wallpaper revision it can reuse.
The editor sends up to 8 KiB of JSON and, for a new picture, exactly
the declared number of bytes in the desktop wallpaper format. The
launcher checks the size, pixel record, palette, absence of paths and
saved base revision before publishing the preview. A different process
cannot reuse the picture. The edit is a theme alone
and follows the saved preferences like any other trial. It shows
the name **Theme preview** and a generic wallpaper name. The editor saves
through its normal action. The preview receipt cannot be applied, and its owner
must end it before applying a theme.

The shell asks [the catalog](src/person_state/browse.rs) for
`browse_themes` and requests individual pictures with `theme_thumbnail`.
The first reply lists up to 128 themes with their fingerprints,
remembered backgrounds, favorites and recent ranks. The fingerprint covers
the theme as it is saved. The shell applies contrast rules when it draws
the cards. A thumbnail reply carries at most 384 × 216 RGBA pixels in
base64, the design fingerprint and a digest of the source bytes. Each
reply fits in 512 KiB and omits paths. `favorite_theme` takes the theme's ID
and changes the private list without publishing a desktop revision.

Only the shell can issue the `browse` trial command. It names the reviewed
design, base revision, optional picture digest and whether the change
affects only the saved design's wallpaper. A disconnected request cannot
reserve a new preview. The launcher checks the selection before showing
it and again when applying it. A theme edited since then requires a fresh
preview. Browsing preserves a pinned wallpaper.

The [session](src/trials/mod.rs) starts locked. The shell sends
`{"locked":false}` on its open `watch_appearance` connection when
Fulcrum reports an unlocked desktop. A lock or a lost shell connection
clears both the displayed and pending selection. The launcher reserves a
sequence before decoding. Stale results cannot replace a newer choice.
Up to two workers can prepare pictures so a replacement can start while
a discarded decode finishes. Waiting requests wake when their choice is superseded and check for
disconnection while both workers are busy. Expiry uses a
monotonic deadline. A restart forgets every trial.

The shell has its own identity. On the person's socket the launcher
identifies an Agent thread from the peer's control group. It refuses a
program that one of the person's buses started, which may be a thread's.
For other commands it uses the terminal session leader, or the parent process
when detached, with the process start time. A connected editor also
has to match the calling process. The launcher accepts no caller-supplied
owner name. A terminal command or connected editor has priority over an
Agent thread or a detached one-shot command. A personal preview or direct
Apply can displace an unattended preview even during decoding. A receipt
cannot commit a superseded choice. Unconnected trials expire within 30
seconds. Connected ones end on disconnect or after at most two minutes.

On the person's socket, `watch_theme_trial` immediately sends the current
palette and then any changes. Each line fits in 8 KiB and has a sequence
and `active`, which is null when the overlay ends. The launcher sends
readable trial colors. Apps combine a theme on trial with the latest saved
preferences. The shell snapshot and palette watch omit the owner, trial ID
and personal paths.

## What it serves the shell

`find_recording`, `recording_stills`, `trim_recording` and `trash_recording`
([`recordings.rs`](src/recordings.rs)) take the file name of a recording in
`~/Videos/Recordings` and never a path. The first says whether it is still
there. The second has Viewer read its length and up to four stills, and says
so when the file is missing. The third opens it in Viewer with Trim on, and the
last moves it to the person's Trash. A
refusal is a failure, and never means that the file is gone.

The shell opens one `watch_appearance` connection. The launcher arms a
[watch](../../libs/crowbar-theme/src/store/watch.rs) on the published
revision and both theme catalogs before sending its first line. It sends
another after a burst of changes or a watch overflow. Each line fits in
128 bytes and gives the connection's sequence number and the committed
revision. A catalog edit, trial or lock report can advance the sequence
alone. `icon_packs` is a number that changes when an icon pack in the
person's `~/.local/share/icons` is added, replaced or removed, and tells the
shell to read `launcher_entries` again. An unreadable
revision is reported as null. The watch has its own slot, sleeps while
the desktop is still and ends when the shell disconnects.

The shell reads `appearance` on a separate connection. The launcher takes
preferences, palette and picture header from one [saved revision](../../libs/crowbar-theme/README.md#saved-revisions).
A trial adds `trial_sequence` and overlays its design and picture while
keeping the committed revision and preferences.
A connected shell trial also sets `requires_receipt`. The watch can
announce the trial before the switcher gets its reply. The shell matches
the sequence to that reply before showing the trial.
The reply includes up to 128 themes within a 512 KiB limit. Themes the person
deleted are left out. Before the first save, revision zero gives Nullkeel Dark
with Signal Feather and reduced motion on.
Starting a session writes no appearance files. The launcher refuses a
damaged revision.

Only the shell socket accepts `reset_appearance`, with no arguments.
The launcher drops pending and displayed previews, then calls the
[recovery action](../../libs/crowbar-actions/README.md#recover-a-readable-desktop).
If publication fails, the error carries a message and the saved
revision the launcher can still verify. A damaged record leaves the
revision unknown. The shell can keep the local fallback through the
reported revision while allowing the next save to take effect.
The appearance watch and trial commands check the most recent reset
number. An immediate status query or cancellation after a terminal
reset cannot reuse an old preview while notification is pending.

`set_text_size` takes `px`, the body text size in pixels, and saves it as
the person's [text size](../../libs/crowbar-theme/README.md#text-size)
through the appearance action. A value that is not one of the eight stops
is refused. It changes no theme, wallpaper or display, and leaves a theme on
trial on screen.

GTK 3 apps read text scaling and fonts from GSettings, not from the portal, which
GTK 4 apps and Chromium follow. So whenever the saved text size or a font
changes, whoever changed it, and when the shell first connects, the launcher
runs `gsettings set org.gnome.desktop.interface` as the person on their
session bus for `text-scaling-factor`, `font-name` and
`monospace-font-name`, with the same values the
[portal](../portal/README.md) serves. It runs once for each new value. A
value is given only for what the person chose in Appearance, so one they set
in GSettings by other means stays. Before the first change of a key the
launcher keeps what the person had there in
`~/.config/crowbaros/gtk-settings.json`, and gives it back when the choice
goes back to the default, also when giving a value failed in between. With
nothing kept, `gsettings reset` does. A value the person sets there after a choice is theirs: only the next choice in
Appearance replaces it, and going back to the default leaves it alone. A
failure is logged and tried again at the next change.

Successful `apply_theme`, `set_background`, `cycle_background`,
`set_text_size`, `follow_theme_wallpaper` and `reset_appearance` replies include the
`theme_id` and `revision` that request committed. If writing app
configuration fails after the choice commits, the successful reply
includes a short `notice` naming the app to check. Replies omit the person's file paths.

The `appearance` reply includes the active catalog ID and palette and omits
background paths. The launcher sets `active_in_catalog` when the library lists
a theme with that ID, whether or not it was edited since it was applied. A
`set_background` request names the applied theme and a file. The action keeps
the colors the theme was applied with and rechecks the desktop before saving
the picture. A stale button cannot replace a pinned wallpaper. While pinned,
`cycle_background` also refuses to replace it. `follow_theme_wallpaper`
requires `id` and `appearance_revision` from the displayed snapshot, and
`wallpaper_revision` unless the kept wallpaper has no pixels. A stale request fails. The direct `apply_theme` request and the
trial's `apply` command can select another design.

The optional `shipped_backgrounds`
lists the active theme's background names that resolve to the artwork the
shell ships. If this list is absent the switcher leaves built-in wallpaper
choices unmarked.

The `wallpaper` field gives the picture revision, dimensions and origin
when recorded. It is null for built-in artwork. The optional `lock_wallpaper`
field gives the same of the lock screen's own picture. The shell uses
`wallpaper_pixels` to fetch pixels for either revision. Both requests work before
anyone has unlocked. A [preview](#desktop-previews) changes only the desktop: the
lock screen's saved picture is still served. If that picture is missing or
damaged, its pixels alone are refused, and the shell shows the desktop's
wallpaper.
Viewer, Files, Settings and the command mark personal pictures. Catalog
artwork is marked as bundled. An unmarked picture has no `origin` in
either reply and stays pinned until released.
The reply also carries the [adjustments](../../libs/crowbar-theme/README.md#wallpapers)
of the desktop, whether the wallpaper is kept and the colors of a solid or
gradient one, and the [lock screen's](../../libs/crowbar-theme/README.md#lock-screen)
layout and own wallpaper likewise.
These requests retain the shell-only peer check. The launcher
opens the fixed configuration directory without following symlinks, requires
a regular file owned by the person with one link, and validates dimensions
and the exact length before reading pixels. A wallpaper is at most 4096 pixels
on either side and 4,194,304 pixels total. The shared format is in
[`crowbar-theme`](../../libs/crowbar-theme/src/wallpaper.rs). For a committed picture the
launcher verifies the stored digest. For a trial it matches the requested
revision to the staged pixels held in memory. The launcher writes a JSON
line of at most 1024 bytes with the byte count and optional original artwork.
It follows a successful reply with the 32-byte wallpaper header and straight
RGBA pixels, then closes the connection. A refusal ends at the newline.
The shell checks the header against the snapshot before allocating pixels.
It never opens or decodes a source image. No request can supply a path.

On a bundled data transfer, the launcher checks the saved revision and
the file it came from in the installed original collection. Only a matching
system picture is decoded for comparison with the normalized RGBA pixels.
If dimensions and bytes agree, the optional `original` field names the
theme, family and file. Missing or overridden originals still get the
bounded picture. The shell can [draw that study locally](../../apps/shell/README.md#native-wallpapers)
without a decoder or personal path.
The `appearance` reply also reports `original_family` from the current catalog
without decoding artwork, and `lock_original_family` for the lock screen's own
picture. An edited theme keeps the field while the picture is still the
original's.

`desktop_font` gives the shell the files of a font, which are in folders its
own account cannot read. It takes one family name, and only a font the saved
appearance uses is answered. The launcher asks `fc-list`
as the person for the files of that family. It takes at most six, the ones
nearest to regular, semibold and bold, upright and italic, and at most 64 MiB
together. Each must be a regular file that begins as a TrueType or
OpenType font. `fc-scan` reads the very bytes that are sent, and they must hold
the family asked for. A file is refused if any font in it goes by the name of
one that CrowbarOS bundles, in any language, since it could stand in for it. The
JSON line gives the size of each file, and the files follow. The list is empty
for a font that is not installed, and `unusable` marks one whose files fail a check.
The shell [checks them again](../../docs/architecture.md#who-a-program-is).

The `fonts` number of `watch_appearance` changes when a font file comes,
changes or goes in the person's or the system's font folders, and the shell
then asks again for the fonts it shows.

`launcher_entries` gives the shell the person's launcher entries, the icons
launcher entries name, and [what Software can add or remove](#what-software-can-add-or-remove).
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
first in the folders of app icons of the
[icon pack](../../libs/crowbar-actions/README.md#icon-packs) the person
chose, and of the themes that pack inherits; then in the hicolor theme's
`scalable/apps`, then each of its PNG sizes, from 48
up to 1024 and then down to 16, then as a file of its own; then in
`/usr/share/pixmaps`. Or it takes the full path `Icon=` gives, if that is in
the person's home or one of those icon folders, and nowhere else. A PNG file may
be at most 1 MiB and 1024 pixels on a side, and an SVG file at most 256 KiB.
In the system's folders, which only root may change, a symlink is followed
to a file root owns. On a full path no symlink is followed. In the person's
folder only one that names another file of the same folder is, as icon packs
use for the other names of a drawing, and the file must be root's or the person's alone, with one link.
The folder of an icon pack may itself be a link, since people keep packs
elsewhere and link them. The launcher reads it as the person, and each file
in it keeps the bounds above and must be a drawing.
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
person's entries and the icon folders are still read on the request's own
thread, so a home on a file system that stalls can hold that request's slot.
The whole reply is at most 4 MiB. What does not fit is left out, and
`omitted` counts the entries left out for the reply's bounds.

`watch_launcher_entries` tells the shell when to read them again. The
launcher follows the person's folder of entries, the system's folders of
entries and the folders beneath them, and every folder an icon's name is looked for in
([`LauncherEntriesWatcher`](../../libs/crowbar-actions/src/watch/entries.rs)),
whether or not they are there yet. The folders inside an icon pack are left out:
the shell reads the entries again when the person chooses another pack, and
when a pack comes or goes. The recipes, and the installs of apps with no
entry, are not followed either: the shell reads the entries again each time
the launcher opens. It sends `{"ok":true}` once the watch is
in place and one more after each burst of changes, an icon that comes after
its entry included. The line says nothing of what changed. The watch has its
own slot and sleeps while nothing changes. The shell reconnects with
increasing delays after a lost connection, and reads the entries again when
the watch is back in place.

### What Software can add or remove

`offers` has the apps of the catalog that are not installed, at most 64, each
with its name in the catalog, its name for people, its one line, its search
words, and what names its icon. The launcher service reads the recipes in
`/usr/share/crowbaros/recipes` as data, runs nothing and asks no network. The
person's own recipes are not offered, and one that takes the place of a recipe
of CrowbarOS's takes its offer out. For each name CrowbarOS ships, the launcher
service asks whether `~/.config/crowbaros/recipes` has a file for it. It does
not list that folder or open a file in it, and follows no link to it or in it.
An app is there, and so not offered, when any of these holds:

- the catalog says it is installed
  (`crowbar_actions::vendor_apps::catalog::is_present`): a Void app by its own
  package, any other by the record of its install;
- an app of its name is installed in the home, whatever its recipe is for now, and
  also while the [files root had in place for it](../../libs/crowbar-actions/recipes/README.md#an-app-with-system-files)
  are missing: its own entry is still shown, and Software says what is wrong;
- a launcher entry of the person's or the system's has its ID, `<name>.desktop`,
  or the ID its maker gives it, which the recipe's `desktop.entry` or
  `void.entry` names;
- one has its name for people, whatever its ID, as Void's package of the same
  app does. An entry kept from display counts. One that is `Hidden`, or whose
  `TryExec` program is missing, does not.

So an app that was installed another way is still offered when its entry has
another ID and another name, and so is a program with no launcher entry that
Software did not install.

An offer's icon is the file beside its recipe, or else the one Base has of a Void
app's own package, drawn and remembered as an entry's is, after all of those and
beside the 128 they may take. It is in `icons` under `catalog:<name>`, and the
offer names it once it is there. Until then, and where there is none, a website
names `applications-internet`, for which the shell draws its own symbol, and any
other app names nothing.

`removable` has the IDs of the entries whose app Software can be asked to
remove: the person's `<name>.desktop` where the record of that app's install in the
home lists it, and each in `/usr/share/applications`, where packages put theirs, that is not in
`/usr/share/crowbaros/base-apps`. An entry kept from display is left out, and so
is a package's that such an entry of the person's own hides. An ID that is also in
`/usr/local/share/applications` is left out, since no package owns that entry.
So is every `com.crowbaros.` ID, since a live apply can bring a CrowbarOS app the
list does not have. An entry of the person's own that stands in for a package's
does not take its ID out: Software removes the package. The image build writes
the list last ([`install-desktop.sh`](../host/install-desktop.sh), `base-apps`),
from the entries the image comes with. A running system never writes it. Without
the list no entry of the system's is in `removable`. Software still says no when
CrowbarOS or another package needs the app.

## Build and test

Base's build builds it in its Void build root with the compositor and the
apps, and CI runs its tests. On a host with Rust:

```sh
cargo test --locked -p crowbar-launcher
```

The tests need no root, and serve real sockets in the system's temporary
directory. Two tests start a real session bus with the host's
`dbus-daemon`: one kills it and sees it started again, and one asks a
stand-in for the file chooser portal there through `crowbar-launcher
pick-files`. They run only with `CROWBAR_HOST_BUS_TESTS=1`, which CI sets,
and otherwise print that they skipped. Each bus has a configuration of its
own that activates nothing, and its runtime directory is a temporary one.
