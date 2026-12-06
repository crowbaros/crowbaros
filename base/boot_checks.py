"""Boot verification checks run inside a booted Base image over SSH."""
import json
import re
import shlex

import image
import rootfs


def root_fills_disk(out):
    """Whether the check's output shows the root partition reaching its
    disk's end, past the image's size, and its Btrfs filling the partition, to
    within the last part of a 4 KiB block that Btrfs leaves unused."""
    try:
        disk, start, size, filesystem = (int(value) for value in out.split())
    except ValueError:
        return False
    image_sectors = (1 + rootfs.CFG["esp_mib"] + rootfs.CFG["root_gib"] * 1024 + 1) * 2048
    return disk > image_sectors and disk - start - size <= 4096 and 0 <= size * 512 - filesystem < 4096


# Void's commands that a NOPASSWD rule once let the person run as root with no
# password and no ask (ADR 0054, #567).
POWER_COMMANDS = ("/usr/bin/reboot", "/usr/bin/poweroff", "/usr/bin/zzz")


def person_sudo_takes_a_password(out):
    """Whether the check's output shows the person in `wheel`, with `reboot`
    and `poweroff` from /usr/local/bin that ask sudo for Void's own, `sudo -n`
    refusing each of Void's power commands and any other, and sudo running a
    command as root once given the person's password: `groups`, `reboot`,
    `poweroff`, a `no-password <command> <rc>` line for each, then
    `password <rc>`."""
    lines = labelled(out)
    refused = {}
    for line in lines.get("no-password", []):
        command, _, rc = line.rpartition(" ")
        refused[command] = rc
    return ("wheel" in (only(lines, "groups") or "").split()
            and only(lines, "reboot") == "/usr/local/bin/reboot"
            and only(lines, "poweroff") == "/usr/local/bin/poweroff"
            and set(refused) == {*POWER_COMMANDS, "true"}
            and all(rc not in ("", "0") for rc in refused.values())
            and only(lines, "password") == "0")


def sudoers_has_no_rule_without_a_password(out):
    """Whether the check's output shows no rule in /etc/sudoers or
    /etc/sudoers.d that takes no password (`NOPASSWD` or `!authenticate`)
    and sudo's rules parse: `rule <line>` for each such line found, then
    `visudo <rc>`."""
    lines = labelled(out)
    return "rule" not in lines and only(lines, "visudo") == "0"


def person_has_home(out):
    """Whether the check's output shows the person's account with a home of
    its own under /home and a login shell: `name:home:shell`, then the home's
    owner and mode."""
    lines = out.splitlines()
    if len(lines) < 2 or len(account := lines[0].split(":")) != 3:
        return False
    name, home, shell = account
    return home == f"/home/{name}" and shell in ("/bin/bash", "/bin/sh") \
        and lines[1].split()[:1] == [name]


def glibc_name(locale):
    """A locale's name as `locale -a` lists it: en_US.UTF-8 is en_US.utf8."""
    name, dot, charset = locale.partition(".")
    return name + dot + charset.lower().replace("-", "")


def person_has_the_locale(out):
    """Whether the check's output shows the person's login with the LANG that
    /etc/locale.conf sets, `locale` warning of nothing, and glibc holding that
    locale: `conf`, `lang`, a `warn` line for each warning, and a `has` line
    for each locale `locale -a` lists."""
    lines = labelled(out)
    conf = only(lines, "conf")
    return (bool(conf) and only(lines, "lang") == conf and "warn" not in lines
            and glibc_name(conf) in lines.get("has", []))


def nvidia_saves_video_memory(out):
    """Whether the check's output shows NVIDIA's module set to save all video
    memory across suspend into /var/tmp, on the root's disk: `modprobe -c`'s
    lines for the module, then the type of the file system under /var/tmp.
    modprobe gives the module every line's options, and the last value of
    each wins."""
    lines = out.splitlines()
    if not lines or lines[-1].strip() in ("", "tmpfs"):
        return False
    options = {}
    for line in lines[:-1]:
        if line.split()[:2] == ["options", "nvidia"]:
            options.update(word.split("=", 1) for word in line.split()[2:] if "=" in word)
    return all(options.get(key) == value
               for key, value in (option.split("=", 1) for option in rootfs.CFG["nvidia_options"]))


def compositor_restarted(out):
    """Whether the check's output shows the compositor's service restarted
    with one new compositor, which stayed: `sv restart`'s exit status, then
    the compositor's account's processes before, after, and a moment later."""
    lines = dict((line.split(" ", 1) + [""])[:2] for line in out.splitlines())
    if not {"restart", "before", "after", "later"} <= lines.keys():
        return False
    after = lines["after"].split()
    return lines["restart"] == "0" and len(after) == 1 \
        and after[0] not in lines["before"].split() and lines["later"].split() == after


# The desktop's services, and how many seconds each must have run. runit
# starts a service that exits again a second later, so one that cannot start
# shows as running for a moment, over and over.
DESKTOP_SERVICES = ("seatd", "crowbar-compositor", "crowbar-shell", "crowbar-launcher",
                    "crowbar-unlock", "crowbar-root-helper", "crowbar-lever", "crowbar-pipewire",
                    "crowbar-monitor-status")
# One digit: the guest's own pattern for it, in CHECKS, counts on that.
STAYED_UP = 3
# The shell's service starts `crowbar-shell-connect`, which waits for the
# compositor's sockets, for as long as 20 seconds each, and then becomes this
# program. Until it has, the service is up and the shell is not.
SHELL_PROGRAM = "/usr/local/bin/crowbaros-shell"
# Lever, as the image holds it and its service, desktop/lever-run, runs it.
LEVER_PROGRAM = "/usr/local/bin/crowbar-lever"
FOOT_PIPE_HELPER = "/usr/local/bin/crowbar-foot-pipe"
FOOT_CONFIG_PATH = "/etc/xdg/foot/foot.ini"
FOOT_PIPE_VISIBLE = f"pipe-visible=[{FOOT_PIPE_HELPER} visible] Control+Print"
FOOT_PIPE_SCROLLBACK = f"pipe-scrollback=[{FOOT_PIPE_HELPER} scrollback] Control+Shift+Print"
LEVER_SURFACE_SOCKET = "/run/crowbar-lever/surface"
LEVER_PERSON_SOCKET = f"/run/user/{image.PERSON_UID}/crowbar-lever/person"
LEVER_STATE = ".local/state/crowbaros/lever"
# Base's service report, which Lever reads for a thread's wait on a service
# (ADR 0052), and what Lever's log says once the shell told it of a
# notification.
SERVICES_REPORT = "/run/crowbar-monitor/services"
LEVER_HEARD_NOTIFICATION = "the shell told of a notification"
LEVER_CGROUP = "/sys/fs/cgroup/crowbar-lever"
# Starting idle memory limit for Lever, in MiB (issue #371 / #373).
LEVER_MEMORY_MIB = 50
# `{"version":1}` and `{"op":"status"}` as frames, in hexadecimal: 4-byte
# big-endian length prefix followed by UTF-8 JSON (lever/README.md).
VERSION_FRAME = "0000000d7b2276657273696f6e223a317d"
STATUS_FRAME = "0000000f7b226f70223a22737461747573227d"
PROBE_TIMEOUT = 3
# In the guest, `probe SOCKET ACCOUNT` connects as that account (or
# `ACCOUNT:GROUP`), states version 1, and if accepted asks `status`. Prints
# `ok <version_hex> <status_json>`, `refused` when closed with nothing sent,
# or `error: <reason>`.
LEVER_PROBE = (
    "probe() { chpst -u \"$2\" python3 -c '\n"
    "import socket, struct, sys\n"
    "s = socket.socket(socket.AF_UNIX)\n"
    f"s.settimeout({PROBE_TIMEOUT})\n"
    "def recv_exact(n):\n"
    "    buf = b\"\"\n"
    "    while len(buf) < n and (more := s.recv(n - len(buf))):\n"
    "        buf += more\n"
    "    return buf\n"
    "try:\n"
    "    s.connect(sys.argv[1])\n"
    "    vframe = bytes.fromhex(sys.argv[2])\n"
    "    s.sendall(vframe)\n"
    "    vreply = recv_exact(len(vframe))\n"
    "    if not vreply:\n"
    "        print(\"refused\")\n"
    "        sys.exit(0)\n"
    "    s.sendall(bytes.fromhex(sys.argv[3]))\n"
    "    hdr = recv_exact(4)\n"
    "    if len(hdr) < 4:\n"
    "        print(\"short\")\n"
    "        sys.exit(0)\n"
    "    (length,) = struct.unpack(\">I\", hdr)\n"
    "    body = recv_exact(length)\n"
    "    print(\"ok\", vreply.hex(), body.decode())\n"
    "except (ConnectionResetError, BrokenPipeError):\n"
    "    print(\"refused\")\n"
    "except OSError as error:\n"
    "    print(\"error:\", error.strerror or error)\n"
    f"' \"$1\" {VERSION_FRAME} {STATUS_FRAME} 2>&1; }}; "
)
# In the guest, the process Lever's service runs, or nothing.
LEVER_PID = ("pid() { sv status /var/service/crowbar-lever | "
             "sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'; }; ")
# In the guest, the person's account name and home.
PERSON_IN_GUEST = (f"u=$(getent passwd {image.PERSON_UID} | cut -d: -f1); "
                   f"h=$(getent passwd {image.PERSON_UID} | cut -d: -f6); ")


def wait_in_guest(condition, seconds=30):
    """In the guest: tries `condition`, a shell command list, five times a
    second until it holds or `seconds` have passed."""
    return (f"t=$(($(date +%s) + {seconds})); until {condition}; do "
            "[ \"$(date +%s)\" -ge \"$t\" ] && break; sleep 0.2; done; ")


def labelled(out):
    """A check's output by the word each line starts with: every `label rest`
    line, as `{label: [rest, ...]}`."""
    lines = {}
    for line in out.splitlines():
        label, _, rest = line.partition(" ")
        lines.setdefault(label, []).append(rest)
    return lines


def only(lines, label):
    """What the one line with this label says, or None when there is no such
    line or more than one."""
    return lines[label][0] if len(lines.get(label, [])) == 1 else None


def lever_status_ok(answer):
    """Whether `answer` from `LEVER_PROBE` shows version 1 echoed and a
    `status` reply with Lever's version, OpenCode configured, free hosted
    Models switched off, and no OpenCode started while idle."""
    if not answer or not answer.startswith(f"ok {VERSION_FRAME} "):
        return False
    try:
        status = json.loads(answer.split(" ", 2)[2])
    except ValueError:
        return False
    harnesses = status.get("harnesses")
    return (isinstance(status, dict)
            and status.get("reply") == "status"
            and isinstance(status.get("version"), str) and bool(status["version"])
            and status.get("harness_started") is False
            and status.get("free_hosted_models") is False
            and isinstance(harnesses, list) and len(harnesses) == 1
            and isinstance(harnesses[0], dict)
            and harnesses[0].get("id") == "opencode"
            and harnesses[0].get("name") == "OpenCode")


def lever_answers_surface(out):
    """Whether Lever answers version 1 and `status` to the shell's account on
    its surface socket, refuses root, the person, and another account with the
    shell's group, keeps others out of the directory, and owns the directory
    and socket with the shell's group alone."""
    lines = labelled(out)
    shell = (only(lines, "shell-account") or "").split()
    if len(shell) != 2:
        return False
    return lever_status_ok(only(lines, "shell")) and all(only(lines, label) == value for label, value in (
        ("root", "refused"), ("person", "refused"), ("group", "refused"),
        ("other", "error: Permission denied"),
        ("directory", f"{image.PERSON_UID} {shell[1]} 2750"), ("socket", f"{image.PERSON_UID} {shell[1]} 660")))


def lever_answers_person(out):
    """Whether Lever answers version 1 and `status` to the person's account on
    its person socket, refuses root by SO_PEERCRED, keeps the shell out of the
    directory, and keeps the directory and socket private to the person."""
    lines = labelled(out)
    return lever_status_ok(only(lines, "person")) and all(only(lines, label) == value for label, value in (
        ("root", "refused"), ("shell", "error: Permission denied"),
        ("directory", f"{image.PERSON_UID} 700"), ("socket", f"{image.PERSON_UID} 600")))


def lever_runs_as_the_person(out):
    """Whether Lever's service stays up running `crowbar-lever` as the person
    with their groups, in the launcher's app environment, starting in their
    home, with its state directory (`700`) and files (`600`) theirs alone."""
    lines = labelled(out)
    up = re.match(r"run: /var/service/crowbar-lever: \(pid \d+\) (\d+)s", only(lines, "service") or "")
    process, person = ((only(lines, label) or "").split() for label in ("process", "person"))
    home = only(lines, "home")
    env = dict(line.split("=", 1) for line in lines.get("env", []) if "=" in line)
    state = [line.split(" ", 2) for line in lines.get("state", [])]
    if not up or len(process) < 3 or not home or not state or any(len(entry) != 3 for entry in state):
        return False
    return int(up[1]) >= STAYED_UP \
        and process[:2] == person[:2] and process[0] == str(image.PERSON_UID) \
        and set(process[2:]) == set(person[2:]) \
        and only(lines, "program") == LEVER_PROGRAM and only(lines, "cwd") == home \
        and env.get("HOME") == home and env.get("XDG_RUNTIME_DIR") == f"/run/user/{image.PERSON_UID}" \
        and env.get("WAYLAND_DISPLAY") == "wayland-0" and env.get("CROWBAR_SESSION") == "crowbaros" \
        and env.get("DBUS_SESSION_BUS_ADDRESS") == f"unix:path=/run/user/{image.PERSON_UID}/bus" \
        and bool(env.get("PATH")) and bool(env.get("LANG")) \
        and state[0] == ["700", str(image.PERSON_UID), f"{home}/{LEVER_STATE}"] \
        and all(entry[:2] == ["600", str(image.PERSON_UID)] for entry in state[1:]) \
        and {"lever.log", "lever.sqlite"} <= {entry[2].rsplit("/", 1)[1] for entry in state[1:]}


def lever_restarted(out):
    """Whether runit starts Lever again after a kill, the new Lever answers the
    shell's account, and `lever.log` records the restart."""
    lines = labelled(out)
    before, after = only(lines, "before"), only(lines, "after")
    return bool(before) and bool(after) and before != after \
        and lever_status_ok(only(lines, "shell")) and only(lines, "logged") == "1"


