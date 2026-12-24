"""Deep guest driver for the CrowbarOS desktop check.

`DesktopSession` sits at the seam between the scenario suite (`scenarios/`)
and the underlying VM (`guest.Guest` + `guest.Qmp`, or fake test adapters).
It owns evidence logging, guest command execution, QMP input and captures,
pixel/region comparisons, shell/Fulcrum/Lever IPC queries, and `~/.config`
backup/restore.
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


def service_log(service):
    """The guest command that prints the whole of a desktop service's log,
    oldest first, from every file svlogd keeps of it in
    `/var/log/crowbar-<service>`."""
    return (f'for f in /var/log/crowbar-{service}/@* /var/log/crowbar-{service}/current; '
            'do [ ! -f "$f" ] || cat "$f"; done')

void_base = guest.void_base
APPEARANCE_CONFIG = void_base.boot_checks_mod.APPEARANCE_CONFIG

CANVAS = {'dark': (0x08, 0x0d, 0x12), 'light': (0xf4, 0xf7, 0xf9), 'warm-paper': (0xf7, 0xf2, 0xe8)}
# Unobscured drawer-background pixel on 1280x960 (right third, below text, above footer).
DRAWER_POINT = (1250, 700)
AGENT_SUMMON = ('meta_l', 'l')
AGENT_TERMINAL_SETUP = r"printf '\033]11;#302040\007'"

# GPUI keeps presenting for ~1 s after input, so wait 3 s to settle before watching 12 s.
STILL_SETTLE = 3
STILL_WINDOW = 12
# Two frames at the guest's 60 Hz: the frame the workspace changes, or the next.
BAR_FOLLOWS = 2 * 1000 / 60

QMP_PUNCTUATION = {
    '\\': ('backslash',),
    ']': ('bracket_right',),
    '@': ('shift', '2'),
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


def canvas_fraction(rows, theme):
    samples = [row[i:i + 3] for row in rows[::8] for i in range(0, len(row), 24)]
    return sum(like(pixel, CANVAS[theme]) for pixel in samples) / len(samples)


def frames_differ(before, after, *, channels=300):
    changed = 0
    for old, new in zip(before, after, strict=True):
        if old != new:
            changed += sum(abs(a - b) > 48 for a, b in zip(old, new, strict=True))
            if changed >= channels:
                return True
    return False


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


def config_backup_script(home, backup_dir, rel_paths, restore=False, *, under=".config"):
    """Guest Python snippet that backs up or restores files and directories in the person's home.

    Preserves exact permissions for files and directory trees, and deletes
    newly created entries that did not exist before backup.
    """
    return f"""
from pathlib import Path
import json, shutil

root = Path({home!r}) / {under!r}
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


