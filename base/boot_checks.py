"""Boot verification checks run inside a booted Base image over SSH."""
import json
import re
import shlex

import image
import rootfs


def boot_menu_stays_hidden(out):
    """Whether `/boot/grub/crowbar-system.cfg` hides the boot menu with a
    one-second timeout."""
    lines = [line.strip() for line in out.splitlines() if line.strip()]
    return (len(lines) == 2
            and set(lines) == {"set timeout_style=hidden", "set timeout=1"})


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


def machine_has_its_own_id(out):
    """Whether `/etc/machine-id` holds one ID of 32 lowercase hex digits and
    D-Bus's machine ID file reads the same."""
    ids = dict(line.split(" ", 1) for line in out.splitlines() if " " in line)
    return (set(ids) == {"etc", "dbus"} and ids["etc"] == ids["dbus"]
            and re.fullmatch(r"[0-9a-f]{32}", ids["etc"]) is not None)


ZRAM_LIMIT_KIB = 8 * 1024 * 1024


def zram_swap_ready(out):
    """Whether the check's output (`/proc/swaps`, then `MemTotal` from
    `/proc/meminfo`) shows one swap, the zram device, at priority 100 and
    within a page of the smaller of half of RAM and 8 GiB."""
    lines = out.splitlines()
    memory = [line.split() for line in lines if line.startswith("MemTotal:")]
    swaps = [line.split() for line in lines[1:] if line.startswith("/")]
    if len(memory) != 1 or len(swaps) != 1 or len(swaps[0]) != 5:
        return False
    name, _, size, _, priority = swaps[0]
    try:
        wanted = min(int(memory[0][1]) // 2, ZRAM_LIMIT_KIB)
        return name == "/dev/zram0" and priority == "100" and abs(int(size) - wanted) <= 4
    except ValueError:
        return False


# Commands formerly covered by NOPASSWD rules; verified to require a password (#567).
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


def fulcrum_runs_realtime(out):
    """Whether `chrt -a -p` output shows Fulcrum's main thread running under
    `SCHED_RR|SCHED_RESET_ON_FORK` at priority 10, and every other thread
    running under `SCHED_OTHER` or `SCHED_BATCH` at priority 0."""
    lines = labelled(out)
    main = only(lines, "process")
    if not main or not re.fullmatch(r"[0-9]+", main):
        return False
    policies = {}
    priorities = {}
    extra_tids = set()
    for line in out.splitlines():
        if line.startswith("process "):
            continue
        if match := re.fullmatch(r"pid ([0-9]+)'s current scheduling (policy|priority): (\S+)", line):
            tid, field, value = match.groups()
            target = policies if field == "policy" else priorities
            if tid in target:
                return False
            target[tid] = value
        elif match := re.fullmatch(r"pid ([0-9]+)'s current (?!scheduling (?:policy|priority):).+", line):
            extra_tids.add(match.group(1))
        else:
            return False
    if (policies.keys() != priorities.keys() or not (extra_tids <= policies.keys())
            or main not in policies or len(policies) < 2):
        return False
    if policies[main] != "SCHED_RR|SCHED_RESET_ON_FORK" or priorities[main] != "10":
        return False
    return all(
        policies[tid] in ("SCHED_OTHER", "SCHED_BATCH") and priorities[tid] == "0"
        for tid in policies if tid != main
    )


DESKTOP_OOM_SCORES = {
    "compositor": "-900",
    "shell": "-900",
    "lever": "0",
    "launcher": "0",
}


def desktop_oom_scores(out):
    """Whether `oom_score_adj` is `-900` for Fulcrum and the shell and `0` for
    Lever and the launcher service."""
    lines = labelled(out)
    return set(lines) == set(DESKTOP_OOM_SCORES) and all(
        only(lines, service) == score for service, score in DESKTOP_OOM_SCORES.items()
    )


def clock_is_kept(out):
    """Whether `/etc/localtime` is a link to a zone the system has, chrony
    answered `clock status`, and `time-zone get` names that same zone."""
    link, _, rest = out.partition("\n")
    magic, _, answers = rest.partition("\n")
    prefix = "/usr/share/zoneinfo/"
    if not link.startswith(prefix) or magic != "TZif":
        return False
    decoder = json.JSONDecoder()
    try:
        clock, end = decoder.raw_decode(answers.lstrip())
        zone, _ = decoder.raw_decode(answers.lstrip()[end:].lstrip())
    except ValueError:
        return False
    return isinstance(clock.get("synced"), bool) and zone.get("zone") == link.removeprefix(prefix)


# Require >= STAYED_UP seconds uptime because crash-looping runit services briefly report 'run' every second.
DESKTOP_SERVICES = ("seatd", "crowbar-compositor", "crowbar-shell", "crowbar-launcher",
                    "crowbar-unlock", "crowbar-identity", "crowbar-root-helper", "crowbar-lever", "crowbar-remote", "crowbar-pipewire",
                    "crowbar-monitor-status", "crowbar-apps", "crowbar-transfer",
                    "crowbar-recorder", "crowbar-vendor-updates", "crowbar-zone-suggestions")
STAYED_UP = 3
assert isinstance(STAYED_UP, int) and 0 <= STAYED_UP <= 9
# Service starts as crowbar-shell-connect while awaiting compositor sockets before exec'ing SHELL_PROGRAM.
SHELL_PROGRAM = "/usr/local/bin/crowbaros-shell"
LEVER_PROGRAM = "/usr/local/bin/crowbar-lever"
FOOT_PIPE_HELPER = "/usr/local/bin/crowbar-foot-pipe"
FOOT_CONFIG_PATH = "/etc/xdg/foot/foot.ini"
FOOT_PIPE_VISIBLE = f"pipe-visible=[{FOOT_PIPE_HELPER} visible] Control+Print"
FOOT_PIPE_SCROLLBACK = f"pipe-scrollback=[{FOOT_PIPE_HELPER} scrollback] Control+Shift+Print"
LEVER_SURFACE_SOCKET = "/run/crowbar-lever/surface"
LEVER_PERSON_SOCKET = f"/run/user/{image.PERSON_UID}/crowbar-lever/person"
LEVER_STATE = ".local/state/crowbaros/lever"
SERVICES_REPORT = "/run/crowbar-monitor/services"
LEVER_HEARD_NOTIFICATION = "the shell told of a notification"
IDENTITY_SOCKET = "/run/crowbar-identity/socket"
FULCRUM_RECORDER_SOCKET = "/run/crowbar-trusted/recorder/wayland"
LEVER_CGROUP = "/sys/fs/cgroup/crowbar-lever"
# Idle RSS ceiling in MiB (issues #371, #373).
LEVER_MEMORY_MIB = 50
# 4-byte BE length + UTF-8 JSON frames (lever/README.md): {"version":1} and {"op":"status"}.
VERSION_FRAME = "0000000d7b2276657273696f6e223a317d"
STATUS_FRAME = "0000000f7b226f70223a22737461747573227d"
PROBE_TIMEOUT = 3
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
LEVER_PID = ("pid() { sv status /var/service/crowbar-lever | "
             "sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'; }; ")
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


def only_the_recorder_opens_a_camera(out):
    """Whether a camera that is plugged in belongs to the `video` group, which
    has no member: the person's own groups are refused at its node, and the
    running recorder has the group, which opens it."""
    lines = labelled(out)
    return (only(lines, "person") == "PermissionError"
            and only(lines, "recorder") == "opened"
            and only(lines, "node") == "root video 660"
            and only(lines, "members") == "0"
            and only(lines, "process") == "has the group")


def only_the_recorder_reaches_fulcrum(out):
    """Whether the folder of Fulcrum's recorder socket is open to the recorder's
    group alone, which has no member: the person's own groups are refused at
    it, and the running recorder has the group and gets through. What that
    process runs or loads comes from the system: its `PATH` has no folder
    outside `/usr` and `/bin`, its `HOME` is an empty folder of root's, and no
    variable names code to load but the system's own driver manifests."""
    lines = labelled(out)
    return (only(lines, "person") == "PermissionError"
            and only(lines, "recorder") == "reached"
            and only(lines, "directory") == "crowbar-compositor crowbar-recorder 2750"
            and only(lines, "socket") == "crowbar-compositor crowbar-recorder 660"
            and only(lines, "members") == "0"
            and only(lines, "process") == "has the group"
            and only(lines, "loads") == "0"
            and only(lines, "home") == "/var/empty root 755 0"
            and all(path.startswith("/usr/share/") and "/../" not in path
                    for paths in lines.get("manifests", []) for path in paths.split(":"))
            and all(re.fullmatch(r"/usr(/[^/.][^/]*)*|/bin", folder) for folder in (only(lines, "path") or "").split(":")))


def only_the_identity_service_answers_for_polkit(out):
    """Whether the system bus's folder is root's, `crowbar-identity`'s account
    holds polkit's name and the person's may not, an action the service does
    not know is refused, and the unlock helper's socket is open to that
    account alone."""
    lines = labelled(out)
    return (only(lines, "folder") == "root root 755"
            and only(lines, "holder") == "crowbar-identity"
            and only(lines, "taken") == "refused"
            and only(lines, "unknown") == "((false, false, @a{ss} {}),)"
            and only(lines, "directory") == "root crowbar-identity 750"
            and only(lines, "socket") == "root crowbar-identity 660"
            and only(lines, "members") == "0")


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
        and any(entry[2].endswith("/lever.log") for entry in state[1:]) \
        and any(re.search(r"/lever-v\d+-[0-9a-f]{8}\.sqlite$", entry[2]) for entry in state[1:])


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
    `cpu`, `memory`, and `pids` delegated."""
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


PAGE_BYTES = 4096
GIB_BYTES = 1024 * 1024 * 1024
LEVER_MEMORY_MAX_RESERVE = 512 * 1024 * 1024


def lever_memory_limits_ready(out):
    """Whether `/sys/fs/cgroup/crowbar-lever`'s `memory.high` and `memory.max`
    match `RAM - max(1 GiB, 25% of RAM)` and `RAM - 512 MiB` to within a page."""
    lines = labelled(out)
    try:
        high = int(only(lines, "high") or "")
        maximum = int(only(lines, "max") or "")
        ram = int(only(lines, "memtotal") or "") * 1024
    except ValueError:
        return False
    if ram <= 0 or high <= 0 or maximum <= 0 or high >= maximum:
        return False
    expected_high = ram - max(GIB_BYTES, ram // 4)
    expected_max = ram - LEVER_MEMORY_MAX_RESERVE
    return (expected_high > 0 and expected_max > 0
            and abs(high - expected_high) <= PAGE_BYTES
            and abs(maximum - expected_max) <= PAGE_BYTES)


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


BUS_SOCKET = f"/run/user/{image.PERSON_UID}/bus"
BUS_ADDRESS = f"unix:path={BUS_SOCKET}"
BUS_COMMAND = f"/usr/bin/dbus-daemon --session --nofork --nopidfile --address={BUS_ADDRESS}"
LAUNCHER_PROGRAM = "/usr/local/bin/crowbar-launcher"
DESKTOP_NAMES = "CrowbarOS:GNOME"
LIST_NAMES = "--print-reply --dest=org.freedesktop.DBus / org.freedesktop.DBus.ListNames"
COUNT_BUS_NAME = "grep -c '\"org.freedesktop.DBus\"'"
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
            and env.get("XDG_CURRENT_DESKTOP") == DESKTOP_NAMES
            and bool(env.get("LANG")) and bool(env.get("HOME")))


def session_bus_restarted(out):
    """Whether, after the bus is killed, the launcher, still the same
    process, starts a new one that answers the person, in the buses' group
    again, and logs it."""
    lines = labelled(out)
    before, after = only(lines, "before"), only(lines, "after")
    launcher = only(lines, "launcher-before")
    return bool(before) and bool(after) and before != after and len(after.split()) == 1 \
        and only(lines, "answer") == "1" and bool(launcher) \
        and only(lines, "launcher-after") == launcher and only(lines, "logged") == "1" \
        and only(lines, "group") == BUS_GROUP


BUS_CGROUP = "/sys/fs/cgroup/crowbar-bus"
BUS_GROUP = "0::/crowbar-bus"
RECORDER_SOCKET = f"/run/user/{image.PERSON_UID}/crowbar-recorder/socket"
BUS_ASK_NAME = "org.crowbaros.CheckBusAsk"
BUS_ASK_PROGRAM = "/tmp/crowbar-bus-ask.py"
BUS_ASK_OUT = "/tmp/crowbar-bus-ask.out"
BUS_ASK_CGROUP = f"{LEVER_CGROUP}/threads/t-busask000000"
RECORDER_REQUESTS = {
    "status": {"op": "status"},
    "follow": {"op": "subscribe"},
    "start": {"op": "start", "target": {"kind": "display", "output": "Virtual-1"},
              "pointer": False, "desktop_sound": False, "microphone": False},
    "pause": {"op": "pause"},
    "microphone": {"op": "microphone", "on": True},
    "discard": {"op": "discard"},
    "stop": {"op": "stop"},
}
BUS_ASK_TEXT = f"""import json, os, socket
said = ["started-cgroup " + open("/proc/self/cgroup").read().strip()]
for name, request in json.loads({json.dumps(json.dumps(RECORDER_REQUESTS))}).items():
    try:
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(15)
            s.connect("{RECORDER_SOCKET}")
            try:
                s.sendall(json.dumps(request).encode() + b"\\n")
            except OSError:
                pass
            reply = json.loads(s.makefile().readline())
        said.append(f"asked-{{name}} {{reply.get('refusal') or reply}}")
    except (OSError, ValueError) as error:
        said.append(f"asked-{{name}} error {{error}}")
with open("{BUS_ASK_OUT}.tmp", "w") as out:
    out.write("\\n".join(said) + "\\n")
os.rename("{BUS_ASK_OUT}.tmp", "{BUS_ASK_OUT}")
"""
BUS_ASK_SERVICE = f"[D-BUS Service]\nName={BUS_ASK_NAME}\nExec=/usr/bin/python3 {BUS_ASK_PROGRAM}\n"
BUS_CALL = "--dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus"
BUS_ASK_FROM_A_THREAD = (
    PERSON_IN_GUEST
    + "s=\"$h/.local/share/dbus-1/services\"; "
    f"bus_ask() {{ chpst -u \"$u\" dbus-send --bus={BUS_ADDRESS} --print-reply {BUS_CALL}.\"$@\"; }}; "
    f"bus_ask_clean() {{ trap - EXIT; rm -f \"$s/{BUS_ASK_NAME}.service\" {BUS_ASK_PROGRAM} {BUS_ASK_OUT} "
    f"{BUS_ASK_OUT}.tmp; rmdir \"$s\" \"${{s%/*}}\" {BUS_ASK_CGROUP} 2>/dev/null; "
    "bus_ask ReloadConfig >/dev/null 2>&1; }; "
    "bus_ask_clean; trap bus_ask_clean EXIT; "
    f"printf %s {shlex.quote(BUS_ASK_TEXT)} > {BUS_ASK_PROGRAM}; "
    f"chpst -u \"$u\" mkdir -p {BUS_ASK_CGROUP}; "
    f"sh -c 'echo $$ > {BUS_ASK_CGROUP}/cgroup.procs && exec chpst -u \"$1\" sh -c \"$2\" _ \"$3\" \"$4\"' _ \"$u\" "
    + shlex.quote(
        "echo \"caller-cgroup $(cat /proc/self/cgroup)\"; "
        f"mkdir -p \"$1\" && printf %s \"$2\" > \"$1/{BUS_ASK_NAME}.service\"; "
        f"dbus-send --bus={BUS_ADDRESS} --print-reply {BUS_CALL}.ReloadConfig >/dev/null 2>&1; "
        f"dbus-send --bus={BUS_ADDRESS} --print-reply --reply-timeout=2000 {BUS_CALL}.StartServiceByName string:{BUS_ASK_NAME} uint32:0 "
        ">/dev/null 2>&1; true")
    + f" \"$s\" {shlex.quote(BUS_ASK_SERVICE)}; "
    + wait_in_guest(f"[ -f {BUS_ASK_OUT} ]")
    + f"cat {BUS_ASK_OUT} 2>/dev/null; "
)


def bus_started_program_refused(out):
    """Whether a program that a thread had the person's bus start ran in the
    buses' group, outside the thread's, and the recorder refused each of its
    requests as it refuses a thread's. The program wrote down each reply, since
    it never takes its name and so the bus gives no answer of its own."""
    lines = labelled(out)
    return (only(lines, "caller-cgroup") == f"0::{BUS_ASK_CGROUP.removeprefix('/sys/fs/cgroup')}"
            and only(lines, "started-cgroup") == BUS_GROUP
            and all(only(lines, f"asked-{name}") == "thread" for name in RECORDER_REQUESTS))


def buses_in_their_group(out):
    """Whether both of the person's buses, and the daemon AT-SPI's launcher
    runs, are in a control group that root owns and nobody else may write to,
    a program one of them starts for a thread is refused by the recorder, and
    the person's own `crowbar record status` is answered."""
    lines = labelled(out)
    files = ("", "/cgroup.procs", "/cgroup.subtree_control", "/cgroup.threads")
    owners = dict(reversed(entry.split(" ", 1)) for entry in lines.get("owner", []) if " " in entry)
    try:
        status = json.loads(only(lines, "person-status") or "")
    except ValueError:
        return False
    return (all(only(lines, label) == BUS_GROUP for label in ("bus", "a11y", "a11y-daemon"))
            and owners == {f"{BUS_CGROUP}{file}": "root" for file in files}
            and only(lines, "writable") == "0"
            and bus_started_program_refused(out)
            and only(lines, "person-rc") == "0"
            and isinstance(status, dict) and status.get("state") == "idle")


A11Y_SOCKET = f"/run/user/{image.PERSON_UID}/at-spi/bus"
A11Y_LAUNCHER = "/usr/libexec/at-spi-bus-launcher --launch-immediately"
# Required by Qt 6 and Chromium to export accessibility trees.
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
    `org.a11y.Status.IsEnabled` true, is in the buses' group again, and the
    address the new session bus gives is its."""
    lines = labelled(out)
    return ((only(lines, "address") or "").startswith(f"('unix:path={A11Y_SOCKET}")
            and only(lines, "enabled") == "(<true>,)"
            and only(lines, "person") == "1" and bool(only(lines, "launcher"))
            and only(lines, "group") == BUS_GROUP)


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


LAUNCH_SOCKET = "/run/crowbar-launch/socket"
CHECK_ENTRY = "crowbar-check.desktop"
CHECK_ENTRY_TEXT = ("[Desktop Entry]\nType=Application\nName=Crowbar Check\n"
                    "Exec=/usr/bin/true\nIcon=crowbar-check\n")
CHECK_ICON = ('<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">'
              '<rect width="16" height="16" fill="#ff0000"/></svg>')
ICON_EDGE = 48
# Read before sending: non-shell peers are refused and closed immediately, and writing to a closed socket triggers ECONNRESET.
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


PORTAL = "--dest=org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop"
PORTAL_BACKEND = "/usr/local/bin/crowbar-portal"
DARK, LIGHT = "1", "2"
# Strip the bus's appended ,guid=... from DBUS_SESSION_BUS_ADDRESS in proc(); D-Bus-activated services reparent to init.
APPEARANCE_CONFIG = (
    "crowbaros/ghostty.conf", "foot", "gtk-3.0", "gtk-4.0", "crowbaros/appearance.lock", "crowbaros/appearance",
)
PORTAL_APPEARANCE = (
    'config=$HOME/.config; d=$config/crowbaros; '
    f'paths="{" ".join(APPEARANCE_CONFIG)}"; '
    'backup_appearance() { mkdir -p "$d" && backup=$(mktemp -d "$config/.portal.XXXXXX") || return 1; '
    'mkdir -p "$backup/saved/crowbaros" "$backup/changed/crowbaros" || return 1; '
    'had=0; if [ -e "$d/appearance/active.json" ]; then had=1; fi; '
    'for rel in $paths; do if [ -e "$config/$rel" ] || [ -L "$config/$rel" ]; then '
    'cp -a "$config/$rel" "$backup/saved/$rel" || return 1; fi; done; trap restore_appearance EXIT; }; '
    'restore_appearance() { trap - EXIT; for rel in $paths; do '
    'if [ -e "$config/$rel" ] || [ -L "$config/$rel" ]; then '
    'mv "$config/$rel" "$backup/changed/$rel" || return 1; fi; '
    'if [ -e "$backup/saved/$rel" ] || [ -L "$backup/saved/$rel" ]; then '
    'mv "$backup/saved/$rel" "$config/$rel" || return 1; fi; done; rm -rf "$backup"; }; '
    'save() { crowbar appearance set --theme "$1" --wallpaper signal-feather.png '
    '--reduced-motion true >/dev/null; }; '
)
PORTAL_IN_GUEST = (
    "scheme() { dbus-send --session --print-reply=literal --reply-timeout=30000 "
    f"{PORTAL} org.freedesktop.portal.Settings.ReadOne "
    "string:org.freedesktop.appearance string:color-scheme 2>&1 | awk '{print $NF}'; }; "
    + PORTAL_APPEARANCE
    + "introspect() { dbus-send --session --print-reply=literal --reply-timeout=30000 --dest=\"$1\" "
    "/org/freedesktop/portal/desktop org.freedesktop.DBus.Introspectable.Introspect 2>&1 | "
    "grep -o 'interface name=\"[^\"]*\"' | cut -d'\"' -f2 | tr '\\n' ' '; }; "
    "proc() { p=$(pgrep -u \"$(id -u)\" -x -f \"$1\" | head -n 1); [ -n \"$p\" ] && "
    "echo \"$(awk '/^Uid:/ {print $2}' \"/proc/$p/status\") "
    "$(tr '\\0' '\\n' < \"/proc/$p/environ\" | sed -n 's/^DBUS_SESSION_BUS_ADDRESS=\\([^,]*\\).*/\\1/p')\"; }; "
)


PORTAL_APPEARANCE_SETTINGS = "org.freedesktop.appearance"
PORTAL_GTK_SETTINGS = "org.gnome.desktop.interface"
PORTAL_GTK_KEYS = ["font-name", "monospace-font-name", "text-scaling-factor"]
PORTAL_KEYS_IN_REPLY = ("grep -v ' variant ' | grep -o 'string \"[^\"]*\"' | cut -d'\"' -f2 "
                        "| grep -v '^org' | sort -u | tr '\\n' ' '")
PORTAL_SETTINGS_IN_GUEST = (
    f"echo \"namespaces $(dbus-send --session --print-reply {PORTAL} org.freedesktop.portal.Settings.ReadAll "
    "array:string: | grep -o 'string \"org[^\"]*\"' | cut -d'\"' -f2 | sort -u | tr '\\n' ' ')\"; "
    f"echo \"gtk-keys $(dbus-send --session --print-reply {PORTAL} org.freedesktop.portal.Settings.ReadAll "
    f"array:string:{PORTAL_GTK_SETTINGS} | {PORTAL_KEYS_IN_REPLY})\"; "
)


def changes(schemes):
    """The colour schemes apps are told of as the scheme goes through
    `schemes`: one for each that differs from the one before it."""
    return [b for a, b in zip(schemes, schemes[1:]) if a != b]


def portal_follows_the_appearance(out):
    """Whether the portal answers the person with the colour scheme of what
    they saved, dark and then light, comes back to what was saved before,
    tells apps of each change once, and serves no settings but ours, so
    GTK's backend, which would report GNOME's, is not asked: of GTK's own
    settings it gives the text scaling factor and the two fonts alone, which
    follow the person's text size and fonts; and whether our backend runs as
    the person, given their session bus, as their bus starts it in the apps'
    environment."""
    lines = labelled(out)
    initial, dark, light, restored = (only(lines, label) for label in ("initial", "dark", "light", "restored"))
    had = only(lines, "had")
    signals = (only(lines, "signals") or "").split()
    namespaces = (only(lines, "namespaces") or "").split()
    gtk_keys = (only(lines, "gtk-keys") or "").split()
    backend = (only(lines, "backend") or "").split()
    return (initial in (DARK, LIGHT) and dark == DARK and light == LIGHT
            and restored == initial and (had == "1" or initial == DARK)
            and signals == changes([initial, dark, light, restored])
            and namespaces == [PORTAL_APPEARANCE_SETTINGS, PORTAL_GTK_SETTINGS]
            and gtk_keys == PORTAL_GTK_KEYS
            and backend == [str(image.PERSON_UID), BUS_ADDRESS]
            and only(lines, "desktop") == DESKTOP_NAMES)


PORTALS_WITH_NO_BACKEND = tuple(f"org.freedesktop.portal.{name}" for name in (
    "Print", "Notification", "Inhibit", "Account", "Email", "DynamicLauncher"))


def portal_offers_a_file_chooser(out):
    """Whether the portal offers apps its file chooser, its settings, and a
    way to open a link or a file, and none of the portals CrowbarOS gives no
    backend, and the GTK fallback answers on the
    person's bus as the person."""
    lines = labelled(out)
    portal = (only(lines, "portal") or "").split()
    chooser = (only(lines, "chooser") or "").split()
    gtk = (only(lines, "gtk") or "").split()
    return ("org.freedesktop.portal.FileChooser" in portal and "org.freedesktop.portal.Settings" in portal
            and "org.freedesktop.portal.OpenURI" in portal
            and not any(name in portal for name in PORTALS_WITH_NO_BACKEND)
            and "org.freedesktop.impl.portal.FileChooser" in chooser
            and "org.freedesktop.impl.portal.FileChooser" in gtk
            and (only(lines, "gtk-process") or "").split() == [str(image.PERSON_UID), BUS_ADDRESS])
KEYRING_CHECK_PATH = rootfs.HERE / "checks/keyring_check.sh"
KEYRING_CHECK = (
    f"PERSON_UID={image.PERSON_UID}\n"
    f"LAB_PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n"
    + KEYRING_CHECK_PATH.read_text()
)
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
LEVER_SENSITIVE_ENV_CHECK_PATH = rootfs.HERE / "checks/lever_sensitive_env_check.sh"
LEVER_SENSITIVE_ENV_CHECK = (
    f"PERSON_UID={image.PERSON_UID}\n"
    f"LAB_PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n"
    + LEVER_SENSITIVE_ENV_CHECK_PATH.read_text()
)


def lever_sensitive_env_works_with_keyring(out):
    """Whether Lever keeps a sensitive env value in the keyring (never in
    lever.json, any of Lever's databases, its log, or a reply), reports locked when the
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


NOTIFY_PROGRAM = "/usr/local/bin/crowbar-notify"
NOTIFY_DIRECTORY = "/run/crowbar-notify"
SHELL_LOG = "/var/log/crowbar-shell/current"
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


# Retired Node.js/Harness artifacts; /usr/local/bin/crowbar-agent is now Lever's Rust CLI.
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


def crowbar_sound_ready(out):
    try:
        state = json.loads(out)
    except ValueError:
        return False
    if not isinstance(state, dict):
        return False
    for group in ("outputs", "inputs"):
        devices = state.get(group)
        if not isinstance(devices, list):
            return False
        for device in devices:
            if not (isinstance(device, dict)
                    and type(device.get("id")) is int and 0 <= device["id"] <= 2**32 - 1
                    and isinstance(device.get("name"), str)
                    and type(device.get("volume_percent")) is int and 0 <= device["volume_percent"] <= 150
                    and isinstance(device.get("muted"), bool)
                    and isinstance(device.get("is_default"), bool)):
                return False
    return True


def crowbar_sound_refuses_a_missing_device(out):
    return out.strip().endswith("set-rc 3") and "is gone or has changed" in out


def crowbar_bluetooth_reads_a_guest_without_an_adapter(out):
    try:
        return json.loads(out) == {"adapter": None, "devices": []}
    except ValueError:
        return False


def crowbar_bluetooth_refuses_without_an_adapter(out):
    return out.strip().endswith("set-rc 4") and "No Bluetooth adapter was found" in out


NO_WIFI_ADAPTER = "No Wi-Fi adapter detected on this machine."


def crowbar_network_ready(out):
    """Whether `crowbar network get` lists the wired interfaces, and iwd
    answered the person with its adapter or with none."""
    try:
        state = json.loads(out)
    except ValueError:
        return False
    if not isinstance(state, dict) or not isinstance(state.get("ethernet"), list):
        return False
    for link in state["ethernet"]:
        if not (isinstance(link, dict) and isinstance(link.get("name"), str)
                and link.get("state") in ("up", "down", "unknown")
                and isinstance(link.get("addresses"), list)):
            return False
    wifi = state.get("wifi")
    if not isinstance(wifi, dict):
        return False
    if wifi.get("status") == "unavailable":
        return wifi.get("reason") == NO_WIFI_ADAPTER
    return (wifi.get("status") == "available" and isinstance(wifi.get("adapter"), str)
            and isinstance(wifi.get("powered"), bool) and isinstance(wifi.get("networks"), list))


def crowbar_network_refuses_an_absent_network(out):
    """Whether joining a network that is not there is a conflict once iwd
    sees the networks, and unavailable with its radio off or no adapter."""
    ends = out.strip()
    return (ends.endswith("connect-rc 3") and "is not in range" in out
            or ends.endswith("connect-rc 4") and (NO_WIFI_ADAPTER in out or "Wi-Fi is off." in out))


def pipewire_runs_realtime(out):
    """Whether PipeWire and pipewire-pulse, as the person, each run a thread
    under a realtime scheduling policy, and PipeWire has logged no RTKit
    error since it started."""
    lines = labelled(out)
    processes = {rest.split()[0] for rest in lines.get("process", [])}
    realtime = set()
    for rest in lines.get("thread", []):
        pid, policy, priority, *_ = rest.split() + ["", "", ""]
        if policy in ("FF", "RR") and priority.isdigit() and int(priority) > 0:
            realtime.add(pid)
    return len(processes) >= 2 and processes <= realtime and only(lines, "rtkit-errors") == "0"


def pipewire_restart_leaves_one_of_each(out):
    """Whether, after `sv restart crowbar-pipewire`, one pipewire-pulse runs,
    not the one from before, under the raised realtime limit, beside one
    WirePlumber."""
    lines = labelled(out)
    before = (only(lines, "before") or "").split()
    pulses = [rest.split() for rest in lines.get("pulse", [])]
    return (len(before) == 1 and len(pulses) == 1 and len(pulses[0]) == 2
            and pulses[0][0] not in before and pulses[0][1] == "95"
            and only(lines, "wireplumber") == "1")

def bluetooth_reachable(out):
    """Whether `bluetoothd` is supervised by runit and answers `org.bluez`
    over the system D-Bus (even with no physical Bluetooth adapter)."""
    lines = out.splitlines()
    return (any(line.startswith("run: /var/service/bluetoothd:") for line in lines)
            and "dbus-exit 0" in lines
            and "array [" in out)


def viewer_media_defaults_ready(out):
    """Whether the media runtime links cleanly and Viewer owns media MIME defaults."""
    lines = labelled(out)
    return (only(lines, "video") == "com.crowbaros.Viewer.desktop"
            and only(lines, "audio") == "com.crowbaros.Viewer.desktop"
            and bool(only(lines, "mpv")) and only(lines, "mpv").startswith("mpv ")
            and only(lines, "conf") == "yes"
            and only(lines, "libmpv") == "yes"
            and "=> /" in out and "not found" not in out)


def opencode_and_tools_installed(out):
    """Whether OpenCode (at the pinned version), ripgrep, and git are on PATH,
    and OpenCode's MIT license ships beside it."""
    lines = labelled(out)
    return (only(lines, "opencode-path") == "/usr/local/bin/opencode"
            and only(lines, "opencode-license") == "MIT License"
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
    - a message refused before a Model is available, leaving no thread,
    - `crowbar-agent models` listing both stub Models,
    - a message answered on the default stub Model,
    - switching the thread's Model, and the thread, in Ask first, asking
      before its shell command runs, with the exact command,
    - OpenCode running while that turn waits on its request,
    - the request answered once from another `crowbar-agent`, and the command
      then run as the person,
    - the person's OpenCode config file untouched by Lever."""
    lines = labelled(out)
    person = only(lines, "person") or ""
    working = (only(lines, "opencode-working") or "").split()
    return (bool(person)
            and len(working) == 2
            and all(field.isdigit() and int(field) >= 1 for field in working)
            and only(lines, "idle-before") == "none"
            and only(lines, "refused-rc") == "1"
            and "No Model is available" in (only(lines, "refused-err") or "")
            and only(lines, "refused-threads") == "0 0"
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


def vendor_apps_install_works(out):
    """Whether the vendor-apps check saw, as the person: the shipped Codex
    recipe owned by root; a stand-in tool installed with `crowbar vendor-apps
    install` from the person's own recipe, with no password asked, its origin
    and SHA-256 shown, the check passed, and no signature said to be checked;
    the tool linked into `~/.local/bin` from its folder under
    `~/.local/share/crowbaros/apps`, and run; `crowbar vendor-apps list`
    showing it installed, from the person's recipe, with the version the tool
    reports; `crowbar vendor-apps remove` taking the link and the folder and
    leaving the tool's own data; and a name with no recipe answered with Void
    carrying it."""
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
            and any(re.fullmatch(r"SHA-256: [0-9a-f]{64} \(the checksum its release gives the file\)", line)
                    for line in install)
            and shown is not None and fetched is not None and shown < fetched
            and "The download matches its SHA-256." in install
            and any(line.startswith("No signature was checked") for line in install)
            and not any("password" in line.lower() for line in install)
            and only(lines, "run") == "crowbar-check-tool 1.0.0"
            and bool(home)
            and only(lines, "link") == f"{home}/.local/share/crowbaros/apps/crowbar-check-tool/tool"
            and re.fullmatch(r"crowbar-check-tool +installed \(crowbar-check-tool 1\.0\.0\) +person +\S.*",
                             only(lines, "list") or "") is not None
            and only(lines, "remove-rc") == "0"
            and "left" not in lines
            and only(lines, "data") == "kept"
            and (only(lines, "void") or "").startswith("Void's repositories carry ripgrep")
            and only(lines, "done") == "")


def updates_are_ready(out):
    """Whether, with a stand-in tool installed at 1.0.0 and its vendor's
    2.0.0 out, `crowbar vendor-apps check` said 2.0.0 is available, and the
    update check, started with nothing kept, kept it as ready soon after, as
    the person, in a file only they read, with no notification sent, no
    release downloaded and nothing installed, and whether updating the tool
    took it out again."""
    lines = labelled(out)
    return (only(lines, "install-rc") == "0"
            and only(lines, "check") == "crowbar-check-tool: v2.0.0 is available; crowbar-check-tool 1.0.0 is installed."
            and only(lines, "ready") == "v2.0.0"
            and only(lines, "owner") == f"{image.PERSON_UID} 600"
            and only(lines, "cards") == "0"
            and only(lines, "fetched") == "0"
            and only(lines, "run") == "crowbar-check-tool 1.0.0"
            and only(lines, "process") == "1"
            and only(lines, "updated") == "crowbar-check-tool 2.0.0"
            and only(lines, "left") == "[]"
            and only(lines, "done") == "")


def zone_suggestions_off(out):
    """Whether the lab account's time zone suggestions are off, their service
    runs as the person, and it made no lookup and kept no network."""
    lines = labelled(out)
    return (only(lines, "setting") == '{"enabled":false}'
            and only(lines, "process") == "1"
            and only(lines, "lookups") == "0"
            and only(lines, "networks") == "0")


def vendor_apps_refuse_root(out):
    """Whether `crowbar vendor-apps install` and `crowbar vendor-apps list`,
    run as root, each refused as an act root may not do, and said why."""
    lines = labelled(out)
    refusals = lines.get("crowbar:", [])
    return (only(lines, "install-rc") == "5"
            and only(lines, "list-rc") == "5"
            and len(refusals) == 2
            and all(refusal.startswith("permission-denied: ")
                    and "never as root: it asks for what an app needs root for" in refusal
                    for refusal in refusals))


def crowbar_describes_its_actions(out):
    """Whether `crowbar` is installed at `/usr/local/bin/crowbar` and
    `crowbar describe` prints a valid schema-1 catalog containing the
    appearance, apps, input, sound, Bluetooth, network, displays, power, snapshot listing, software, window and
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
        (("sound", "get"), False, False),
        (("sound", "set"), True, False),
        (("bluetooth", "get"), False, False),
        (("bluetooth", "set"), True, False),
        (("bluetooth", "scan"), True, False),
        (("bluetooth", "pair"), True, False),
        (("bluetooth", "connect"), True, False),
        (("bluetooth", "disconnect"), True, False),
        (("bluetooth", "remove"), True, False),
        (("network", "get"), False, False),
        (("network", "set"), True, False),
        (("network", "scan"), True, False),
        (("network", "connect"), True, False),
        (("network", "disconnect"), True, False),
        (("network", "forget"), True, False),
        (("displays", "list"), False, False),
        (("displays", "configure"), True, False),
        (("displays", "keep"), True, False),
        (("displays", "revert"), True, False),
        (("power", "get"), False, False),
        (("power", "set"), True, False),
        (("power", "restart"), True, True),
        (("power", "off"), True, True),
        (("power", "sleep"), True, True),
        (("snapshots", "list"), False, True),
        (("snapshots", "create"), True, True),
        (("snapshots", "restore"), True, True),
        (("system-copy", "create"), True, False),
        (("system-copy", "list"), False, False),
        (("system-copy", "run"), True, False),
        (("system-copy", "changes"), False, False),
        (("system-copy", "discard"), True, False),
        (("system-copy", "apply"), True, True),
        (("system-copy", "undo"), True, True),
        (("system-copy", "applied"), False, True),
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
        (("diagnostics", "core"), True, True),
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


VENDOR_APPS_CHECK = (rootfs.HERE / "checks/vendor_apps_check.sh").read_text()
USB_CAMERA = (rootfs.HERE / "checks/usb_camera.py").read_text()
VENDOR_UPDATES_CHECK = (rootfs.HERE / "checks/vendor_updates_check.sh").read_text()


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
            and "Create a snapshot" in prompt and f"Label: {label}" in prompt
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


DEBUGGING_TOOLS = ("strace", "gdb", "lsof", "lspci", "lsusb", "perf")
FALLBACK_GLYPHS = [f"{ord(char):x}" for char in "灯台あ燈塔등대प्रकाशลม"]
AGENT_CLI_TOOLS = ("gh", "curl", "jq", "fd", "unzip", "zip", "zstd", "patch", "rsync", "tree", "python3")
COMMON_COMMANDS = ("clear", "tput", "reset", "ping", "traceroute", "man", "file", "mkfs.ext4", "e2fsck",
                   "iw", "ethtool", "xz", "unxz", "dig", "host", "nslookup", "wget", "killall", "pstree",
                   "fuser", "nano", "wl-copy", "wl-paste", "htop", "nc", "whois", "time")
GH_GIT_CREDENTIAL_HELPER = "!/usr/bin/gh auth git-credential"
SYSTEM_SKILLS_DIR = "/usr/share/crowbaros/skills"
CROWBAROS_GUIDES = ("SKILL.md", "system.md", "software.md", "github.md", "delegation.md")


def debugging_tools_installed(out):
    """Whether the person finds every one of Base's debugging tools."""
    found = {line.split()[1] for line in out.splitlines() if line.startswith("found ")}
    return found == set(DEBUGGING_TOOLS)


def common_commands_installed(out):
    """Whether every command most people expect on Linux is a program on the
    person's PATH, and not only a shell keyword such as bash's `time`."""
    found = {line.split()[1] for line in out.splitlines()
             if line.startswith("found ") and len(line.split()) == 3 and line.split()[2].startswith("/")}
    return found == set(COMMON_COMMANDS)


def agent_cli_tools_and_git_gh_ready(out):
    """Whether the person finds every agent CLI tool on PATH, `/etc/gitconfig`
    wires GitHub and Gist HTTPS credentials to `gh` as their final helper, and
    `user.name`/`user.email` are left unset."""
    lines = labelled(out)
    found = set(lines.get("found", []))
    gh_helpers = lines.get("github-helper", [])
    gist_helpers = lines.get("gist-helper", [])
    return (found == set(AGENT_CLI_TOOLS)
            and bool(gh_helpers) and gh_helpers[-1] == GH_GIT_CREDENTIAL_HELPER
            and bool(gist_helpers) and gist_helpers[-1] == GH_GIT_CREDENTIAL_HELPER
            and only(lines, "user-name-rc") == "1"
            and only(lines, "user-email-rc") == "1")


def crowbaros_skill_installed(out):
    """Whether `/usr/share/crowbaros/skills/crowbaros/` ships all guides
    owned by root, and both `~/.agents/skills/crowbaros` and
    `~/.config/opencode/skills/crowbaros` link to it."""
    lines = labelled(out)
    expected_target = f"{SYSTEM_SKILLS_DIR}/crowbaros"
    return (all(only(lines, guide) == "root root 644" for guide in CROWBAROS_GUIDES)
            and only(lines, "agents-link") == expected_target
            and only(lines, "opencode-link") == expected_target)


LOGGED_SERVICES = ("compositor", "shell", "launcher", "unlock", "identity", "ctrl-alt-del", "root-helper",
                   "lever", "remote", "pipewire", "monitor-status", "apps", "transfer", "recorder",
                   "vendor-updates", "zone-suggestions")
LOG_SIZE = "s4194304"
LOG_FILES = "n10"
LOG_FILES_ON_A_FULL_DISK = "N1"
SVLOGD_STAMP = re.compile(r"\d{4}-\d\d-\d\d_\d\d:\d\d:\d\d\.\d+ ")


def desktop_logs_kept(out):
    """Whether svlogd keeps every desktop service's log, behind the limit on
    floods, with the size and number of files to rotate at, each line
    timestamped, Fulcrum's too, which reaches it from Fulcrum's own virtual
    terminal; the person reads every one but the root helper's, and the
    kernel's messages from the boot; what an app writes into the apps' pipe
    reaches the apps' log; and no service still writes a log of its own."""
    lines = labelled(out)
    first = only(lines, "first") or ""
    return (set(lines.get("reads", [])) == set(LOGGED_SERVICES) - {"root-helper"}
            and lines.get("denied", []) == ["root-helper"]
            and set(lines.get("svlogd", [])) == set(LOGGED_SERVICES)
            and set(lines.get("limit", [])) == set(LOGGED_SERVICES)
            and only(lines, "config") == f"{LOG_SIZE} {LOG_FILES} {LOG_FILES_ON_A_FULL_DISK}"
            and SVLOGD_STAMP.match(first) is not None
            and only(lines, "apps") == "1" and only(lines, "dmesg") == "0"
            and only(lines, "old") == "")


CORES = "/var/log/crowbar-cores"
CRASHED_SERVICE = "crowbar-ctrl-alt-del"


def crashes_leave_cores(out):
    """Whether a program of the person's and a service as root, each sent
    SIGABRT, left a core dump, an ELF core kept whole before it was named,
    each named for its program and process and read by root alone, the
    person's too, which may hold what their keyring keeps, though the person
    lists them; whether the
    system's log says where each went; and whether runit started the service
    again as a new process."""
    lines = labelled(out)
    pid = only(lines, "person-pid") or "-"
    service_pid = only(lines, "service-pid") or "-"
    again = only(lines, "service-again") or ""
    person_core = only(lines, "person-core") or ""
    service_core = only(lines, "service-core") or ""
    return (person_core.startswith(f"{CORES}/core.sleep.{pid}.")
            and only(lines, "person-owner") == "root root 600"
            and only(lines, "person-core-is") == "ELF"
            and only(lines, "person-reads") == "no"
            and only(lines, "person-lists") == "1"
            and service_core.startswith(f"{CORES}/core.{CRASHED_SERVICE[:15]}.{service_pid}.")
            and only(lines, "service-owner") == "root root 600"
            and only(lines, "logged") == "2"
            and again.isdigit() and again != service_pid)


LOG_SUBVOLUME = "/.crowbar-store/log"
STORAGE_TOP = "/run/crowbar-storage/top"
BTRFS_NOATIME_MOUNTS = ("/", "/home", "/var/log", STORAGE_TOP)


def btrfs_mounts_have_noatime(out):
    """Whether `findmnt -no TARGET,OPTIONS` for each of `BTRFS_NOATIME_MOUNTS`
    reports `noatime` among its mount options."""
    mounts = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) != 2:
            return False
        target, options = parts
        if target in mounts:
            return False
        mounts[target] = set(options.split(","))
    return (set(mounts) == set(BTRFS_NOATIME_MOUNTS)
            and all("noatime" in opts and "relatime" not in opts for opts in mounts.values()))


def logs_outside_snapshots(out):
    """Whether `/var/log` is the store's log subvolume, so system snapshots
    leave it out, and the newest snapshot, made by an earlier check, holds
    none of the desktop's logs."""
    lines = labelled(out)
    return (only(lines, "fsroot") == LOG_SUBVOLUME and only(lines, "inode") == "256"
            and only(lines, "running") == "yes"
            and only(lines, "snapshot") not in (None, "")
            and only(lines, "in-snapshot") == "no")


CORE_COPY_CHECK = (
    f"PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n"
    + (rootfs.HERE / "checks/core_copy_check.sh").read_text()
)
CORE_ASK_LINES = (
    "Copy a core dump",
    "Programs running as you can read the copy, the Agent among them. A core holds what its program held: one of the shell, Fulcrum, the unlock helper, or the root helper may hold your password, and one of Lever, a harness, or the keyring's daemon values from the keyring.",
    "Program: sleep",
)


def person_copies_a_core(out):
    """Whether the person, over SSH, was told `diagnostics core` needs a
    terminal when it had none (`unavailable`, exit 4), and at a terminal was
    shown the act, naming the core, its program, where the copy goes, and
    what a core holds, gave their password, and got the core: a copy their
    account's alone, in a folder their account's alone, that is an ELF core
    of as many bytes as the ask showed, with nothing half-written beside it."""
    lines = labelled(out)
    core = only(lines, "core") or ""
    said = lines.get("said", [])
    name = image.LAB_ACCOUNT["name"]
    size = next((line for line in said if line.startswith("Size: ")), "")
    shown = re.search(r"\((\d+) bytes\)$", size) or re.fullmatch(r"Size: (\d+) bytes", size)
    return (core.startswith("core.sleep.")
            and only(lines, "no-terminal-rc") == "4"
            and only(lines, "asked") == "1" and only(lines, "rc") == "0"
            and all(line in said for line in CORE_ASK_LINES)
            and f"Core: {core}" in said
            and any(line.startswith("Copy to: /home/") and line.endswith(f"/.cache/crowbaros/cores/{core}")
                    for line in said)
            and only(lines, "copy") == f"{name} 600" and only(lines, "folder") == f"{name} 700"
            and shown is not None and only(lines, "bytes") == shown.group(1)
            and only(lines, "parts") == "0"
            and only(lines, "is") == "ELF")


SYSTEM_COPY_CHECK = (rootfs.HERE / "checks/system_copy_check.sh").read_text()
SYSTEM_COPY_LINES = {
    "uid": str(image.PERSON_UID),
    "read": "2",
    "create-rc": "0",
    "shadow": "left-out",
    "run-rc": "0",
    "run-status": "0",
    "run-said": "0 account",
    "fail-rc": "0",
    "fail-status": "9",
    "fail-said": "tried 3 1",
    "package": "0 gone kept",
    "changes-rc": "0",
    "hosts": "True",
    "hostname": "removed True",
    "account": "True True",
    "cores-seen": "yes",
    "crashed": "139 139",
    "cores-added": "0",
    "stopped-TERM": "yes",
    "stopped-KILL": "yes",
    "unisolated-rc": "4",
    "unisolated-said": "1",
    "unisolated-ran": "0",
    "listed": "1",
    "discard-rc": "0",
    "left": "0",
    "processes": "0",
    "same": "yes",
}


def a_system_copy_leaves_the_system_alone(out):
    """Whether the person, with no ask and no password, made a copy of the
    system without what they cannot read, acted as root in it, was given a
    failure's own exit status and both sides of what changed under one digest,
    removed a package from the copy alone, had a program crash in it with no
    core kept by the real system, had every process in it end when
    `crowbar` was stopped or killed, had nothing run where there are no user
    namespaces, and discarded it. The real files are what they were and
    nothing is left, a copy cut short among it."""
    lines = labelled(out)
    digests = (only(lines, "digest") or "").split()
    counts = [only(lines, name) or "" for name in ("holds", "unreadable")]
    return (all(only(lines, name) == value for name, value in SYSTEM_COPY_LINES.items())
            and all(count.isdigit() and int(count) > 0 for count in counts)
            and len(digests) == 2 and digests[0] == digests[1]
            and re.fullmatch(r"[0-9a-f]{64}", digests[0]) is not None)


SYSTEM_COPY_APPLY_CHECK = (
    f"PASSWORD={shlex.quote(image.LAB_ACCOUNT['password'])}\n"
    + (rootfs.HERE / "checks/system_copy_apply_check.sh").read_text()
)
APPLY_BEFORE = "644 before 644 before 644 before"
SYSTEM_COPY_APPLY_LINES = {
    "uid": str(image.PERSON_UID),
    "first": APPLY_BEFORE,
    "run-rc": "0",
    "refused-asked": "1",
    "refused-rc": "5",
    "refused-held": APPLY_BEFORE,
    "meanwhile-asked": "1",
    "meanwhile-rc": "3",
    "meanwhile-held": "644 before 644 other 644 before",
    "stale-asked": "0",
    "stale-rc": "3",
    "stale-held": "644 before 644 other 644 before",
    "records": "0",
    "yes-asked": "1",
    "yes-rc": "0",
    "yes-held": "644 before after 755 before after 644 before",
    "again-asked": "0",
    "again-rc": "3",
    "undone-asked": "1",
    "undone-rc": "0",
    "undone-held": APPLY_BEFORE,
    "killed-asked": "1",
    "killed-rc": "4",
    "killed-held": "644 before after 644 before 644 before",
    "killed-state": "partial applied not_applied",
    "temporary": "0",
    "recovered-asked": "1",
    "recovered-rc": "0",
    "recovered-held": APPLY_BEFORE,
    "states": "applied undone applied undone",
    "others": "same",
    "discard-rc": "0",
}
SYSTEM_COPY_APPLY_SHOWN = [
    "Change 2 files under /etc",
    "1. What changes",
    "The files change now. Programs may use them at once or when they next start. An undo gives back the files, not what a running program did with them.",
    "Changes: /etc/apply-check-one",
    "Changes: /etc/apply-check-two",
    "2. Change a file",
    "File: /etc/apply-check-one",
    "Adds line 2: after",
    "3. Change a file",
    "File: /etc/apply-check-two",
    "Permissions: 0644 becomes 0755",
    "Adds line 2: after",
]


def a_yes_applies_what_was_shown(out):
    """Whether the person was shown every changed line of two files from a
    system copy, and those two alone changed on a yes. A no, a file changed
    before the ask or while it waited, and a second send changed nothing. An
    undo gave the files back. With the root helper killed between the two
    files, its record said after it restarted which of them had changed, and
    an undo gave that one back."""
    lines = labelled(out)
    shown = lines.get("shown", [])
    start = shown.index(SYSTEM_COPY_APPLY_SHOWN[0]) if SYSTEM_COPY_APPLY_SHOWN[0] in shown else 0
    return (all(only(lines, name) == value for name, value in SYSTEM_COPY_APPLY_LINES.items())
            and shown[start:start + len(SYSTEM_COPY_APPLY_SHOWN)] == SYSTEM_COPY_APPLY_SHOWN)


PANIC_RECORDS = "/var/log/crowbar-pstore"
PANIC = "echo c > /proc/sysrq-trigger"
PANIC_MESSAGE = "Kernel panic - not syncing: sysrq triggered crash"


def panic_kept(out):
    """Whether the boot after the panic kept one set of its records in
    `PANIC_RECORDS`, the panic's message among them, and freed the room the
    firmware held them in: no record left in pstore, nor when pstore is
    mounted again and reads the firmware's variables afresh. efivarfs is no
    witness: it lists the variables it found when stage 1 mounted it."""
    lines = labelled(out)
    return (only(lines, "kept") == "1" and only(lines, "message") not in (None, "0")
            and only(lines, "pstore") == "0" and only(lines, "firmware") == "0"
            and only(lines, "panic") == "10")


def person_reads_the_panic(out):
    """Whether the person, in the system's log's group, reads the panic's
    message in the records the boot after it kept."""
    lines = labelled(out)
    return only(lines, "message") not in (None, "0")


CHECKS = [
    ("Void Linux", "cat /etc/os-release",
     lambda out: 'ID="void"' in out or "ID=void" in out),
    ("kernel matches the boot menu", "uname -r; grep -o 'kernel [^)]*' /boot/grub/crowbar-system.cfg",
     lambda out: out.split()[0] in out.split("kernel", 1)[1]),
    ("the boot menu stays hidden unless asked for",
     "grep -E '^set timeout(_style)?=' /boot/grub/crowbar-system.cfg",
     boot_menu_stays_hidden),
    ("root is the labelled Btrfs", "findmnt -no SOURCE,FSTYPE,OPTIONS /",
     lambda out: "btrfs" in out and "rw" in out),
    ("Base's Btrfs mounts do not record access times",
     f"for m in {' '.join(BTRFS_NOATIME_MOUNTS)}; do findmnt -no TARGET,OPTIONS --mountpoint \"$m\"; done",
     lambda out: btrfs_mounts_have_noatime(out)),
    ("booted with UEFI", "test -d /sys/firmware/efi && echo efi", lambda out: "efi" in out),
    ("hostname", "hostname", lambda out: out.strip() == rootfs.CFG["hostname"]),
    ("the machine has an ID of its own, and D-Bus reads it",
     "echo \"etc $(cat /etc/machine-id)\"; echo \"dbus $(cat /var/lib/dbus/machine-id)\"",
     machine_has_its_own_id),
    ("runit is PID 1", "cat /proc/1/comm", lambda out: out.strip() == "runit"),
    ("services are up", "sv status /var/service/*",
     lambda out: all(f"run: /var/service/{s}:" in out
                     for s in ("sshd", "dhcpcd", "chronyd", "agetty-ttyS0", "dbus", "iwd",
                               "bluetoothd", "crowbar-pipewire", "crowbar-ctrl-alt-del"))),
    ("chrony answers the person, and the clocks have a time zone",
     "readlink /etc/localtime; head -c 4 /etc/localtime; echo; "
     f"su -s /bin/sh -c 'crowbar clock status --json && crowbar time-zone get --json' "
     f"\"$(getent passwd {image.PERSON_UID} | cut -d: -f1)\"",
     lambda out: clock_is_kept(out)),
    ("the root fills a disk larger than the image",
     "p=$(basename \"$(readlink -f \"$(findmnt -no SOURCE / | sed 's/\\[.*//')\")\"); "
     "d=$(basename \"$(readlink -f /sys/class/block/$p/..)\"); "
     "cat /sys/class/block/$d/size /sys/class/block/$p/start /sys/class/block/$p/size; "
     "btrfs filesystem show --raw / | awk '/devid/ {print $4}'",
     lambda out: root_fills_disk(out)),
    ("swap is compressed memory", "cat /proc/swaps; grep '^MemTotal:' /proc/meminfo",
     lambda out: zram_swap_ready(out)),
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
    ("the person's account has a home and a login shell",
     f"getent passwd {image.PERSON_UID} | cut -d: -f1,6,7; "
     f"stat -c '%U %a' \"$(getent passwd {image.PERSON_UID} | cut -d: -f6)\"",
     lambda out: person_has_home(out)),
    ("the person's account takes the build's key over SSH", "id -u",
     lambda out: out.strip() == str(image.PERSON_UID), "person"),
    ("the system's log keeps services' and the kernel's messages",
     "m=crowbar-check-$$; logger -t crowbar-check \"$m-service\"; echo \"$m-kernel\" > /dev/kmsg; "
     "for i in $(seq 50); do "
     "grep -rqs \"$m-service\" /var/log/socklog && grep -qs \"$m-kernel\" /var/log/socklog/kernel/current && break; "
     "sleep 0.2; done; "
     "grep -rhs \"$m-\" /var/log/socklog | sed 's/.*crowbar-check-[0-9]*-//' | sort -u",
     lambda out: {"service", "kernel"} <= set(out.split())),
    # sudo -n -l tests whether a command would run without a password without executing power commands.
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
    ("the person's login has the locale Base sets",
     PERSON_IN_GUEST
     + "echo \"conf $(sed -n 's/^LANG=//p' /etc/locale.conf | tr -d '\"')\"; "
     "su - \"$u\" -c 'echo \"lang $LANG\"; locale 2>&1 >/dev/null | sed \"s/^/warn /\"; "
     "locale -a | sed \"s/^/has /\"'",
     lambda out: person_has_the_locale(out)),
    ("desktop fonts cover Han, kana, Hangul, Devanagari and Thai text in regular and bold",
     f"for code in {' '.join(FALLBACK_GLYPHS)}; do "
     'if [ -n "$(fc-list -f 1 :charset=$code:weight=regular:index=0)" ] && '
     '[ -n "$(fc-list -f 1 :charset=$code:weight=bold:index=0)" ]; then echo "$code"; fi; done',
     lambda out: out.split() == FALLBACK_GLYPHS, "person"),
    # crowbar-compositor runs nothing else, so pgrep -u identifies the compositor; restarting leaves it locked.
    ("the compositor's service restarts",
     "c=crowbar-compositor; b=$(pgrep -u $c | xargs); sv restart $c >/dev/null; echo \"restart $?\"; "
     "for i in $(seq 50); do a=$(pgrep -u $c | xargs); [ -n \"$a\" ] && [ \"$a\" != \"$b\" ] && break; "
     "sleep 0.2; done; sleep 2; echo \"before $b\"; echo \"after $a\"; echo \"later $(pgrep -u $c | xargs)\"",
     lambda out: compositor_restarted(out)),
    # Placed after compositor restart to verify the shell recovers and every service stays up >= STAYED_UP seconds.
    ("the desktop's services stay up",
     "for i in $(seq 150); do "
     f"o=$(sv status {' '.join('/var/service/' + s for s in DESKTOP_SERVICES)}); "
     # Inspect /proc/$p/exe of the exact sv status PID so uptime and binary belong to the same process.
     "p=$(echo \"$o\" | sed -n 's|^run: /var/service/crowbar-shell: (pid \\([0-9]*\\)).*|\\1|p'); "
     "e=$(readlink \"/proc/$p/exe\" 2>/dev/null); "
     "echo \"$o\" | grep -Evq '^run: [^ ]+ \\(pid [0-9]+\\) "
     f"([{STAYED_UP}-9]|[0-9]{{2,}})s' || [ \"$e\" != {SHELL_PROGRAM} ] || break; "
     "sleep 0.2; done; echo \"$o\"; echo \"shell $e\"",
     lambda out: desktop_services_stay_up(out)),
    ("Fulcrum's main thread runs realtime, and its other threads do not",
     "p=$(pgrep -u crowbar-compositor | xargs); echo \"process $p\"; "
     "case \"$p\" in ''|*[!0-9]*) ;; *) LC_ALL=C chrt -a -p \"$p\" ;; esac",
     lambda out: fulcrum_runs_realtime(out)),
    ("the kernel's OOM killer spares Fulcrum and the shell",
     "svc_pid() { sv status \"/var/service/$1\" | "
     "sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'; }; "
     "adj() { case \"$2\" in ''|*[!0-9]*) echo \"$1 bad-pid($2)\" ;; "
     "*) echo \"$1 $(cat \"/proc/$2/oom_score_adj\" 2>/dev/null)\" ;; esac; }; "
     "adj compositor \"$(pgrep -x crowbar-composi | xargs)\"; "
     "adj shell \"$(svc_pid crowbar-shell)\"; "
     "adj lever \"$(svc_pid crowbar-lever)\"; "
     "adj launcher \"$(svc_pid crowbar-launcher)\"",
     lambda out: desktop_oom_scores(out)),
    # Live IPC check between unlock helper and compositor; safe because the desktop starts locked.
    ("the compositor answers the unlock helper's lock",
     "/usr/local/bin/crowbar-unlock lock; echo \"exit $?\"",
     lambda out: out.strip() == "exit 0"),
    # Connect as each account so root cannot mask mode checks; crowbar-compositor:crowbar-shell enters by group to test SO_PEERCRED.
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
    ("only the identity service answers in polkit's place",
     PERSON_IN_GUEST
     + "bus() { chpst -u \"$u\" gdbus call --system \"$@\" 2>&1; }; "
     "names='-d org.freedesktop.DBus -o /org/freedesktop/DBus -m org.freedesktop.DBus'; "
     "echo \"folder $(stat -c '%U %G %a' /run/dbus)\"; "
     "holder=$(bus $names.GetConnectionUnixUser org.freedesktop.PolicyKit1 | tr -dc '0-9 ' | sed 's/^32 *//'); "
     "echo \"holder $(getent passwd \"$holder\" | cut -d: -f1)\"; "
     "bus $names.RequestName org.freedesktop.PolicyKit1 4 | grep -q AccessDenied && echo 'taken refused' || echo 'taken yes'; "
     "echo \"unknown $(bus -d org.freedesktop.PolicyKit1 -o /org/freedesktop/PolicyKit1/Authority "
     "-m org.freedesktop.PolicyKit1.Authority.CheckAuthorization \"('unix-process', {'pid': <uint32 1>})\" "
     "org.freedesktop.policykit.exec '{}' 1 '')\"; "
     f"stat -c 'directory %U %G %a' {IDENTITY_SOCKET.rsplit('/', 1)[0]}; stat -c 'socket %U %G %a' {IDENTITY_SOCKET}; "
     "echo \"members $(getent group crowbar-identity | cut -d: -f4 | wc -w)\"",
     lambda out: only_the_identity_service_answers_for_polkit(out)),
    ("only the recorder reaches Fulcrum's recorder socket",
     PERSON_IN_GUEST
     + "probe() { chpst -u \"$1\" python3 -c '\n"
     "import socket, sys\n"
     "try:\n"
     "    socket.socket(socket.AF_UNIX).connect(sys.argv[1])\n"
     "    print(\"reached\")\n"
     "except OSError as error:\n"
     "    print(type(error).__name__)\n"
     f"' {FULCRUM_RECORDER_SOCKET}; }}; "
     "g=\"$u:$(id -Gn \"$u\" | tr ' ' ':')\"; echo \"person $(probe \"$g\")\"; "
     "echo \"recorder $(probe \"$g:crowbar-recorder\")\"; "
     f"stat -c 'directory %U %G %a' {FULCRUM_RECORDER_SOCKET.rsplit('/', 1)[0]}; "
     f"stat -c 'socket %U %G %a' {FULCRUM_RECORDER_SOCKET}; "
     "echo \"members $(getent group crowbar-recorder | cut -d: -f4 | wc -w)\"; "
     "gid=$(getent group crowbar-recorder | cut -d: -f3); "
     "p=$(sv status /var/service/crowbar-recorder | sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'); "
     "grep '^Groups:' \"/proc/$p/status\" | grep -qw \"$gid\" && echo 'process has the group' "
     "|| echo 'process lacks the group'; "
     "tr '\\0' '\\n' < \"/proc/$p/environ\" > /tmp/recorder-environ; "
     "sed -n 's/^PATH=/path /p' /tmp/recorder-environ; "
     "echo \"loads $(grep -cE '^(LD_|XDG_[A-Z]*_HOME=|LIBVA_|GBM_BACKENDS|GCONV_PATH|FFMPEG_DATADIR|FREI0R_PATH|LADSPA_PATH|OPENSSL_"
     "|__EGL_(VENDOR_LIBRARY_DIRS|EXTERNAL_PLATFORM)|VK_(ADD_|INSTANCE_|LAYER|DRIVER|ICD))' /tmp/recorder-environ)\"; "
     "h=$(sed -n 's/^HOME=//p' /tmp/recorder-environ); "
     "echo \"home $h $(stat -c '%U %a' \"$h\") $(ls -A \"$h\" | wc -l)\"; "
     "sed -n 's/^\\(__EGL_VENDOR_LIBRARY_FILENAMES\\|VK_[A-Z_]*\\)=\\(.*\\/.*\\)/manifests \\2/p' /tmp/recorder-environ; "
     "rm -f /tmp/recorder-environ",
     lambda out: only_the_recorder_reaches_fulcrum(out)),
    ("only the recorder opens a camera",
     PERSON_IN_GUEST
     + f"cat > /tmp/usb_camera.py <<'CAMERA'\n{USB_CAMERA}\nCAMERA\n"
     "nohup python3 /tmp/usb_camera.py 'Check Camera' 7 > /tmp/usb-camera.log 2>&1 < /dev/null & camera=$!; "
     "node=''; for i in $(seq 1 50); do for about in /sys/class/video4linux/video*; do "
     "grep -qs '^Check Camera' \"$about/name\" && [ \"$(cat \"$about/index\")\" = 0 ] && node=/dev/${about##*/}; done; "
     "[ -n \"$node\" ] && [ \"$(stat -c %G \"$node\")\" = video ] && break; sleep .1; done; "
     "probe() { chpst -u \"$1\" python3 -c '\n"
     "import os, sys\n"
     "try:\n"
     "    os.close(os.open(sys.argv[1], os.O_RDWR))\n"
     "    print(\"opened\")\n"
     "except OSError as error:\n"
     "    print(type(error).__name__)\n"
     "' \"$node\"; }; "
     "g=\"$u:$(id -Gn \"$u\" | tr ' ' ':')\"; echo \"person $(probe \"$g\")\"; "
     "echo \"recorder $(probe \"$g:video\")\"; "
     "stat -c 'node %U %G %a' \"$node\"; "
     "echo \"members $(getent group video | cut -d: -f4 | wc -w)\"; "
     "gid=$(getent group video | cut -d: -f3); "
     "p=$(sv status /var/service/crowbar-recorder | sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'); "
     "grep '^Groups:' \"/proc/$p/status\" | grep -qw \"$gid\" && echo 'process has the group' "
     "|| echo 'process lacks the group'; "
     "kill $camera; rm -f /tmp/usb_camera.py /tmp/usb-camera.log",
     lambda out: only_the_recorder_opens_a_camera(out)),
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
    ("remote access starts off and refuses a Lever thread under the same account",
     PERSON_IN_GUEST
     + 'chpst -u "$u" env HOME="$h" /usr/local/bin/crowbar remote status --json | '
     "python3 -c 'import json,sys; d=json.load(sys.stdin); "
     'print("off" if d["enabled"] is False and d["origin"] is None and d["sessions"] == 0 else "unexpected")\'; '
     f"cg={LEVER_CGROUP}/threads/t-remotecheck0; "
     'chpst -u "$u" mkdir "$cg" || exit 1; '
     'sh -c \'echo $$ > "$1/cgroup.procs" && exec chpst -u "$2" env HOME="$3" '
     '/usr/local/bin/crowbar remote status --json\' _ "$cg" "$u" "$h" >/dev/null 2>&1; '
     'echo "thread $?"; rmdir "$cg"',
     lambda out: out.splitlines() == ["off", "thread 5"]),
    ("the agent's memory stays below the desktop's",
     f"echo \"high $(cat {LEVER_CGROUP}/memory.high)\"; "
     f"echo \"max $(cat {LEVER_CGROUP}/memory.max)\"; "
     "awk '/^MemTotal:/ {print \"memtotal\", $2; exit}' /proc/meminfo",
     lambda out: lever_memory_limits_ready(out)),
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
    ("PipeWire takes realtime priority without RTKit",
     PERSON_IN_GUEST
     + "for p in $(pgrep -u \"$u\" -f '^/usr/bin/pipewire( |$)'); do "
     "echo \"process $p\"; ps -L -o cls=,rtprio=,comm= -p \"$p\" | sed \"s/^/thread $p /\"; done; "
     "p=$(sv status /var/service/crowbar-pipewire | sed -n 's|^run: [^ ]* (pid \\([0-9]*\\)).*|\\1|p'); "
     "since=$(date -u -d \"$(ps -o lstart= -p \"$p\")\" +%Y-%m-%d_%H:%M:%S); "
     "echo \"rtkit-errors $(awk -v s=\"$since\" '$1 >= s && /RTKit error/' /var/log/crowbar-pipewire/current | wc -l)\"",
     lambda out: pipewire_runs_realtime(out)),
    ("restarting PipeWire leaves one pipewire-pulse and one WirePlumber, both new",
     PERSON_IN_GUEST
     + "pulses() { pgrep -u \"$u\" -f '^/usr/bin/pipewire -c pipewire-pulse.conf'; }; "
     "old=$(pulses); echo \"before $old\"; sv restart crowbar-pipewire >/dev/null; "
     + wait_in_guest("[ \"$(pulses | wc -l)\" = 1 ] && [ \"$(pulses)\" != \"$old\" ] "
                     "&& [ \"$(pgrep -u \"$u\" -x wireplumber | wc -l)\" = 1 ] "
                     f"&& [ -S /run/user/{image.PERSON_UID}/pulse/native ]")
     + "for p in $(pulses); do echo \"pulse $p $(awk '/realtime priority/ {print $4}' /proc/$p/limits)\"; done; "
     "echo \"wireplumber $(pgrep -u \"$u\" -x wireplumber | wc -l)\"",
     lambda out: pipewire_restart_leaves_one_of_each(out)),
    ("bluetoothd is supervised and reachable over system D-Bus",
     wait_in_guest("dbus-send --system --print-reply --dest=org.bluez / "
                   "org.freedesktop.DBus.ObjectManager.GetManagedObjects >/dev/null 2>&1")
     + "sv status /var/service/bluetoothd; "
     "out=$(dbus-send --system --print-reply --dest=org.bluez / "
     "org.freedesktop.DBus.ObjectManager.GetManagedObjects 2>&1); rc=$?; "
     "echo \"dbus-exit $rc\"; printf '%s\\n' \"$out\"",
     lambda out: bluetooth_reachable(out)),
    ("Viewer handles video and audio MIME defaults and its media runtime loads",
     PERSON_IN_GUEST
     + "echo \"video $(su -s /bin/sh \"$u\" -c 'xdg-mime query default video/mp4')\"; "
     "echo \"audio $(su -s /bin/sh \"$u\" -c 'xdg-mime query default audio/mpeg')\"; "
     "echo \"mpv $(su -s /bin/sh \"$u\" -c 'mpv --version | head -n 1')\"; "
     "test -f /etc/mpv/mpv.conf && echo 'conf yes' || echo 'conf no'; "
     "test -r /usr/lib/libmpv.so.2 && echo 'libmpv yes' || echo 'libmpv no'; "
     "ldd /usr/bin/mpv /usr/lib/libmpv.so.2",
     lambda out: viewer_media_defaults_ready(out)),
    ("OpenCode, ripgrep, and git are on PATH, and OpenCode's license ships with it",
     "echo \"opencode-path $(command -v opencode)\"; "
     "echo \"opencode-license $(head -n 1 /usr/share/licenses/opencode/LICENSE)\"; "
     "echo \"opencode-version $(opencode --version)\"; "
     "echo \"rg-path $(command -v rg)\"; "
     "echo \"git-path $(command -v git)\"",
     lambda out: opencode_and_tools_installed(out)),
    ("crowbar vendor-apps installs, lists, and removes a tool as the person, from a stand-in release",
     VENDOR_APPS_CHECK,
     lambda out: vendor_apps_install_works(out), "person"),
    ("the update check keeps a stand-in tool's new release as ready, sending no notification and installing nothing",
     VENDOR_UPDATES_CHECK,
     lambda out: updates_are_ready(out)),
    ("the lab account ships with time zone suggestions off, and nothing was looked up",
     "echo \"setting $(crowbar zone-suggestions get --json | tr -d ' \\n')\"; "
     "echo \"process $(pgrep -u \"$(id -u)\" -x -f /usr/local/bin/crowbar-zone-suggestions | wc -l)\"; "
     "echo \"lookups $(grep -c -e 'looked up' -e 'time zone was not found' /var/log/crowbar-zone-suggestions/current)\"; "
     "echo \"networks $(find \"$HOME/.local/state/crowbaros\" -name zone-networks.json | wc -l)\"",
     lambda out: zone_suggestions_off(out), "person"),
    ("crowbar vendor-apps refuses to install or list as root",
     "/usr/local/bin/crowbar vendor-apps install crowbar-check-tool </dev/null 2>&1; echo \"install-rc $?\"; "
     "/usr/local/bin/crowbar vendor-apps list </dev/null 2>&1; echo \"list-rc $?\"",
     lambda out: vendor_apps_refuse_root(out)),
    ("crowbar is on PATH and describes its actions",
     "echo \"path $(command -v crowbar)\"; crowbar describe",
     lambda out: crowbar_describes_its_actions(out), "person"),
    ("crowbar sound get reads the audio graph as the person",
     f"XDG_RUNTIME_DIR=/run/user/{image.PERSON_UID} crowbar sound get --json",
     lambda out: crowbar_sound_ready(out), "person"),
    ("crowbar sound set refuses a device that PipeWire does not have",
     f"XDG_RUNTIME_DIR=/run/user/{image.PERSON_UID} crowbar sound set output 4294967295 Missing --mute true "
     "2>&1; echo \"set-rc $?\"",
     lambda out: crowbar_sound_refuses_a_missing_device(out), "person"),
    ("crowbar bluetooth get answers as the person on a machine with no adapter",
     "crowbar bluetooth get --json",
     lambda out: crowbar_bluetooth_reads_a_guest_without_an_adapter(out), "person"),
    ("crowbar bluetooth set is refused as unavailable with no adapter",
     "crowbar bluetooth set --powered true 2>&1; echo \"set-rc $?\"",
     lambda out: crowbar_bluetooth_refuses_without_an_adapter(out), "person"),
    ("crowbar network get reads the interfaces and Wi-Fi as the person",
     "crowbar network get --json",
     lambda out: crowbar_network_ready(out), "person"),
    ("crowbar network connect refuses a network that is not there",
     "crowbar network connect 'CrowbarOS boot check' 2>&1; echo \"connect-rc $?\"",
     lambda out: crowbar_network_refuses_an_absent_network(out), "person"),
    # Intentionally omits CROWBAR_THREAD_ID; thread-scoped launches route via Fulcrum and are tested there.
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
    ("over SSH, the person's act as root takes their password at the terminal, and no ask",
     ROOT_HELPER_PASSWORD_CHECK,
     lambda out: ssh_act_takes_the_persons_password(out), "person"),
    ("the root helper logs which word let the person's act run, and no password",
     f"grep ' caller=person ' /var/log/crowbar-root-helper/current | grep ' op=act:snapshots.create ' "
     "| tail -n 2 | sed 's/.* outcome=/outcome /'; "
     f"echo \"leaked $(grep -rsF -- {ROOT_HELPER_WRONG_PASSWORD} /var/log | wc -l)\"",
     lambda out: the_root_helper_logged_the_password_word_and_no_password(out)),
    ("the person runs an AppImage, its squashfs mounted through FUSE",
     APPIMAGE_CHECK,
     lambda out: person_runs_an_appimage(out), "person"),
    ("OpenCode answers through Lever against the stub Model, asks before a command, and runs it as the person once answered",
     OPENCODE_STUB_CHECK,
     lambda out: opencode_stub_turn_ok(out)),
    # su -l simulates a clean console login reading /etc/profile.d (unlike SSH); Lever serves as a launcher-started app.
    ("a console login and an app the launcher started have the person's ~/.local/bin first on one PATH",
     LEVER_PID + PERSON_IN_GUEST
     + wait_in_guest("[ -n \"$(pid)\" ]")
     + "echo \"home $h\"; "
     "su -l \"$u\" -c 'echo \"login $PATH\"'; "
     "echo \"app $(tr '\\0' '\\n' < \"/proc/$(pid)/environ\" | sed -n 's/^PATH=//p')\"",
     lambda out: a_console_login_and_an_app_share_one_path(out)),
    # Non-interactive SSH skips profile.d (uses sshd SetEnv); bash -l tests interactive SSH login shells.
    ("a command and a login shell over SSH as the person have ~/.local/bin first on the launcher's PATH",
     "echo \"home $HOME\"; echo \"command $PATH\"; bash -l -c 'echo \"login $PATH\"'",
     lambda out: ssh_has_the_persons_path(out), "person"),
    ("the launcher's session bus answers the person in their runtime directory",
     PERSON_IN_GUEST + BUS_IN_GUEST
     + wait_in_guest("p=$(bus); [ -n \"$p\" ] && [ \"$(ask \"$u\")\" = 1 ]")
     + "echo \"answer $(ask \"$u\")\"; "
     "echo \"ready $(grep -c 'The session bus answers at' /var/log/crowbar-launcher/current)\"; "
     f"stat -c 'directory %u %a' /run/user/{image.PERSON_UID}; "
     f"stat -c 'socket %u %F' {BUS_SOCKET}; "
     "awk '/^Uid:/ {print \"process\", $2, $3, $4, $5}' \"/proc/$p/status\"; "
     "echo \"parent $(readlink \"/proc/$(awk '/^PPid:/ {print $2}' \"/proc/$p/status\")/exe\")\"; "
     "tr '\\0' '\\n' < \"/proc/$p/environ\" | sed 's/^/env /'",
     lambda out: session_bus_answers(out)),
    ("a login shell as the person finds the session bus, and the shell's account's does not",
     PERSON_IN_GUEST
     + f"su -l \"$u\" -c {shlex.quote(bus_report('login-'))}; "
     f"su -l crowbar-shell -s /bin/sh -c {shlex.quote(bus_report('shell-'))}",
     lambda out: logins_find_the_session_bus(out)),
    ("a command over SSH as the person finds the session bus",
     bus_report(""),
     lambda out: ssh_finds_the_session_bus(out), "person"),
    ("only the person may connect to their session bus",
     PERSON_IN_GUEST + BUS_IN_GUEST
     + "echo \"person $(ask \"$u\")\"; echo \"root $(ask root)\"; "
     "echo \"shell $(ask crowbar-shell)\"; echo \"compositor $(ask crowbar-compositor)\"",
     lambda out: only_the_person_reaches_the_session_bus(out)),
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
     "echo \"ready $(grep -c 'The accessibility bus answers at' /var/log/crowbar-launcher/current)\"; "
     "tr '\\0' '\\n' < \"/proc/$l/environ\" | sed 's/^/env /'",
     lambda out: accessibility_bus_answers(out)),
    ("the person's buses are in a group root keeps, and the recorder refuses a program one starts for a thread",
     PERSON_IN_GUEST + BUS_IN_GUEST + A11Y_IN_GUEST
     + wait_in_guest("p=$(bus); l=$(a11y); [ -n \"$p\" ] && [ -n \"$l\" ] && d=$(pgrep -P \"$l\" -x dbus-daemon) "
                     f"&& [ -S {RECORDER_SOCKET} ]")
     + "echo \"bus $(cat \"/proc/$p/cgroup\")\"; echo \"a11y $(cat \"/proc/$l/cgroup\")\"; "
     "echo \"a11y-daemon $(cat \"/proc/$d/cgroup\")\"; "
     f"stat -c 'owner %U %n' {BUS_CGROUP} {BUS_CGROUP}/cgroup.procs {BUS_CGROUP}/cgroup.subtree_control "
     f"{BUS_CGROUP}/cgroup.threads; "
     f"echo \"writable $(find {BUS_CGROUP} -perm /022 | wc -l)\"; "
     + BUS_ASK_FROM_A_THREAD
     + "status=$(chpst -u \"$u\" env HOME=\"$h\" /usr/local/bin/crowbar record status --json 2>&1); "
     "echo \"person-rc $?\"; echo \"person-status $(printf '%s' \"$status\" | tr '\\n' ' ')\"",
     lambda out: buses_in_their_group(out)),
    # Desktop boots locked so the shell logs a drop without displaying it; send once so activation-time drops cannot hide.
    ("an app's notification reaches the shell through the person's notification service",
     PERSON_IN_GUEST + NOTIFY_IN_GUEST
     + "m=crowbar-check-$$; i=$(send \"$m\"); "
     + wait_in_guest(f"[ -n \"$i\" ] && "
                     f"grep -q \"SHELL notification dropped id=$i reason=locked\" {SHELL_LOG}")
     + "echo \"names $(info | grep -c 'string \"CrowbarOS\"')\"; "
     f"p=$(pgrep -x -f {NOTIFY_PROGRAM}); "
     "awk '/^Uid:/ {print \"process\", $2, $3, $4, $5}' \"/proc/$p/status\"; "
     # Check D-Bus activation logs rather than PPID because activated services reparent to init.
     "echo \"activated $(cat /var/log/crowbar-launcher/current /var/log/socklog/*/current 2>/dev/null | "
     "grep -c \"Successfully activated service 'org.freedesktop.Notifications'\")\"; "
     "echo \"shell-account $(id -u crowbar-shell)\"; "
     f"echo \"person-group $(getent passwd {image.PERSON_UID} | cut -d: -f4)\"; "
     f"stat -c 'directory %u %g %a' {NOTIFY_DIRECTORY}; "
     f"stat -c 'socket %u %g %a %F' {NOTIFY_DIRECTORY}/socket; "
     "echo \"sent $i\"; "
     f"echo \"dropped $(grep -c \"SHELL notification dropped id=$i reason=locked\" {SHELL_LOG})\"; "
     f"echo \"connected $(grep -c 'SHELL notifications connected uid={image.PERSON_UID}' {SHELL_LOG})\"; "
     f"echo \"words $(grep -c -e \"$m\" -e 'the body' {SHELL_LOG})\"; "
     + wait_in_guest(f"grep -q '{LEVER_HEARD_NOTIFICATION}' \"$h/{LEVER_STATE}/lever.log\"", seconds=10)
     + f"echo \"lever-heard $(grep -c '{LEVER_HEARD_NOTIFICATION}' \"$h/{LEVER_STATE}/lever.log\")\"; "
     f"echo \"lever-words $(grep -c -e \"$m\" -e 'the body' \"$h/{LEVER_STATE}/lever.log\")\"",
     lambda out: notification_reaches_the_shell(out)),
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
    # Introspect GTK backend before Settings check so GTK is live and would answer Settings if portals.conf allowed it.
    ("the portal offers apps a file picker from CrowbarOS, as the person, and only the portals Base serves",
     PORTAL_IN_GUEST
     + "echo \"chooser $(introspect org.freedesktop.impl.portal.desktop.crowbar)\"; "
     "echo \"gtk $(introspect org.freedesktop.impl.portal.desktop.gtk)\"; "
     "echo \"portal $(introspect org.freedesktop.portal.Desktop)\"; "
     "echo \"gtk-process $(proc /usr/libexec/xdg-desktop-portal-gtk)\"",
     lambda out: portal_offers_a_file_chooser(out), "person"),
    ("the portal reports the saved appearance, dark or light, and tells apps when it changes",
     PORTAL_IN_GUEST
     + "backup_appearance || exit 1; "
     + wait_in_guest("i=$(scheme); [ \"$i\" = 1 ] || [ \"$i\" = 2 ]")
     + "mkdir -p \"$d\"; dbus-monitor --session \"type='signal',interface='org.freedesktop.portal.Settings',member='SettingChanged'\" "
     "> \"$d/.portal-signals\" 2>&1 & m=$!; sleep 1; "
     "save nullkeel-dark || exit 1; " + wait_in_guest("[ \"$(scheme)\" = 1 ]", 10) + "k=$(scheme); "
     "save nullkeel-light || exit 1; " + wait_in_guest("[ \"$(scheme)\" = 2 ]", 10) + "l=$(scheme); "
     "restore_appearance || exit 1; "
     + wait_in_guest("[ \"$(scheme)\" = \"$i\" ]", 10) + "r=$(scheme); sleep 1; kill \"$m\"; "
     "echo \"had $had\"; echo \"initial $i\"; echo \"dark $k\"; echo \"light $l\"; echo \"restored $r\"; "
     "echo \"signals $(grep -o 'variant *uint32 [0-9]*' \"$d/.portal-signals\" | awk '{print $NF}' | tr '\\n' ' ')\"; "
     "rm -f \"$d/.portal-signals\"; "
     + PORTAL_SETTINGS_IN_GUEST +
     f"echo \"backend $(proc {PORTAL_BACKEND})\"; "
     "echo \"desktop $(tr '\\0' '\\n' < "
     "\"/proc/$(pgrep -u \"$(id -u)\" -x -f /usr/libexec/xdg-desktop-portal | head -n 1)/environ\" "
     "| sed -n 's/^XDG_CURRENT_DESKTOP=//p')\"",
     lambda out: portal_follows_the_appearance(out), "person"),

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
     "echo \"group $(cat \"/proc/$a/cgroup\")\"; "
     "echo \"logged $(grep -c \"The session bus, process $b, \" /var/log/crowbar-launcher/current)\"",
     lambda out: session_bus_restarted(out)),
    # Notification IDs reset to 1 after bus restart, so count total dropped lines before/after.
    ("after the bus is started again, one notification service serves it and reaches the shell",
     PERSON_IN_GUEST + NOTIFY_IN_GUEST
     + f"d=$(grep -c 'SHELL notification dropped' {SHELL_LOG}); send crowbar-check-again >/dev/null; "
     + wait_in_guest(f"[ \"$(grep -c 'SHELL notification dropped' {SHELL_LOG})\" -gt \"$d\" ]")
     + f"echo \"dropped-before $d\"; echo \"dropped-after $(grep -c 'SHELL notification dropped' {SHELL_LOG})\"; "
     f"echo \"services $(pgrep -c -x -f {NOTIFY_PROGRAM})\"; "
     "echo \"stopped $(cat /var/log/crowbar-launcher/current /var/log/socklog/*/current 2>/dev/null | "
     "grep -c 'NOTIFY the session bus went: stopping')\"",
     lambda out: notification_service_follows_the_bus(out)),
    ("the accessibility bus answers again once the bus under it is started again",
     PERSON_IN_GUEST + A11Y_IN_GUEST
     + wait_in_guest("l=$(a11y); [ -n \"$l\" ] && [ \"$(reach \"$u\")\" = 1 ] && "
                     "[ \"$(a11y_enabled \"$u\")\" = '(<true>,)' ] && "
                     f"chpst -u \"$u\" gdbus call --address {BUS_ADDRESS} --dest org.a11y.Bus "
                     "--object-path /org/a11y/bus --method org.a11y.Bus.GetAddress >/dev/null 2>&1")
     + f"echo \"address $(chpst -u \"$u\" gdbus call --address {BUS_ADDRESS} --dest org.a11y.Bus "
     "--object-path /org/a11y/bus --method org.a11y.Bus.GetAddress 2>&1)\"; "
     "echo \"enabled $(a11y_enabled \"$u\")\"; "
     "echo \"person $(reach \"$u\")\"; echo \"launcher $(a11y)\"; "
     "echo \"group $(cat \"/proc/$(a11y)/cgroup\")\"",
     lambda out: accessibility_bus_restarted(out)),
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
    ("the kernel's command line carries Base's settings", "cat /proc/cmdline",
     lambda out: set(rootfs.CFG["kernel_args"]) <= set(out.split())),
    ("NVIDIA's module is built, and not loaded without an NVIDIA card",
     "modinfo -n nvidia; cut -d' ' -f1 /proc/modules",
     lambda out: bool(out.split()) and re.search(r"/nvidia\.ko(\.\w+)?$", out.split()[0]) is not None
     and not {name.replace("-", "_") for name in rootfs.NVIDIA_MODULES} & set(out.split()[1:])),
    # Read from modprobe's configuration, as the VM's module never loads.
    ("NVIDIA's module saves video memory to the disk across suspend",
     "modprobe -c | grep '^options nvidia '; findmnt -no FSTYPE -T /var/tmp",
     lambda out: nvidia_saves_video_memory(out)),
    ("the logs, cores, and panic records are kept outside system snapshots",
     "echo \"fsroot $(findmnt -no FSROOT --mountpoint /var/log)\"; echo \"inode $(stat -c %i /var/log)\"; "
     "[ -s /var/log/crowbar-compositor/current ] && echo 'running yes'; "
     f"s=$(ls -td {STORAGE_TOP}/.crowbar-store/snapshots/*/ 2>/dev/null | head -n 1); echo \"snapshot $s\"; "
     "if [ -n \"$s\" ] && [ ! -e \"$s/var/log/crowbar-compositor\" ]; then echo 'in-snapshot no'; "
     "else echo 'in-snapshot yes'; fi",
     lambda out: logs_outside_snapshots(out)),
    ("Base has its debugging tools",
     f"for c in {' '.join(DEBUGGING_TOOLS)}; do command -v \"$c\" >/dev/null && echo \"found $c\"; done; true",
     lambda out: debugging_tools_installed(out), "person"),
    ("Base has the commands people expect on Linux",
     f"for c in {' '.join(COMMON_COMMANDS)}; do p=$(type -P \"$c\") && [ -x \"$p\" ] && echo \"found $c $p\"; done; true",
     lambda out: common_commands_installed(out), "person"),
    ("the person pings without root",
     "ping -c 1 -W 2 127.0.0.1 >/dev/null; echo \"ping-rc $?\"",
     lambda out: only(labelled(out), "ping-rc") == "0", "person"),
    ("Base has its agent CLI tools and wires git to gh",
     f"for c in {' '.join(AGENT_CLI_TOOLS)}; do command -v \"$c\" >/dev/null && echo \"found $c\"; done; "
     "git config --system --get-all credential.https://github.com.helper 2>/dev/null | sed 's/^/github-helper /'; "
     "git config --system --get-all credential.https://gist.github.com.helper 2>/dev/null | sed 's/^/gist-helper /'; "
     "git config --get user.name >/dev/null 2>&1; echo \"user-name-rc $?\"; "
     "git config --get user.email >/dev/null 2>&1; echo \"user-email-rc $?\"",
     lambda out: agent_cli_tools_and_git_gh_ready(out), "person"),
    ("Base installs the crowbaros OS skill and links it for agents",
     f"(cd {SYSTEM_SKILLS_DIR}/crowbaros && stat -c '%n %U %G %a' {' '.join(CROWBAROS_GUIDES)}) 2>/dev/null; "
     "echo \"agents-link $(readlink \"$HOME/.agents/skills/crowbaros\" 2>/dev/null)\"; "
     + wait_in_guest("[ -L \"$HOME/.config/opencode/skills/crowbaros\" ]", 10)
     + "echo \"opencode-link $(readlink \"$HOME/.config/opencode/skills/crowbaros\" 2>/dev/null)\"",
     lambda out: crowbaros_skill_installed(out), "person"),
    ("svlogd keeps the desktop's logs, and the person reads all but the root helper's",
     f"for s in {' '.join(LOGGED_SERVICES)}; do "
     "if [ -r /var/log/crowbar-$s/current ]; then echo \"reads $s\"; else echo \"denied $s\"; fi; "
     "pgrep -x -f \"svlogd -tt /var/log/crowbar-$s\" >/dev/null && echo \"svlogd $s\"; "
     "pgrep -x -f \"/usr/local/bin/crowbar-log-limit /var/log/crowbar-$s\" >/dev/null && echo \"limit $s\"; done; "
     "echo \"config $(tr '\\n' ' ' < /var/log/crowbar-shell/config | sed 's/ $//')\"; "
     "echo \"first $(head -n 1 /var/log/crowbar-compositor/current)\"; "
     "p=apps-probe-$$; timeout 5 sh -c \"echo $p > /run/crowbar-apps-output\"; "
     + wait_in_guest("grep -q \"$p\" /var/log/crowbar-apps/current", 10)
     + "echo \"apps $(grep -c \"$p\" /var/log/crowbar-apps/current)\"; "
     "cat /var/log/dmesg.log >/dev/null; echo \"dmesg $?\"; "
     "echo \"old $(ls /var/log/crowbar-*.log 2>/dev/null | grep -v '^/var/log/crowbar-apps.log$' | xargs)\"",
     lambda out: desktop_logs_kept(out), "person"),
    ("a crash leaves a core dump only root reads",
     PERSON_IN_GUEST
     + "chpst -u \"$u\" sleep 60 & p=$!; "
     + wait_in_guest("[ \"$(cat /proc/$p/comm 2>/dev/null)\" = sleep ]", 10)
     + "kill -ABRT \"$p\"; wait \"$p\"; "
     + f"kept() {{ ls {CORES}/core.\"$1\".* 2>/dev/null | grep -v '\\.part$' | head -n 1; }}; "
     + wait_in_guest("[ -n \"$(kept sleep.$p)\" ]")
     + "c=$(kept sleep.$p); "
     "echo \"person-pid $p\"; echo \"person-core $c\"; stat -c 'person-owner %U %G %a' \"$c\"; "
     "echo \"person-core-is $(head -c 4 \"$c\" | tail -c 3)\"; "
     "g=\"$u:$(id -Gn \"$u\" | tr ' ' ':')\"; "
     "if chpst -u \"$g\" head -c 4 \"$c\" >/dev/null 2>&1; then echo 'person-reads yes'; else echo 'person-reads no'; fi; "
     f"echo \"person-lists $(chpst -u \"$g\" ls {CORES} | grep -cxF \"${{c##*/}}\")\"; "
     f"s=$(sv status /var/service/{CRASHED_SERVICE} | sed -n 's/^run: [^(]*(pid \\([0-9]*\\)).*/\\1/p'); "
     "kill -ABRT \"$s\"; "
     + wait_in_guest(f"[ -n \"$(kept {CRASHED_SERVICE[:15]}.$s)\" ]")
     + f"d=$(kept {CRASHED_SERVICE[:15]}.$s); "
     "echo \"service-pid $s\"; echo \"service-core $d\"; stat -c 'service-owner %U %G %a' \"$d\"; "
     f"pid() {{ sv status /var/service/{CRASHED_SERVICE} | sed -n 's/^run: [^(]*(pid \\([0-9]*\\)).*/\\1/p'; }}; "
     + wait_in_guest("n=$(pid); [ -n \"$n\" ] && [ \"$n\" != \"$s\" ]")
     + "echo \"service-again $(pid)\"; "
     "logged() { grep -hF -e \"$c\" -e \"$d\" /var/log/socklog/everything/current | grep -c crowbar-keep-core; }; "
     + wait_in_guest("[ \"$(logged)\" -ge 2 ]")
     + "echo \"logged $(logged)\"",
     lambda out: crashes_leave_cores(out)),
    ("over SSH, the person takes a core with their password at the terminal",
     CORE_COPY_CHECK,
     lambda out: person_copies_a_core(out), "person"),
    ("the person acts as root in a copy of the system and the real one stays as it was",
     SYSTEM_COPY_CHECK,
     lambda out: a_system_copy_leaves_the_system_alone(out), "person"),
    ("a yes applies what a system copy showed, and a stop partway is on record and undone",
     SYSTEM_COPY_APPLY_CHECK,
     lambda out: a_yes_applies_what_was_shown(out), "person"),
    ("no failed kernel messages", "dmesg --level=emerg,alert,crit",
     lambda out: out.strip() == ""),
]


