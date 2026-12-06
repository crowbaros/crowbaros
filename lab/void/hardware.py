"""The desktop check's second target: a real machine whose disk holds a lab
build of Base, reached over SSH (#619).

The machine is named at run time, never in this repository: `CROWBAR_HARDWARE`
is its SSH destination, a host or a name in the runner's own SSH config, and
`CROWBAR_HARDWARE_KEY` the key that logs in as root, by default Base's own
`.lab/base/id_ed25519`, which every image of Base authorizes for root.

Commands and logs go over SSH, as the VM's do. The keyboard and pointer are
`uinput_driver.py`, run as root on the machine over one SSH connection. A
capture is `grim` run as the person at the person's Wayland socket, at the
display's own scale. Fixed points of the lab's canvas are placed on the
machine's first display by `Placement`.

The machine refuses to run unless its disk is a lab build that has not run the
scenarios yet: Base's boot checks set the person's password, write to the
keyring, and restart the desktop, and the scenarios count on a new disk.
Writing a fresh lab build to the disk stays outside this repository.
"""
import datetime
import json
import os
from pathlib import Path
import re
import select
import shlex
import shutil
import subprocess
import tempfile
import threading
import time
import uuid

import guest

void_base = guest.void_base

DESTINATION = 'CROWBAR_HARDWARE'
KEY = 'CROWBAR_HARDWARE_KEY'
# Only a lab image carries these (`base/host/image.sh`).
STUB_MODEL = '/usr/local/lib/crowbar-lab/stub-model.py'
BUILD_MARK = '/usr/local/lib/crowbar-lab/build.json'
# Made as a run begins, at once and once only, so a disk that has run the
# scenarios says so and two runs cannot both claim it.
RAN = '/var/lib/crowbar-lab/scenarios-ran'
DRIVER = Path(__file__).resolve().parent / 'uinput_driver.py'
EFI_GLOBAL = '8be4df61-93ca-11d2-aa0d-00e098032b8c'
# Python run as root on the machine: its next boot is the entry it booted
# from. A variable in efivarfs is its attributes, then its value.
BOOT_NEXT = f'''
import pathlib, struct
efi = pathlib.Path({{efivars!r}})
current = (efi / 'BootCurrent-{EFI_GLOBAL}').read_bytes()[4:6]
(efi / 'BootNext-{EFI_GLOBAL}').write_bytes(struct.pack('<I', 7) + current)
print('Boot%04X' % struct.unpack('<H', current))
'''

# What a log about a real machine must not hold: its addresses on the network
# and its network cards'. Loopback stays.
IPV4 = re.compile(r'\b(?!127\.)(?:\d{1,3}\.){3}\d{1,3}\b')
IPV6 = re.compile(r'(?<![\w:])(?:(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}|(?:[0-9a-f]{1,4}:)+:(?:[0-9a-f]{1,4}:?)*'
                  r'[0-9a-f]{0,4})(?![\w:])', re.I)
MAC = re.compile(r'\b[0-9a-f]{2}(?::[0-9a-f]{2}){5}\b', re.I)
# The kernel names the machine's maker and model on its `DMI:` line.
DMI = re.compile(r'DMI: .*')
# What Fulcrum's log and the kernel's say a keyboard, a mouse, or a disk is:
# its maker, its model, and its serial. What happened to it stays.
PARTS = (
    (re.compile(r'(input device added name=).*?( sysname=)'), r'\1an-input-device\2'),
    (re.compile(r'(\binput: ).*?( as /)'), r'\1an-input-device\2'),
    (re.compile(r'(\b(?:Product|Manufacturer|SerialNumber): ).*'), r'\1removed'),
    (re.compile(r'\[[^\]\n]*\]( on usb-)'), r'[a-device]\1'),
    (re.compile(r'(\bATA-\d+: ).*'), r'\1a-disk'),
    (re.compile(r'(\bDirect-Access\s+).*'), r'\1a-disk'),
)
# Words the lab itself uses, which a machine's name may share.
LAB_WORDS = {'crowbar', 'crowbaros', 'root', 'localhost', 'the', 'machine'}


class NotALabBuild(RuntimeError):
    """The machine's disk is not a lab build, so the run stops before it
    changes anything."""


class NotFresh(RuntimeError):
    """The machine's disk has run the scenarios before."""


class WrongDisk(Exception):
    """After a reboot, the machine came up on a disk that is not the one this
    run claimed. It is no `RuntimeError`, so no wait swallows it, and from
    then on nothing more runs on the machine."""


