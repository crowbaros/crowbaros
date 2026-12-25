#!/usr/bin/env python3
"""Raise each of #707's twelve asks in the windowed VM and capture each
through QEMU's screendump, since a screencopy leaves the ask out.

Boot Base with `base/void_base.py boot --window` first, with Fulcrum and the
root helper of this checkout pushed into it. The captures go in the folder
named, one PNG for each ask: all twelve at 1x over a dark desktop, three
again at 2x, and two again over a light one, as #707 lists them.

Every act on the card is fixed here, so each run shows the same words. The
person's asks are raised on Fulcrum's root helper socket as root; YOLO mode
and a root allowance are asked for as the shell asks for them, after a press
on the shell made through a tablet the guest's kernel sees as real.

Two small programs run in the guest. `HOLD` holds asks open on the root
helper's socket: it states version 2, sends each message it is given, and
stays connected until its stdin closes. `TABLET` is that tablet: it reads one
act a line, `at x y` (a fraction of the display), `press`, `release`,
`super` (held down), or `unsuper`.
"""

import argparse
import json
import struct
import zlib
import shlex
import socket
import subprocess
import sys
import time
from pathlib import Path

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import guest
from desktop_session import AGENT_SUMMON

WORK = guest.void_base.WORK
KEY = WORK / "id_ed25519"
MONITOR = WORK / "monitor.sock"
SSH_PORT = guest.void_base.CFG["ssh_port"]

ROOT_HELPER = "/run/crowbar-trusted/root-helper/compositor"
UNLOCK = "/run/crowbar-trusted/unlock/compositor"
CONTROL = "/run/crowbar-trusted/compositor/control"
SHELL = "crowbar-shell"
THREAD = "t-5c1a2e7b9d04"

HOLD = r"""
import json, socket, struct, sys
path, *messages = sys.argv[1:]
s = socket.socket(socket.AF_UNIX); s.connect(path)
def send(obj):
    b = json.dumps(obj).encode(); s.sendall(struct.pack(">I", len(b)) + b)
send({"version": 2})
n = struct.unpack(">I", s.recv(4, socket.MSG_WAITALL))[0]; s.recv(n, socket.MSG_WAITALL)
for m in messages: send(json.loads(m))
sys.stdin.read()
"""

TABLET = r"""
import fcntl, struct, sys, time
UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_ABSBIT, UI_DEV_CREATE, UI_DEV_DESTROY = 0x40045564, 0x40045565, 0x40045567, 0x5501, 0x5502
EV_SYN, EV_KEY, EV_ABS, BTN_LEFT, KEY_LEFTMETA, ABS_X, ABS_Y, MAX = 0, 1, 3, 0x110, 125, 0, 1, 32767
fd = open("/dev/uinput", "wb", buffering=0)
for evbit in (EV_KEY, EV_ABS, EV_SYN):
    fcntl.ioctl(fd, UI_SET_EVBIT, evbit)
fcntl.ioctl(fd, UI_SET_KEYBIT, BTN_LEFT)
fcntl.ioctl(fd, UI_SET_KEYBIT, KEY_LEFTMETA)
for axis in (ABS_X, ABS_Y):
    fcntl.ioctl(fd, UI_SET_ABSBIT, axis)
absmax = [0] * 64; absmax[ABS_X] = absmax[ABS_Y] = MAX
fd.write(struct.pack("80s4hi64i64i64i64i", b"crowbar-ask-captures-tablet", 3, 1, 1, 1, 0, *absmax, *([0] * 192)))
fcntl.ioctl(fd, UI_DEV_CREATE)
time.sleep(1.0)
def emit(kind, code, value):
    fd.write(struct.pack("llHHi", 0, 0, kind, code, value))
for line in sys.stdin:
    words = line.split()
    if words[0] == "at":
        emit(EV_ABS, ABS_X, int(float(words[1]) * MAX)); emit(EV_ABS, ABS_Y, int(float(words[2]) * MAX))
    elif words[0] in ("press", "release"):
        emit(EV_KEY, BTN_LEFT, 1 if words[0] == "press" else 0)
    elif words[0] in ("super", "unsuper"):
        emit(EV_KEY, KEY_LEFTMETA, 1 if words[0] == "super" else 0)
    emit(EV_SYN, 0, 0)
    time.sleep(0.05)
time.sleep(0.3)
fcntl.ioctl(fd, UI_DEV_DESTROY)
"""