class DesktopSession:
    """Driver for one booted CrowbarOS desktop guest run."""

    def __init__(self, vm, qmp=None, evidence=None):
        self.guest = vm
        self.work = vm.work
        self.evidence = evidence or evidence_mod.EvidenceLog(self.work / 'desktop.log', separator=' — ')
        self.qmp = qmp

    @property
    def results(self):
        return self.evidence.results

    @property
    def logfile(self):
        return self.evidence.stream

    def close(self):
        try:
            if self.qmp is not None:
                try:
                    self.qmp.close()
                finally:
                    self.qmp = None
        finally:
            self.evidence.close()

    def log(self, message):
        self.evidence.log(message)

    def record(self, name, condition, detail=''):
        return self.evidence.record(name, condition, detail)

    def check(self, name, condition, detail=''):
        return self.evidence.check(name, condition, detail, fatal=True)

    def failed(self):
        return self.evidence.failed()

    def summary(self, not_evidence=False):
        return self.evidence.summary(not_evidence=not_evidence)

    def write_results(self, path):
        self.evidence.write_json(path)

    def run(self, command, timeout=20):
        self.log('guest$ ' + command)
        result = self.guest.ssh(command, check=False, timeout=timeout)
        self.log((result.stdout + result.stderr).rstrip())
        if result.returncode:
            raise RuntimeError(f'guest command exited {result.returncode}: {command}')
        return result.stdout

    def python(self, code, user=None):
        prefix = f'chpst -u {user}:{user} ' if user else ''
        return self.run(prefix + 'python3 -c ' + shlex.quote(code))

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
    def backup_config(self, rel_paths, prefix='crowbar-cfg-', *, under='.config'):
        """Back up paths under the person's config or state directory and restore them on exit.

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
            self.python(config_backup_script(home, directory, rel_paths, restore=False, under=under), person)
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
                self.python(config_backup_script(home, directory, rel_paths, restore=True, under=under), person)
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
        # Save the drawer state before raising TimeoutError because the timeout message omits it.
        try:
            (self.work / 'timeout-agent-view.json').write_text(json.dumps(self.agent_view(), indent=1))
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
        return self.wait('shell ready', lambda: self.snapshot().get('connected'))

    def click(self, x, y, *, size=(1280, 960)):
        width, height = size
        self.qmp.pointer(x / width, y / height)
        self.qmp.click()

    def click_v1(self, x, y):
        """Click coordinates on Virtual-1 when Virtual-2 (1024x768) is plugged to its right."""
        self.click(x, y, size=(1280 + 1024, 960))

    def tap(self, *keys):
        self.qmp.command('input-send-event', events=[
            {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': key}}}
            for down, chord in [(True, keys), (False, reversed(keys))] for key in chord])

    def key(self, *keys):
        for key in keys:
            self.qmp.key(key, True)
        for key in reversed(keys):
            self.qmp.key(key, False)

    def type(self, text):
        for seq in qmp_keys_for_text(text):
            self.tap(*seq)
            time.sleep(0.15)

    def button(self, down):
        self.qmp.command('input-send-event', events=[{'type': 'btn', 'data': {'down': down, 'button': 'left'}}])
        time.sleep(0.15)

    def scroll(self, x, y, direction='down', count=1, delay=0.0):
        """Scroll the mouse wheel at `(x, y)` on a 1280x960 display."""
        btn = 'wheel-down' if direction == 'down' else 'wheel-up'
        self.qmp.pointer(x / 1280, y / 960)
        for _ in range(count):
            for down in (True, False):
                self.qmp.command('input-send-event', events=[
                    {'type': 'btn', 'data': {'down': down, 'button': btn}}])
            if delay:
                time.sleep(delay)

    def shell_log(self):
        return self.guest.ssh(service_log('shell'), check=False).stdout

    def app_log(self):
        return self.guest.ssh(service_log('apps'), check=False).stdout

    def compositor_log(self):
        return self.run(service_log('compositor'))

    def lock(self):
        self.run('/etc/zzz.d/suspend/50-crowbar-lock')

    def shell_unlock(self):
        """The compositor's reply when the shell asks it to unlock."""
        return self.ask_framed(
            '/run/crowbar-trusted/compositor/control',
            '{"op":"unlock"}',
            user='crowbar-shell',
            timeout=5,
            parse_json=False,
        )

    def lock_screen_shown(self):
        """Whether Fulcrum has shown the shell's lock screen since the session
        last locked, and so given it the keyboard. Until then a locked
        session's keys reach nothing."""
        lines = self.guest.ssh(f"{service_log('compositor')} | grep -e 'session locked by=' "
                               "-e 'session unlocked' -e 'lock screen shown'", check=False).stdout.splitlines()
        return bool(lines) and 'lock screen shown' in lines[-1]

    def unlock(self, password='crowbar'):
        """The person's password, typed with nothing first, as the lock screen
        sends it to the unlock helper, once the lock screen is shown."""
        self.wait('the lock screen is shown', self.lock_screen_shown)
        self.type(password)
        self.key('ret')

    def capture(self, name, head=0):
        self.qmp.screendump(self.work / f'{name}.png', head)

    def pixel(self, name, x, y, head=0):
        """Captures a display as `name`, and returns the colour of one of its
        pixels: red, green, and blue."""
        self.capture(name, head)
        width, height, rows = guest.png_pixels(self.work / f'{name}.png')
        if not (0 <= x < width and 0 <= y < height):
            raise ValueError(f'{name}.png is {width} by {height}, and has no pixel at {x},{y}')
        return tuple(rows[y][3 * x:3 * x + 3])

    def region(self, name, x, y, width, height, head=0):
        """Read a region, including content that separates equal backgrounds."""
        self.capture(name, head)
        image_width, image_height, rows = guest.png_pixels(self.work / f'{name}.png')
        if not (0 <= x < x + width <= image_width and 0 <= y < y + height <= image_height):
            raise ValueError('screenshot region is outside the display')
        return b''.join(row[3 * x:3 * (x + width)] for row in rows[y:y + height])

    def count(self, text, log=None, service='compositor'):
        """How many lines in the guest hold `text`: of the file `log`, or,
        with none given, of a desktop service's log."""
        source = f'cat {log}' if log else service_log(service)
        result = self.guest.ssh(f'{source} | grep -c -e {shlex.quote(text)}', check=False)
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

    def crowbar_command(self, *args):
        person, home = self.person()
        return shlex.join(['chpst', '-u', f'{person}:{person}', 'env', '-i', f'HOME={home}',
                           'PATH=/usr/local/bin:/usr/bin:/bin', 'crowbar', *args])

    def appearance_command(self, *args):
        return self.crowbar_command('appearance', *args)

    def save_appearance(self, theme, reduced_motion):
        self.run(self.appearance_command('set', '--theme', theme, '--wallpaper', 'signal-feather',
                                         '--studio', 'false', '--reduced-motion', str(reduced_motion).lower()))

    def preferences(self):
        folder = shlex.quote(self.person()[1] + '/.config/crowbaros')
        read = self.appearance_command('get', '--json')
        result = self.run(f'if [ -e {folder}/appearance/active.json ]; then {read}; fi')
        return json.loads(result) if result.strip() else None

    def published_theme(self):
        person, home = self.person()
        return json.loads(self.python(f"""
from pathlib import Path
import hashlib, json, re

folder = Path({home!r}) / '.config/crowbaros/appearance'
active = json.loads((folder / 'active.json').read_bytes())
record = active['record']
if not re.fullmatch('[0-9a-f]{{64}}', record):
    raise ValueError('Invalid appearance record ID')
data = (folder / f'revision-{{record}}.json').read_bytes()
if hashlib.sha256(data).hexdigest() != record:
    raise ValueError('Damaged appearance record')
choice = json.loads(data)
if active.get('schema_version') != 2 or choice.get('schema_version') != 2:
    raise ValueError('Unsupported appearance version')
if choice['revision'] != active['revision']:
    raise ValueError('The appearance revision does not match its reference')
design = choice['design']
print(json.dumps({{'revision': choice['revision'], 'theme_id': design['theme_id'], 'colors': design['colors'],
                  'background': choice['background']['filename']}}))
""", person))

    def displays(self, request):
        """One request to the shell's display bridge, as Studio Settings
        makes it, and its reply."""
        code = ("import json, socket; s=socket.socket(socket.AF_UNIX); s.settimeout(3); "
                "s.connect('/run/crowbar-displays/socket'); "
                f"s.sendall({json.dumps(json.dumps(request) + chr(10))}.encode()); "
                "print(s.makefile('rb').readline().decode())")
        return json.loads(self.python(code, self.person()[0]))

    def clipboard(self, mime, app_class='com.crowbaros.Viewer', *, refocus=(640, 480)):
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
        # wl-paste maps a temporary surface to read the selection; click to return keyboard focus.
        self.click(*refocus)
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
        # Avoid crossing a minute boundary during the 15 s settle+watch window so the clock does not redraw.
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
        """The commits each of the shell's layers has made, by name, as the
        last of Fulcrum's reports that names it says. A report names only what
        committed since the one before."""
        reports = self.run(f"{service_log('compositor')} | grep 'commits so far' || true")
        return {name: int(count) for name, count in re.findall(r'layer crowbaros-(\w+): (\d+)', reports)}

    def reports(self):
        """How many reports Fulcrum has written."""
        return self.count('commits so far')

    def bar_drawn(self):
        """How soon the bar drew after each change to the workspaces, in ms."""
        log = self.guest.ssh(f'{service_log("compositor")} | grep "layer crowbaros-bar drew"',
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
            'compositor.log': service_log('compositor'),
            'shell.log': service_log('shell'),
            'launcher.log': service_log('launcher'),
            'unlock.log': service_log('unlock'),
            'lever.log': service_log('lever'),
            'apps.log': service_log('apps'),
            'kernel.log': 'dmesg | tail -200',
        }
        for name, command in commands.items():
            try:
                r = self.guest.ssh(command, check=False, timeout=6)
                (self.work / name).write_text(r.stdout + r.stderr)
            except (OSError, subprocess.TimeoutExpired) as error:
                (self.work / name).write_text(str(error))
        try:
            if self.qmp is None:
                self.qmp = self.guest.qmp()
            self.capture('final-or-failure')
        except (OSError, RuntimeError, ValueError) as error:
            self.log(f'Could not capture final display: {error}')