def place(value, lab, size, middle=True):
    """One coordinate of a point on the lab's canvas, on a display `size`
    logical pixels long: a point in the first third keeps its distance from
    the start, one in the last third its distance from the end, and, across
    the display (`middle`), one between its distance from the middle. Down
    the display, one in the first two thirds keeps its distance from the top,
    so a list down a window stays in order. On the lab's own display each
    stays where it is. The dock's entries, centred at the bottom, the bar's
    controls at either end, and the rows of a window below the bar land where
    they are on a display of another size."""
    if value > lab * 2 / 3:
        return size - (lab - value)
    if value < lab / 3 or not middle:
        return value
    return size / 2 + (value - lab / 2)


class Placement:
    """Where a real machine puts a point: a fixed point of the lab's canvas,
    placed on its first display; a point found on the desktop, as the VM
    does; and a box of the lab's canvas, in a capture's pixels."""

    def lab(self, x, y, beside=0, layout=None):
        outputs = layout()
        first = outputs[0]
        within = lambda value, lab, size, middle=True: min(max(place(value, lab, size, middle), 0), size - 1)
        return guest.desktop_fraction(first['x'] + within(x, guest.LAB_WIDTH, first['width']),
                                      first['y'] + within(y, guest.LAB_HEIGHT, first['height'], False), outputs)

    def desktop(self, x, y, layout):
        return guest.desktop_fraction(x, y, layout())

    def image(self, box, head, size, layout):
        """The box keeps its size, and goes where its middle is placed, kept
        within the capture: a box as big as the lab's canvas is the whole of
        a smaller display."""
        output = layout()[head]
        across, down = size[0] / output['width'], size[1] / output['height']
        x, y, width, height = box
        left = place(x + width / 2, guest.LAB_WIDTH, output['width']) - width / 2
        top = place(y + height / 2, guest.LAB_HEIGHT, output['height'], middle=False) - height / 2
        wide = min(size[0], max(1, round(width * across)))
        high = min(size[1], max(1, round(height * down)))
        return (min(max(round(left * across), 0), size[0] - wide), min(max(round(top * down), 0), size[1] - high),
                wide, high)


PLACEMENT = Placement()


def read_ppm(data):
    """The width, height, and pixels of a binary PPM, as `grim -t ppm` writes."""
    fields, at = [], 0
    while len(fields) < 4:
        while at < len(data) and data[at:at + 1].isspace():
            at += 1
        if at >= len(data):
            raise ValueError('the PPM ends in its header')
        if data[at:at + 1] == b'#':
            at = data.find(b'\n', at)
            if at < 0:
                raise ValueError('the PPM ends in its header')
            continue
        end = at
        while end < len(data) and not data[end:end + 1].isspace():
            end += 1
        fields.append(data[at:end])
        at = end
    magic, width, height, depth = fields[0], int(fields[1]), int(fields[2]), int(fields[3])
    if magic != b'P6' or depth != 255:
        raise ValueError(f'a PPM of kind {magic!r} and depth {depth} is not one this reads')
    pixels = data[at + 1:at + 1 + width * height * 3]
    if len(pixels) != width * height * 3:
        raise ValueError('the PPM ends before its pixels do')
    return width, height, pixels