def ssh_args():
    return [
        "ssh", "-p", str(SSH_PORT), "-i", str(KEY),
        "-o", f"UserKnownHostsFile={WORK / 'known_hosts'}", "-o", "StrictHostKeyChecking=no",
        "-o", "LogLevel=ERROR", "root@127.0.0.1",
    ]


def ssh(command, input=None, check=True):
    return subprocess.run(ssh_args() + [command], input=input, text=True, capture_output=True, check=check)


def monitor(command, wait=0.3):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.connect(str(MONITOR))
        sock.sendall(command.encode() + b"\n")
        time.sleep(wait)


def screendump(path):
    path = Path(path).resolve()
    path.unlink(missing_ok=True)
    monitor(f"screendump {path} -f png", wait=0.2)
    deadline = time.monotonic() + 10
    while not (path.exists() and path.stat().st_size > 0 and png_complete(path)):
        if time.monotonic() > deadline:
            raise SystemExit(f"QEMU wrote no screendump at {path}")
        time.sleep(0.1)
    return path


def png_complete(path):
    return path.read_bytes().endswith(b"IEND\xaeB`\x82")


def framed(path, request, user="root", version=1):
    """Sends one request over a framed socket in the guest and returns the reply."""
    command = guest.ask_framed(path, request, strict=True)
    if version != 1:
        command = command.replace('{"version":1}', '{"version":%d}' % version)
    if user != "root":
        command = f"chpst -u {user}:{user} {command}"
    return ssh(command).stdout.strip()


def unlock():
    framed(UNLOCK, {"op": "unlock"})
    time.sleep(1.0)


def shell_control(request):
    return framed(CONTROL, request, user=SHELL)


def as_person(command):
    person = ssh("id -nu 1003").stdout.strip()
    return ssh(f"su - {person} -c {shlex.quote(command)}")


class Held:
    """Asks held open on the root helper's socket, until `close`."""

    def __init__(self, *asks):
        script = f"python3 -c {shlex.quote(HOLD)} {ROOT_HELPER} " + " ".join(
            shlex.quote(json.dumps(ask)) for ask in asks
        )
        self.process = subprocess.Popen(
            ssh_args() + [script], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
        )

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=10)


def tablet(*acts):
    """Drives the guest's tablet through `acts`, each one line of TABLET's,
    and leaves the pointer in the display's bottom left corner, out of every
    capture."""
    ssh(f"python3 -c {shlex.quote(TABLET)}", input="\n".join(acts + ("at 0.001 0.999",)) + "\n")


def press_at(fx, fy):
    tablet(f"at {fx} {fy}", "press", "release")


def act(title, rows, sentence=None):
    act = {"title": title, "rows": [
        {"label": label, "value": value, "machine": machine} for label, value, machine in rows
    ]}
    if sentence:
        act["sentence"] = sentence
    return act


def person_ask(id, act):
    return {"op": "ask", "id": id, "caller": "person", "act": act}


def thread_ask(id, act, thread=THREAD):
    return {"op": "ask", "id": id, "caller": "thread", "thread": thread, "act": act}


REMOVE = act("Remove software", [
    ("Packages", "htop", True),
    ("Command", "/usr/bin/xbps-remove -y -- htop", True),
])
COMMAND = act("Run a command as root", [
    ("Command", "/usr/bin/rsync -aHAX --delete --exclude /var/cache/xbps --exclude /var/log "
                "--exclude /home/crowbar/.cache / /run/media/crowbar/backup-disk/system-2026-12-10", True),
    ("In", "/", True),
])
CORE = act("Copy a core dump", [
    ("Core", "core.crowbar-lever.812.1765300000", True),
    ("Program", "crowbar-lever", True),
    ("Size", "3.0 MiB (3145728 bytes)", False),
    ("Copy to", "/home/crowbar/.cache/crowbaros/cores/core.crowbar-lever.812.1765300000", True),
], sentence="Programs running as you can read the copy, the Agent among them. A core holds what its "
            "program held: one of the shell, Fulcrum, the unlock helper, or the root helper may hold your password, "
            "and one of Lever, a harness, or the keyring's daemon values from the keyring.")
RESTART = act("Restart the machine", [("Command", "/usr/bin/reboot", True)],
              sentence="The machine restarts now, and apps close without saving.")