AFTER_A_PANIC = [
    ("the boot after a kernel panic keeps the panic's records",
     f"echo \"kept $(ls {PANIC_RECORDS} | wc -l)\"; "
     f"echo \"message $(cat {PANIC_RECORDS}/*/* | grep -cF {shlex.quote(PANIC_MESSAGE)})\"; "
     "echo \"pstore $(ls -A /sys/fs/pstore | wc -l)\"; "
     "umount /sys/fs/pstore && mount -t pstore -o nosuid,noexec,nodev pstore /sys/fs/pstore; "
     "echo \"firmware $(ls -A /sys/fs/pstore | wc -l)\"; "
     "echo \"panic $(cat /proc/sys/kernel/panic)\"",
     lambda out: panic_kept(out)),
    ("the person reads the kernel panic's last messages",
     f"echo \"message $(cat {PANIC_RECORDS}/*/* | grep -cF {shlex.quote(PANIC_MESSAGE)})\"",
     lambda out: person_reads_the_panic(out), "person"),
    ("what was applied from a system copy is still on record after a kernel panic",
     "crowbar system-copy applied --json | jq -r '[.records[:4][].state] | join(\" \")'",
     lambda out: out.strip() == SYSTEM_COPY_APPLY_LINES["states"], "person"),
]


def as_run(checks):
    return [(name, image.LAB_ACCOUNT["name"] if as_person else "root", command, ok)
            for name, command, ok, *as_person in checks]


