"""Deep guest driver for the CrowbarOS desktop check.

`DesktopSession` sits at the seam between the scenario suite (`scenarios/`)
and the target it drives: the VM (`guest.Guest`, whose devices are QEMU's,
over `guest.Qmp`), real hardware (`hardware.Machine`, whose devices are a
uinput keyboard and pointer and `grim`), or fake test adapters. It owns
evidence logging, command execution over SSH, input and captures,
pixel/region comparisons, shell/Fulcrum/Lever IPC queries, and `~/.config`
backup/restore. The scenarios reach the target through it alone, and never
ask which target it is.

Points come in two kinds. A point on the lab's canvas, the VM's 1280 by 960
display where the scenarios' fixed points were measured, goes to `click`,
`point`, `scroll`, `pixel`, and `region`; the target places it on its own
display (`placement`). A point found at run time on the desktop, from
Fulcrum, the shell's control socket, or a window's tree, goes to `click_at`
and `point_at`, in logical pixels.
"""
import base64
from contextlib import contextmanager
import json
import re
import shlex
import subprocess
import time

import evidence as evidence_mod
import guest

void_base = guest.void_base

# The ground of the shell's surfaces in each saved theme: the canvas of
# `apps/shell/src/theme.rs`, as red, green, and blue.
CANVAS = {'dark': (0x08, 0x0d, 0x12), 'light': (0xf4, 0xf7, 0xf9), 'warm-paper': (0xf7, 0xf2, 0xe8)}
# A point of the first display that the Agent's surface covers with its
# ground alone: in its right third, below its text and above its foot.
DRAWER_POINT = (1250, 700)
AGENT_TERMINAL_SETUP = r"printf '\033]11;#302040\007'"

# How long a desktop is given to settle, as GPUI keeps presenting for a second
# after input, and how long it is then watched.
STILL_SETTLE = 3
STILL_WINDOW = 12
# Two frames at the guest's 60 Hz: the frame the workspace changes, or the next.
BAR_FOLLOWS = 2 * 1000 / 60

QMP_PUNCTUATION = {
    '\\': ('backslash',),
    ']': ('bracket_right',),
    '#': ('shift', '3'),
    '*': ('shift', '8'),
    '(': ('shift', '9'),
    ')': ('shift', '0'),
    '^': ('shift', '6'),
    '%': ('shift', '5'),
    '<': ('shift', 'comma'),
    '>': ('shift', 'dot'),
    ' ': ('spc',),
    '-': ('minus',),
    '_': ('shift', 'minus'),
    '.': ('dot',),
    ',': ('comma',),
    '/': ('slash',),
    '?': ('shift', 'slash'),
    ';': ('semicolon',),
    ':': ('shift', 'semicolon'),
    '=': ('equal',),
    '+': ('shift', 'equal'),
    "'": ('apostrophe',),
    '"': ('shift', 'apostrophe'),
}


def like(colour, expected):
    """Whether two colours are the same to within what a renderer rounds."""
    return len(colour) == len(expected) == 3 and all(abs(a - b) <= 2 for a, b in zip(colour, expected))


def qmp_keys_for_text(text):
    """Maps plain ASCII text to QMP key chord tuples for `DesktopSession.key(*seq)`."""
    chords = []
    for ch in text:
        if ch in QMP_PUNCTUATION:
            chords.append(QMP_PUNCTUATION[ch])
        elif 'a' <= ch <= 'z' or '0' <= ch <= '9':
            chords.append((ch,))
        elif 'A' <= ch <= 'Z':
            chords.append(('shift', ch.lower()))
        else:
            raise ValueError(f'unsupported character for QMP typing: {ch!r}')
    return chords


def drawer_reached_lever_idle(view):
    """Whether the shell's Agent view snapshot shows the drawer up, connected
    to Lever, with Lever's version reported, OpenCode configured (`no_harness`
    false), and no harness process started while idle."""
    state = (view or {}).get('state') or {}
    return (
        bool((view or {}).get('drawer_up'))
        and not (view or {}).get('mark_overlay')
        and bool(state.get('configured'))
        and bool(state.get('connected'))
        and isinstance(state.get('lever_version'), str)
        and bool(state.get('lever_version'))
        and state.get('harness_started') is False
        and state.get('no_harness') is False
        and state.get('model') is None
        and state.get('turns') == []
        and state.get('mark') == 'idle'
    )