INSTALL = act("Install software", [
    ("Packages", "ripgrep fd", True),
    ("Command", "/usr/bin/xbps-install -y -- ripgrep fd", True),
])
BATCH = {"title": "5 acts as root", "acts": [
    act("Create a snapshot", [("Label", "before-update", True)],
        sentence="A read-only snapshot of the system files. Your home is not in it."),
    act("Update all software", [
        ("Command", "/usr/bin/xbps-install -Suy xbps", True),
        ("Then", "/usr/bin/xbps-install -Suy", True),
    ]),
    act("Install software", [
        ("Packages", "ripgrep fd bat", True),
        ("Command", "/usr/bin/xbps-install -y -- ripgrep fd bat", True),
    ]),
    act("Restart a service", [
        ("Service", "sshd", True),
        ("Command", "/usr/bin/sv restart /var/service/sshd", True),
    ], sentence="The service stops and starts again."),
    act("Restart the machine", [("Command", "/usr/bin/reboot", True)],
        sentence="The machine restarts now, and apps close without saving."),
]}


def wait_ready():
    time.sleep(0.9)


def capture_person(out, name, ask_act, before=None, at=None):
    held = Held(person_ask(name, ask_act))
    try:
        time.sleep(1.2 if at is None else 0.0)
        if before:
            before()
        if at is not None:
            time.sleep(at)
        else:
            wait_ready()
        screendump(out / f"{name}.png")
    finally:
        held.close()
        time.sleep(0.5)


def capture_waiting(out, name, ask_act, tries=12):
    """The half-second wait caught about half way: several dumps soon after
    the ask shows, keeping the one whose Yes is filled nearest half."""
    best, best_gap = None, None
    for attempt in range(tries):
        held = Held(person_ask(f"{name}-{attempt}", ask_act))
        try:
            time.sleep(0.15 + 0.03 * attempt)
            path = screendump(out / f".{name}-{attempt}.png")
        finally:
            held.close()
            time.sleep(0.4)
        fill = yes_fill(path)
        gap = abs(fill - 0.5) if fill is not None else 1.0
        if best_gap is None or gap < best_gap:
            if best:
                best.unlink(missing_ok=True)
            best, best_gap = path, gap
        else:
            path.unlink(missing_ok=True)
        if best_gap < 0.15:
            break
    best.rename(out / f"{name}.png")