def lever_is_small(out):
    """Whether the idle Lever holds less than `LEVER_MEMORY_MIB` MiB of RSS."""
    return out.strip().isdigit() and 0 < int(out) < LEVER_MEMORY_MIB * 1024


def lever_cgroup_ready(out):
    """Whether Lever runs in its delegated control group leaf and owns the
    control group root, interface files, leaf, and `threads/` directory with
    `cpu`, `memory`, and `pids` delegated (ADR 0050)."""
    lines = labelled(out)
    required_controllers = {"cpu", "memory", "pids"}
    root_ctrls = set((only(lines, "root-controllers") or "").split())
    threads_ctrls = set((only(lines, "threads-controllers") or "").split())
    owners = {}
    for entry in lines.get("owner", []):
        parts = entry.split(" ", 1)
        if len(parts) != 2:
            return False
        owners[parts[1]] = parts[0]
    expected_paths = {
        LEVER_CGROUP,
        f"{LEVER_CGROUP}/cgroup.procs",
        f"{LEVER_CGROUP}/cgroup.subtree_control",
        f"{LEVER_CGROUP}/cgroup.threads",
        f"{LEVER_CGROUP}/lever",
        f"{LEVER_CGROUP}/lever/cgroup.procs",
        f"{LEVER_CGROUP}/threads",
    }
    uid = str(image.PERSON_UID)
    return (only(lines, "proc-cgroup") == "0::/crowbar-lever/lever"
            and required_controllers <= root_ctrls
            and required_controllers <= threads_ctrls
            and set(owners) == expected_paths
            and all(owner == uid for owner in owners.values()))


def desktop_services_stay_up(out):
    """Whether the check's output shows each of the desktop's services
    running, and for at least STAYED_UP seconds, and the shell's service
    running the shell: `sv status` of the services, then `shell` and the
    program the shell's service runs."""
    up = {}
    for line in out.splitlines():
        if found := re.match(r"run: /var/service/([^:]+): \(pid \d+\) (\d+)s", line):
            up[found[1]] = int(found[2])
    return all(up.get(service, 0) >= STAYED_UP for service in DESKTOP_SERVICES) \
        and f"shell {SHELL_PROGRAM}" in out.splitlines()


# The person's session bus, which the launcher service starts and keeps
# running (ADR 0041), and the program it runs as.
BUS_SOCKET = f"/run/user/{image.PERSON_UID}/bus"
BUS_ADDRESS = f"unix:path={BUS_SOCKET}"
BUS_COMMAND = f"/usr/bin/dbus-daemon --session --nofork --nopidfile --address={BUS_ADDRESS}"
LAUNCHER_PROGRAM = "/usr/local/bin/crowbar-helpers"
LIST_NAMES = "--print-reply --dest=org.freedesktop.DBus / org.freedesktop.DBus.ListNames"
# Counts the lines of an answer to `ListNames` that name the bus itself.
COUNT_BUS_NAME = "grep -c '\"org.freedesktop.DBus\"'"
# In the guest: the bus's process, the launcher's, and `ask ACCOUNT`, which
# asks the bus for its names as that account and prints how many times the
# bus's own name is in the answer.
BUS_IN_GUEST = (
    f"bus() {{ pgrep -x -f '{BUS_COMMAND}'; }}; "
    "launcher() { sv status /var/service/crowbar-launcher | "
    "sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'; }; "
    f"ask() {{ chpst -u \"$1\" dbus-send --bus={BUS_ADDRESS} {LIST_NAMES} 2>&1 | {COUNT_BUS_NAME}; }}; "
)


def bus_report(prefix):
    """A shell command list that prints, each line labelled with `prefix`,
    the session bus's address and the runtime directory a shell has, and
    how many times the bus's own name is in its answer to `ListNames`."""
    return (f"echo \"{prefix}address $DBUS_SESSION_BUS_ADDRESS\"; "
            f"echo \"{prefix}runtime $XDG_RUNTIME_DIR\"; "
            f"echo \"{prefix}answer $(dbus-send --session {LIST_NAMES} 2>&1 | {COUNT_BUS_NAME})\"")


def session_bus_answers(out):
    """Whether the person's session bus answers the person at its socket in
    their runtime directory, which is theirs alone, runs as them, was started
    by the launcher, which logged it answering before it served, and has the
    apps' environment, so a service it starts on demand has it too."""
    lines = labelled(out)
    env = dict(line.split("=", 1) for line in lines.get("env", []) if "=" in line)
    uid = str(image.PERSON_UID)
    ready = only(lines, "ready") or ""
    return (only(lines, "answer") == "1"
            and ready.isdigit() and int(ready) >= 1
            and only(lines, "directory") == f"{uid} 700"
            and only(lines, "socket") == f"{uid} socket"
            and only(lines, "process") == " ".join([uid] * 4)
            and only(lines, "parent") == LAUNCHER_PROGRAM
            and env.get("DBUS_SESSION_BUS_ADDRESS") == BUS_ADDRESS
            and env.get("XDG_RUNTIME_DIR") == f"/run/user/{uid}"
            and env.get("WAYLAND_DISPLAY") == "wayland-0"
            and env.get("XDG_CURRENT_DESKTOP") == "CrowbarOS"
            and bool(env.get("LANG")) and bool(env.get("HOME")))


def session_bus_restarted(out):
    """Whether, after the bus is killed, the launcher, still the same
    process, starts a new one that answers the person, and logs it."""
    lines = labelled(out)
    before, after = only(lines, "before"), only(lines, "after")
    launcher = only(lines, "launcher-before")
    return bool(before) and bool(after) and before != after and len(after.split()) == 1 \
        and only(lines, "answer") == "1" and bool(launcher) \
        and only(lines, "launcher-after") == launcher and only(lines, "logged") == "1"


# The person's accessibility bus, which the launcher keeps beside the
# session bus (ADR 0046, ADR 0047): AT-SPI's bus launcher, which takes
# `org.a11y.Bus` on the session bus, and the bus it runs. In the guest:
# `a11y`, the launcher's bus launcher, and `reach ACCOUNT`, which asks the
# accessibility bus for its names as that account and prints how many times
# the bus's own name is in the answer.
A11Y_SOCKET = f"/run/user/{image.PERSON_UID}/at-spi/bus"
A11Y_LAUNCHER = "/usr/libexec/at-spi-bus-launcher --launch-immediately"
# What tells Qt and Chromium to offer a tree (base/helpers' accessibility_bus.rs).
A11Y_ENVIRONMENT = ("QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1", "ACCESSIBILITY_ENABLED=1")
A11Y_IN_GUEST = (
    f"a11y() {{ pgrep -x -f '{A11Y_LAUNCHER}'; }}; "
    f"reach() {{ chpst -u \"$1\" dbus-send --bus=unix:path={A11Y_SOCKET} {LIST_NAMES} 2>&1 | {COUNT_BUS_NAME}; }}; "
    f"a11y_enabled() {{ chpst -u \"$1\" gdbus call --address {BUS_ADDRESS} --dest org.a11y.Bus "
    f"--object-path /org/a11y/bus --method org.freedesktop.DBus.Properties.Get org.a11y.Status IsEnabled 2>&1; }}; "
)


def accessibility_bus_answers(out):
    """Whether the launcher, as the person, runs AT-SPI's bus launcher in
    the apps' environment, which tells Qt and Chromium to offer a tree;
    whether the session bus gives the person the accessibility bus's address
    in their runtime directory and reports `org.a11y.Status.IsEnabled` true
    so AccessKit apps wake; and whether that bus answers the person and
    refuses the shell's account and the compositor's. It answers root too:
    AT-SPI's own configuration lets root in, as root may go anywhere."""
    lines = labelled(out)
    env = set(lines.get("env", []))
    uid = str(image.PERSON_UID)
    address = only(lines, "address") or ""
    ready = only(lines, "ready") or ""
    return (address.startswith(f"('unix:path={A11Y_SOCKET}")
            and only(lines, "enabled") == "(<true>,)"
            and only(lines, "person") == "1"
            and only(lines, "root") == "1"
            and all(only(lines, label) == "0" for label in ("shell", "compositor"))
            and only(lines, "process") == " ".join([uid] * 4)
            and only(lines, "parent") == LAUNCHER_PROGRAM
            and ready.isdigit() and int(ready) >= 1
            and f"DBUS_SESSION_BUS_ADDRESS={BUS_ADDRESS}" in env
            and all(setting in env for setting in A11Y_ENVIRONMENT))


def accessibility_bus_restarted(out):
    """Whether, after the session bus was killed and started again, the
    launcher's accessibility bus answers the person again, reports
    `org.a11y.Status.IsEnabled` true, and the address the new session bus
    gives is its."""
    lines = labelled(out)
    return ((only(lines, "address") or "").startswith(f"('unix:path={A11Y_SOCKET}")
            and only(lines, "enabled") == "(<true>,)"
            and only(lines, "person") == "1" and bool(only(lines, "launcher")))


def logins_find_the_session_bus(out):
    """Whether a login shell as the person (`su -l`) has the bus's address
    and runtime directory and reaches the bus, and one as the shell's account
    is given neither, and does not reach it."""
    lines = labelled(out)
    return (only(lines, "login-address") == BUS_ADDRESS
            and only(lines, "login-runtime") == f"/run/user/{image.PERSON_UID}"
            and only(lines, "login-answer") == "1"
            and only(lines, "shell-address") == ""
            and only(lines, "shell-runtime") == ""
            and only(lines, "shell-answer") == "0")


def ssh_finds_the_session_bus(out):
    """Whether a command over SSH as the person has the bus's address and
    runtime directory and reaches the bus."""
    lines = labelled(out)
    return (only(lines, "address") == BUS_ADDRESS
            and only(lines, "runtime") == f"/run/user/{image.PERSON_UID}"
            and only(lines, "answer") == "1")


# The PATH the launcher gives an app, after the person's `~/.local/bin`, where
# `crowbar-install` links a vendor app's command (ADR 0040). A login at a
# console or over SSH gets the same.
SYSTEM_PATH = "/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin"


def person_path(home):
    """The PATH the person gets, in an app and at a login: their
    `~/.local/bin` first, then the system's."""
    return f"{home}/.local/bin:{SYSTEM_PATH}"


def a_console_login_and_an_app_share_one_path(out):
    """Whether a login shell as the person (`su -l`) and Lever, which the
    launcher started as an app, each have the person's PATH, with
    `~/.local/bin` in their home first."""
    lines = labelled(out)
    home = only(lines, "home") or ""
    return (home.startswith("/")
            and only(lines, "login") == person_path(home)
            and only(lines, "app") == person_path(home))


def ssh_has_the_persons_path(out):
    """Whether a command over SSH as the person, and a login shell it
    starts, each have the PATH the launcher gives an app, with
    `~/.local/bin` in their home first."""
    lines = labelled(out)
    home = only(lines, "home") or ""
    return (home.startswith("/")
            and only(lines, "command") == person_path(home)
            and only(lines, "login") == person_path(home))


def only_the_person_reaches_the_session_bus(out):
    """Whether the person's bus answers them, and refuses root, the shell's
    account, and the compositor's."""
    lines = labelled(out)
    return only(lines, "person") == "1" and all(
        only(lines, label) == "0" for label in ("root", "shell", "compositor"))


# The launcher service's socket, where the shell asks for the person's
# launcher entries and the icons they name (ADR 0040).
LAUNCH_SOCKET = "/run/crowbar-launch/socket"
# The check's own entry, and its icon, a red square, in the person's home.
CHECK_ENTRY = "crowbar-check.desktop"
CHECK_ENTRY_TEXT = ("[Desktop Entry]\nType=Application\nName=Crowbar Check\n"
                    "Exec=/usr/bin/true\nIcon=crowbar-check\n")
CHECK_ICON = ('<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">'
              '<rect width="16" height="16" fill="#ff0000"/></svg>')
# The icon square's side, as the launcher service draws each icon.
ICON_EDGE = 48
# As an account: asks the launcher service for its entries and prints `entry` with
# how many are the check's and its path, `icon` with the check's icon's side,
# its length, and its centre pixel in hexadecimal, or `refused` and why. The
# service refuses another account at once, before it reads the request, so
# the refusal is read first: a request sent to a socket already closed would
# reset it, and the refusal with it.
ENTRIES_ASK = """
import base64, json, socket, sys
s = socket.socket(socket.AF_UNIX)
try:
    s.connect(sys.argv[1])
    s.settimeout(1)
    try:
        data = s.recv(65536)
    except socket.timeout:
        data = b""
    s.settimeout(10)
    if not data:
        s.sendall(b'{"op":"launcher_entries"}\\n')
    while more := s.recv(65536):
        data += more
except OSError as error:
    print("error", error)
    sys.exit()
reply = json.loads(data)
if not reply.get("ok"):
    print("refused", reply.get("error"))
    sys.exit()
mine = [e["path"] for e in reply["entries"] if e["id"] == sys.argv[2]]
print("entry", len(mine), *mine)
icon = reply["icons"].get(sys.argv[3])
rgba = base64.b64decode(icon["rgba"]) if icon else b""
at = (icon["width"] * (icon["height"] // 2) + icon["width"] // 2) * 4 if icon else 0
print("icon", icon["width"] if icon else 0, len(rgba), rgba[at:at + 4].hex())
"""
# In the guest, as root: `entries ACCOUNT` asks the launcher service as that account.
ENTRIES_IN_GUEST = (f"entries() {{ chpst -u \"$1\" python3 -c {shlex.quote(ENTRIES_ASK)} "
                    f"{LAUNCH_SOCKET} {CHECK_ENTRY} crowbar-check 2>&1; }}; ")


def person_entries_listed(out):
    """Whether the launcher service gives the shell's account an entry the person
    wrote in their home, by its full path there, with the icon it names drawn
    from the person's icon folder; no longer lists the entry once it is
    removed; refuses root, whose user ID is not the shell's; and is not
    reached by the person, whom the socket's permissions keep out."""
    lines = labelled(out)
    shell = (only(lines, "shell-entry") or "").split()
    return (len(shell) == 2 and shell[0] == "1" and shell[1].startswith("/home/")
            and shell[1].endswith(f"/.local/share/applications/{CHECK_ENTRY}")
            and only(lines, "shell-icon") == f"{ICON_EDGE} {ICON_EDGE * ICON_EDGE * 4} ff0000ff"
            and only(lines, "root") == "refused Only the shell may make a request"
            and only(lines, "person") == "error [Errno 13] Permission denied"
            and only(lines, "gone-entry") == "0")