def encode_recording(frames, destination, pattern='frame-%03d.png'):
    """Turn ordered QMP captures into a short, portable motion recording."""
    subprocess.run(
        ['ffmpeg', '-hide_banner', '-loglevel', 'error', '-y',
         '-framerate', '3', '-i', str(frames / pattern),
         '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-movflags', '+faststart',
         str(destination)],
        check=True,
        timeout=60,
    )


def config_backup_script(home, backup_dir, rel_paths, restore=False):
    """Guest Python snippet that backs up or restores files/directories under `~/.config`.

    Preserves exact permissions for files and directory trees, and deletes
    newly created entries that did not exist before backup.
    """
    return f"""
from pathlib import Path
import json, shutil

root = Path({home!r}) / '.config'
backup = Path({backup_dir!r}) / 'original-config'
paths = {list(rel_paths)!r}
if {restore!r}:
    manifest = json.loads((backup / 'manifest.json').read_text())
    for rel, kind in manifest.items():
        target = root / rel
        saved = backup / 'items' / rel
        if kind is None:
            if target.is_dir() and not target.is_symlink():
                shutil.rmtree(target)
            else:
                target.unlink(missing_ok=True)
        elif kind == 'dir':
            if target.exists() or target.is_symlink():
                if target.is_dir() and not target.is_symlink():
                    shutil.rmtree(target)
                else:
                    target.unlink()
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copytree(saved, target)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(saved, target)
else:
    items = backup / 'items'
    items.mkdir(parents=True, exist_ok=True)
    manifest = {{}}
    for rel in paths:
        source = root / rel
        dest = items / rel
        if not source.exists():
            manifest[rel] = None
        elif source.is_dir():
            manifest[rel] = 'dir'
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copytree(source, dest)
        else:
            manifest[rel] = 'file'
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, dest)
    (backup / 'manifest.json').write_text(json.dumps(manifest))
"""


def display_request(request):
    """Guest Python that makes one request of the shell's display bridge and
    prints the reply."""
    return ("import json, socket; s=socket.socket(socket.AF_UNIX); s.settimeout(3); "
            "s.connect('/run/crowbar-displays/socket'); "
            f"s.sendall({json.dumps(json.dumps(request) + chr(10))}.encode()); "
            "print(s.makefile('rb').readline().decode())")


class ScenarioEvidence(evidence_mod.EvidenceLog):
    """The desktop check's evidence: each row names the scenario that
    recorded it, or holds `None` when no scenario had begun. `begun` lists
    the scenarios that began, in order, for the scorecard."""

    scenario = None

    def __init__(self, *arguments, **keywords):
        super().__init__(*arguments, **keywords)
        self.begun = []

    def begin(self, name):
        self.scenario = name
        self.begun.append(name)

    def record(self, name, condition, detail=''):
        passed = super().record(name, condition, detail)
        self.results[-1] = {'scenario': self.scenario, **self.results[-1]}
        return passed

    def skip(self, name, reason):
        super().skip(name, reason)
        self.results[-1] = {'scenario': self.scenario, **self.results[-1]}