def yes_fill(path):
    """How far the bar along the dim Yes's foot has filled, from 0 to 1: the
    bar's length against the length of the outlined Yes's top edge, the
    rightmost outline in the lower right of the display. None when no dim
    Yes shows."""
    width, height, rows = guest.png_pixels(path)
    bar, outline = bytes((0x2F, 0xBF, 0x85)), bytes((0x26, 0x2D, 0x38))

    def runs(row, colour):
        found, start = [], None
        for x in range(width // 2, width + 1):
            here = x < width and row[x * 3:x * 3 + 3] == colour
            if here and start is None:
                start = x
            elif not here and start is not None:
                found.append((start, x - start))
                start = None
        return found

    edge = bar_run = 0
    for y in range(height // 2, height):
        outlines = [run for run in runs(rows[y], outline) if run[1] > 30]
        if outlines:
            edge = max(edge, max(outlines)[1])
        bars = runs(rows[y], bar)
        if bars:
            bar_run = max(bar_run, max(length for _, length in bars))
    return bar_run / edge if edge and bar_run else None


def surface_up():
    """Whether the Agent's surface shows, as the shell last said."""
    said = ssh(
        "grep -hE 'SHELL agent-surface up=|SHELL apps total=' /var/log/crowbar-shell.log | tail -n 1", check=False
    ).stdout
    return "up=true" in said


def surface(up):
    """Brings the Agent's surface up, or puts it away, with the summon chord."""
    for _ in range(4):
        if surface_up() == up:
            return
        monitor("sendkey " + "-".join(AGENT_SUMMON), wait=1.5)
    raise SystemExit(f"the Agent's surface did not come {'up' if up else 'down'}")


def summon():
    surface(True)


def dismiss_surface():
    surface(False)


def ask_yolo(out, name, duration):
    press_at(0.3, 0.005)
    reply = shell_control({"op": "ask_yolo_mode", "duration": duration})
    if '"ok"' not in reply:
        raise SystemExit(f"YOLO mode's ask was not raised: {reply}")
    wait_ready()
    time.sleep(0.3)
    screendump(out / f"{name}.png")
    monitor("sendkey esc", wait=0.6)


def ask_allowance(out, name):
    summon()
    press_at(0.9, 0.5)
    reply = shell_control({"op": "ask_root_allowance", "thread": THREAD})
    if '"ok"' not in reply:
        raise SystemExit(f"the root allowance's ask was not raised: {reply}")
    wait_ready()
    time.sleep(0.3)
    screendump(out / f"{name}.png")
    monitor("sendkey esc", wait=0.6)
    dismiss_surface()


def capture_thread(out, name, extra=2):
    summon()
    asks = [thread_ask(f"{name}-{n}", act, thread=f"t-5c1a2e7b9d0{n}") for n, act in
            enumerate([INSTALL, RESTART, REMOVE][: extra + 1])]
    held = Held(*asks)
    try:
        time.sleep(1.6)
        screendump(out / f"{name}.png")
    finally:
        held.close()
        time.sleep(0.5)
        dismiss_surface()


SCALES = {"1x": (1920, 1080, 120), "2x": (3840, 2160, 240)}


def display(scale):
    """Sets the display to a fixed mode, so every capture is the same size:
    1920 by 1080 at 1x, and 3840 by 2160 at 2x, the same in logical pixels."""
    width, height, scale_120 = SCALES[scale]
    name = json.loads(shell_control({"op": "outputs"}))["outputs"][0]["name"]
    reply = shell_control({
        "op": "configure_output", "name": name, "width": width, "height": height,
        "refresh": 60000, "x": 0, "y": 0, "scale": scale_120,
    })
    if '"ok"' not in reply:
        raise SystemExit(f"the display was not set to {scale}: {reply}")
    time.sleep(2.5)


LIGHT_APP = "com.crowbaros.StudioSettings.desktop"


def theme(name):
    """Sets the desktop's theme, and over a light desktop opens a light app
    behind the asks: every wallpaper is dark, so the light is in the app's
    window. Studio Settings shows nothing of the person's."""
    as_person(f"crowbar appearance set --theme {name}")
    time.sleep(2.0)
    if name == "light":
        as_person(f"crowbar apps start {LIGHT_APP}")
        time.sleep(4.0)
        monitor("sendkey meta_l-up", wait=1.5)
    else:
        windows = json.loads(as_person("crowbar windows list --json").stdout or "{}").get("windows", [])
        for window in windows:
            as_person(f"crowbar windows close {shlex.quote(str(window['id']))}")
        time.sleep(1.0 if windows else 0.0)


def drawer_place(popped):
    """Keeps the Agent's surface in its drawer, or as a window, and starts
    the shell again to take it."""
    place = json.dumps({"fraction": None, "popped": popped})
    as_person(f"printf '%s' {shlex.quote(place)} > ~/.config/crowbaros/drawer.json")
    ssh("sv restart crowbar-shell")
    time.sleep(4.0)


def window_region(path, frame):
    """How much of the popped-out Agent's surface shows at the bottom right
    of the screendump at `path`, in its pixels, inside its frame."""
    def framed(p):
        return p[1] > 150 and p[2] > 180 and p[0] < 120

    width, height, rows = guest.png_pixels(path)
    left = next(x for x in range(width // 2, width) if framed(rows[height - height // 12][x * 3:x * 3 + 3]))
    top = next(y for y in range(height // 3, height) if framed(rows[y][(width - 12) * 3:(width - 12) * 3 + 3]))
    return width - (left + frame), height - (top + frame)


def capture_narrowest(out, name, scale):
    """A thread's ask at the narrowest region Fulcrum draws one in, 240 by
    300 logical pixels: the popped-out Agent's surface moved so that only
    that much of it shows, at the display's bottom right."""
    factor = SCALES[scale][2] // 120
    width, height = SCALES[scale][0], SCALES[scale][1]
    target = (240 * factor, 300 * factor)

    def at(x, y):
        return f"at {x / width} {y / height}"

    def drag(x0, y0, x1, y1):
        tablet(at(x0, y0), "super", "press", at((x0 + x1) / 2, (y0 + y1) / 2), at(x1, y1), "release", "unsuper")

    drawer_place(True)
    try:
        summon()
        probe = out / f".{name}-region.png"
        drag(width // 2, height // 2, width - 20, height - 20)
        time.sleep(0.8)
        for _ in range(6):
            screendump(probe)
            shown = window_region(probe, 2 * factor)
            if shown == target:
                break
            x0, y0 = width - shown[0] + 20, height - shown[1] + 20
            drag(x0, y0, x0 + shown[0] - target[0], y0 + shown[1] - target[1])
            time.sleep(0.8)
        else:
            raise SystemExit(f"the Agent's surface shows {shown}, not {target}")
        probe.unlink(missing_ok=True)
        held = Held(thread_ask(name, INSTALL))
        try:
            time.sleep(1.6)
            screendump(out / f"{name}.png")
        finally:
            held.close()
            time.sleep(0.5)
    finally:
        drawer_place(False)


SHOTS = [
    "01-remove-software", "02-remove-software-waiting", "03-run-a-command", "04-copy-a-core-dump",
    "05-restart-the-machine", "06-batch-top", "07-batch-end", "08-yolo-until-off", "09-yolo-1-hour",
    "10-root-allowance", "11-thread-ask", "12-thread-ask-narrowest",
]

VARIANTS = [
    ("1x", "dark", SHOTS),
    ("2x", "dark", ["01-remove-software", "08-yolo-until-off", "12-thread-ask-narrowest"]),
    ("1x", "light", ["01-remove-software", "08-yolo-until-off"]),
]


def write_png(path, width, height, rows):
    """Writes RGB `rows`, three bytes a pixel, as a PNG."""
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + row for row in rows)
    Path(path).write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def crop(path, shot, scale):
    """Crops a capture, in place, to what the ask is about: the card over its
    dimmed display, the Agent's side of the display, or, for the narrowest,
    the corner it shows in. Sizes are logical pixels, so 1x and 2x frame the
    same."""
    factor = SCALES[scale][2] // 120
    width, height, rows = guest.png_pixels(path)
    if shot == "11-thread-ask":
        box = (width - 760 * factor, 0, 760 * factor, height)
    elif shot == "12-thread-ask-narrowest":
        box = (width - 480 * factor, height - 560 * factor, 480 * factor, 560 * factor)
    else:
        box = ((width - 1200 * factor) // 2, (height - 800 * factor) // 2, 1200 * factor, 800 * factor)
    x, y, w, h = box
    write_png(path, w, h, [rows[row][x * 3:(x + w) * 3] for row in range(y, y + h)])


def capture(out, shot, scale, name):
    if shot == "01-remove-software":
        capture_person(out, name, REMOVE)
    elif shot == "02-remove-software-waiting":
        capture_waiting(out, name, REMOVE)
    elif shot == "03-run-a-command":
        capture_person(out, name, COMMAND)
    elif shot == "04-copy-a-core-dump":
        capture_person(out, name, CORE)
    elif shot == "05-restart-the-machine":
        capture_person(out, name, RESTART)
    elif shot == "06-batch-top":
        capture_person(out, name, BATCH)
    elif shot == "07-batch-end":
        capture_person(out, name, BATCH, before=lambda: monitor("sendkey end", wait=0.2))
    elif shot == "08-yolo-until-off":
        ask_yolo(out, name, "until-off")
    elif shot == "09-yolo-1-hour":
        ask_yolo(out, name, "1-hour")
    elif shot == "10-root-allowance":
        ask_allowance(out, name)
    elif shot == "11-thread-ask":
        capture_thread(out, name)
    elif shot == "12-thread-ask-narrowest":
        capture_narrowest(out, name, scale)


TITLES = {
    THREAD: "Set up code search",
    "t-5c1a2e7b9d00": "Add fast code search to the dev setup",
}


def title_threads():
    """Tells Fulcrum the threads' titles, as the shell does for threads
    Lever lists: the guest runs no harness, so it lists none."""
    for thread, title in TITLES.items():
        reply = shell_control({"op": "thread_title", "thread": thread, "title": title})
        if '"ok"' not in reply:
            raise SystemExit(f"Fulcrum took no title for {thread}: {reply}")


def capture_all(out, only=None):
    out.mkdir(parents=True, exist_ok=True)
    title_threads()
    for scale, desktop, shots in VARIANTS:
        wanted = [shot for shot in shots if only is None or shot in only]
        if not wanted:
            continue
        display(scale)
        theme(desktop)
        for shot in wanted:
            name = f"{shot}--{scale}--{desktop}"
            capture(out, shot, scale, name)
            crop(out / f"{name}.png", shot, scale)
    display("1x")
    theme("dark")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("out", type=Path, help="the folder the captures go in")
    parser.add_argument("--only", help="names of captures, comma separated")
    parser.add_argument("--unlock", action="store_true", help="unlock the desktop first")
    args = parser.parse_args()
    if args.unlock:
        unlock()
    only = set(args.only.split(",")) if args.only else None
    capture_all(args.out, only)


if __name__ == "__main__":
    main()