# The portal (ADR 0041), on the person's session bus: the portal's own
# Settings, which our backend serves, and its file chooser, which GTK's does.
PORTAL = "--dest=org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop"
PORTAL_BACKEND = "/usr/local/bin/crowbar-portal"
# The colour scheme the portal reports for each saved appearance: 1 is dark
# and 2 is light, as the portal's Settings defines them.
DARK, LIGHT = "1", "2"
# In the guest, as the person: `scheme` asks the portal for the colour
# scheme, the way an app does, and prints the number it answers; `save
# THEME` saves an appearance the way Studio Settings does, written aside and
# renamed into place; `introspect NAME` prints the interfaces NAME serves at
# the portal's path; and `proc PROGRAM` the user ID of that program's process
# and the session bus it was given, without the bus's own ID, which the bus
# adds for what it starts. The bus starts each service in a process
# that then leaves it to init, so its parent says nothing.
PORTAL_IN_GUEST = (
    "scheme() { dbus-send --session --print-reply=literal --reply-timeout=30000 "
    f"{PORTAL} org.freedesktop.portal.Settings.ReadOne "
    "string:org.freedesktop.appearance string:color-scheme 2>&1 | awk '{print $NF}'; }; "
    "d=$HOME/.config/crowbaros; f=$d/appearance.json; "
    "save() { mkdir -p \"$d\" && (umask 077; printf '{\"schema_version\":1,\"theme\":\"%s\",'"
    "'\"wallpaper\":\"signal-feather\",\"studio\":false,\"reduced_motion\":true}' \"$1\" > \"$d/.portal-check\") "
    "&& mv \"$d/.portal-check\" \"$f\"; }; "
    "introspect() { dbus-send --session --print-reply=literal --reply-timeout=30000 --dest=\"$1\" "
    "/org/freedesktop/portal/desktop org.freedesktop.DBus.Introspectable.Introspect 2>&1 | "
    "grep -o 'interface name=\"[^\"]*\"' | cut -d'\"' -f2 | tr '\\n' ' '; }; "
    "proc() { p=$(pgrep -u \"$(id -u)\" -x -f \"$1\" | head -n 1); [ -n \"$p\" ] && "
    "echo \"$(awk '/^Uid:/ {print $2}' \"/proc/$p/status\") "
    "$(tr '\\0' '\\n' < \"/proc/$p/environ\" | sed -n 's/^DBUS_SESSION_BUS_ADDRESS=\\([^,]*\\).*/\\1/p')\"; }; "
)


def changes(schemes):
    """The colour schemes apps are told of as the scheme goes through
    `schemes`: one for each that differs from the one before it."""
    return [b for a, b in zip(schemes, schemes[1:]) if a != b]


def portal_follows_the_appearance(out):
    """Whether the portal answers the person with the colour scheme of what
    they saved, dark and then light, comes back to what was saved before,
    tells apps of each change once, and serves no settings but ours, so
    GTK's backend, which would report GNOME's, is not asked; and whether our
    backend runs as the person, given their session bus, as their bus starts
    it in the apps' environment."""
    lines = labelled(out)
    initial, dark, light, restored = (only(lines, label) for label in ("initial", "dark", "light", "restored"))
    had = only(lines, "had")
    signals = (only(lines, "signals") or "").split()
    namespaces = (only(lines, "namespaces") or "").split()
    backend = (only(lines, "backend") or "").split()
    return (initial in (DARK, LIGHT) and dark == DARK and light == LIGHT
            and restored == initial and (had == "1" or initial == DARK)
            and signals == changes([initial, dark, light, restored])
            and namespaces == ["org.freedesktop.appearance"]
            and backend == [str(image.PERSON_UID), BUS_ADDRESS]
            and only(lines, "desktop") == "CrowbarOS")


# The portals the portal offers only with a backend that CrowbarOS gives
# none: the portals file names one for settings, file pickers, and choosing
# an app to open a link or a file with (ADR 0041).
PORTALS_WITH_NO_BACKEND = tuple(f"org.freedesktop.portal.{name}" for name in (
    "Print", "Notification", "Inhibit", "Account", "Email", "DynamicLauncher"))


def portal_offers_a_file_chooser(out):
    """Whether the portal offers apps its file chooser, its settings, and a
    way to open a link or a file, and none of the portals CrowbarOS gives no
    backend, and GTK's backend, which opens the picker, answers on the
    person's bus as the person."""
    lines = labelled(out)
    portal = (only(lines, "portal") or "").split()
    gtk = (only(lines, "gtk") or "").split()
    return ("org.freedesktop.portal.FileChooser" in portal and "org.freedesktop.portal.Settings" in portal
            and "org.freedesktop.portal.OpenURI" in portal
            and not any(name in portal for name in PORTALS_WITH_NO_BACKEND)
            and "org.freedesktop.impl.portal.FileChooser" in gtk
            and (only(lines, "gtk-process") or "").split() == [str(image.PERSON_UID), BUS_ADDRESS])
# The person's keyring (ADR 0041), which the unlock helper unlocks. Each
# check runs a step of the guest script.
KEYRING_CHECK_PATH = rootfs.HERE / "checks/keyring_check.sh"
KEYRING_CHECK = (
    f"PERSON_UID={image.PERSON_UID}\n"
    f"LAB_PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n"
    + KEYRING_CHECK_PATH.read_text()
)
# What the guest script stores and reads back, and the daemon the unlock
# helper leaves running, with the password on its input and not here.
KEYRING_SECRET = "stored-by-the-boot-check"
KEYRING_DAEMON = "/usr/bin/gnome-keyring-daemon --replace --unlock --components=secrets"
UNLOCKED = '{"ok":true}'


def keyring_step(step):
    """The guest command that runs one step of the keyring's checks."""
    return KEYRING_CHECK + f"\nstep_{step}\n"


def keyring_locked_before_unlock(out):
    """Whether, before any unlock, the person has no keyring, an app reads
    no secret, and the unlock helper has unlocked nothing."""
    lines = labelled(out)
    lookup = only(lines, "lookup")
    return lookup is not None and lookup != "0" and only(lines, "secret") == "" \
        and only(lines, "keyrings") == "0" and only(lines, "unlocks") == "0"


def keyring_made_by_unlock(out):
    """Whether the password sent as the shell sends it unlocked the desktop
    and made the person's keyring, theirs alone, where a secret stored through
    libsecret reads back, with the daemon the helper started running as the
    person, given no password in its arguments."""
    lines = labelled(out)
    return (only(lines, "password") == "0" and only(lines, "reply") == UNLOCKED
            and only(lines, "keyring") == "KEYRING unlocked" and only(lines, "locked") == "false"
            and only(lines, "store") == "0" and only(lines, "lookup") == KEYRING_SECRET
            and only(lines, "file") == f"{image.LAB_ACCOUNT['name']} 600"
            and only(lines, "daemon-uid") == str(image.PERSON_UID)
            and (only(lines, "daemon") or "").strip() == KEYRING_DAEMON)


def keyring_unlocked_again(out):
    """Whether the daemon the bus starts in place of a killed one is locked,
    and the unlock helper unlocks it, so the secret reads back with no
    prompt."""
    lines = labelled(out)
    return (only(lines, "restarted-locked") == "true" and only(lines, "restarted") == "yes"
            and only(lines, "reply") == UNLOCKED and only(lines, "keyring") == "KEYRING unlocked"
            and only(lines, "locked") == "false" and only(lines, "lookup") == KEYRING_SECRET
            and only(lines, "prompts") == "0")


def password_in_no_arguments_or_log(out):
    """Whether the check's password, 24 characters, is in no process's
    arguments and no file under /var/log, of which some were read, after every
    step that handed it on, `passwd` among them."""
    lines = labelled(out)
    return (only(lines, "length") == "24" and only(lines, "arguments") == "0"
            and only(lines, "logs") == "0" and only(lines, "files") == "1")


def keyring_stays_locked_when_passwords_differ(out):
    """Whether a login password that is not the keyring's unlocks the desktop,
    and the helper logs that the keyring stayed locked."""
    lines = labelled(out)
    return (only(lines, "reply") == UNLOCKED
            and (only(lines, "keyring") or "").startswith("KEYRING stayed locked: its password is not the login's")
            and only(lines, "locked") == "true")


def passwd_rekeys_the_keyring(out):
    """Whether `passwd` as the person gave the keyring their new password, so
    the helper unlocks it with that one and the secret reads back, and
    whether locking the desktop then leaves the keyring unlocked."""
    lines = labelled(out)
    return (only(lines, "passwd") == "0" and only(lines, "restarted-locked") == "true"
            and only(lines, "reply") == UNLOCKED and only(lines, "keyring") == "KEYRING unlocked"
            and only(lines, "lookup") == KEYRING_SECRET and only(lines, "lock") == "0"
            and only(lines, "locked-after-lock") == "false")
# Lever's sensitive environment variables in the person's keyring (ADR 0062, #631).
LEVER_SENSITIVE_ENV_CHECK_PATH = rootfs.HERE / "checks/lever_sensitive_env_check.sh"
LEVER_SENSITIVE_ENV_CHECK = (
    f"PERSON_UID={image.PERSON_UID}\n"
    f"LAB_PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n"
    + LEVER_SENSITIVE_ENV_CHECK_PATH.read_text()
)


def lever_sensitive_env_works_with_keyring(out):
    """Whether Lever keeps a sensitive env value in the keyring (never in
    lever.json, lever.sqlite, its log, or a reply), reports locked when the
    keyring locks, recovers by itself at unlock, passes the value to a harness
    started after a Lever restart, and removes it when the instance is removed."""
    lines = labelled(out)
    return (only(lines, "set-reply") == "ok"
            and only(lines, "daemon-locked") == "true"
            and only(lines, "locked-state") == "locked"
            and only(lines, "locked-send-code") == "locked"
            and only(lines, "recovered-state") == "ready"
            and only(lines, "recovered-set") == "yes"
            and only(lines, "send-reply") == "sent"
            and only(lines, "env-match") == "yes"
            and only(lines, "file-has-name") == "1"
            and only(lines, "leaked") == "0"
            and only(lines, "remove-reply") == "ok"
            and only(lines, "keyring-after-remove") == "gone"
            and only(lines, "prompts") == "0")


# The person's notification service (ADR 0041), which their session bus
# starts on first use, and where it reaches the shell.
NOTIFY_PROGRAM = "/usr/local/bin/crowbar-notify"
NOTIFY_DIRECTORY = "/run/crowbar-notify"
SHELL_LOG = "/var/log/crowbar-shell.log"
# In the guest: `send SUMMARY` sends a notification as the person, as an app
# on their bus would, and prints its ID; `info` asks the service its name.
NOTIFY_IN_GUEST = (
    f"send() {{ chpst -u \"$u\" env DBUS_SESSION_BUS_ADDRESS={BUS_ADDRESS} "
    "notify-send -p -a crowbar-check \"$1\" 'the body'; }; "
    f"info() {{ chpst -u \"$u\" dbus-send --bus={BUS_ADDRESS} --print-reply "
    "--dest=org.freedesktop.Notifications /org/freedesktop/Notifications "
    "org.freedesktop.Notifications.GetServerInformation 2>&1; }; "
)


def notification_reaches_the_shell(out):
    """Whether the notification service answers as CrowbarOS's, runs as the
    person, was started by their session bus, and passed a notification sent with
    `notify-send` to the shell through a socket in a directory that is the
    shell's and the person's group's alone, and the shell, locked, dropped
    it and logged that without its words, and told Lever, for a thread's
    wait, which never logged its words either."""
    lines = labelled(out)
    uid = str(image.PERSON_UID)
    shell = (only(lines, "shell-account") or "").split()
    group = only(lines, "person-group")
    sent = only(lines, "sent") or ""
    return (only(lines, "names") == "2"
            and only(lines, "process") == " ".join([uid] * 4)
            and (only(lines, "activated") or "").isdigit() and int(only(lines, "activated")) >= 1
            and len(shell) == 1 and bool(group)
            and only(lines, "directory") == f"{shell[0]} {group} 2750"
            and only(lines, "socket") == f"{shell[0]} {group} 660 socket"
            and sent.isdigit() and int(sent) > 0
            and only(lines, "dropped") == "1"
            and only(lines, "connected") not in (None, "0")
            and only(lines, "words") == "0"
            and only(lines, "lever-heard") not in (None, "0")
            and only(lines, "lever-words") == "0")


def lever_reads_the_service_report(out):
    """Whether Lever is given Base's service report, for a thread's wait on a
    service, and the person, as whom Lever runs, can read it, with Lever's
    own service in it."""
    lines = labelled(out)
    return (only(lines, "arg") == f"--services-report {SERVICES_REPORT}"
            and only(lines, "lever-line") == "1"
            and only(lines, "directory") == "0 755")


def notification_service_follows_the_bus(out):
    """Whether, after the bus was started again, the service the last bus
    started stopped, one service runs, and a notification sent on the new
    bus reached the shell."""
    lines = labelled(out)
    before, after = only(lines, "dropped-before") or "", only(lines, "dropped-after") or ""
    stopped = only(lines, "stopped") or ""
    return (before.isdigit() and after.isdigit() and int(after) > int(before)
            and only(lines, "services") == "1"
            and stopped.isdigit() and int(stopped) >= 1)


# Retired Pi Durable Harness, Node.js, and `crowbar-agent` service artifacts
# that Base's image must no longer carry (ADR 0036). `/usr/local/bin/crowbar-agent`
# is back as Lever's Rust client.
RETIRED_AGENT_PATHS = (
    "/usr/local/lib/crowbar-agent",
    "/usr/share/licenses/crowbar-agent",
    "/usr/bin/node",
    "/usr/local/bin/node",
    "/etc/sv/crowbar-agent",
    "/var/service/crowbar-agent",
    "/run/crowbar-agent",
)
RETIRED_AGENT_COMMANDS = ("node", "npm", "npx")


def no_harness_or_node(out):
    """Whether the check's output shows the image holds no retired Harness,
    no Node.js, and no `crowbar-agent` service."""
    return out.strip() == "clean"


def pipewire_audio_ready(out):
    """Whether PipeWire, WirePlumber, and pipewire-pulse are up as the person
    and `wpctl status` reports a working audio graph."""
    lines = out.splitlines()
    return ("pulse-socket yes" in lines
            and "PipeWire" in out
            and "Audio" in out
            and "WirePlumber" in out)


def bluetooth_reachable(out):
    """Whether `bluetoothd` is supervised by runit and answers `org.bluez`
    over the system D-Bus (even with no physical Bluetooth adapter)."""
    lines = out.splitlines()
    return (any(line.startswith("run: /var/service/bluetoothd:") for line in lines)
            and "dbus-exit 0" in lines
            and "array [" in out)