class DesktopSession:
    """Driver for one booted CrowbarOS desktop guest run."""

    def __init__(self, vm, devices=None, evidence=None):
        # The target: SSH to it, and what it can do. A test's fake guest
        # places points as the VM does, and hides nothing.
        self.guest = vm
        self.work = vm.work
        self.placement = getattr(vm, 'placement', guest.LAB_DISPLAY)
        self.redact = getattr(vm, 'redact', lambda text: text)
        self.evidence = evidence or ScenarioEvidence(self.work / 'desktop.log', separator=' — ')
        # The keyboard, pointer, and captures, once `connect` has them.
        self.devices = devices
        # Each capture the run took, by name, and the scenario that took it.
        self.shots = {}
        # Checks the target skips, by name, each with why: on real hardware,
        # those that hold the VM's own devices to be there or not.
        self.skip_checks = {}
        # Captures the target skips, by a word in their name, each with why:
        # on real hardware, those that may show the machine's network.
        self.skip_captures = {}
        # The displays, as last read, and when.
        self._layout = (None, 0.0)
        # Whether the display may show the machine: a capture was skipped for
        # it, and none taken since.
        self.showing_the_machine = False
        # The harness behind the Agent's scenarios, when a scenario installed
        # one in place of the OpenCode Base pins: name, version, and how the
        # version was read.
        self.harness = None

    @property
    def results(self):
        return self.evidence.results

    @property
    def scenario(self):
        """The scenario whose checks are being recorded, by its name."""
        return self.evidence.scenario

    def begin_scenario(self, name):
        """Name the scenario that begins on every row recorded from now on."""
        self.evidence.begin(name)
        self.log(f'SCENARIO: {name}')

    def skip(self, name, reason):
        """A check this target cannot run, and why. It neither passes nor
        fails, and the scorecard shows it skipped."""
        self.evidence.skip(name, self.redact(str(reason)))

    def connect(self):
        """The target's keyboard, pointer, and captures."""
        self.devices = self.guest.devices(self.layout)

    def note_harness(self, name, version, how):
        """The harness the Agent's scenarios ran on, for the scorecard, when
        it is not the OpenCode Base pins."""
        self.harness = {'name': name, 'version': version, 'how': how}

    @property
    def logfile(self):
        return self.evidence.stream

    def close(self):
        try:
            if self.devices is not None:
                try:
                    self.devices.close()
                finally:
                    self.devices = None
        finally:
            self.evidence.close()

    def log(self, message):
        self.evidence.log(self.redact(message))

    def record(self, name, condition, detail=''):
        if name in self.skip_checks:
            self.skip(name, self.skip_checks[name])
            return True
        return self.evidence.record(name, condition, self.redact(detail))

    def check(self, name, condition, detail=''):
        if name in self.skip_checks:
            self.skip(name, self.skip_checks[name])
            return True
        return self.evidence.check(name, condition, self.redact(detail), fatal=True)

    def save(self, name, text):
        """Keep `text` in the run's directory as `name`, with what the target
        hides taken out."""
        (self.work / name).write_text(self.redact(text))

    def failed(self):
        return self.evidence.failed()

    def summary(self, not_evidence=False):
        return self.evidence.summary(not_evidence=not_evidence)

    def write_results(self, path):
        self.evidence.write_json(path)

    def run(self, command, timeout=20, first=None):
        """Runs a command on the target, logs what it printed, and returns
        its output. `first(output)` sees the output before it is logged, for
        output that itself names what the log must hide."""
        self.log('guest$ ' + command)
        result = self.guest.ssh(command, check=False, timeout=timeout)
        if first is not None:
            first(result.stdout)
        self.log((result.stdout + result.stderr).rstrip())
        if result.returncode:
            raise RuntimeError(f'guest command exited {result.returncode}: {command}')
        return result.stdout

    def python(self, code, user=None, first=None):
        prefix = f'chpst -u {user}:{user} ' if user else ''
        return self.run(prefix + 'python3 -c ' + shlex.quote(code), first=first)

    def ask_framed(self, path, request, user=None, timeout=10, parse_json=True, strict=None):
        """Send one 4-byte length-prefixed JSON request to a CrowbarOS Unix socket."""
        if strict is None:
            strict = parse_json
        prefix = f'chpst -u {user}:{user} ' if user else ''
        out = self.run(
            prefix + guest.ask_framed(path, request, timeout=timeout, strict=strict),
            timeout=max(timeout + 10, 20),
        )
        return json.loads(out) if parse_json else out

    @contextmanager
    def backup_config(self, rel_paths, prefix='crowbar-cfg-'):
        """Back up `~/.config/<rel>` paths as the person and restore them on exit.

        Yields the temporary directory inside the guest so callers that also
        need a scratch folder can reuse it. Only deletes the backup once
        restoration succeeds so a failed restore preserves recovery files.
        """
        person, home = self.person()
        backup_root = f'{home}/.cache'
        directory = self.python(
            f'import os, tempfile; os.makedirs({backup_root!r}, exist_ok=True); '
            f'print(tempfile.mkdtemp(prefix={prefix!r}, dir={backup_root!r}))',
            person,
        ).strip()
        try:
            self.python(config_backup_script(home, directory, rel_paths, restore=False), person)
        except BaseException:
            try:
                self.python(f'import shutil; shutil.rmtree({directory!r}, ignore_errors=True)', person)
            except Exception:
                pass
            raise
        try:
            yield directory
        finally:
            try:
                self.python(config_backup_script(home, directory, rel_paths, restore=True), person)
            except BaseException:
                self.log(f'config restore failed; backup preserved at {directory}')
                raise
            self.python(f'import shutil; shutil.rmtree({directory!r}, ignore_errors=True)', person)

    def wait(self, name, probe, timeout=40):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                value = probe()
                if value:
                    return value
            except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired):
                pass
            time.sleep(0.5)
        # What the drawer showed when it was waited for in vain, for the
        # evidence: a wait on it says only that it was not as asked.
        try:
            self.save('timeout-agent-view.json', json.dumps(self.agent_view(), indent=1))
        except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired):
            pass
        raise TimeoutError(name)

    def _shell_control(self, command, limit):
        code = ("import socket; s=socket.socket(socket.AF_UNIX); s.settimeout(3); "
                "s.connect('/run/user/1001/crowbaros-shell/control.sock'); "
                f"s.sendall({command!r}); print(s.makefile('rb').read({limit}).decode())")
        result = self.guest.ssh('chpst -u crowbar-shell:crowbar-shell python3 -c ' + shlex.quote(code),
                                check=False, timeout=6)
        return json.loads(result.stdout)

    def snapshot(self):
        return self._shell_control(b'snapshot', 65537)

    def agent_view(self):
        """The shell's view of the Agent drawer and mark, read from the
        shell's own control socket as `crowbar-shell`."""
        return self._shell_control(b'agent', 1048577)

    def ready(self):
        connected = self.wait('shell ready', lambda: self.snapshot().get('connected'))
        if hasattr(self.guest, 'hide'):
            # A target that hides each display's identity learns them before
            # anything can write one.
            try:
                self.layout()
            except (OSError, RuntimeError, subprocess.TimeoutExpired):
                pass
        return connected

    def layout(self):
        """The displays as the desktop lays them out, in logical pixels, from
        the shell's display bridge. Read without a line in the log: a click
        may read it. A drag's moves share one reading; plugging
        a display in, configuring one, and rebooting read it afresh."""
        outputs, read = self._layout
        if outputs is not None and time.monotonic() - read < 0.3:
            return outputs
        code = display_request({'op': 'outputs'})
        person = self.person()[0]
        result = self.guest.ssh(f'chpst -u {person}:{person} python3 -c ' + shlex.quote(code), check=False, timeout=10)
        try:
            outputs = json.loads(result.stdout)['outputs']
        except (ValueError, KeyError, TypeError):
            raise RuntimeError('the display bridge gave no layout: ' + (result.stdout + result.stderr).strip())
        if not outputs:
            raise RuntimeError('the desktop has no display')
        outputs = guest.logical(outputs)
        hide = getattr(self.guest, 'hide', None)
        for output in outputs if hide else ():
            hide(output.get('identity'))
        self._layout = (outputs, time.monotonic())
        return outputs

    def point(self, x, y):
        """Move the pointer to a point on the lab's canvas, which the target
        places on its first display."""
        self.devices.pointer(*self.placement.lab(x, y, layout=self.layout))

    def point_at(self, x, y):
        """Move the pointer to a point found on the desktop, in logical pixels."""
        self.devices.pointer(*self.placement.desktop(x, y, self.layout))

    def click(self, x, y):
        """Click a point on the lab's canvas, placed on the first display."""
        self.point(x, y)
        self.devices.click()

    def click_v1(self, x, y):
        """Click a point of the lab's canvas on the first display while a
        second (1024x768) is plugged in to its right. A target with one
        display places it as `click` does."""
        self.devices.pointer(*self.placement.lab(x, y, beside=1024, layout=self.layout))
        self.devices.click()

    def click_at(self, x, y):
        """Click a point found on the desktop, in logical pixels: from
        Fulcrum, the shell's control socket, or a window's tree."""
        self.point_at(x, y)
        self.devices.click()

    def click_in(self, output, x, y):
        """Click a point given within a display, in logical pixels, as
        Fulcrum's screenshot reply gives a window's place: the display's own
        place on the desktop is added."""
        display = next((o for o in self.layout() if o['name'] == output), None)
        if display is None:
            raise RuntimeError(f'the desktop has no display {output}')
        self.click_at(display['x'] + x, display['y'] + y)

    def key(self, *keys):
        for key in keys:
            self.devices.key(key, True)
        for key in reversed(keys):
            self.devices.key(key, False)

    def type(self, text):
        for seq in qmp_keys_for_text(text):
            self.key(*seq)

    def button(self, down):
        self.devices.button('left', down)
        time.sleep(0.15)

    def double_click(self):
        """Two quick clicks where the pointer is."""
        for down in (True, False, True, False):
            self.devices.button('left', down)
            time.sleep(0.05)

    def scroll(self, x, y, direction='down', count=1, delay=0.0):
        """Scroll the mouse wheel at a point on the lab's canvas."""
        btn = 'wheel-down' if direction == 'down' else 'wheel-up'
        self.point(x, y)
        for _ in range(count):
            for down in (True, False):
                self.devices.button(btn, down)
            if delay:
                time.sleep(delay)

    def plug_display(self, head, width, height):
        """Plug a display into a connector. A target that cannot says why,
        by raising `guest.Unsupported`."""
        self._layout = (None, 0.0)
        self.guest.plug_monitor(head, width, height)

    def reboot(self, program='reboot'):
        """Reboot with `program`, in the background so SSH can answer first,
        once the target is ready to come back to the same disk."""
        self._layout = (None, 0.0)
        self.guest.prepare_reboot()
        self.run(f"nohup sh -c 'sleep 1; {program}' >/dev/null 2>&1 &")

    def shell_log(self):
        return self.guest.ssh('cat /var/log/crowbar-shell.log', check=False).stdout

    def app_log(self):
        return self.guest.ssh('cat /var/log/crowbar-apps.log', check=False).stdout

    def compositor_log(self):
        return self.run('cat /var/log/crowbar-compositor.log')

    def shell_unlock(self):
        """The compositor's reply when the shell asks it to unlock."""
        return self.ask_framed(
            '/run/crowbar-trusted/compositor/control',
            '{"op":"unlock"}',
            user='crowbar-shell',
            timeout=5,
            parse_json=False,
        )

    def unlock(self, password='crowbar'):
        """The person's password, typed with nothing first, as the lock screen
        sends it to the unlock helper."""
        self.type(password)
        self.key('ret')

    def may_show_the_machine(self):
        """Whether the display may show what this target keeps out of its
        captures: a capture was skipped and none taken since, Quick Settings
        is open, or Studio Settings is, whose pages name the machine's
        network and displays. A desktop that cannot be read may. A target
        that skips no capture has nothing to keep out."""
        if self.showing_the_machine:
            return True
        if not self.skip_captures:
            return False
        try:
            log = self.guest.ssh('cat /var/log/crowbar-shell.log', check=False, timeout=6)
            if log.returncode:
                return True
            if log.stdout.rfind('SHELL quick-settings open=true') > log.stdout.rfind('SHELL quick-settings open=false'):
                return True
            return any(c.get('class') == 'com.crowbaros.StudioSettings' for c in self.snapshot().get('clients', []))
        except Exception:  # noqa: BLE001 - what cannot be read is not captured
            return True

    def capture(self, name, head=0):
        """Capture a display as `name`.png in the run's directory; `name` may
        hold a folder. A desktop that refuses a capture while it is locked,
        as Fulcrum refuses a client, has the capture recorded as skipped."""
        skipped = next((why for word, why in self.skip_captures.items() if word in name), None)
        if skipped:
            self.skip(f'capture {name}', skipped)
            self.showing_the_machine = True
            return
        path = self.work / f'{name}.png'
        path.parent.mkdir(parents=True, exist_ok=True)
        try:
            self.devices.screendump(path, head)
        except guest.CaptureRefused as refused:
            if not self.snapshot().get('locked'):
                raise
            self.skip(f'capture {name}', f'the locked desktop gives no pixels to a capture: {refused}')
            return
        self.showing_the_machine = False
        if '/' not in name:
            self.shots[name] = self.scenario

    def box(self, name, x, y, width, height, head=0):
        """A box on the lab's canvas, as the target places it in the pixels of
        the capture `name`: its left, top, width, and height there."""
        size = guest.png_pixels(self.work / f'{name}.png')[:2]
        left, top, width, height = self.placement.image((x, y, width, height), head, size, self.layout)
        if not (0 <= left < left + width <= size[0] and 0 <= top < top + height <= size[1]):
            raise ValueError(f'{name}.png is {size[0]} by {size[1]}, and has no region at '
                             f'{left},{top} {width}x{height}')
        return left, top, width, height

    def region_of(self, name, x, y, width, height, head=0):
        """The pixels of a box on the lab's canvas in the capture `name`,
        three bytes a pixel, row by row."""
        left, top, width, height = self.box(name, x, y, width, height, head)
        rows = guest.png_pixels(self.work / f'{name}.png')[2]
        return b''.join(row[3 * left:3 * (left + width)] for row in rows[top:top + height])

    def pixel_of(self, name, x, y, head=0):
        """The colour of a point on the lab's canvas in the capture `name`:
        red, green, and blue. On a display at a scale above 1, a logical
        pixel is several, and this is the first."""
        left, top, _, _ = self.box(name, x, y, 1, 1, head)
        row = guest.png_pixels(self.work / f'{name}.png')[2][top]
        return tuple(row[3 * left:3 * left + 3])

    def pixel(self, name, x, y, head=0):
        """Captures a display as `name`, and returns the colour of one of its
        pixels: red, green, and blue."""
        self.capture(name, head)
        return self.pixel_of(name, x, y, head)

    def region(self, name, x, y, width, height, head=0):
        """Read a region, including content that separates equal backgrounds."""
        self.capture(name, head)
        return self.region_of(name, x, y, width, height, head)

    def count(self, text, log='/var/log/crowbar-compositor.log'):
        """How many lines of a log in the guest hold `text`."""
        result = self.guest.ssh(f'grep -c -e {shlex.quote(text)} {log}', check=False)
        return int(result.stdout.strip() or 0)

    def person(self):
        """The person's account name and home: every app runs as it."""
        if not hasattr(self, '_person'):
            account = self.run(f'getent passwd {void_base.PERSON_UID}').split(':')
            self._person = account[0], account[5]
        return self._person

    def as_app(self, command, out):
        """Starts a command as an app would run: as the person, with their
        groups, at the ordinary Wayland socket, with its output in `out`."""
        person, home = self.person()
        self.run(f'cd {home} && setsid -f chpst -u "{person}:$(id -Gn {person} | tr " " :)" '
                 f'env -i HOME={home} PATH=/usr/local/bin:/usr/bin:/bin '
                 f'XDG_RUNTIME_DIR=/run/user/{void_base.PERSON_UID} WAYLAND_DISPLAY=wayland-0 '
                 f'{command} >{out} 2>&1 </dev/null')

    def preferences(self):
        result = self.guest.ssh(f'cat {self.person()[1]}/.config/crowbaros/appearance.json', check=False)
        return json.loads(result.stdout) if result.returncode == 0 else None

    def displays(self, request):
        """One request to the shell's display bridge, as Studio Settings
        makes it, and its reply."""
        self._layout = (None, 0.0)
        hide = getattr(self.guest, 'hide', None)

        def hide_displays(output):
            # A display plugged in mid-run is first named by this reply, so
            # its identity is hidden before the reply is logged.
            try:
                reply = json.loads(output)
            except ValueError:
                return
            for display in reply.get('outputs', []) if hide and isinstance(reply, dict) else ():
                if isinstance(display, dict):
                    hide(display.get('identity'))

        return json.loads(self.python(display_request(request), self.person()[0], first=hide_displays))

    def clipboard(self, mime, app_class='com.crowbaros.Viewer'):
        """Read the compositor's actual selection as another ordinary client."""
        person, home = self.person()
        encoded = self.python(f'''
import base64, os, subprocess
env = dict(os.environ, HOME={home!r}, XDG_RUNTIME_DIR='/run/user/{void_base.PERSON_UID}',
           WAYLAND_DISPLAY='wayland-0')
result = subprocess.run(['wl-paste', '--no-newline', '--type', {mime!r}],
                        env=env, check=True, stdout=subprocess.PIPE, timeout=12)
print(base64.b64encode(result.stdout).decode('ascii'))
''', person)
        # wl-paste's fallback reader briefly maps its own surface to receive
        # the selection. Return the keyboard with a real click after it exits.
        self.click(640, 480)
        self.wait('the app regains focus after the clipboard reader',
                  lambda: self.snapshot()['active'].get('class') == app_class)
        return base64.b64decode(encoded.strip())

    def clipboard_history(self):
        """Read Fulcrum's clipboard history over the shell's control channel."""
        return self.ask_framed(
            '/run/crowbar-trusted/compositor/control',
            '{"op":"clipboard_history"}',
            user='crowbar-shell',
            timeout=5,
        )['items']

    def probe_window(self, command, app_id, out):
        """Opens one of the probe's maximized windows as an app. A new window
        takes the keyboard, as on any desktop."""
        self.as_app(command, out)
        window = self.wait(app_id + ' maps', lambda: next((c for c in self.snapshot()['clients'] if c['class'] == app_id), None))
        self.wait(app_id + ' takes the keyboard', lambda: self.snapshot()['active']['address'] == window['address'])
        return window

    def still(self, name):
        """Once a still desktop settles, it commits nothing and draws nothing
        (#269). Fulcrum writes its report after a commit or a frame, at most
        every 5 s, so a desktop that keeps drawing adds a report in 12 s."""
        # The clock changes what the bar and the lock screen show each minute,
        # so the 15 s looked at stay within one minute.
        second = int(self.run('date +%S'))
        if second > 40:
            time.sleep(62 - second)
        time.sleep(STILL_SETTLE)
        before = self.reports()
        time.sleep(STILL_WINDOW)
        after = self.reports()
        self.check(name, after == before,
                   f'{after - before} reports in {STILL_WINDOW} s')

    def layer_commits(self):
        """The commits each of the shell's layers has made, by name, as
        Fulcrum last reported them."""
        report = self.run("grep 'commits so far' /var/log/crowbar-compositor.log | tail -1 || true")
        return {name: int(count) for name, count in re.findall(r'layer crowbaros-(\w+): (\d+)', report)}

    def reports(self):
        """How many reports Fulcrum has written."""
        return int(self.run("grep -c 'commits so far' /var/log/crowbar-compositor.log || true").strip() or 0)

    def bar_drawn(self):
        """How soon the bar drew after each change to the workspaces, in ms."""
        log = self.guest.ssh('grep "layer crowbaros-bar drew" /var/log/crowbar-compositor.log',
                             check=False).stdout
        return [float(ms) for ms in re.findall(r'drew ([\d.]+) ms after the workspaces changed', log)]

    def base_checks(self):
        """Run every Base boot check from `void_base.boot_checks()` and report each."""
        failed = []
        for name, user, command, ok in void_base.boot_checks():
            self.log(f'guest({user})$ {command}' if user != 'root' else f'guest$ {command}')
            result = self.guest.ssh(command, check=False, timeout=120, user=user)
            output = (result.stdout + result.stderr).rstrip()
            if output:
                self.log(output)
            passed = result.returncode == 0 and ok(result.stdout)
            detail = '' if passed else (f'exit {result.returncode}' if result.returncode else output)
            if not self.record(name, passed, detail):
                failed.append(name)
        if failed:
            raise AssertionError('Base boot checks failed: ' + ', '.join(failed))

    def diagnostics(self):
        commands = {
            'processes.txt': 'ps -eo pid,ppid,uid,gid,args; sv status /var/service/*',
            'compositor.log': 'cat /var/log/crowbar-compositor.log',
            'shell.log': 'cat /var/log/crowbar-shell.log',
            'launcher.log': 'cat /var/log/crowbar-launcher.log',
            'unlock.log': 'cat /var/log/crowbar-unlock.log',
            'lever.log': 'cat /var/log/crowbar-lever.log',
            'apps.log': 'cat /var/log/crowbar-apps.log',
            'kernel.log': 'dmesg | tail -200',
        }
        for name, command in commands.items():
            try:
                r = self.guest.ssh(command, check=False, timeout=6)
                (self.work / name).write_text(self.redact(r.stdout + r.stderr))
            except (OSError, subprocess.TimeoutExpired) as error:
                (self.work / name).write_text(self.redact(str(error)))
        try:
            if self.devices is None:
                self.connect()
            if self.may_show_the_machine():
                self.skip('capture final-or-failure', 'the display may show what this target keeps out of its captures')
            else:
                self.capture('final-or-failure')
        except (OSError, RuntimeError, ValueError, subprocess.SubprocessError, guest.CaptureRefused,
                guest.Unsupported) as error:
            self.log(f'Could not capture final display: {error}')
