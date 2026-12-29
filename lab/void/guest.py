"""Drives an isolated QEMU guest booted from Base's image under UEFI.

Both the compositor check and the desktop check use this module. Every run
owns a directory with its own copy of Base's disk, firmware variables, SSH
port, and Unix QMP and VNC sockets, and reaches the guest with Base's SSH key.
A run that passes deletes its disk. `disks.py` lists and releases the others.
The sockets are in a short directory of the run's own under the system's
temporary directory, since a Unix socket's path is at most 107 bytes and a
worktree's run directory can be longer than that.
"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib

if (base := str(Path(__file__).resolve().parents[2] / "base")) not in sys.path:
    sys.path.insert(0, base)

import capacity
import scratch
import vm as base_vm
import void_base

ROOT = void_base.ROOT

DISK_NAME = "disk.raw"
LOCK_NAME = "run.lock"
RECORD_NAME = "run.json"
BUILD_OPTIONS = ("--lab-account",)
LOCK_SECONDS = 5

SOCKETS_FOLDER_BYTES = scratch.SOCKET_BYTES - len("/ssh-crowbar-shell.sock.") - 16

FRAMED_CLIENT = """
import json, socket, struct, sys
strict = len(sys.argv) > 4 and sys.argv[4] == "1"
def send(message):
    s.sendall(struct.pack(">I", len(message)) + message)
def read():
    length = f.read(4)
    if len(length) < 4:
        raise EOFError("peer closed before frame length")
    size = struct.unpack(">I", length)[0]
    message = f.read(size)
    if len(message) < size:
        raise EOFError("peer closed mid-frame")
    return message
s = socket.socket(socket.AF_UNIX)
s.settimeout(float(sys.argv[3]))
try:
    s.connect(sys.argv[1])
    f = s.makefile("rb")
    send(b'{"version":1}')
    hello = read()
    if hello != b'{"version":1}':
        raise EOFError(f"unexpected version handshake: {hello!r}")
    send(sys.argv[2].encode())
    while True:
        message = read()
        try:
            parsed = json.loads(message)
        except ValueError:
            break
        if not (isinstance(parsed, dict) and "event" in parsed and "reply" not in parsed):
            break
    print(message.decode(errors="replace"))
except (OSError, EOFError) as err:
    if strict:
        print(f"{sys.argv[1]}: {err}", file=sys.stderr)
        sys.exit(1)
"""
OPEN_LEVER_STORE = """
import os, re, sys
state = os.path.realpath(sys.argv[1])
found = set()
try:
    with open(state + "/running") as marker:
        files = f"/proc/{int(marker.read())}/fd/"
    for file in os.listdir(files):
        try:
            folder, name = os.path.split(os.readlink(files + file))
        except FileNotFoundError:
            continue
        if folder == state and re.fullmatch(r"lever.*[.]sqlite", name):
            found.add(name)
except (OSError, ValueError) as error:
    sys.exit(f"no Lever is running on {state}: {error}")
if len(found) != 1:
    sys.exit(f"expected Lever to have one database open in {state}, found {sorted(found)}")
print(os.path.join(state, *found))
"""
FULCRUM_VERSION_FRAME = b'\x00\x00\x00\x0d{"version":1}'


def ask_framed(path, request, timeout=5, strict=False):
    """The guest command that sends `request` (str or dict) over a 4-byte
    framed CrowbarOS Unix socket at `path` and prints the reply.

    With `strict=False` (default), peer close or handshake rejection prints
    nothing and exits 0 (used by refusal probes). With `strict=True`, errors
    are printed to stderr and the guest command exits non-zero."""
    payload = request if isinstance(request, str) else json.dumps(request)
    return (
        f"python3 -c {shlex.quote(FRAMED_CLIENT)} "
        f"{shlex.quote(str(path))} {shlex.quote(payload)} {shlex.quote(str(timeout))} "
        f"{'1' if strict else '0'}"
    )


def ask_fulcrum(path, request, timeout=5):
    """The guest command that sends `request` to Fulcrum's socket at `path`."""
    return ask_framed(path, request, timeout=timeout)