class Devices:
    """A real machine's keyboard, pointer, and captures, as the session
    drives QEMU's: the uinput driver over one SSH connection, kept open, and
    `grim` as the person. A reboot ends the connection, and the next input
    makes a new one."""

    def __init__(self, machine, layout, ready_within=30, answer_within=15):
        self.machine = machine
        self.layout = layout
        self.ready_within = ready_within
        self.answer_within = answer_within
        self.process = None
        self.errors = []

    def _start(self):
        self.machine.check_disk()
        # Base loads uinput only when something asks for it.
        command = 'modprobe uinput 2>/dev/null; python3 -c ' + shlex.quote(DRIVER.read_text())
        self.process = subprocess.Popen(self.machine.ssh_args() + [command], stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
        stderr = self.process.stderr
        self.reader = threading.Thread(target=lambda: self.errors.extend(stderr), daemon=True)
        self.reader.start()
        answer = self._answer(self.ready_within)
        if answer != 'ready':
            self._stop()
            raise RuntimeError('the input driver did not start: ' + self.machine.redact(
                answer or b''.join(self.errors[-5:]).decode(errors='replace')))

    def _answer(self, timeout):
        readable, _, _ = select.select([self.process.stdout], [], [], timeout)
        if not readable:
            return ''
        return self.process.stdout.readline().decode(errors='replace').strip()

    def _stop(self):
        if self.process is None:
            return
        process, self.process = self.process, None
        try:
            process.stdin.close()
        except OSError:
            pass
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        self.reader.join(timeout=5)
        process.stdout.close()
        process.stderr.close()

    def send(self, command):
        """Send one command to the driver, and wait for its answer. A
        connection that a reboot ended is made again, once."""
        for attempt in (1, 2):
            if self.process is None or self.process.poll() is not None:
                self._stop()
                self._start()
            try:
                self.process.stdin.write(command.encode() + b'\n')
                answer = self._answer(self.answer_within)
            except OSError:
                answer = ''
            if answer == 'ok':
                return
            if answer.startswith('error'):
                raise RuntimeError(f'the input driver refused {command!r}: {answer}')
            self._stop()
        raise RuntimeError(f'the input driver did not answer {command!r}')

    def key(self, qcode, down):
        self.send(f'key {qcode} {int(down)}')
        time.sleep(0.15)

    def pointer(self, x, y):
        self.send(f'pointer {x!r} {y!r}')
        time.sleep(0.3)

    def click(self):
        for down in (True, False):
            self.button('left', down)
            time.sleep(0.15)

    def button(self, name, down):
        if name.startswith('wheel-'):
            # QEMU's wheel is a button pressed and let go; a notch is one turn.
            if down:
                self.send('wheel ' + name.split('-', 1)[1])
        else:
            self.send(f'button {name} {int(down)}')

    def screendump(self, path, head):
        outputs = self.layout()
        if head >= len(outputs):
            raise guest.Unsupported(f'the machine has {len(outputs)} display(s), and none at {head}')
        output = outputs[head]
        self.machine.check_disk()
        person = void_base.LAB_ACCOUNT['name']
        command = (f'chpst -u {person}:{person} env XDG_RUNTIME_DIR=/run/user/{void_base.PERSON_UID} '
                   f'WAYLAND_DISPLAY=wayland-0 grim -t ppm -s {output["scale"] / 120:g} '
                   f'-o {shlex.quote(output["name"])} -')
        result = subprocess.run(self.machine.ssh_args() + [command], capture_output=True, timeout=60)
        if result.returncode:
            raise guest.CaptureRefused(self.machine.redact(result.stderr.decode(errors='replace').strip()))
        guest.write_png(path, *read_ppm(result.stdout))

    def close(self):
        self._stop()


class Machine:
    """A real machine running a lab build of Base: the desktop check's target
    when it runs with `--target hardware`."""

    kind = 'hardware'
    placement = PLACEMENT

    def __init__(self, work, destination, key, checkout='', checkout_dirty=False):
        self.work = Path(work)
        self.destination = destination
        self.key = Path(key)
        # SSH's record of the machine's host key, kept outside the run's
        # directory and removed when the run ends.
        self.known_hosts = Path(tempfile.gettempdir()) / f'crowbaros-hardware-{uuid.uuid4().hex[:12]}' / 'known_hosts'
        self.checkout = checkout
        self.checkout_dirty = checkout_dirty
        # What the disk holds, once `start` has read its mark.
        self.build = None
        self.revision = ''
        self.dirty = False
        self.verified = False
        # The boot before a reboot, until the machine is seen to come back on
        # this disk; this run's claim on the disk; and why nothing more runs
        # there, once it came up on another.
        self.boot_before = None
        self.token = None
        self.wrong_disk = ''
        # Whether the run may have changed the disk: set as it claims it.
        self.touched = False
        # What else the run keeps out of what it writes: each display's
        # maker, model, and serial, once the session has read them.
        self.hidden = set()
        self._names = self._machine_names()

    @classmethod
    def create(cls, runs_dir, environment=os.environ):
        """A run's directory, for the machine the environment names."""
        destination = environment.get(DESTINATION, '').strip()
        if not destination:
            raise SystemExit(f'Name the machine in {DESTINATION}: its SSH destination, a host or a name in '
                             'your SSH config. Its disk must hold a freshly written lab build.')
        key = Path(environment.get(KEY) or void_base.KEY)
        if not key.exists():
            raise SystemExit(f'No SSH key at {key}: set {KEY}, or build Base once for its key')
        runs_dir = Path(runs_dir)
        runs_dir.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix=time.strftime('%Y%m%dT%H%M%S-hardware-'), dir=runs_dir))
        checkout = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=void_base.ROOT, text=True).strip()
        dirty = bool(subprocess.check_output(['git', 'status', '--porcelain'], cwd=void_base.ROOT))
        # The run's record names no machine: only that it ran on one.
        (work / 'run.json').write_text(json.dumps({
            'workspace': str(work), 'target': cls.kind, 'checkout': checkout, 'checkout_dirty': dirty,
        }, indent=2) + '\n')
        return cls(work, destination, key, checkout, dirty)

    def _machine_names(self):
        """The machine's own names, as SSH resolves the destination: each is
        kept out of what the run writes."""
        names = {self.destination}
        try:
            config = subprocess.run(['ssh', '-G', self.destination], capture_output=True, text=True, timeout=10)
            names |= {line.split(None, 1)[1].strip() for line in config.stdout.splitlines()
                      if line.startswith('hostname ')}
        except (OSError, subprocess.TimeoutExpired):
            pass
        for name in list(names):
            if not IPV4.fullmatch(name):
                names |= {name.split('.', 1)[0]} | ({name.split('.', 1)[1]} if '.' in name else set())
        return sorted((n for n in names if n and n.lower() not in LAB_WORDS), key=len, reverse=True)

    def hide(self, identity):
        """Keep a display's identity, its maker, model, and serial, out of
        what the run writes."""
        if identity and identity.strip():
            self.hidden.add(identity.strip())

    def redact(self, text):
        """`text` with the machine's names and every network address in it
        replaced, for what the run logs and saves."""
        for name in self._names:
            text = re.sub(r'(?<![\w-])' + re.escape(name) + r'(?![\w-])', 'the-machine', text, flags=re.I)
        text = text.replace(str(self.key), 'the-ssh-key')
        for identity in sorted(self.hidden, key=len, reverse=True):
            text = text.replace(identity, 'the-display')
        text = DMI.sub("DMI: the machine's model", text)
        for part, hidden in PARTS:
            text = part.sub(hidden, text)
        text = MAC.sub('xx:xx:xx:xx:xx:xx', text)
        text = IPV6.sub('an-ipv6-address', text)
        return IPV4.sub('an-ipv4-address', text)

    def ssh_args(self, user='root'):
        self.known_hosts.parent.mkdir(mode=0o700, exist_ok=True)
        return ['ssh', '-i', str(self.key), '-o', 'IdentitiesOnly=yes', '-o', 'BatchMode=yes',
                '-o', 'ConnectTimeout=10', '-o', 'ServerAliveInterval=5', '-o', 'ServerAliveCountMax=3',
                # A freshly written disk has new host keys, so each run keeps its own.
                '-o', 'StrictHostKeyChecking=accept-new', '-o', f'UserKnownHostsFile={self.known_hosts}',
                '-o', 'HashKnownHosts=yes',
                '-o', 'GlobalKnownHostsFile=/dev/null', '-o', 'LogLevel=ERROR', f'{user}@{self.destination}']

    def ssh(self, command, check=True, timeout=120, user='root', input=None):
        if self.wrong_disk:
            raise WrongDisk(self.wrong_disk)
        if self.boot_before is not None:
            # Once the machine has booted again, the first command it answers
            # finds this run's own claim on the disk, or nothing more runs
            # there. Until it answers, the command is not run, and the caller
            # sees the connection fail.
            booted = self._run('cat /proc/sys/kernel/random/boot_id', 15)
            if booted.returncode:
                return self._failed(command, booted, check)
            if booted.stdout.strip() != self.boot_before:
                claim = self._run(f'cat {BUILD_MARK} >/dev/null && cat {RAN}/begun', 15)
                if claim.returncode == 255:
                    return self._failed(command, claim, check)
                if claim.returncode or claim.stdout.strip() != self.token:
                    self.wrong_disk = ('after a reboot the machine came up on a disk that is not the lab build '
                                       'this run claimed, so nothing more runs there')
                    raise WrongDisk(self.wrong_disk)
                self.boot_before = None
        result = self._run(command, timeout, user, input)
        if check and result.returncode != 0:
            raise RuntimeError(self.redact(f'machine command failed ({result.returncode}): {command}\n'
                                           f'{result.stdout}{result.stderr}'))
        return result

    def _failed(self, command, result, check):
        """What the caller of `ssh` gets when its command did not run."""
        if check:
            raise RuntimeError(self.redact(f'the machine did not run: {command}\n{result.stderr}'))
        return result

    def _run(self, command, timeout, user='root', input=None):
        return subprocess.run(self.ssh_args(user) + [command], input=input, text=True, capture_output=True,
                              timeout=timeout)

    def reachable(self, timeout=15):
        try:
            return self._run('true', timeout).returncode == 0
        except subprocess.TimeoutExpired:
            return False

    def wait_ssh(self, timeout=180):
        deadline = time.monotonic() + timeout
        while not self.reachable():
            if time.monotonic() > deadline:
                raise RuntimeError(f'the machine did not answer SSH in {timeout} s')
            time.sleep(2)

    def start(self):
        """Reach the machine, refuse a disk that is not a fresh lab build,
        and mark the disk as having begun a run. Nothing on the machine
        changes before the disk has passed."""
        self.wait_ssh()
        if self.ssh(f'test -f {STUB_MODEL}', check=False).returncode:
            raise NotALabBuild(f"the machine's disk is not a lab build: it has no {STUB_MODEL}, which only "
                               'images built with --lab-account carry. Write a fresh lab build to it')
        account = self.ssh(f'getent passwd {void_base.PERSON_UID}', check=False).stdout.split(':')[0]
        if account != void_base.LAB_ACCOUNT['name']:
            raise NotALabBuild(f"the machine's person is not the lab account `{void_base.LAB_ACCOUNT['name']}`, "
                               "and Base's boot checks would change their password and keyring")
        try:
            build = json.loads(self.ssh(f'cat {BUILD_MARK}', check=False).stdout)
            commit, dirty, built, programs = build['commit'], build['dirty'], build['built'], build['programs']
            if not (isinstance(commit, str) and isinstance(dirty, bool) and isinstance(programs, dict)):
                raise TypeError(build)
        except (ValueError, KeyError, TypeError):
            raise NotALabBuild(f"the machine's disk has no mark of the build it holds at {BUILD_MARK}: it is "
                               'a lab build from before builds carried one. Write a fresh lab build to it')
        self.ssh(f'mkdir -p {os.path.dirname(RAN)}')
        # One mkdir claims the disk: a second run's fails. From here the run
        # may have changed the disk, even if SSH loses the answer.
        self.touched = True
        claimed = self.ssh(f'mkdir {RAN}', check=False)
        if claimed.returncode == 255:
            raise RuntimeError(self.redact('the machine did not answer whether it was claimed: '
                                           + claimed.stderr.strip()))
        if claimed.returncode:
            # The mkdir made nothing.
            self.touched = False
            if self.ssh(f'test -d {RAN}', check=False).returncode:
                raise RuntimeError(self.redact(f'could not claim the disk at {RAN}: {claimed.stderr.strip()}'))
            raise NotFresh("the machine's disk has run the scenarios before, and they count on a new disk. "
                           'Write a fresh lab build to it')
        stamp = datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
        self.token = f'{stamp} {uuid.uuid4().hex}'
        self.ssh(f'echo {shlex.quote(self.token)} > {RAN}/begun')
        self.build, self.revision, self.dirty, self.verified = build, commit, dirty, True

    def describe(self):
        """The build the disk holds, for the run's log."""
        build = self.build
        changes = ', with changes that were not committed' if build['dirty'] else ''
        return f"The machine's disk holds the lab build of {build['commit']}{changes}, built {build['built']}"

    def running(self):
        """Whether the run may read the machine's logs: only once it has
        passed as a lab build, never once it came up on another disk, and
        while it answers."""
        if not self.verified or self.wrong_disk:
            return False
        try:
            # After a reboot, this settles whether the machine is on this
            # run's disk before anything reads it.
            return self.ssh('true', check=False, timeout=10).returncode == 0
        except (WrongDisk, subprocess.TimeoutExpired):
            return False

    def check_disk(self):
        """Raise `WrongDisk` if the machine came up on another disk after a
        reboot, before anything connects to it other than by `ssh`."""
        if self.wrong_disk or self.boot_before is not None:
            # A machine that does not answer yet is no machine to connect to.
            self.ssh('true', timeout=15)

    def devices(self, layout):
        return Devices(self, layout)

    def plug_monitor(self, head, width, height):
        raise guest.Unsupported('real hardware has no display a program can plug in')

    def prepare_reboot(self):
        """Have the firmware boot this disk once more: its next boot is the
        boot entry it booted from. A real machine may boot another disk by
        default."""
        self.ssh('{ grep -q " /sys/firmware/efi/efivars efivarfs " /proc/mounts '
                 '|| mount -t efivarfs efivarfs /sys/firmware/efi/efivars; } && '
                 'python3 -c ' + shlex.quote(BOOT_NEXT.format(efivars='/sys/firmware/efi/efivars')))
        self.boot_before = self.ssh('cat /proc/sys/kernel/random/boot_id').stdout.strip()

    def stop(self):
        """The machine stays up, to be looked at; only SSH's record of it goes."""
        shutil.rmtree(self.known_hosts.parent, ignore_errors=True)

    def discard_disk(self):
        """The disk is the machine's own, and the next run needs it written
        afresh: it is never discarded here."""
        return False