def mpv_defaults_ready(out):
    """Whether `mpv --version` runs cleanly, its linked libraries resolve, and
    `video/mp4` + `audio/mpeg` default to `mpv.desktop`."""
    lines = labelled(out)
    return (only(lines, "video") == "mpv.desktop"
            and only(lines, "audio") == "mpv.desktop"
            and bool(only(lines, "mpv")) and only(lines, "mpv").startswith("mpv ")
            and only(lines, "conf") == "yes"
            and "=> /" in out and "not found" not in out)


def opencode_and_tools_installed(out):
    """Whether OpenCode (at the pinned version), ripgrep, and git are on PATH."""
    lines = labelled(out)
    return (only(lines, "opencode-path") == "/usr/local/bin/opencode"
            and rootfs.CFG["opencode_version"] in (only(lines, "opencode-version") or "")
            and bool(only(lines, "rg-path"))
            and bool(only(lines, "git-path")))


def foot_pipe_bindings_ready(out):
    """Whether Base's foot configuration carries both terminal-text pipe chords,
    installs the executable helper they call, and passes `foot --check-config`."""
    lines = labelled(out)
    cfg_lines = {line.strip() for line in lines.get("cfg", [])}
    return (only(lines, "helper-exec") == "yes"
            and only(lines, "check-config-rc") == "0"
            and FOOT_PIPE_VISIBLE in cfg_lines
            and FOOT_PIPE_SCROLLBACK in cfg_lines)


def opencode_stub_turn_ok(out):
    """Whether the OpenCode + stub Model boot check saw:
    - no OpenCode running while Lever is idle before and after,
    - a message refused before a Model is available,
    - `crowbar-agent models` listing both stub Models,
    - a message answered on the default stub Model,
    - switching the thread's Model, and the thread, in Ask first, asking
      before its shell command runs, with the exact command,
    - the request answered once from another `crowbar-agent`, and the command
      then run as the person,
    - the person's OpenCode config file untouched by Lever."""
    lines = labelled(out)
    person = only(lines, "person") or ""
    return (bool(person)
            and only(lines, "idle-before") == "none"
            and only(lines, "refused-rc") == "1"
            and "No Model is available" in (only(lines, "refused-err") or "")
            and only(lines, "models-rc") == "0"
            and "stub/stub-1" in " ".join(lines.get("models-out", []))
            and "stub/stub-2" in " ".join(lines.get("models-out", []))
            and only(lines, "hello-rc") == "0"
            and "Hello from stub-1!" in " ".join(lines.get("hello-out", []))
            and only(lines, "set-model-rc") == "0"
            and only(lines, "request-asked") == "[request] Run: id -un && id -u"
            and only(lines, "answer-rc") == "0"
            and only(lines, "cmd-rc") == "0"
            and "Command ran on stub-2 as:" in " ".join(lines.get("cmd-out", []))
            and person in " ".join(lines.get("cmd-out", []))
            and str(image.PERSON_UID) in " ".join(lines.get("cmd-out", []))
            and only(lines, "thread-cgroup") == "yes"
            and only(lines, "config-unchanged") == "yes"
            and only(lines, "idle-after") == "none")


def crowbar_install_works(out):
    """Whether the crowbar-install check saw, as the person: the shipped Codex
    recipe owned by root; a stand-in tool installed from the person's own
    recipe, with no password asked, its origin and SHA-256 shown, the check
    passed, and no signature said to be checked; the tool linked into
    `~/.local/bin` from its folder under `~/.local/share/crowbaros/apps`, and
    run; `--list` showing the version the tool reports; `--remove` taking the
    link and the folder and leaving the tool's own data; and a name with no
    recipe answered with Void carrying it."""
    lines = labelled(out)
    install = [line.strip() for line in lines.get("install-out", [])]
    home = only(lines, "home") or ""
    shown = next((i for i, line in enumerate(install) if line.startswith("SHA-256: ")), None)
    fetched = next((i for i, line in enumerate(install) if line.startswith("Downloading ")), None)
    return (only(lines, "uid") == str(image.PERSON_UID)
            and only(lines, "shipped") == "root 644"
            and only(lines, "install-rc") == "0"
            and any(line.startswith("Using your recipe ") for line in install)
            and any(line.startswith("Origin:  http://127.0.0.1:") for line in install)
            and any(re.fullmatch(r"SHA-256: [0-9a-f]{64} \(GitHub's digest of the file\)", line)
                    for line in install)
            and shown is not None and fetched is not None and shown < fetched
            and "The download matches its SHA-256." in install
            and any(line.startswith("No signature was checked") for line in install)
            and not any("password" in line.lower() for line in install)
            and only(lines, "run") == "crowbar-check-tool 1.0.0"
            and bool(home)
            and only(lines, "link") == f"{home}/.local/share/crowbaros/apps/crowbar-check-tool/tool"
            and only(lines, "list") == "crowbar-check-tool  crowbar-check-tool 1.0.0"
            and only(lines, "remove-rc") == "0"
            and "left" not in lines
            and only(lines, "data") == "kept"
            and (only(lines, "void") or "").startswith("Void's repositories carry ripgrep")
            and only(lines, "done") == "")


def crowbar_install_refuses_root(out):
    """Whether crowbar-install, run as root, refused, and said why."""
    lines = labelled(out)
    return only(lines, "rc") == "1" and "never as root" in " ".join(lines.get("crowbar-install:", []))


def crowbar_describes_its_actions(out):
    """Whether `crowbar` is installed at `/usr/local/bin/crowbar` and
    `crowbar describe` prints a valid schema-1 catalog containing the
    appearance, apps, input, power, snapshot listing, software, window and
    workspace, and service actions with their types and mutation/root flags."""
    first, sep, body = out.partition("\n")
    if first.strip() != "path /usr/local/bin/crowbar" or not sep:
        return False
    try:
        catalog = json.loads(body)
    except ValueError:
        return False
    if not isinstance(catalog, dict) or catalog.get("schema_version") != 1:
        return False
    actions = catalog.get("actions")
    if not isinstance(actions, list):
        return False
    by_name = {
        (a.get("thing"), a.get("act")): a
        for a in actions
        if isinstance(a, dict)
    }
    expected = [
        (("appearance", "get"), False, False),
        (("appearance", "set"), True, False),
        (("apps", "list"), False, False),
        (("apps", "start"), True, False),
        (("input", "get"), False, False),
        (("input", "set"), True, False),
        (("power", "get"), False, False),
        (("power", "set"), True, False),
        (("power", "restart"), True, True),
        (("power", "off"), True, True),
        (("power", "sleep"), True, True),
        (("snapshots", "list"), False, True),
        (("snapshots", "create"), True, True),
        (("snapshots", "restore"), True, True),
        (("software", "search"), False, False),
        (("software", "show"), False, False),
        (("software", "install"), True, True),
        (("software", "remove"), True, True),
        (("software", "update"), True, True),
        (("windows", "list"), False, False),
        (("workspaces", "show"), True, False),
        (("windows", "move"), True, False),
        (("windows", "focus"), True, False),
        (("windows", "close"), True, False),
        (("services", "list"), False, False),
        (("services", "show"), False, False),
        (("services", "start"), True, True),
        (("services", "stop"), True, True),
        (("services", "restart"), True, True),
        (("vendor-apps", "list"), False, False),
        (("vendor-apps", "show"), False, False),
        (("vendor-apps", "save"), True, False),
        (("vendor-apps", "install"), True, False),
        (("vendor-apps", "remove"), True, False),
        (("vendor-apps", "update"), True, False),
    ]
    for key, mutates, needs_root in expected:
        entry = by_name.get(key)
        if not entry:
            return False
        if (
            entry.get("mutates") is not mutates
            or entry.get("needs_root") is not needs_root
            or not isinstance(entry.get("input_schema"), dict)
            or not isinstance(entry.get("output_schema"), dict)
        ):
            return False
    return True


LAUNCHER_PERSON_SOCKET = f"/run/user/{image.PERSON_UID}/crowbar-launcher/socket"
LAUNCHER_PERSON_PROBE = """
import json, socket, sys
s = socket.socket(socket.AF_UNIX)
try:
    s.connect(sys.argv[1])
    s.settimeout(1)
    try:
        data = s.recv(4096)
    except socket.timeout:
        data = b""
    s.settimeout(3)
    if not data:
        s.sendall(b'{"op":"launch","desktop":"/usr/share/applications/foot.desktop"}\\n')
    while b"\\n" not in data and (more := s.recv(4096)):
        data += more
except OSError as error:
    print("error", error.strerror or error)
    sys.exit(0)
reply = json.loads(data)
print("ok" if reply.get("ok") else "refused", reply.get("error", ""))
"""
LAUNCHER_PERSON_IN_GUEST = (
    f"lp_probe() {{ chpst -u \"$1\" python3 -c {shlex.quote(LAUNCHER_PERSON_PROBE)} "
    f"{LAUNCHER_PERSON_SOCKET} 2>&1; }}; "
)
APPS_START_ENTRY = "crowbar-apps-check.desktop"
APPS_START_ENTRY_TEXT = (
    "[Desktop Entry]\n"
    "Type=Application\n"
    "Name=Crowbar Apps Check\n"
    "Comment=Temporary boot check app\n"
    "Exec=/bin/sh /tmp/crowbar-apps-check.sh %f\n"
    "MimeType=text/plain;\n"
)
APPS_START_URI_ENTRY = "crowbar-apps-uri-check.desktop"
APPS_START_URI_ENTRY_TEXT = (
    "[Desktop Entry]\n"
    "Type=Application\n"
    "Name=Crowbar Apps URI Check\n"
    "Comment=Temporary boot check URI app\n"
    "Exec=/bin/sh /tmp/crowbar-apps-uri-check.sh %u\n"
    "MimeType=x-scheme-handler/https;\n"
)
APPS_START_HELPER = (
    "#!/bin/sh\n"
    "out=/tmp/crowbar-apps-check.out\n"
    "{\n"
    "  echo \"app-uid $(id -u)\"\n"
    "  echo \"app-cgroup $(cat /proc/self/cgroup)\"\n"
    "  echo \"app-thread ${CROWBAR_THREAD_ID:-unset}\"\n"
    "  echo \"app-wayland ${WAYLAND_DISPLAY:-unset}\"\n"
    "  echo \"app-arg1 ${1:-unset}\"\n"
    "} > \"$out.tmp\" && mv \"$out.tmp\" \"$out\"\n"
)
APPS_START_URI_HELPER = (
    "#!/bin/sh\n"
    "out=/tmp/crowbar-apps-uri-check.out\n"
    "printf 'uri-arg1 %s\\n' \"${1:-unset}\" > \"$out.tmp\" && mv \"$out.tmp\" \"$out\"\n"
)


def crowbar_apps_start_works(out):
    """Whether Base's launcher person socket has private 0700/0600 permissions
    and refuses root and `crowbar-shell`, `crowbar apps list` includes both
    system and personal entries, `crowbar apps start` called by the person from
    inside a Lever thread control group starts the app as the person outside
    that control group with `WAYLAND_DISPLAY=wayland-0`, no
    `CROWBAR_THREAD_ID`, and its file argument delivered, a `%u` entry receives
    an HTTPS link unchanged, a `%f` entry refuses an HTTPS link with exit 2,
    and an unknown ID is refused with exit 2."""
    lines = labelled(out)
    uid = str(image.PERSON_UID)
    if (
        only(lines, "dir") != f"{uid} 700"
        or only(lines, "socket") != f"{uid} 600"
        or only(lines, "root-probe") != "refused Only the person's account may make a request"
        or only(lines, "shell-probe") != "error Permission denied"
    ):
        return False
    if only(lines, "list-rc") != "0" or only(lines, "start-rc") != "0" or only(lines, "uri-rc") != "0":
        return False
    try:
        listed = json.loads(only(lines, "list-json") or "")
        started = json.loads(only(lines, "start-json") or "")
    except ValueError:
        return False
    apps = listed.get("apps") if isinstance(listed, dict) else None
    if not isinstance(apps, list):
        return False
    by_id = {a.get("id"): a for a in apps if isinstance(a, dict)}
    personal = by_id.get(APPS_START_ENTRY)
    if (
        "foot.desktop" not in by_id
        or not personal
        or personal.get("name") != "Crowbar Apps Check"
        or personal.get("mime_types") != ["text/plain"]
    ):
        return False
    if started != {"id": APPS_START_ENTRY, "name": "Crowbar Apps Check", "started": True,
                   "for": "person"}:
        return False
    caller_cg = only(lines, "caller-cgroup") or ""
    app_cg = only(lines, "app-cgroup") or ""
    return (
        "/crowbar-lever/threads/t-appscheck000" in caller_cg
        and bool(app_cg)
        and "/crowbar-lever/threads/" not in app_cg
        and only(lines, "app-uid") == uid
        and only(lines, "app-thread") == "unset"
        and only(lines, "app-wayland") == "wayland-0"
        and only(lines, "app-arg1") == "/tmp/crowbar-apps-check-file"
        and only(lines, "uri-arg1") == "https://example.org/crowbar-check"
        and only(lines, "link-on-file-rc") == "2"
        and only(lines, "unknown-rc") == "2"
    )