def boot_checks():
    """Each check a booted Base must pass, as `(name, user, command, ok)`."""
    return as_run(CHECKS)


def checks_after_a_panic():
    """Each check Base must pass once it has come back from `PANIC`, as
    `(name, user, command, ok)`."""
    return as_run(AFTER_A_PANIC)


def murmuration_checks():
    return as_run([
        ("the launcher and Fulcrum share a restricted idle invitation socket",
         "set -e; s=/run/crowbar-idle/socket; test -S \"$s\"; "
         "stat -c '%U %G %a' /run/crowbar-idle \"$s\"; "
         "p=$(pgrep -u crowbar-compositor -f '^(/usr/local/bin/)?crowbar-compositor( |$)'); "
         "tr '\\0' '\\n' < \"/proc/$p/cmdline\" | grep -FxA1 -- --idle-art-socket",
         lambda out: out.splitlines() == [
             "root crowbar-compositor 750", "root crowbar-compositor 660",
             "--idle-art-socket", "/run/crowbar-idle/socket"]),
        ("Fjord starts enabled on Automatic, verifies its pack and accepts cancellation and disable",
         r"""cd /usr/local/lib/murmuration && timeout 45 python3 -I - <<'PYTHON'
import json, select, subprocess
from pathlib import Path

for name in ("LICENSE", "THIRD-PARTY.txt", "COPYRIGHT-library.html", "Fjord.json"):
    if not Path("/usr/share/licenses/murmuration", name).samefile(name):
        raise SystemExit("missing Fjord notice")
status = json.loads(subprocess.check_output(["crowbar", "idle-art", "get", "--json"]))
if (status["installed"] is not True or status["enabled"] is not True or status["profile"] != "automatic"
        or status["wake_on_mouse"] is not True
        or any(status[key] is not False for key in ("fixed", "gentle", "dim", "natural"))):
    raise SystemExit("expected a verified, enabled Fjord with the default playback choices")
manifest = subprocess.check_output(["./fjord", "inspect", "--pack", "Fjord.pack"], timeout=30)
if json.loads(manifest) != json.loads(Path("Fjord.json").read_bytes()):
    raise SystemExit("unexpected Fjord manifest")
with subprocess.Popen(["./fjord", "watch", "--desktop-v1", "--pack", "Fjord.pack"],
                      stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
    try:
        if not select.select([child.stdout], [], [], 2)[0] or child.stdout.readline(21) != b"murmuration/1 ready\n":
            raise SystemExit("invalid desktop greeting")
        tail, _ = child.communicate(timeout=2)
        if tail or child.returncode:
            raise SystemExit("failed to cancel before start")
    finally:
        if child.poll() is None:
            child.kill()
subprocess.run(["crowbar", "idle-art", "set", "--wake-on-mouse", "false"], check=True, stdout=subprocess.DEVNULL)
subprocess.run(["crowbar", "idle-art", "disable"], check=True, stdout=subprocess.DEVNULL)
manual = json.loads(subprocess.check_output(["crowbar", "idle-art", "get", "--json"]))
if manual["enabled"] is not False or manual["wake_on_mouse"] is not False:
    raise SystemExit("could not keep keyboard-only wake with automatic playback off")
print("Fjord verified and disabled")
PYTHON""",
         lambda out: out.strip() == "Fjord verified and disabled", "person"),
    ])


def murmuration_after_restart():
    return as_run([
        ("Fjord keeps manual start and keyboard-only wake across a reboot",
         "crowbar idle-art get --json | jq -e '.installed == true and .enabled == false and .wake_on_mouse == false'",
         lambda out: out.strip() == "true", "person"),
    ])