class Qmp:
    """A QMP connection: QEMU's JSON control protocol."""

    def __init__(self, sock_path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(10)
        self.sock.connect(str(sock_path))
        self.file = self.sock.makefile("rw")
        self.read()  # greeting
        self.command("qmp_capabilities")

    def read(self):
        while True:
            line = self.file.readline()
            if not line:
                raise ConnectionError("QMP disconnected")
            message = json.loads(line)
            if "event" not in message:
                return message

    def command(self, name, **arguments):
        self.file.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
        self.file.flush()
        reply = self.read()
        if "error" in reply:
            raise RuntimeError(f"QMP {name}: {reply['error']}")
        return reply.get("return")

    def key(self, qcode, down):
        """One key goes down or up on the guest's keyboard."""
        self.command("input-send-event", events=[
            {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": qcode}}}])
        time.sleep(0.15)

    def pointer(self, x, y):
        """Moves the tablet. x and y are fractions of the whole desktop."""
        self.command("input-send-event", events=[
            {"type": "abs", "data": {"axis": "x", "value": int(x * 0x7fff)}},
            {"type": "abs", "data": {"axis": "y", "value": int(y * 0x7fff)}}])
        time.sleep(0.3)

    def click(self):
        for down in (True, False):
            self.command("input-send-event", events=[
                {"type": "btn", "data": {"down": down, "button": "left"}}])
            time.sleep(0.15)

    def screendump(self, path, head):
        path = Path(path)
        path.unlink(missing_ok=True)
        self.command("screendump", filename=str(path), device="gpu0", head=head, format="png")

    def close(self):
        self.file.close()
        self.sock.close()


def png_pixels(path):
    """The pixels of a screendump: its width, its height, and its rows, each
    the bytes of its pixels, three a pixel. It reads what QEMU writes and no
    more: eight bits a channel, RGB or RGBA, not interlaced."""
    data = Path(path).read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path} is not a PNG")
    at, packed, header = 8, b"", None
    while at < len(data):
        length, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + length]
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            packed += body
        at += 12 + length
    width, height, depth, colour, _, _, interlace = header
    if depth != 8 or colour not in (2, 6) or interlace:
        raise ValueError(f"{path}: a PNG of depth {depth}, colour type {colour}, "
                         f"interlace {interlace} is not one this reads")
    channels = 3 if colour == 2 else 4
    stride = width * channels
    raw = zlib.decompress(packed)
    rows, above = [], bytes(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind, row = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        # Undo PNG row filters (spec section 9: Sub, Up, Average, Paeth).
        if kind == 1:
            for i in range(channels, stride):
                row[i] = (row[i] + row[i - channels]) & 255
        elif kind == 2:
            row = bytearray((a + b) & 255 for a, b in zip(row, above))
        elif kind == 3:
            for i in range(stride):
                left = row[i - channels] if i >= channels else 0
                row[i] = (row[i] + ((left + above[i]) >> 1)) & 255
        elif kind == 4:
            for i in range(stride):
                left = row[i - channels] if i >= channels else 0
                corner = above[i - channels] if i >= channels else 0
                estimate = left + above[i] - corner
                near = min((abs(estimate - left), 0, left), (abs(estimate - above[i]), 1, above[i]),
                           (abs(estimate - corner), 2, corner))
                row[i] = (row[i] + near[2]) & 255
        elif kind != 0:
            raise ValueError(f"{path}: row {y} has the unknown filter {kind}")
        above = bytes(row)
        rows.append(above if channels == 3 else
                    bytes(c for i in range(0, stride, 4) for c in above[i:i + 3]))
    return width, height, rows


def build_base(log_path, build=True):
    """Build Base's image with the lab account, logging output to `log_path`,
    and return each program's digest. Without `build`, the image and the
    programs are taken as the last build left them."""
    if not build:
        lack = [path for path in (void_base.BASE_DISK, *void_base.binaries().values())
                if not path.exists()]
        if lack:
            raise RuntimeError(f"--no-build needs the last build's {lack[0]}; run without it first")
        # --no-build requires a cached image built with --lab-account so SSH login works.
    else:
        with Path(log_path).open("w") as log:
            result = subprocess.run(
                [sys.executable, void_base.HERE / "void_base.py", "build", *BUILD_OPTIONS],
                stdout=log, stderr=subprocess.STDOUT,
            )
        if result.returncode:
            raise RuntimeError(f"Base's build failed; see {log_path}")
    return {name: void_base.sha256(path) for name, path in void_base.binaries().items()}


NOT_EVIDENCE = ("NOT EVIDENCE: --no-build booted the image the last build left, which this run "
                "did not build from the files as they are now")


def add_arguments(parser):
    """The options both checks take."""
    parser.add_argument("--no-build", dest="build", action="store_false",
                        help="boot the image the last build left, to try a change to the check "
                             "itself sooner. Only a fresh build supplies evidence")


class Guest:
    """One isolated UEFI VM run on a copy of Base's disk."""

    def __init__(self, work, name, ssh_port, revision="", dirty=False):
        self.work = Path(work)
        self.name = name
        self.ssh_port = ssh_port
        self.revision = revision
        self.dirty = dirty
        self.disk = self.work / DISK_NAME
        self.nvram = self.work / "nvram.fd"
        self.pidfile = self.work / "qemu.pid"
        run = hashlib.sha256(os.fsencode(self.work.resolve())).hexdigest()[:16]
        self.sockets = Path(tempfile.gettempdir()) / f"crowbaros-{run}"
        self.qmp_sock = self.sockets / "qmp.sock"
        self.serial_log = self.work / "serial.log"
        self.known_hosts = self.work / "known_hosts"
        self.vnc = [self.sockets / f"vnc{n}.sock" for n in range(2)]
        self.key = void_base.KEY
        self.space = None
        self.lock = None
        self.recorded = {}

    @classmethod
    def create(cls, runs_dir, name):
        runs_dir = Path(runs_dir)
        runs_dir.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix=time.strftime("%Y%m%dT%H%M%S-"), dir=runs_dir))
        with socket.socket() as free_port:
            free_port.bind(("127.0.0.1", 0))
            port = free_port.getsockname()[1]
        revision = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=void_base.ROOT, text=True).strip()
        dirty = bool(subprocess.check_output(
            ["git", "status", "--porcelain"], cwd=void_base.ROOT))
        vm = cls(work, name, port, revision=revision, dirty=dirty)
        vm.record(workspace=str(work), ssh_port=port, image=str(void_base.BASE_DISK),
                  revision=revision, dirty=dirty)
        return vm

    def record(self, **facts):
        """Add `facts` to the run's record, which is always one whole JSON object."""
        self.recorded.update(facts)
        part = self.work / f"{RECORD_NAME}.part"
        part.write_text(json.dumps(self.recorded, indent=2) + "\n")
        part.replace(self.work / RECORD_NAME)

    def running(self):
        return base_vm.pid_running(self.pidfile)

    def start(self, before_boot=lambda: None):
        """Boot this run's own grown copy of Base's image through UEFI. `before_boot`
        is called once the copy is made, and nothing boots when it raises."""
        self._make_sockets_folder()
        try:
            self._take_lock()
            for path in (self.qmp_sock, self.pidfile, self.known_hosts, *self.vnc):
                path.unlink(missing_ok=True)
            self.space = capacity.reserve("guest", place=void_base.ROOT)
            self._make_disk()
            base_vm.prepare_disk(void_base.BASE_DISK, self.disk, self.nvram, void_base.CFG)
            before_boot()
            self._boot()
            if self.pidfile.exists():
                self.space.follow(int(self.pidfile.read_text()))
        except BaseException:
            self._give_back_space()
            shutil.rmtree(self.sockets, ignore_errors=True)
            raise

    def _take_lock(self):
        """Hold the run's lock until `close`. The guest inherits it, so the kernel
        keeps it while either of them lives."""
        if self.lock is None:
            self.lock = os.open(self.work / LOCK_NAME, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
        deadline = time.monotonic() + LOCK_SECONDS
        while True:
            try:
                return fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                if time.monotonic() > deadline:
                    self.close()
                    raise RuntimeError(f"Another program holds {self.work / LOCK_NAME}") from None
                time.sleep(0.05)

    def _make_disk(self):
        self.disk.unlink(missing_ok=True)
        made = os.open(self.disk, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            self.record(disk={"name": DISK_NAME, "inode": os.fstat(made).st_ino})
        finally:
            os.close(made)

    def close(self):
        """Let go of the run's lock. A guest that is still running keeps it."""
        if self.lock is not None:
            os.close(self.lock)
            self.lock = None

    def _make_sockets_folder(self):
        try:
            scratch.check_path_length(self.sockets, SOCKETS_FOLDER_BYTES)
            self.sockets.mkdir(mode=0o700, exist_ok=True)
            scratch.check_socket(self.sockets)
        except (OSError, scratch.ScratchError) as error:
            shutil.rmtree(self.sockets, ignore_errors=True)
            reason = error.strerror if isinstance(error, OSError) else error
            raise RuntimeError(f"The guest's sockets cannot go in the temporary folder: {reason}. "
                               "Set TMPDIR to a short folder you can write to") from None

    def _boot(self):
        void_base.run(
            *void_base.qemu(self.name, self.disk, self.nvram, self.ssh_port),
            # Expose one VNC head per connector so plug_monitor can hotplug a second display via SetDesktopSize.
            "-vnc", f"unix:{self.vnc[0]},display=gpu0,head=0",
            "-vnc", f"unix:{self.vnc[1]},display=gpu0,head=1",
            "-qmp", f"unix:{self.qmp_sock},server=on,wait=off",
            "-chardev", f"file,id=ser0,path={self.serial_log}", "-serial", "chardev:ser0",
            "-display", "none", "-daemonize", "-pidfile", self.pidfile,
            pass_fds=[self.lock],
        )

    def ssh_args(self, user="root"):
        control_path = base_vm.ssh_control_path(self.sockets, user) if self.sockets.is_dir() else None
        return base_vm.ssh_args(self.key, self.ssh_port, self.known_hosts, user, control_path=control_path)

    def ssh(self, command, check=True, timeout=120, user="root", input=None):
        result = subprocess.run(
            self.ssh_args(user) + [command], input=input, text=True, capture_output=True, timeout=timeout,
        )
        if check and result.returncode != 0:
            raise RuntimeError(
                f"guest command failed ({result.returncode}): {command}\n"
                f"{result.stdout}{result.stderr}"
            )
        return result

    def wait_ssh(self, timeout=180):
        # Drop any pre-reboot ControlMaster socket so the first probe dials fresh.
        base_vm.close_ssh_controls(self.sockets)

        def ready():
            try:
                return self.ssh("true", check=False, timeout=15).returncode == 0
            except subprocess.TimeoutExpired:
                return False

        base_vm.wait_for(ready, self.running, timeout, "SSH", self.serial_log, interval=2)

    def qmp(self):
        return Qmp(self.qmp_sock)

    def plug_monitor(self, head, width, height):
        """Plug a monitor into a connector by asking QEMU's VNC server for a
        desktop size. QEMU passes the size to virtio-gpu, which raises a
        hotplug event in the guest."""
        sock = socket.socket(socket.AF_UNIX)
        try:
            sock.connect(str(self.vnc[head]))
            sock.settimeout(5)
            sock.recv(12)                       # server version
            sock.sendall(b"RFB 003.008\n")
            count = sock.recv(1)[0]             # security types
            sock.recv(count)
            sock.sendall(b"\x01")               # none
            sock.recv(4)                        # security result
            sock.sendall(b"\x01")               # shared
            header = sock.recv(24)              # server init
            name_length = struct.unpack(">I", header[20:24])[0]
            sock.recv(name_length)
            # RFB SetDesktopSize (type 251): header + 1 screen rect (id, x, y, width, height, flags).
            sock.sendall(
                struct.pack(">BxHHBx", 251, width, height, 1)
                + struct.pack(">IHHHHI", 0, 0, 0, width, height, 0)
            )
            time.sleep(1)
        finally:
            sock.close()

    def _give_back_space(self):
        if self.space and not self.running():
            self.space.release()

    def stop(self):
        try:
            self._stop()
        finally:
            self._give_back_space()
            base_vm.close_ssh_controls(self.sockets)
            shutil.rmtree(self.sockets, ignore_errors=True)

    def discard_disk(self):
        """Delete the run's disk, 12 GB a run, and say whether it is gone. A
        run that passed has no use for it; one that failed keeps it, to be
        booted and looked at. A guest that did not stop keeps its disk too:
        it is still writing it."""
        if self.running():
            return False
        self.disk.unlink(missing_ok=True)
        return True

    def _stop(self):
        def fallback_quit(pid):
            try:
                qmp = self.qmp()
                try:
                    qmp.command("quit")
                finally:
                    qmp.close()
            except (OSError, RuntimeError, ValueError):
                try:
                    os.kill(pid, 15)
                except ProcessLookupError:
                    pass

        base_vm.stop_guest(
            self.pidfile,
            self.running,
            lambda: self.ssh("nohup sh -c 'sleep 1; poweroff' >/dev/null 2>&1 &", check=False, timeout=8),
            fallback_quit,
            grace_steps=150,
            fallback_steps=50,
            interval=0.2,
            sleep_fn=time.sleep,
        )