ROOT_HELPER_SOCKET = "/run/crowbar-root-helper/socket"
ROOT_HELPER_PROBE = (
    "rh_probe() { chpst -u \"$2\" python3 -c '\n"
    "import socket, struct, sys\n"
    "s = socket.socket(socket.AF_UNIX)\n"
    f"s.settimeout({PROBE_TIMEOUT})\n"
    "def recv_exact(n):\n"
    "    buf = b\"\"\n"
    "    while len(buf) < n and (more := s.recv(n - len(buf))):\n"
    "        buf += more\n"
    "    return buf\n"
    "def send_frame(data):\n"
    "    s.sendall(struct.pack(\">I\", len(data)) + data)\n"
    "try:\n"
    "    s.connect(sys.argv[1])\n"
    "    vframe = bytes.fromhex(sys.argv[2])\n"
    "    s.sendall(vframe)\n"
    "    vreply = recv_exact(len(vframe))\n"
    "    if not vreply:\n"
    "        print(\"refused\")\n"
    "        sys.exit(0)\n"
    "    send_frame(sys.argv[3].encode())\n"
    "    hdr = recv_exact(4)\n"
    "    if len(hdr) < 4:\n"
    "        print(\"short\")\n"
    "        sys.exit(0)\n"
    "    (length,) = struct.unpack(\">I\", hdr)\n"
    "    body = recv_exact(length)\n"
    "    print(\"ok\", vreply.hex(), body.decode())\n"
    "except (ConnectionResetError, BrokenPipeError):\n"
    "    print(\"refused\")\n"
    "except OSError as error:\n"
    "    print(\"error:\", error.strerror or error)\n"
    f"' \"$1\" {VERSION_FRAME} \"$3\" 2>&1; }}; "
)
ROOT_HELPER_MUTATING_REQ = json.dumps(
    {
        "op": "act",
        "act": {
            "kind": "action",
            "thing": "windows",
            "act": "close",
            "args": {"window": "0x1"},
        },
    },
    separators=(",", ":"),
)
# Stopping a service Base keeps up, sent to the root helper itself: refused
# with the reason before any ask (#587).
ROOT_HELPER_KEPT_UP_REQ = json.dumps(
    {
        "op": "act",
        "act": {
            "kind": "action",
            "thing": "services",
            "act": "stop",
            "args": {"name": "crowbar-lever"},
        },
    },
    separators=(",", ":"),
)
# What `crowbar services list` must show running and kept up on every boot.
SERVICES_KEPT_UP = ("crowbar-compositor", "crowbar-root-helper", "crowbar-lever", "crowbar-monitor-status")


def services_are_listed(out):
    """Whether, as the person, `crowbar services list --json` exits 0 with a
    fresh report that shows the desktop's services running and kept up;
    `crowbar services stop crowbar-lever --json` is refused `permission-denied`
    (exit 5) with the reason; the root helper, asked directly, refuses the same
    stop before any ask; and Lever still runs."""
    lines = labelled(out)
    if only(lines, "list-rc") != "0":
        return False
    try:
        listed = json.loads(only(lines, "list-json") or "")
    except ValueError:
        return False
    if not isinstance(listed, dict) or not isinstance(listed.get("services"), list):
        return False
    age = listed.get("report_age_secs")
    if not isinstance(age, int) or not 0 <= age <= 20:
        return False
    by_name = {s.get("name"): s for s in listed["services"] if isinstance(s, dict)}
    for name in SERVICES_KEPT_UP:
        service = by_name.get(name)
        if not service or service.get("state") != "run" or not service.get("kept_up"):
            return False
    if only(lines, "kept-rc") != "5":
        return False
    try:
        refused = json.loads(only(lines, "kept-json") or "")
    except ValueError:
        return False
    error = refused.get("error") if isinstance(refused, dict) else None
    if not isinstance(error, dict) or error.get("kind") != "permission-denied" \
            or "Base keeps 'crowbar-lever' up" not in str(error.get("message")):
        return False
    helper = only(lines, "helper-kept")
    if not helper or not helper.startswith(f"ok {VERSION_FRAME} "):
        return False
    try:
        reply = json.loads(helper.split(" ", 2)[2])
    except ValueError:
        return False
    if reply.get("reply") != "error" or reply.get("code") != "permission-denied" \
            or "Base keeps 'crowbar-lever' up" not in str(reply.get("message")):
        return False
    return only(lines, "lever") == "run"


def root_helper_answers(out):
    """Whether Base's root helper runs as root under runit, owns its socket
    directory (`0750`) and socket (`0660`) for root and the person's group,
    answers the person's account with version-1 status attributed to `person`,
    refuses root, `crowbar-shell` (both by directory mode and via SO_PEERCRED
    with the person's group), and another account via SO_PEERCRED, refuses a
    request for an action it never carries out with `permission-denied`,
    and lists system snapshots through `crowbar snapshots list --json` with
    exit 0. The checks above hold that no sudo rule takes no password."""
    lines = labelled(out)
    person_gid = only(lines, "person-gid")
    if not person_gid or not person_gid.isdigit():
        return False
    if only(lines, "process-uid") != "0":
        return False
    if only(lines, "directory") != f"0 {person_gid} 750":
        return False
    if only(lines, "socket") != f"0 {person_gid} 660":
        return False
    if not all(
        only(lines, label) == expected
        for label, expected in (
            ("root", "refused"),
            ("shell", "error: Permission denied"),
            ("shell-group", "refused"),
            ("other-group", "refused"),
        )
    ):
        return False
    person_status = only(lines, "person")
    if not person_status or not person_status.startswith(f"ok {VERSION_FRAME} "):
        return False
    try:
        status_json = json.loads(person_status.split(" ", 2)[2])
    except ValueError:
        return False
    if status_json != {"reply": "status", "version": 1, "caller": {"kind": "person"}}:
        return False
    mutating = only(lines, "mutating")
    if not mutating or not mutating.startswith(f"ok {VERSION_FRAME} "):
        return False
    try:
        mutating_json = json.loads(mutating.split(" ", 2)[2])
    except ValueError:
        return False
    if (
        not isinstance(mutating_json, dict)
        or mutating_json.get("reply") != "error"
        or mutating_json.get("code") != "permission-denied"
        or not isinstance(mutating_json.get("message"), str)
        or not mutating_json["message"]
    ):
        return False
    if only(lines, "list-rc") != "0":
        return False
    try:
        listed = json.loads(only(lines, "list-json") or "")
    except ValueError:
        return False
    if (
        not isinstance(listed, dict)
        or not isinstance(listed.get("snapshots"), list)
        or not (listed.get("pending") is None or isinstance(listed.get("pending"), str))
    ):
        return False
    return True


CROWBAR_INSTALL_CHECK = (rootfs.HERE / "checks/crowbar_install_check.sh").read_text()


# Not the lab account's password: the SSH check types it first, and looks
# for it in every log after.
ROOT_HELPER_WRONG_PASSWORD = "wrong-for-the-boot-check"
ROOT_HELPER_PASSWORD_CHECK = (
    f"PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n"
    f"WRONG={ROOT_HELPER_WRONG_PASSWORD}\n"
    + (rootfs.HERE / "checks/root_helper_password_check.sh").read_text()
)


def ssh_act_takes_the_persons_password(out):
    """Whether the person, logged in over SSH (its login user ID theirs),
    was told an act as root needs a terminal when it had none (`unavailable`,
    exit 4), and at a terminal was shown the exact act, a system snapshot
    with the check's own label, and asked for their password, told a wrong
    one was wrong with nothing echoed, and saw the act run on the right one:
    the snapshot is listed."""
    lines = labelled(out)
    uid = str(image.PERSON_UID)
    prompt = lines.get("prompt", [])
    label = only(lines, "label") or ""
    return (only(lines, "loginuid") == uid and only(lines, "uid") == uid
            and label.startswith("ssh-check-")
            and only(lines, "no-terminal-rc") == "4"
            and only(lines, "asked") == "1"
            and "This act as root takes your password:" in prompt
            and "action: snapshots create" in prompt and f"label: {label}" in prompt
            and f"Password for {image.LAB_ACCOUNT['name']}:" in prompt
            and only(lines, "wrong-told") == "1" and only(lines, "echoed") == "0"
            and only(lines, "rc") == "0" and only(lines, "listed") == "0")


def the_root_helper_logged_the_password_word_and_no_password(out):
    """Whether the root helper's log says the person's snapshot over SSH with
    no terminal was cancelled at the password and the one at a terminal ran
    on the password after one wrong one (`outcome` lines, the last two), and
    no log in `/var/log` holds the wrong password typed (`leaked 0`)."""
    lines = labelled(out)
    return (lines.get("outcome", []) == ["cancelled:caller_disconnected_at_password", "ok:password:wrong=1"]
            and only(lines, "leaked") == "0")


def person_runs_an_appimage(out):
    """Whether the AppImage check saw, as the person: `fusermount` owned by
    root and setuid, `/dev/fuse` open to every account, and a small AppImage
    made with the lab's runtime that ran with no error. Its AppRun ran as
    the person, from that AppImage, with the squashfs mounted through FUSE
    and a file read from it, and the mount was gone after."""
    lines = labelled(out)
    run = labelled("\n".join(lines.get("run", [])))
    uid = str(image.PERSON_UID)
    file = only(lines, "file")
    return (only(lines, "uid") == uid and only(lines, "fusermount") == "root 4755"
            and only(lines, "device") == "666" and only(lines, "mksquashfs-rc") == "0"
            and only(lines, "rc") == "0" and only(run, "apprun") == f"uid {uid}"
            and file is not None and only(run, "appimage") == file
            and (only(run, "mounted") or "").startswith("fuse")
            and only(run, "payload") == "read through FUSE"
            and (only(run, "appdir") or "").startswith("/tmp/.mount_")
            and only(lines, "left") == "0")


APPIMAGE_CHECK = (rootfs.HERE / "checks/appimage_check.sh").read_text()


OPENCODE_STUB_CHECK_PATH = rootfs.HERE / "checks/opencode_stub_check.sh"
OPENCODE_STUB_CHECK = (
    f"PERSON_UID={image.PERSON_UID}\n"
    f"VERSION_FRAME={VERSION_FRAME}\n"
    f"STATUS_FRAME={STATUS_FRAME}\n"
    f"PROBE_TIMEOUT={PROBE_TIMEOUT}\n"
    + OPENCODE_STUB_CHECK_PATH.read_text()
)


# What a booted base must show, as (name, guest command, test on its output).
CHECKS = [
    ("Void Linux", "cat /etc/os-release",
     lambda out: 'ID="void"' in out or "ID=void" in out),
    ("kernel matches the boot menu", "uname -r; grep -o 'kernel [^)]*' /boot/grub/crowbar-system.cfg",
     lambda out: out.split()[0] in out.split("kernel", 1)[1]),
    ("root is the labelled Btrfs", "findmnt -no SOURCE,FSTYPE,OPTIONS /",
     lambda out: "btrfs" in out and "rw" in out),
    ("booted with UEFI", "test -d /sys/firmware/efi && echo efi", lambda out: "efi" in out),
    ("hostname", "hostname", lambda out: out.strip() == rootfs.CFG["hostname"]),
    ("runit is PID 1", "cat /proc/1/comm", lambda out: out.strip() == "runit"),
    ("services are up", "sv status /var/service/*",
     lambda out: all(f"run: /var/service/{s}:" in out
                     for s in ("sshd", "dhcpcd", "agetty-ttyS0", "dbus", "iwd",
                               "bluetoothd", "crowbar-pipewire", "crowbar-ctrl-alt-del"))),
    # The disk's size, the root partition's start and size, in 512-byte
    # sectors, then the size of the root's Btrfs, in bytes.
    ("the root fills a disk larger than the image",
     "p=$(basename \"$(readlink -f \"$(findmnt -no SOURCE / | sed 's/\\[.*//')\")\"); "
     "d=$(basename \"$(readlink -f /sys/class/block/$p/..)\"); "
     "cat /sys/class/block/$d/size /sys/class/block/$p/start /sys/class/block/$p/size; "
     "btrfs filesystem show --raw / | awk '/devid/ {print $4}'",
     lambda out: root_fills_disk(out)),
    ("the image loads both vendors' microcode early",
     "lsinitrd /boot/initramfs-$(uname -r).img 2>/dev/null | grep -o 'kernel/x86/microcode/[A-Za-z]*.bin' | sort -u",
     lambda out: set(rootfs.MICROCODE) <= set(out.split())),
    ("the person may join Wi-Fi with iwctl",
     f"su -s /bin/sh -c 'id -nG; iwctl device list' \"$(getent passwd {image.PERSON_UID} | cut -d: -f1)\"",
     lambda out: "netdev" in out.splitlines()[0].split() if out else False),
    # sshd -T names each setting in lowercase or, in newer releases, as written.
    ("SSH takes keys and no passwords", "sshd -T | grep -iE '^(passwordauthentication|kbdinteractiveauthentication|pubkeyauthentication) '",
     lambda out: {"passwordauthentication no", "kbdinteractiveauthentication no",
                  "pubkeyauthentication yes"} <= set(out.lower().splitlines())),
    # Its name, home, and shell, then who owns the home and its mode.
    ("the person's account has a home and a login shell",
     f"getent passwd {image.PERSON_UID} | cut -d: -f1,6,7; "
     f"stat -c '%U %a' \"$(getent passwd {image.PERSON_UID} | cut -d: -f6)\"",
     lambda out: person_has_home(out)),
    # Logged in as the person, not as root: the build's key reaches their account too.
    ("the person's account takes the build's key over SSH", "id -u",
     lambda out: out.strip() == str(image.PERSON_UID), "person"),
    # A service's message and a kernel message, each with a mark of its own,
    # reach the system's log on the root.
    ("the system's log keeps services' and the kernel's messages",
     "m=crowbar-check-$$; logger -t crowbar-check \"$m-service\"; echo \"$m-kernel\" > /dev/kmsg; "
     "for i in $(seq 50); do "
     "grep -rqs \"$m-service\" /var/log/socklog && grep -qs \"$m-kernel\" /var/log/socklog/kernel/current && break; "
     "sleep 0.2; done; "
     "grep -rhs \"$m-\" /var/log/socklog | sed 's/.*crowbar-check-[0-9]*-//' | sort -u",
     lambda out: {"service", "kernel"} <= set(out.split())),
    # As the person: sudo takes their password for everything, power too, so
    # no program of theirs restarts, powers off, or sleeps the machine without
    # the root helper's ask (ADR 0054). `sudo -n -l` only asks whether a
    # command would run with no password; it runs nothing.
    ("the person's sudo takes their password, for power too",
     "echo \"groups $(id -nG)\"; echo \"reboot $(command -v reboot)\"; "
     "echo \"poweroff $(command -v poweroff)\"; sudo -k; "
     + "".join(f"sudo -n -l {c} >/dev/null 2>&1; echo \"no-password {c} $?\"; " for c in POWER_COMMANDS)
     + "sudo -n true >/dev/null 2>&1; echo \"no-password true $?\"; "
     f"printf '%s\\n' {shlex.quote(image.LAB_ACCOUNT['password'])} | sudo -S -k -p '' true >/dev/null 2>&1; "
     "echo \"password $?\"; sudo -k",
     lambda out: person_sudo_takes_a_password(out), "person"),
    ("Base keeps no sudo rule that takes no password",
     "grep -rhsE '^[[:space:]]*[^#[:space:]].*(NOPASSWD|!authenticate)' /etc/sudoers /etc/sudoers.d "
     "| sed 's/^/rule /'; visudo -cq; echo \"visudo $?\"",
     lambda out: sudoers_has_no_rule_without_a_password(out)),
    # A login as the person reads LANG from /etc/locale.conf, the file the
    # launcher reads it from for every app; `locale` warns on stderr of a
    # locale glibc lacks.
    ("the person's login has the locale Base sets",
     PERSON_IN_GUEST
     + "echo \"conf $(sed -n 's/^LANG=//p' /etc/locale.conf | tr -d '\"')\"; "
     "su - \"$u\" -c 'echo \"lang $LANG\"; locale 2>&1 >/dev/null | sed \"s/^/warn /\"; "
     "locale -a | sed \"s/^/has /\"'",
     lambda out: person_has_the_locale(out)),
    # The compositor's account runs nothing but the compositor. Restarting
    # its service leaves one compositor, a new one, which stays up; the
    # desktop check finds it locked.
    ("the compositor's service restarts",
     "c=crowbar-compositor; b=$(pgrep -u $c | xargs); sv restart $c >/dev/null; echo \"restart $?\"; "
     "for i in $(seq 50); do a=$(pgrep -u $c | xargs); [ -n \"$a\" ] && [ \"$a\" != \"$b\" ] && break; "
     "sleep 0.2; done; sleep 2; echo \"before $b\"; echo \"after $a\"; echo \"later $(pgrep -u $c | xargs)\"",
     lambda out: compositor_restarted(out)),
    # After the restart above, which the shell must come back from. Waits
    # until every service has run for STAYED_UP seconds and the shell's
    # service runs the shell, for at most 30.
    ("the desktop's services stay up",
     "for i in $(seq 150); do "
     f"o=$(sv status {' '.join('/var/service/' + s for s in DESKTOP_SERVICES)}); "
     # The program of the process that line of `sv status` names, so the
     # time it has run and what it runs are one process's.
     "p=$(echo \"$o\" | sed -n 's|^run: /var/service/crowbar-shell: (pid \\([0-9]*\\)).*|\\1|p'); "
     "e=$(readlink \"/proc/$p/exe\" 2>/dev/null); "
     "echo \"$o\" | grep -Evq '^run: [^ ]+ \\(pid [0-9]+\\) "
     f"([{STAYED_UP}-9]|[0-9]{{2,}})s' || [ \"$e\" != {SHELL_PROGRAM} ] || break; "
     "sleep 0.2; done; echo \"$o\"; echo \"shell $e\"",
     lambda out: desktop_services_stay_up(out)),
    # The unlock helper and the compositor are two programs that speak one
    # framing (ADR 0035), and the tests of each play the other: here they
    # meet. This is the suspend hook's command, and the desktop is locked
    # from boot, so it changes nothing.
    ("the compositor answers the unlock helper's lock",
     "/usr/local/bin/crowbar-unlock lock; echo \"exit $?\"",
     lambda out: out.strip() == "exit 0"),
    # Lever (ADR 0036) starts at boot, before anyone unlocks. Waits for its
    # answer to the shell's account on the surface socket, for at most 30s.
    # Each peer connects as itself so root cannot mask mode errors, and
    # crowbar-compositor:crowbar-shell enters the directory by group to test
    # SO_PEERCRED refusal.
    ("Lever answers the shell's account on its surface socket, and no other",
     LEVER_PROBE + PERSON_IN_GUEST
     + wait_in_guest(f"s=$(probe {LEVER_SURFACE_SOCKET} crowbar-shell); "
                     f"case \"$s\" in 'ok {VERSION_FRAME} '*) true;; *) false;; esac")
     + f"echo \"shell $s\"; echo \"root $(probe {LEVER_SURFACE_SOCKET} root)\"; "
     f"echo \"person $(probe {LEVER_SURFACE_SOCKET} \"$u\")\"; "
     f"echo \"group $(probe {LEVER_SURFACE_SOCKET} crowbar-compositor:crowbar-shell)\"; "
     f"echo \"other $(probe {LEVER_SURFACE_SOCKET} crowbar-compositor)\"; "
     f"stat -c 'directory %u %g %a' {LEVER_SURFACE_SOCKET.rsplit('/', 1)[0]}; "
     f"stat -c 'socket %u %g %a' {LEVER_SURFACE_SOCKET}; "
     "echo \"shell-account $(id -u crowbar-shell) $(id -g crowbar-shell)\"",
     lambda out: lever_answers_surface(out)),
    ("Lever answers the person's account on its person socket, and no other",
     LEVER_PROBE + PERSON_IN_GUEST
     + f"echo \"person $(probe {LEVER_PERSON_SOCKET} \"$u\")\"; "
     f"echo \"root $(probe {LEVER_PERSON_SOCKET} root)\"; "
     f"echo \"shell $(probe {LEVER_PERSON_SOCKET} crowbar-shell)\"; "
     f"stat -c 'directory %u %a' {LEVER_PERSON_SOCKET.rsplit('/', 1)[0]}; "
     f"stat -c 'socket %u %a' {LEVER_PERSON_SOCKET}",
     lambda out: lever_answers_person(out)),
    ("foot's configuration carries both terminal-text pipe chords and its helper is installed",
     PERSON_IN_GUEST
     + f"test -x {FOOT_PIPE_HELPER} && echo 'helper-exec yes' || echo 'helper-exec no'; "
     f"sed 's/^/cfg /' {FOOT_CONFIG_PATH}; "
     f"chpst -u \"$u\" env HOME=\"$h\" LANG=en_US.UTF-8 foot --check-config -c {FOOT_CONFIG_PATH} >/dev/null 2>&1; "
     "echo \"check-config-rc $?\"",
     lambda out: foot_pipe_bindings_ready(out)),
    # Waits until the service has run for STAYED_UP seconds, for at most 30s.
    ("Lever runs as the person, in an app's environment, with its state theirs alone",
     LEVER_PID + PERSON_IN_GUEST
     + wait_in_guest("o=$(sv status /var/service/crowbar-lever); echo \"$o\" | "
                     f"grep -Eq '^run: [^ ]+ \\(pid [0-9]+\\) ([{STAYED_UP}-9]|[0-9]{{2,}})s'")
     + "p=$(pid); echo \"service $o\"; "
     "awk '/^Uid:/{u=$2} /^Gid:/{g=$2} /^Groups:/{$1=\"\"; gr=$0} END{print \"process\", u, g, gr}' \"/proc/$p/status\"; "
     "echo \"person $(id -u \"$u\") $(id -g \"$u\") $(id -G \"$u\")\"; "
     "echo \"program $(readlink \"/proc/$p/exe\")\"; "
     "echo \"cwd $(readlink \"/proc/$p/cwd\")\"; "
     "echo \"home $h\"; "
     "tr '\\0' '\\n' < \"/proc/$p/environ\" | sed 's/^/env /'; "
     f"stat -c 'state %a %u %n' \"$h/{LEVER_STATE}\" \"$h/{LEVER_STATE}\"/*",
     lambda out: lever_runs_as_the_person(out)),
    ("Lever is given Base's service report, and the person can read it",
     LEVER_PID + PERSON_IN_GUEST
     + "p=$(pid); "
     "tr '\\0' '\\n' < \"/proc/$p/cmdline\" | grep -A1 -x -- --services-report | paste -sd ' ' | sed 's/^/arg /'; "
     + wait_in_guest(f"[ -s {SERVICES_REPORT} ]")
     + f"echo \"lever-line $(chpst -u \"$u\" grep -c '^run: /var/service/crowbar-lever:' {SERVICES_REPORT})\"; "
     f"stat -c 'directory %u %a' $(dirname {SERVICES_REPORT})",
     lambda out: lever_reads_the_service_report(out)),
    ("Lever's control group exists, delegates controllers, and is the person's",
     LEVER_PID
     + "p=$(pid); "
     "echo \"proc-cgroup $(cat \"/proc/$p/cgroup\")\"; "
     f"echo \"root-controllers $(cat {LEVER_CGROUP}/cgroup.controllers)\"; "
     f"echo \"threads-controllers $(cat {LEVER_CGROUP}/threads/cgroup.controllers)\"; "
     f"stat -c 'owner %u %n' {LEVER_CGROUP} {LEVER_CGROUP}/cgroup.procs "
     f"{LEVER_CGROUP}/cgroup.subtree_control {LEVER_CGROUP}/cgroup.threads "
     f"{LEVER_CGROUP}/lever {LEVER_CGROUP}/lever/cgroup.procs {LEVER_CGROUP}/threads",
     lambda out: lever_cgroup_ready(out)),
    ("Lever's service starts it again after a kill, and its log records the restart",
     LEVER_PROBE + LEVER_PID + PERSON_IN_GUEST
     + "b=$(pid); kill -KILL \"$b\"; s=; "
     + wait_in_guest(f"a=$(pid); [ -n \"$a\" ] && [ \"$a\" != \"$b\" ] "
                     f"&& s=$(probe {LEVER_SURFACE_SOCKET} crowbar-shell) "
                     f"&& case \"$s\" in 'ok {VERSION_FRAME} '*) true;; *) false;; esac")
     + "echo \"before $b\"; echo \"after $a\"; echo \"shell $s\"; "
     "echo \"logged $(grep -c \"restart: the Lever before this one, process $b, ended without stopping\" "
     f"\"$h/{LEVER_STATE}/lever.log\")\"",
     lambda out: lever_restarted(out)),
    ("the idle Lever holds less than 50 MiB of memory",
     LEVER_PID + "awk '/^VmRSS:/ {print $2}' \"/proc/$(pid)/status\"",
     lambda out: lever_is_small(out)),
    ("crowbar-agent reaches Lever as the person",
     PERSON_IN_GUEST
     + "out=$(su -s /bin/sh \"$u\" -c '/usr/local/bin/crowbar-agent --list 2>&1'); rc=$?; "
     "echo \"exit $rc\"; printf '%s\\n' \"$out\"",
     lambda out: out.startswith("exit 0\n") and "No threads yet." in out),
    ("PipeWire and WirePlumber serve a working audio graph for the person",
     PERSON_IN_GUEST
     + wait_in_guest(f"[ -S /run/user/{image.PERSON_UID}/pipewire-0 ] && [ -S /run/user/{image.PERSON_UID}/pulse/native ] "
                     f"&& su -s /bin/sh \"$u\" -c 'XDG_RUNTIME_DIR=/run/user/{image.PERSON_UID} wpctl status' 2>/dev/null "
                     "| grep -q WirePlumber")
     + f"[ -S /run/user/{image.PERSON_UID}/pulse/native ] && echo 'pulse-socket yes' || echo 'pulse-socket no'; "
     f"su -s /bin/sh \"$u\" -c 'XDG_RUNTIME_DIR=/run/user/{image.PERSON_UID} wpctl status'",
     lambda out: pipewire_audio_ready(out)),
    ("bluetoothd is supervised and reachable over system D-Bus",
     wait_in_guest("dbus-send --system --print-reply --dest=org.bluez / "
                   "org.freedesktop.DBus.ObjectManager.GetManagedObjects >/dev/null 2>&1")
     + "sv status /var/service/bluetoothd; "
     "out=$(dbus-send --system --print-reply --dest=org.bluez / "
     "org.freedesktop.DBus.ObjectManager.GetManagedObjects 2>&1); rc=$?; "
     "echo \"dbus-exit $rc\"; printf '%s\\n' \"$out\"",
     lambda out: bluetooth_reachable(out)),
    ("mpv runs cleanly as the person and handles video and audio MIME defaults",
     PERSON_IN_GUEST
     + "echo \"video $(su -s /bin/sh \"$u\" -c 'xdg-mime query default video/mp4')\"; "
     "echo \"audio $(su -s /bin/sh \"$u\" -c 'xdg-mime query default audio/mpeg')\"; "
     "echo \"mpv $(su -s /bin/sh \"$u\" -c 'mpv --version | head -n 1')\"; "
     "test -f /etc/mpv/mpv.conf && echo 'conf yes' || echo 'conf no'; "
     "ldd /usr/bin/mpv",
     lambda out: mpv_defaults_ready(out)),
    ("OpenCode, ripgrep, and git are on PATH",
     "echo \"opencode-path $(command -v opencode)\"; "
     "echo \"opencode-version $(opencode --version)\"; "
     "echo \"rg-path $(command -v rg)\"; "
     "echo \"git-path $(command -v git)\"",
     lambda out: opencode_and_tools_installed(out)),
    # crowbar-install (ADR 0040), as the person over SSH, against a stand-in
    # release on the guest's loopback address: nothing comes from a vendor.
    ("crowbar-install installs, lists, and removes a tool as the person, from a stand-in release",
     CROWBAR_INSTALL_CHECK,
     lambda out: crowbar_install_works(out), "person"),
    ("crowbar-install refuses to run as root",
     "/usr/local/bin/crowbar-install --list 2>&1; echo \"rc $?\"",
     lambda out: crowbar_install_refuses_root(out)),
    # The crowbar command (ADR 0049): on PATH as the person, and describes its actions.
    ("crowbar is on PATH and describes its actions",
     "echo \"path $(command -v crowbar)\"; crowbar describe",
     lambda out: crowbar_describes_its_actions(out), "person"),
    # `crowbar apps list` and `crowbar apps start` (ADR 0049, ADR 0050):
    # starts an app through Base's launcher service person socket so an app
    # started from inside a Lever thread control group runs as the person's
    # app outside that control group, with its file argument delivered. The
    # call carries no CROWBAR_THREAD_ID: a thread's own call goes to Fulcrum
    # on the thread's Wayland socket, which the compositor check covers.
    ("crowbar apps list and start run an app through the launcher outside a thread's control group",
     PERSON_IN_GUEST + LAUNCHER_PERSON_IN_GUEST
     + wait_in_guest(f"[ -S {LAUNCHER_PERSON_SOCKET} ]")
     + f"stat -c 'dir %u %a' {LAUNCHER_PERSON_SOCKET.rsplit('/', 1)[0]}; "
     f"stat -c 'socket %u %a' {LAUNCHER_PERSON_SOCKET}; "
     "echo \"root-probe $(lp_probe root)\"; "
     "echo \"shell-probe $(lp_probe crowbar-shell)\"; "
     "a=\"$h/.local/share/applications\"; "
     "rm -f /tmp/crowbar-apps-check.sh /tmp/crowbar-apps-check.out /tmp/crowbar-apps-check.out.tmp "
     "/tmp/crowbar-apps-uri-check.sh /tmp/crowbar-apps-uri-check.out /tmp/crowbar-apps-uri-check.out.tmp; "
     f"printf %s {shlex.quote(APPS_START_HELPER)} > /tmp/crowbar-apps-check.sh; "
     f"printf %s {shlex.quote(APPS_START_URI_HELPER)} > /tmp/crowbar-apps-uri-check.sh; "
     "chmod 0755 /tmp/crowbar-apps-check.sh /tmp/crowbar-apps-uri-check.sh; "
     "chpst -u \"$u\" sh -c 'mkdir -p \"$1\" && printf %s \"$2\" > \"$1/$3\" && printf %s \"$4\" > \"$1/$5\"' "
     f"_ \"$a\" {shlex.quote(APPS_START_ENTRY_TEXT)} {APPS_START_ENTRY} "
     f"{shlex.quote(APPS_START_URI_ENTRY_TEXT)} {APPS_START_URI_ENTRY}; "
     "list_out=$(chpst -u \"$u\" env HOME=\"$h\" XDG_RUNTIME_DIR=\"/run/user/"
     f"{image.PERSON_UID}\" /usr/local/bin/crowbar apps list --json 2>&1); "
     "echo \"list-rc $?\"; "
     "echo \"list-json $(printf '%s' \"$list_out\" | tr '\\n' ' ')\"; "
     f"cg={LEVER_CGROUP}/threads/t-appscheck000; "
     "chpst -u \"$u\" mkdir -p \"$cg\"; "
     "start_out=$(sh -c "
     "'printf \"%s\\n\" \"$$\" > \"$1/cgroup.procs\" && "
     "exec chpst -u \"$2\" env HOME=\"$3\" XDG_RUNTIME_DIR=\"/run/user/"
     f"{image.PERSON_UID}\" sh -c "
     "\"echo caller-cgroup \\$(cat /proc/self/cgroup) >&3; "
     f"exec /usr/local/bin/crowbar apps start {APPS_START_ENTRY} /tmp/crowbar-apps-check-file --json\"' "
     "_ \"$cg\" \"$u\" \"$h\" 3>&1 2>&1); rc=$?; "
     "printf '%s\\n' \"$start_out\" | grep '^caller-cgroup '; "
     "echo \"start-rc $rc\"; "
     "echo \"start-json $(printf '%s\\n' \"$start_out\" | grep -v '^caller-cgroup ' | tr '\\n' ' ')\"; "
     + wait_in_guest("[ -f /tmp/crowbar-apps-check.out ]", 10)
     + "cat /tmp/crowbar-apps-check.out 2>/dev/null || true; "
     "chpst -u \"$u\" env HOME=\"$h\" XDG_RUNTIME_DIR=\"/run/user/"
     f"{image.PERSON_UID}\" /usr/local/bin/crowbar apps start {APPS_START_URI_ENTRY} "
     "https://example.org/crowbar-check --json >/dev/null 2>&1; "
     "echo \"uri-rc $?\"; "
     + wait_in_guest("[ -f /tmp/crowbar-apps-uri-check.out ]", 10)
     + "cat /tmp/crowbar-apps-uri-check.out 2>/dev/null || true; "
     "chpst -u \"$u\" env HOME=\"$h\" XDG_RUNTIME_DIR=\"/run/user/"
     f"{image.PERSON_UID}\" /usr/local/bin/crowbar apps start {APPS_START_ENTRY} "
     "https://example.org/crowbar-check --json >/dev/null 2>&1; "
     "echo \"link-on-file-rc $?\"; "
     "chpst -u \"$u\" env HOME=\"$h\" XDG_RUNTIME_DIR=\"/run/user/"
     f"{image.PERSON_UID}\" /usr/local/bin/crowbar apps start no-such-app.desktop --json >/dev/null 2>&1; "
     "echo \"unknown-rc $?\"; "
     f"chpst -u \"$u\" rm -f \"$a/{APPS_START_ENTRY}\" \"$a/{APPS_START_URI_ENTRY}\"; "
     "rm -f /tmp/crowbar-apps-check.sh /tmp/crowbar-apps-check.out /tmp/crowbar-apps-check.out.tmp "
     "/tmp/crowbar-apps-uri-check.sh /tmp/crowbar-apps-uri-check.out /tmp/crowbar-apps-uri-check.out.tmp; "
     "rmdir \"$cg\" 2>/dev/null || true",
     lambda out: crowbar_apps_start_works(out)),
    # The root helper (ADR 0054): runs as root, serves only the person's UID,
    # refuses crowbar-shell, root, and other accounts, refuses a system change
    # it does not carry out, and lists system snapshots through
    # `crowbar snapshots list --json`.
    ("the root helper runs as root, answers only the person, lists snapshots with no sudo rule, and refuses a system change it does not carry out",
     ROOT_HELPER_PROBE + PERSON_IN_GUEST
     + f"g=$(getent passwd {image.PERSON_UID} | cut -d: -f4); "
     "gn=$(getent group \"$g\" | cut -d: -f1); "
     + wait_in_guest(f"s=$(rh_probe {ROOT_HELPER_SOCKET} \"$u\" '{{\"op\":\"status\"}}'); "
                     f"case \"$s\" in 'ok {VERSION_FRAME} '*) true;; *) false;; esac")
     + "p=$(sv status /var/service/crowbar-root-helper | sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'); "
     "echo \"person-gid $g\"; "
     "echo \"process-uid $(awk '/^Uid:/ {print $2}' \"/proc/$p/status\")\"; "
     f"stat -c 'directory %u %g %a' {ROOT_HELPER_SOCKET.rsplit('/', 1)[0]}; "
     f"stat -c 'socket %u %g %a' {ROOT_HELPER_SOCKET}; "
     "echo \"person $s\"; "
     f"echo \"root $(rh_probe {ROOT_HELPER_SOCKET} root '{{\"op\":\"status\"}}')\"; "
     f"echo \"shell $(rh_probe {ROOT_HELPER_SOCKET} crowbar-shell '{{\"op\":\"status\"}}')\"; "
     f"echo \"shell-group $(rh_probe {ROOT_HELPER_SOCKET} \"crowbar-shell:$gn\" '{{\"op\":\"status\"}}')\"; "
     f"echo \"other-group $(rh_probe {ROOT_HELPER_SOCKET} \"crowbar-compositor:$gn\" '{{\"op\":\"status\"}}')\"; "
     f"echo \"mutating $(rh_probe {ROOT_HELPER_SOCKET} \"$u\" {shlex.quote(ROOT_HELPER_MUTATING_REQ)})\"; "
     "out=$(chpst -u \"$u\" /usr/local/bin/crowbar snapshots list --json 2>&1); rc=$?; "
     "echo \"list-rc $rc\"; "
     "echo \"list-json $(printf '%s' \"$out\" | tr '\\n' ' ')\"",
     lambda out: root_helper_answers(out)),
    # Base's services as actions (#587): the person lists them with no root,
    # and a stop of a service Base keeps up is refused by `crowbar` and by
    # the root helper itself, before any ask, so nothing is stopped.
    ("crowbar services list reads Base's services as the person, and a service Base keeps up is refused before any ask",
     ROOT_HELPER_PROBE + PERSON_IN_GUEST
     + wait_in_guest("chpst -u \"$u\" /usr/local/bin/crowbar services list --json >/dev/null 2>&1")
     + "out=$(chpst -u \"$u\" /usr/local/bin/crowbar services list --json 2>&1); rc=$?; "
     "echo \"list-rc $rc\"; "
     "echo \"list-json $(printf '%s' \"$out\" | tr '\\n' ' ')\"; "
     "out=$(chpst -u \"$u\" /usr/local/bin/crowbar services stop crowbar-lever --json 2>&1); rc=$?; "
     "echo \"kept-rc $rc\"; "
     "echo \"kept-json $(printf '%s' \"$out\" | tr '\\n' ' ')\"; "
     f"echo \"helper-kept $(rh_probe {ROOT_HELPER_SOCKET} \"$u\" {shlex.quote(ROOT_HELPER_KEPT_UP_REQ)})\"; "
     "echo \"lever $(sv status /var/service/crowbar-lever | cut -d: -f1)\"",
     lambda out: services_are_listed(out)),
    # Over SSH the person's own act as root takes their password at the
    # terminal, and raises no ask on the local display (ADR 0054). The root
    # helper's log says so, and holds no password.
    ("over SSH, the person's act as root takes their password at the terminal, and no ask",
     ROOT_HELPER_PASSWORD_CHECK,
     lambda out: ssh_act_takes_the_persons_password(out), "person"),
    ("the root helper logs which word let the person's act run, and no password",
     f"grep ' caller=person ' /var/log/crowbar-root-helper.log | grep ' op=act:snapshots.create ' "
     "| tail -n 2 | sed 's/.* outcome=/outcome /'; "
     f"echo \"leaked $(grep -rsF -- {ROOT_HELPER_WRONG_PASSWORD} /var/log | wc -l)\"",
     lambda out: the_root_helper_logged_the_password_word_and_no_password(out)),
    # An AppImage, as a vendor's app comes (ADR 0040): the person runs one
    # through FUSE, with Base's setuid fusermount, and no password.
    ("the person runs an AppImage, its squashfs mounted through FUSE",
     APPIMAGE_CHECK,
     lambda out: person_runs_an_appimage(out), "person"),
    ("OpenCode answers through Lever against the stub Model, asks before a command, and runs it as the person once answered",
     OPENCODE_STUB_CHECK,
     lambda out: opencode_stub_turn_ok(out)),
    # `su -l` stands in for a console login, which a check over SSH cannot
    # make: it starts a login shell with a clean environment and the same
    # default PATH as a console's `login`, and /etc/profile.d adds to it.
    # Lever is an app the launcher started (desktop/lever-run).
    ("a console login and an app the launcher started have the person's ~/.local/bin first on one PATH",
     LEVER_PID + PERSON_IN_GUEST
     + wait_in_guest("[ -n \"$(pid)\" ]")
     + "echo \"home $h\"; "
     "su -l \"$u\" -c 'echo \"login $PATH\"'; "
     "echo \"app $(tr '\\0' '\\n' < \"/proc/$(pid)/environ\" | sed -n 's/^PATH=//p')\"",
     lambda out: a_console_login_and_an_app_share_one_path(out)),
    # A command over SSH reads no profile, so its PATH is sshd's. An
    # interactive login over SSH is a login shell with sshd's environment.
    ("a command and a login shell over SSH as the person have ~/.local/bin first on the launcher's PATH",
     "echo \"home $HOME\"; echo \"command $PATH\"; bash -l -c 'echo \"login $PATH\"'",
     lambda out: ssh_has_the_persons_path(out), "person"),
    # The person's session bus (ADR 0041), after the checks of what may use
    # it, as killing the bus, last, may disturb what is connected to it. Waits
    # for the bus to answer the person, for at most 30s.
    ("the launcher's session bus answers the person in their runtime directory",
     PERSON_IN_GUEST + BUS_IN_GUEST
     + wait_in_guest("p=$(bus); [ -n \"$p\" ] && [ \"$(ask \"$u\")\" = 1 ]")
     + "echo \"answer $(ask \"$u\")\"; "
     "echo \"ready $(grep -c 'The session bus answers at' /var/log/crowbar-launcher.log)\"; "
     f"stat -c 'directory %u %a' /run/user/{image.PERSON_UID}; "
     f"stat -c 'socket %u %F' {BUS_SOCKET}; "
     "awk '/^Uid:/ {print \"process\", $2, $3, $4, $5}' \"/proc/$p/status\"; "
     "echo \"parent $(readlink \"/proc/$(awk '/^PPid:/ {print $2}' \"/proc/$p/status\")/exe\")\"; "
     "tr '\\0' '\\n' < \"/proc/$p/environ\" | sed 's/^/env /'",
     lambda out: session_bus_answers(out)),
    # su -l starts a login shell with a clean environment, as a console
    # login does, so what it finds comes from /etc/profile.d.
    ("a login shell as the person finds the session bus, and the shell's account's does not",
     PERSON_IN_GUEST
     + f"su -l \"$u\" -c {shlex.quote(bus_report('login-'))}; "
     f"su -l crowbar-shell -s /bin/sh -c {shlex.quote(bus_report('shell-'))}",
     lambda out: logins_find_the_session_bus(out)),
    # A command over SSH reads no profile: sshd gives the person these.
    ("a command over SSH as the person finds the session bus",
     bus_report(""),
     lambda out: ssh_finds_the_session_bus(out), "person"),
    ("only the person may connect to their session bus",
     PERSON_IN_GUEST + BUS_IN_GUEST
     + "echo \"person $(ask \"$u\")\"; echo \"root $(ask root)\"; "
     "echo \"shell $(ask crowbar-shell)\"; echo \"compositor $(ask crowbar-compositor)\"",
     lambda out: only_the_person_reaches_the_session_bus(out)),
    # The accessibility bus (ADR 0046, ADR 0047), beside the session bus.
    # Waits for the launcher to have it answering, for at most 30s.
    ("the launcher's accessibility bus answers the person, and apps are told to offer their trees",
     PERSON_IN_GUEST + A11Y_IN_GUEST
     + wait_in_guest("l=$(a11y); [ -n \"$l\" ] && [ \"$(reach \"$u\")\" = 1 ] && "
                     "[ \"$(a11y_enabled \"$u\")\" = '(<true>,)' ]")
     + f"echo \"address $(chpst -u \"$u\" gdbus call --address {BUS_ADDRESS} --dest org.a11y.Bus "
     "--object-path /org/a11y/bus --method org.a11y.Bus.GetAddress 2>&1)\"; "
     "echo \"enabled $(a11y_enabled \"$u\")\"; "
     "echo \"person $(reach \"$u\")\"; echo \"root $(reach root)\"; "
     "echo \"shell $(reach crowbar-shell)\"; echo \"compositor $(reach crowbar-compositor)\"; "
     "awk '/^Uid:/ {print \"process\", $2, $3, $4, $5}' \"/proc/$l/status\"; "
     "echo \"parent $(readlink \"/proc/$(awk '/^PPid:/ {print $2}' \"/proc/$l/status\")/exe\")\"; "
     "echo \"ready $(grep -c 'The accessibility bus answers at' /var/log/crowbar-launcher.log)\"; "
     "tr '\\0' '\\n' < \"/proc/$l/environ\" | sed 's/^/env /'",
     lambda out: accessibility_bus_answers(out)),
    # The desktop is locked from boot, so the shell drops what it is sent and
    # logs that: the drop shows the notification crossed. The service starts
    # on this first ask, and reaches the shell before it takes its name, so
    # this sends once, and waits for at most 30s for the shell to log it.
    ("an app's notification reaches the shell through the person's notification service",
     PERSON_IN_GUEST + NOTIFY_IN_GUEST
     + "m=crowbar-check-$$; i=$(send \"$m\"); "
     + wait_in_guest(f"[ -n \"$i\" ] && "
                     f"grep -q \"SHELL notification dropped id=$i reason=locked\" {SHELL_LOG}")
     + "echo \"names $(info | grep -c 'string \"CrowbarOS\"')\"; "
     f"p=$(pgrep -x -f {NOTIFY_PROGRAM}); "
     "awk '/^Uid:/ {print \"process\", $2, $3, $4, $5}' \"/proc/$p/status\"; "
     # The bus starts a service through a process that then exits, so the
     # bus's own word says it started this one: in the launcher's log, where
     # the bus writes, or the system's, if it writes there.
     "echo \"activated $(cat /var/log/crowbar-launcher.log /var/log/socklog/*/current 2>/dev/null | "
     "grep -c \"Successfully activated service 'org.freedesktop.Notifications'\")\"; "
     "echo \"shell-account $(id -u crowbar-shell)\"; "
     f"echo \"person-group $(getent passwd {image.PERSON_UID} | cut -d: -f4)\"; "
     f"stat -c 'directory %u %g %a' {NOTIFY_DIRECTORY}; "
     f"stat -c 'socket %u %g %a %F' {NOTIFY_DIRECTORY}/socket; "
     "echo \"sent $i\"; "
     f"echo \"dropped $(grep -c \"SHELL notification dropped id=$i reason=locked\" {SHELL_LOG})\"; "
     f"echo \"connected $(grep -c 'SHELL notifications connected uid={image.PERSON_UID}' {SHELL_LOG})\"; "
     f"echo \"words $(grep -c -e \"$m\" -e 'the body' {SHELL_LOG})\"; "
     # The shell tells Lever whether or not it draws the notification.
     + wait_in_guest(f"grep -q '{LEVER_HEARD_NOTIFICATION}' \"$h/{LEVER_STATE}/lever.log\"", seconds=10)
     + f"echo \"lever-heard $(grep -c '{LEVER_HEARD_NOTIFICATION}' \"$h/{LEVER_STATE}/lever.log\")\"; "
     f"echo \"lever-words $(grep -c -e \"$m\" -e 'the body' \"$h/{LEVER_STATE}/lever.log\")\"",
     lambda out: notification_reaches_the_shell(out)),
    # The person's own launcher entry (ADR 0040), written as the person,
    # asked for as the shell, and removed again.
    ("the launcher service gives the shell an entry in the person's home, with its icon, and no one else",
     PERSON_IN_GUEST + ENTRIES_IN_GUEST
     + "a=$h/.local/share/applications; i=$h/.local/share/icons/hicolor/scalable/apps; "
     "chpst -u \"$u\" sh -c 'mkdir -p \"$1\" \"$2\" && printf %s \"$3\" > \"$1/$5\" "
     "&& printf %s \"$4\" > \"$2/crowbar-check.svg\"' _ \"$a\" \"$i\" "
     f"{shlex.quote(CHECK_ENTRY_TEXT)} {shlex.quote(CHECK_ICON)} {CHECK_ENTRY}; "
     "entries crowbar-shell | sed -n 's/^\\(entry\\|icon\\) /shell-\\1 /p; s/^\\(error\\|refused\\) /shell-\\1 /p'; "
     "echo \"root $(entries root | head -n 1)\"; "
     "echo \"person $(entries \"$u\" | head -n 1)\"; "
     f"chpst -u \"$u\" rm -f \"$a/{CHECK_ENTRY}\" \"$i/crowbar-check.svg\"; "
     "chpst -u \"$u\" rmdir -p --ignore-fail-on-non-empty \"$i\" 2>/dev/null; "
     "entries crowbar-shell | sed -n 's/^entry \\([0-9]*\\).*/gone-entry \\1/p'",
     lambda out: person_entries_listed(out)),
    # The portal (ADR 0041), as the person over SSH, before the bus is
    # killed. GTK's backend first, so it is running when the portal is
    # asked for its settings, and would answer if the portals file let it.
    ("the portal offers apps a file picker from GTK's backend, as the person, and only the portals Base serves",
     PORTAL_IN_GUEST
     + "echo \"gtk $(introspect org.freedesktop.impl.portal.desktop.gtk)\"; "
     "echo \"portal $(introspect org.freedesktop.portal.Desktop)\"; "
     "echo \"gtk-process $(proc /usr/libexec/xdg-desktop-portal-gtk)\"",
     lambda out: portal_offers_a_file_chooser(out), "person"),
    # What was saved before is put back, or removed if nothing was. Each
    # wait is at most 10s; the backend looks at the file every 600 ms.
    ("the portal reports the saved appearance, dark or light, and tells apps when it changes",
     PORTAL_IN_GUEST
     + "had=0; [ -e \"$f\" ] && had=1 && cp -p \"$f\" \"$d/.portal-saved\"; "
     + wait_in_guest("i=$(scheme); [ \"$i\" = 1 ] || [ \"$i\" = 2 ]")
     + "mkdir -p \"$d\"; dbus-monitor --session \"type='signal',interface='org.freedesktop.portal.Settings',member='SettingChanged'\" "
     "> \"$d/.portal-signals\" 2>&1 & m=$!; sleep 1; "
     "save dark; " + wait_in_guest("[ \"$(scheme)\" = 1 ]", 10) + "k=$(scheme); "
     "save light; " + wait_in_guest("[ \"$(scheme)\" = 2 ]", 10) + "l=$(scheme); "
     "if [ \"$had\" = 1 ]; then mv \"$d/.portal-saved\" \"$f\"; else rm -f \"$f\"; fi; "
     + wait_in_guest("[ \"$(scheme)\" = \"$i\" ]", 10) + "r=$(scheme); sleep 1; kill \"$m\"; "
     "echo \"had $had\"; echo \"initial $i\"; echo \"dark $k\"; echo \"light $l\"; echo \"restored $r\"; "
     "echo \"signals $(grep -o 'variant *uint32 [0-9]*' \"$d/.portal-signals\" | awk '{print $NF}' | tr '\\n' ' ')\"; "
     "rm -f \"$d/.portal-signals\"; "
     f"echo \"namespaces $(dbus-send --session --print-reply {PORTAL} org.freedesktop.portal.Settings.ReadAll "
     "array:string: | grep -o 'string \"org[^\"]*\"' | cut -d'\"' -f2 | sort -u | tr '\\n' ' ')\"; "
     f"echo \"backend $(proc {PORTAL_BACKEND})\"; "
     "echo \"desktop $(tr '\\0' '\\n' < "
     "\"/proc/$(pgrep -u \"$(id -u)\" -x -f /usr/libexec/xdg-desktop-portal | head -n 1)/environ\" "
     "| sed -n 's/^XDG_CURRENT_DESKTOP=//p')\"",
     lambda out: portal_follows_the_appearance(out), "person"),

    # The person's keyring (ADR 0041), on the bus, before the bus's kill.
    # The first comes before anything unlocks; `passwd` leaves the lab's
    # password in place, and the desktop locked; the last looks for the
    # check's password after them all.
    ("before any unlock, the person has no keyring and an app reads no secret",
     keyring_step("before"),
     lambda out: keyring_locked_before_unlock(out)),
    ("the unlock helper makes the person's keyring with their password, and a stored secret reads back",
     keyring_step("unlock"),
     lambda out: keyring_made_by_unlock(out)),
    ("a keyring daemon started again is locked until the unlock helper unlocks it, with no prompt",
     keyring_step("restart"),
     lambda out: keyring_unlocked_again(out)),
    ("a login password that is not the keyring's unlocks the desktop, and the keyring stays locked",
     keyring_step("differ"),
     lambda out: keyring_stays_locked_when_passwords_differ(out)),
    ("passwd gives the keyring the person's new password, and locking the desktop leaves it unlocked",
     keyring_step("passwd"),
     lambda out: passwd_rekeys_the_keyring(out)),
    ("the person's password is in no process's arguments and no log",
     keyring_step("hidden"),
     lambda out: password_in_no_arguments_or_log(out)),
    ("Lever keeps sensitive harness env values in the keyring across restart and recovers at unlock",
     LEVER_SENSITIVE_ENV_CHECK,
     lambda out: lever_sensitive_env_works_with_keyring(out)),
    ("the launcher starts the session bus again after a kill, and logs it",
     PERSON_IN_GUEST + BUS_IN_GUEST
     + "l=$(launcher); b=$(bus); kill -KILL \"$b\"; a=; "
     + wait_in_guest("a=$(bus); [ -n \"$a\" ] && [ \"$a\" != \"$b\" ] && [ \"$(ask \"$u\")\" = 1 ]")
     + "echo \"before $b\"; echo \"after $a\"; echo \"answer $(ask \"$u\")\"; "
     "echo \"launcher-before $l\"; echo \"launcher-after $(launcher)\"; "
     "echo \"logged $(grep -c \"The session bus, process $b, \" /var/log/crowbar-launcher.log)\"",
     lambda out: session_bus_restarted(out)),
    # After the bus above was killed: the service it had started ends with
    # it, and the new bus starts, on this first ask, the one that reaches the
    # shell. Its IDs start again, so this counts the shell's drops.
    ("after the bus is started again, one notification service serves it and reaches the shell",
     PERSON_IN_GUEST + NOTIFY_IN_GUEST
     + f"d=$(grep -c 'SHELL notification dropped' {SHELL_LOG}); send crowbar-check-again >/dev/null; "
     + wait_in_guest(f"[ \"$(grep -c 'SHELL notification dropped' {SHELL_LOG})\" -gt \"$d\" ]")
     + f"echo \"dropped-before $d\"; echo \"dropped-after $(grep -c 'SHELL notification dropped' {SHELL_LOG})\"; "
     f"echo \"services $(pgrep -c -x -f {NOTIFY_PROGRAM})\"; "
     "echo \"stopped $(cat /var/log/crowbar-launcher.log /var/log/socklog/*/current 2>/dev/null | "
     "grep -c 'NOTIFY the session bus went: stopping')\"",
     lambda out: notification_service_follows_the_bus(out)),
    # AT-SPI's bus launcher ends with the session bus it sat on, and the
    # launcher starts it again: waits for at most 30s.
    ("the accessibility bus answers again once the bus under it is started again",
     PERSON_IN_GUEST + A11Y_IN_GUEST
     + wait_in_guest("l=$(a11y); [ -n \"$l\" ] && [ \"$(reach \"$u\")\" = 1 ] && "
                     "[ \"$(a11y_enabled \"$u\")\" = '(<true>,)' ] && "
                     f"chpst -u \"$u\" gdbus call --address {BUS_ADDRESS} --dest org.a11y.Bus "
                     "--object-path /org/a11y/bus --method org.a11y.Bus.GetAddress >/dev/null 2>&1")
     + f"echo \"address $(chpst -u \"$u\" gdbus call --address {BUS_ADDRESS} --dest org.a11y.Bus "
     "--object-path /org/a11y/bus --method org.a11y.Bus.GetAddress 2>&1)\"; "
     "echo \"enabled $(a11y_enabled \"$u\")\"; "
     "echo \"person $(reach \"$u\")\"; echo \"launcher $(a11y)\"",
     lambda out: accessibility_bus_restarted(out)),
    # ADR 0036 retired the Pi Durable Harness and Node.js: fail if the image
    # still carries any Harness files, Node.js, or the `crowbar-agent` service.
    ("the image holds no Harness, no Node.js, and no crowbar-agent service",
     f"for p in {' '.join(RETIRED_AGENT_PATHS)}; do "
     "[ -e \"$p\" ] || [ -L \"$p\" ] && echo \"path $p\"; done; "
     f"for c in {' '.join(RETIRED_AGENT_COMMANDS)}; do "
     "found=$(command -v \"$c\" 2>/dev/null || true); [ -n \"$found\" ] && echo \"cmd $c $found\"; done; "
     "pkgs=$(xbps-query -l) || exit 1; "
     "printf '%s\\n' \"$pkgs\" | awk '$2 ~ /^nodejs([0-9]|-)/ {print \"pkg \" $2}'; "
     "echo clean",
     lambda out: no_harness_or_node(out)),
    ("network has an address", "ip -4 -o addr show scope global",
     lambda out: "inet " in out),
    ("packages keep their groups", "stat -c '%G %n' /usr/bin/wall /var/db/dhcpcd",
     lambda out: "tty /usr/bin/wall" in out and "_dhcpcd /var/db/dhcpcd" in out),
    ("kernel command line carries NVIDIA's settings", "cat /proc/cmdline",
     lambda out: set(rootfs.CFG["kernel_args"]) <= set(out.split())),
    # The first line is where the module is, or nothing; then each PCI
    # device's vendor, and the modules loaded. The VM has no NVIDIA card, so
    # none of NVIDIA's loads; a real machine with one may load them.
    ("NVIDIA's module is built, and not loaded without an NVIDIA card",
     "modinfo -n nvidia; for v in /sys/bus/pci/devices/*/vendor; do echo \"pci $(cat \"$v\")\"; done 2>/dev/null; "
     "cut -d' ' -f1 /proc/modules",
     lambda out: nvidia_module_built_and_loaded_only_with_a_card(out)),
    # Read from modprobe's configuration, as the VM's module never loads.
    ("NVIDIA's module saves video memory to the disk across suspend",
     "modprobe -c | grep '^options nvidia '; findmnt -no FSTYPE -T /var/tmp",
     lambda out: nvidia_saves_video_memory(out)),
    ("no failed kernel messages", "dmesg --level=emerg,alert,crit",
     lambda out: out.strip() == ""),
]


def nvidia_module_built_and_loaded_only_with_a_card(out):
    """Whether the check's output shows NVIDIA's module built, and none of
    NVIDIA's modules loaded unless a PCI device is NVIDIA's (vendor 0x10de)."""
    lines = out.split()
    if not lines or re.search(r"/nvidia\.ko(\.\w+)?$", lines[0]) is None:
        return False
    rest = out.splitlines()[1:]
    card = "pci 0x10de" in (line.strip() for line in rest)
    loaded = {line.strip() for line in rest if not line.startswith("pci ")}
    return card or not {name.replace("-", "_") for name in rootfs.NVIDIA_MODULES} & loaded


def boot_checks():
    """Each check a booted Base must pass, as `(name, user, command, ok)`."""
    return [(name, image.LAB_ACCOUNT["name"] if as_person else "root", command, ok)
            for name, command, ok, *as_person in CHECKS]
