#!/usr/bin/env python3
"""The real Agent drawer, Lever and Fulcrum on a private display, driven one step at a time.

  live_session.py up                     build, then start a session with a scripted harness
  live_session.py up --harness claude    start it with real Claude Code, signed in (see `accounts`)
  live_session.py press new-thread       act, then `look` to see the result
  live_session.py do new 'send "Hello"' 'wait idle' look
                                         take several steps in one call
  live_session.py reload                 build again and swap the programs, keeping the threads
  live_session.py down                   stop

Real harnesses spend the quota of the person they are signed in as.
"""
import argparse
from collections import Counter
from contextlib import contextmanager, suppress
import ctypes
from dataclasses import replace
from datetime import datetime, timezone
import hashlib
import itertools
import json
import os
from pathlib import Path
import queue
import re
import selectors
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import live_accounts
import live_compare
from live_input import Input
import live_picture
import live_tree

ROOT = Path(__file__).resolve().parents[2]
SESSIONS = ROOT / '.lab/live'
PROGRAMS = ROOT / 'target/debug'
FULCRUM = ROOT / 'compositor/target/debug'
ASSETS = (ROOT / 'apps/shell/assets', ROOT / 'libs/crowbar-theme', ROOT / 'base/desktop/themes')
SIZE = '1280x800'
HOME = Path('/home/person')
PERSON = 1003
RUNTIME = Path(f'/run/user/{PERSON}')
APPS_SOCKET = RUNTIME / 'wayland-0'
APPS = Path('/usr/share/applications')
LOCAL_APPS = Path('/usr/local/share/applications')
LEVER_SETTINGS = ROOT / 'apps/lever-settings/packaging/com.crowbaros.LeverSettings.desktop'
LAUNCHER_SOCKET = Path('/run/crowbar-launch/socket')
UNUSED = (*(f'/usr/bin/{name}' for name in ('dbus-daemon', 'dbus-broker', 'dbus-broker-launch', 'dbus-launch',
                                              'gnome-keyring-daemon')),
          '/usr/lib/at-spi-bus-launcher', '/usr/libexec/at-spi-bus-launcher')
LOCAL_PROGRAMS = Path('/usr/local/bin')
INSTALLED = ('crowbar-launcher', 'crowbaros-lever-settings')
DISPLAY = Path('/run/display')
WATCHER = Path('/run/watcher')
INSIDE = Path('/session')
SCRIPT = Path(__file__).with_name('live_script.json')
CLOCK = Path(__file__).with_name('live_clock.c')
LAUNCHER = Path(__file__).with_name('live_launcher.c')
STUB = 'stub'
AGENT_WINDOW = 'com.crowbaros.Agent'
SHOWN = 'agent surface shown '
THEMED = 'SHELL theme='
WATCHED = {'fulcrum': FULCRUM / 'crowbar-compositor', 'launcher': PROGRAMS / 'crowbar-launcher',
           'lever': PROGRAMS / 'crowbar-lever',
           'shell': PROGRAMS / 'crowbaros-shell'}
SETTINGS = PROGRAMS / 'crowbaros-lever-settings'
TOOLS = ('bwrap', 'sway', 'grim', 'xkbcli', 'cc')
IDLE_LIMIT = 2 * 3600
STEP_LIMIT = 20
START_LIMIT = 60
APPEAR_LIMIT = 3
STILL = 0.25
HOLD_OTHERS = 'filter', 'share-target:', 'thread:'
STRIPS = 'resize', 'resize-threads'
DOUBLE_CLICK = 0.45
SCROLL = 'Scroll to it, or start with a larger --size'
UNCOVER = 'Close what is over it first, as with: key escape'
BAR = 12
TICK = 1.1
DRAFT_LIMIT = 3
SUMMON_LIMIT = 0.5
APP_STARTS = 0.5
LIST_OPENS = 0.1
ERROR_CLEARS = 1
MOST_FRAMES = 400
SESSION_NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9._-]*')
NEW_KEYRING = 1
KEYCTL = {'x86_64': 250, 'aarch64': 219}
FIRST_MINUTE = datetime(2026, 1, 5, 9, 41, tzinfo=timezone.utc)
SECONDS = {'s': 1, 'm': 60, 'h': 3600, 'd': 86400}
HIDDEN_BUS = 'unix:path=/nonexistent'
OUTER = {'PATH': '/usr/local/bin:/usr/bin:/bin'}
HOLDS = ('models', 'turn')
STEPS = (
    ('look', '?name', 'say what the app in front, or else the drawer, shows, and capture it'),
    ('shot', '?name', 'capture the whole display once it is still'),
    ('state', '*names', "print fields of the drawer's state, or save all of it"),
    ('press', 'control', 'click a control by the ID or the name `look` lists'),
    ('hover', 'control', 'put the pointer on a control'),
    ('click', 'x y', 'click a point of the display'),
    ('move', 'x y', 'move the pointer to a point of the display'),
    ('drag', 'x y to_x to_y', 'drag from one point of the display to another'),
    ('scroll', 'x y notches', 'turn the wheel at a point; positive is down'),
    ('key', '+chords', 'press keys, such as super+l, ctrl+shift+l or escape'),
    ('type', 'text', 'type on the keyboard; \\n is a line break, typed as Shift+Enter'),
    ('new', '', 'open the drawer at an empty new thread'),
    ('send', 'text', 'type a message, press Enter and wait until Lever has it'),
    ('wait', 'what *value', 'wait for the last turn: idle, request or text <words>; or for control <id or name>, gone <id or name>, window <app id> or state <field> <value>'),
    ('motion', 'seconds *then', 'take a step, and say how content moved from its start until these seconds after it'),
    ('clock', 'ahead', "move a scripted session's clock ahead, as in 90s, 30m, 1h or 2d"),
    ('theme', 'name', "use a theme, such as nullkeel-light, in the shell and the apps"),
    ('text-size', 'px', 'set the size of body text everywhere, from 11 to 20'),
    ('hold', 'point', 'make the scripted harness wait at models or turn'),
    ('release', 'point', 'let it go on'),
    ('logs', '?lines', 'print what Lever, the shell, Fulcrum and the harness logged since the last time'),
    ('restart', '+programs', 'restart lever, shell or launcher, keeping the threads'),
    ('run', 'command', "run a shell command where the harness runs, and print what it says"),
    ('app', 'command', "start an app on the session's desktop, in place of the last one"),
)
WAITS = {'idle': 0, 'request': 0, 'window': 1, 'text': 1, 'control': 1, 'gone': 1, 'state': 2}


class Cancelled(Exception):
    pass


@contextmanager
def time_limit(seconds, what):
    """Raises TimeoutError after `seconds`. Inside another limit, the nearer one holds."""
    outer = signal.getitimer(signal.ITIMER_REAL)[0]
    if outer and outer <= seconds:
        yield
        return

    def expired(*_):
        raise TimeoutError(f'{what} took longer than {seconds:g} s')

    began = time.monotonic()
    before = signal.signal(signal.SIGALRM, expired)
    signal.setitimer(signal.ITIMER_REAL, seconds)
    try:
        yield
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, before)
        if outer:
            signal.setitimer(signal.ITIMER_REAL, max(outer - (time.monotonic() - began), 0.001))


def ask_shell(path, about):
    with socket.socket(socket.AF_UNIX) as link:
        link.connect(str(path))
        link.sendall(about)
        data = b''
        while chunk := link.recv(65536):
            data += chunk
    return json.loads(data)


def ask_launcher(request):
    """What Base's launcher answers the shell."""
    with socket.socket(socket.AF_UNIX) as link, link.makefile('r') as lines:
        link.connect(str(LAUNCHER_SOCKET))
        link.sendall(json.dumps(request).encode() + b'\n')
        answer = json.loads(lines.readline())
    if not answer.get('ok'):
        raise RuntimeError(f"The launcher refused it: {answer.get('error')}")
    return answer


def shortened(text, limit):
    text = ' ⏎ '.join(line for line in text.splitlines() if line.strip())
    return text if len(text) <= limit else text[:limit] + f'… ({len(text)} characters)'


def covering(controls, target):
    """The ID of what would take a press on a control of the drawer in its place, or None.

    The drawer lists its controls in the order it draws them. Its last own one is the strip that resizes it. What comes
    after belongs to a menu or panel that takes every press on the drawer, also beside itself.
    """
    at = controls.index(target)
    strip = max((place for place, control in enumerate(controls) if control['id'] in STRIPS), default=len(controls))
    if at <= strip < len(controls) - 1:
        return controls[strip + 1]['id']
    x, y = target['x'] + target['w'] / 2, target['y'] + target['h'] / 2
    return next((control['id'] for control in controls[at + 1:] if not control['id'].startswith(HOLD_OTHERS)
                 and control['x'] <= x < control['x'] + control['w'] and control['y'] <= y < control['y'] + control['h']), None)


def waiting_requests(turn):
    return [request for request in turn.get('requests') or () if request.get('state') == 'waiting']


def summary(view):
    """The drawer in a few lines: what it shows, its last turn, and anything it says beside them."""
    state = view['state']
    chosen = [state.get('thread_harness_name'), state.get('model') or state.get('pending_model'),
              state.get('effort') or state.get('pending_effort'), state.get('mode') or state.get('pending_mode')]
    place = 'closed' if not view['drawer_up'] else 'popped out' if view.get('popped_out') else 'open'
    lines = [' · '.join(filter(None, (
        f'drawer {place}',
        'thread list' if state.get('list_view') else state.get('title') or 'no thread',
        ' '.join(filter(None, chosen)),
        state.get('mark'), 'sending' if state.get('sending') else None,
        None if state.get('connected') else 'NOT CONNECTED TO LEVER')))]
    lines += [f'{name}: {state[name]}' for name in ('error', 'settings_error', 'modes_error') if state.get(name)]
    if view.get('draft'):
        lines.append(f"draft: {shortened(view['draft'], 200)}")
    if view.get('list'):
        lines.append(f"list: {shortened(json.dumps(view['list'], ensure_ascii=False), 300)}")
    for turn in (state.get('turns') or [])[-1:]:
        ended = turn['state']
        lines.append(f"turn {turn['turn']} {ended['kind']}: {shortened(turn['message'], 120)}")
        lines += [f"  steered: {shortened(steer['text'], 120)}" for steer in turn.get('steered') or ()]
        lines += [f"  queued: {shortened(json.dumps(entry, ensure_ascii=False), 200)}" for entry in turn.get('queued') or ()]
        if turn.get('acts'):
            lines.append(f"  {len(turn['acts'])} acts, the last: {shortened(turn['acts'][-1].get('title') or '', 120)}")
        lines += [f'  request: {shortened(json.dumps(request, ensure_ascii=False), 300)}'
                  for request in waiting_requests(turn)]
        lines.append(f"  answer: {shortened(turn['answer'], 400) or '(none yet)'}")
        lines += [f"  note: {shortened(note['text'], 300)}" for note in turn.get('notes') or ()]
        if ended.get('message'):
            lines.append(f"  failed: {shortened(ended['message'], 300)}")
        if turn.get('failure'):
            lines.append(f"  failure: {shortened(json.dumps(turn['failure'], ensure_ascii=False), 300)}")
        if (turn.get('retry') or {}).get('ask'):
            lines.append(f"  retry asks: {shortened(turn['retry']['ask'], 200)}")
    return lines


def reached(view, what, *value):
    state = view['state']
    turns = state.get('turns') or []
    if what == 'idle':
        return bool(turns) and turns[-1]['state']['kind'] != 'working' and not state.get('sending')
    if what == 'request':
        return any(map(waiting_requests, turns))
    if what == 'text':
        return bool(turns) and value[0] in turns[-1]['answer']
    return json.dumps({**state, **view}.get(value[0])).strip('"') == value[1]


def outcome(turn):
    """How a turn ended, with what the drawer says about it."""
    said = turn['state'].get('message') or next((note['text'] for note in reversed(turn.get('notes') or ())), '')
    return f"turn {turn['turn']} {turn['state']['kind']}" + (f': {shortened(said, 200)}' if said else '')


def messages(state):
    """How many messages Lever has taken in the thread: as turns, into a turn, and behind one."""
    turns = state.get('turns') or []
    return (turns[-1]['turn'] if turns else 0, sum(len(turn.get('steered') or ()) for turn in turns),
            sum(len(turn.get('queued') or ()) for turn in turns))


def digest(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


class Session:
    """The programs of one session. It runs inside the sandbox."""

    def __init__(self, harnesses, model, effort, mode):
        self.children = {}
        self.shots = 0
        self.listed = None
        self.unread = ''
        self.pressed = None, 0
        self.read = {}
        self.started = dict(settings=digest(SETTINGS))
        self.input = None
        self.env = {name: os.environ[name] for name in ('PATH', 'HOME', 'TMPDIR', 'XDG_RUNTIME_DIR', 'LC_ALL',
                                                        'DBUS_SESSION_BUS_ADDRESS', 'DBUS_SYSTEM_BUS_ADDRESS')}
        self.trusted = RUNTIME / 'fulcrum'
        self.surface = RUNTIME / 'lever-surface'
        self.control = RUNTIME / 'crowbaros-shell/control.sock'
        self.clock = INSIDE / 'clock' if (INSIDE / 'clock.so').exists() else None
        if self.clock:
            self.set_clock(FIRST_MINUTE.timestamp() - time.time())
            self.env.update(LD_PRELOAD=str(INSIDE / 'clock.so'), LIVE_CLOCK=str(self.clock))
        self.write_settings(harnesses, model, effort, mode)
        self.display = dict({name: value for name, value in self.env.items() if name != 'LD_PRELOAD'}, WAYLAND_DISPLAY=str(display_socket(DISPLAY)))
        self.input = Input(self.display['WAYLAND_DISPLAY'])
        self.measure()
        self.start_fulcrum()
        self.start_launcher()
        self.start_lever()
        self.start_shell()
        self.connected()

    def set_clock(self, seconds):
        self.ahead = seconds
        with self.clock.open('r+b' if self.clock.exists() else 'wb') as file:
            file.write(struct.pack('=q', round(seconds * 1e9)))

    @staticmethod
    def write_settings(harnesses, model, effort, mode):
        instances = []
        for name, program in harnesses.items():
            if name == STUB:
                instances.append(dict(id=STUB, kind='opencode', name='Stub', enabled=True, program=program,
                                      env={'OPENAI_API_KEY': 'stub'},
                                      args=['--script', str(INSIDE / 'script.json'), '--log', str(INSIDE / 'stub.log')]))
                continue
            harness = live_accounts.HARNESSES[name]
            instances.append(dict(id=harness.instance, kind=harness.kind, name=harness.label, enabled=True,
                                  program=program, **harness.settings))
        first = next(iter(harnesses))
        start = {'instance': instances[0]['id']}
        usual = live_accounts.HARNESSES.get(first)
        chosen = dict(model=model or (usual and usual.model), mode=mode,
                      effort=effort or (usual.effort if usual and not model else None))
        start.update({name: value for name, value in chosen.items() if value})
        settings = INSIDE / 'lever/settings.json'
        settings.parent.mkdir(exist_ok=True)
        settings.write_text(json.dumps(dict(version=1, instances=instances, new_thread=start), indent=1))

    def spawn(self, name, args, env, ready, **options):
        with (INSIDE / f'{name}.log').open('ab') as log:
            child = subprocess.Popen(list(map(str, args)), env=env, stdout=log, stderr=log,
                                     stdin=subprocess.DEVNULL, **options)
        self.children[name] = child
        if name in WATCHED:
            self.started[name] = digest(Path(args[0]))
            (INSIDE / 'programs.json').write_text(json.dumps(self.started))
        with time_limit(STEP_LIMIT, f'Starting {name}'):
            while not (found := ready()):
                if child.poll() is not None:
                    raise RuntimeError(f'{name} stopped with {child.returncode} as it started. See {name}.log')
                time.sleep(0.005)
        return found

    def measure(self):
        """Learns the display's size, which a window that shows it can change."""
        header = self.grab('-t', 'ppm', '-')[:32].split(maxsplit=3)
        self.input.size = int(header[1]), int(header[2])

    def start_fulcrum(self):
        self.trusted.mkdir(mode=0o700)
        (RUNTIME / 'crowbar-lever').mkdir(mode=0o700)
        user = str(os.getuid())
        args = [FULCRUM / 'crowbar-compositor', '--backend', 'nested', '--shell-uid', user, '--apps-uid', user,
                '--layout', INSIDE / 'layout.json']
        for name in ('shell', 'shell-control', 'agent-wayland', 'person-actions'):
            args += [f'--{name}-socket', self.trusted / name]
        args += ['--apps-socket', self.trusted / 'apps']
        self.spawn('fulcrum', args, dict(self.display, FULCRUM_LOG='info'), (self.trusted / 'person-actions').exists)
        self.apps = live_tree.Relay(APPS_SOCKET, self.trusted / 'apps')

    def start_launcher(self):
        LAUNCHER_SOCKET.unlink(missing_ok=True)
        preload = ' '.join(filter(None, (str(INSIDE / 'launcher.so'), self.env.get('LD_PRELOAD'))))
        self.spawn('launcher', [PROGRAMS / 'crowbar-launcher'], dict(self.env, LD_PRELOAD=preload), LAUNCHER_SOCKET.exists)

    def start_lever(self):
        self.surface.unlink(missing_ok=True)
        user = str(os.getuid())
        self.spawn('lever', [PROGRAMS / 'crowbar-lever', '--state', INSIDE / 'lever/state',
                             '--surface-socket', self.surface, '--shell-uid', user,
                             '--person-socket', RUNTIME / 'crowbar-lever/person', '--person-uid', user,
                             '--settings', INSIDE / 'lever/settings.json', '--cgroup-dir', RUNTIME / 'no-cgroups',
                             '--fulcrum-wayland-socket', self.trusted / 'agent-wayland'],
                   dict(self.env, CROWBAR_BIN=''), self.surface.exists)

    def start_shell(self):
        self.control.unlink(missing_ok=True)
        links = []
        try:
            for name in ('shell', 'shell-control'):
                links.append(socket.socket(socket.AF_UNIX))
                links[-1].connect(str(self.trusted / name))
            theirs, ours = socket.socketpair()
            self.apps.join(ours, links[0])
            links[0] = theirs
            wayland, control = (link.fileno() for link in links)
            env = dict(self.env, WAYLAND_DISPLAY='unused', WAYLAND_SOCKET=str(wayland),
                       CROWBAR_SHELL_CONTROL_FD=str(control), CROWBAR_LEVER_SOCKET=str(self.surface),
                       CROWBAR_LAUNCH_SOCKET=str(LAUNCHER_SOCKET),
                       RUST_LOG='info', RUST_BACKTRACE='1')
            self.spawn('shell', [PROGRAMS / 'crowbaros-shell'], env, self.control.exists, pass_fds=(wayland, control))
        finally:
            for link in links:
                link.close()

    def connected(self):
        with time_limit(STEP_LIMIT, 'Connecting the shell to Lever'):
            while not (state := self.view()['state']).get('connected'):
                time.sleep(0.02)
        if state.get('settings_error'):
            raise RuntimeError(f"Lever refused its settings: {state['settings_error']}")

    def stop(self, name):
        child = self.children[name]
        child.terminate()
        try:
            child.wait(timeout=8)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
        del self.children[name]

    def close(self):
        for name in reversed(list(self.children)):
            self.stop(name)

    def view(self):
        return ask_shell(self.control, b'agent')

    def windows(self):
        """The class of the window that has the keyboard, or '', and of each one in view."""
        desktop = ask_shell(self.control, b'snapshot')
        return desktop['active'].get('class') or '', [
            window['class'] for window in desktop['clients']
            if not window['minimized'] and window['workspace']['id'] == desktop['workspace']]

    def grab(self, *options):
        return subprocess.run(['grim', *options], env=self.display, check=True, stdout=subprocess.PIPE).stdout

    def drawer(self, view):
        """The left, top, width and height of what the drawer or its window shows, or None if it is closed."""
        width, height = self.input.size
        if not view['drawer_up']:
            return None
        if view.get('popped_out'):
            if others := [name for name in self.windows()[1] if name != AGENT_WINDOW]:
                raise LookupError(f"The drawer is a window beside {', '.join(others)}, and its place cannot be told apart. "
                                  'Close the others, or use click with a point from a shot')
            until = time.monotonic() + APPEAR_LIMIT
            while not (place := self.window_that_holds(view['controls'])):
                if time.monotonic() > until - APPEAR_LIMIT / 2:
                    self.leave_the_window()
                if time.monotonic() > until:
                    raise LookupError('The drawer is a window, and its frame is not in view. '
                                      'Use click with a point from a shot')
                time.sleep(0.05)
            return place
        edge = next((entry for entry in view['controls'] if entry['id'] == 'resize'), None)
        left = round(edge['x'] + edge['w']) if edge else width * 2 // 3
        return left, 0, width - left, height

    def drawer_edge(self, view):
        """Where the docked drawer begins, with its line and the strip that resizes it."""
        strip = next((entry for entry in view['controls'] if entry['id'] == 'resize'), None)
        return round(strip['x']) - 1 if strip else self.drawer(view)[0]

    def leave_the_window(self):
        """Puts the pointer in a corner of the desktop, since over a window's frame it hides part of it."""
        self.input.move(1, self.input.size[1] - 1)

    def window_that_holds(self, controls):
        """Where the picture shows a window, if it is large enough for these controls."""
        place = live_picture.window_place(live_picture.ppm_rows(self.grab('-t', 'ppm', '-')))
        fits = place and all(at['x'] + at['w'] <= place[2] and at['y'] + at['h'] <= place[3] for at in controls)
        return place if fits else None

    def settled(self):
        """Waits until the display has been still for a moment. Work in progress keeps moving, so not for long."""
        last, since = None, time.monotonic()
        until = since + 1.5
        while time.monotonic() < min(until, since + STILL):
            now = self.grab('-t', 'ppm', '-')
            if now != last:
                last, since = now, time.monotonic()
            time.sleep(0.02)

    def steady(self):
        """Waits until what can be pressed has been the same for a moment since the last input.

        A program draws what a press opened a moment later.
        """
        seen, since = None, self.input.used
        until = time.monotonic() + 1.5
        while time.monotonic() < min(until, since + STILL):
            now = self.controls()
            if seen not in (None, now):
                since = time.monotonic()
            seen = now
            time.sleep(0.02)

    def in_front(self):
        """The controls of the app window that has the keyboard, from its root down, if it tells of any.

        `unread` says why when they cannot be told apart from another window's.
        """
        self.unread = ''
        front = self.windows()[0]
        if front in ('', AGENT_WINDOW):
            return []
        place, _ = live_tree.focused_window(self.trusted / 'person-actions')
        try:
            return self.apps.controls(front, place.title) if place else []
        except LookupError as error:
            self.unread = str(error)
            return []

    def frame(self):
        """Where the frame of the app window that has the keyboard is.

        Fulcrum counts from inside the room the bar and the dock keep. The shell says how much that is, and the area
        Fulcrum tells of has to be what is left.
        """
        until = time.monotonic() + APPEAR_LIMIT
        while time.monotonic() < until:
            place, usable = live_tree.focused_window(self.trusted / 'person-actions')
            if not place:
                raise LookupError('Fulcrum does not say where the window in front is')
            top, bottom, left, right = self.apps.room()
            if usable == (self.input.size[0] - left - right, self.input.size[1] - top - bottom):
                rows = (0, self.input.size[1]) if place.fullscreen else (top, top + usable[1])
                return replace(place, x=place.x + left, y=place.y + top, top=rows[0], bottom=rows[1])
            time.sleep(0.05)
        raise LookupError('The room the bar and the dock keep is not what Fulcrum leaves out. '
                          'Use click with a point from a shot')

    def off_display(self, x, y):
        inside = 0 <= x < self.input.size[0] and 0 <= y < self.input.size[1]
        return None if inside else ('past the edge of the display', SCROLL)

    def app_missed(self, app, control, frame, view):
        """Why a press on this control of the app in front would miss it, and what to do about that, or None."""
        left, top = frame.inside(app[0])
        x, y = left + control.middle[0], top + control.middle[1]
        if missed := self.off_display(x, y):
            return missed
        if not frame.top <= y < frame.bottom:
            return 'level with the bar or the dock', SCROLL
        if cover := live_tree.over(app, control):
            return f'under {cover!r}', UNCOVER
        if view['drawer_up'] and not view.get('popped_out') and x >= self.drawer_edge(view):
            return 'under the drawer', 'Close it first, with: press close'
        return None

    def spot(self, name):
        """The middle of a control: of the app in front by its name, or of the drawer by its ID. None if out of view."""
        app = self.in_front()
        if control := live_tree.named(app).get(name):
            left, top = self.frame().inside(app[0])
            return left + control.middle[0], top + control.middle[1]
        view = self.view()
        found = next((entry for entry in view['controls'] if entry['id'] == name), None)
        if not found:
            return None
        left, top = self.drawer(view)[:2] if view.get('popped_out') else (0, 0)
        return left + found['x'] + found['w'] / 2, top + found['y'] + found['h'] / 2

    def find(self, name):
        """The middle of a control on the display, once it is in view and has stopped moving, with nothing over it."""
        self.steady()
        until = time.monotonic() + APPEAR_LIMIT
        last = None
        while time.monotonic() < until:
            spot = self.spot(name)
            if spot and spot == last:
                break
            last = spot
            time.sleep(0.04)
        else:
            raise LookupError(f"No control {name!r} in view. In view: {' '.join(map(repr, self.controls()))}"
                              + (f'. {self.unread}' if self.unread else ''))
        app, view = self.in_front(), self.view()
        if control := live_tree.named(app).get(name):
            missed = self.app_missed(app, control, self.frame(), view)
        else:
            entry = next((entry for entry in view['controls'] if entry['id'] == name), None)
            cover = entry and covering(view['controls'], entry)
            missed = (f'under {cover!r}', UNCOVER) if cover else self.off_display(*spot)
        if missed:
            raise LookupError('{!r} is {}. {}'.format(name, *missed))
        return spot

    def disabled(self, name):
        control = live_tree.named(self.in_front()).get(name)
        return [f'{name!r} is disabled'] if control and 'disabled' in control.states else []

    def controls(self):
        """The names in the app in front, then the IDs in the drawer."""
        return [*live_tree.named(self.in_front()), *(entry['id'] for entry in self.view()['controls'])]

    def picture(self, name, *options):
        self.settled()
        return self.take(name, *options)

    def take(self, name, *options):
        self.shots += 1
        path = INSIDE / f"{self.shots:03}{f'-{name}' if name else ''}.png"
        path.write_bytes(live_picture.png(live_picture.ppm_rows(self.grab(*options, '-t', 'ppm', '-'))))
        return str(path)

    def do_shot(self, name=None):
        return [self.picture(name)]

    def do_look(self, name=None):
        self.settled()
        app = self.in_front()
        frame = None
        try:
            if self.unread:
                raise LookupError(self.unread)
            frame = self.frame() if app else None
            place, whole = self.clipped(frame) if app else self.drawer(self.view()), []
        except LookupError as error:
            place, whole = None, [f'The picture is the whole display: {error}']
        area = ('-g', '{},{} {}x{}'.format(*place)) if place else ()
        path = self.take(name, *area)
        return [*self.shown(frame), *whole, path]

    def shown(self, frame=None):
        """What is in front, in lines: an app with its controls, or the drawer. Controls it said last time are not repeated."""
        view, app = self.view(), self.in_front()
        if app:
            controls = []
            for name, control in live_tree.named(app).items():
                missed = frame and self.app_missed(app, control, frame, view)
                controls.append(live_tree.described(name, control) + (f', {missed[0]}' if missed else ''))
        else:
            under = {}
            for control in view['controls']:
                under.setdefault(covering(view['controls'], control), []).append(control['id'])
            controls = [*under.pop(None, ()), *(f"\nunder {cover}: {' '.join(names)}" for cover, names in under.items())]
        before, self.listed = self.listed, controls
        if app:
            return [f'{app[0].name} is in front, a window', *(['controls as before'] if controls == before else controls)]
        return [*summary(view), 'controls: ' + (
            'as before' if controls and controls == before else ' '.join(controls).replace(' \n', '\n') or 'none')]

    def clipped(self, place):
        width, height = self.input.size
        left, top = max(0, place.x), max(0, place.y)
        return left, top, min(width, place.x + place.width) - left, min(height, place.y + place.height) - top

    def do_state(self, *names):
        view = self.view()
        until = time.monotonic() + 0.5
        while time.monotonic() < until:
            time.sleep(0.06)
            last, view = view, self.view()
            if view == last:
                break
        if not names:
            path = INSIDE / 'view.json'
            path.write_text(json.dumps(view, indent=1))
            return [str(path)]
        merged = {**view['state'], **view}
        return [f'{name}: {json.dumps(merged[name], ensure_ascii=False)}' if name in merged else
                f"{name}: no such field. Fields: {' '.join(sorted(merged))}" for name in names]

    @staticmethod
    def times_logged(program, words):
        return (INSIDE / f'{program}.log').read_text(errors='replace').count(words)

    def times_shown(self):
        return self.times_logged('fulcrum', SHOWN)

    def drawn_since(self, before):
        """Waits until Fulcrum shows the drawer. A key that comes sooner can stop the shell for good."""
        until = time.monotonic() + APPEAR_LIMIT
        while self.times_shown() == before:
            if time.monotonic() > until:
                raise RuntimeError('The drawer opened and was never drawn: the shell stopped. Go on with: restart shell')
            time.sleep(0.02)

    def do_press(self, control):
        place = self.find(control)
        found = live_tree.named(self.in_front()).get(control)
        if found and not found.takes_a_press:
            raise LookupError(f'{control!r} is a {found.role}, which takes no press. Use click with a point from a shot')
        before, said = self.times_shown(), self.disabled(control)
        if place == self.pressed[0]:
            time.sleep(max(0, self.pressed[1] + DOUBLE_CLICK - time.monotonic()))
        self.input.click(*place)
        self.pressed = place, time.monotonic()
        if not found and control in ('dock', 'pop-out'):
            self.drawn_since(before)
            if control == 'pop-out':
                self.leave_the_window()
            self.settled()
        if not found and control == 'close':
            while self.view()['drawer_up']:
                time.sleep(0.02)
        return said

    def do_hover(self, control):
        self.input.move(*self.find(control))

    def points(self, *given):
        """The places on the display that these numbers name, all checked before anything moves."""
        found = list(map(float, given))
        for at, end in zip(found, itertools.cycle(self.input.size)):
            if not 0 <= at < end:
                raise ValueError('That point is not on the display, which is {}x{}'.format(*self.input.size))
        return found

    def do_click(self, x, y):
        self.input.click(*self.points(x, y))

    def do_move(self, x, y):
        self.input.move(*self.points(x, y))

    def do_drag(self, *points):
        self.input.drag(*self.points(*points))

    def do_scroll(self, x, y, notches):
        self.input.scroll(*self.points(x, y), int(notches))

    def do_key(self, *chords):
        for chord in chords:
            opened = self.view()['drawer_up'] if chord.lower() == 'super+l' else None
            self.input.chord(chord)
            time.sleep(0.03)
            until = time.monotonic() + SUMMON_LIMIT
            while opened is not None and self.view()['drawer_up'] == opened and time.monotonic() < until:
                time.sleep(0.02)

    def do_type(self, text):
        self.input.text(text)
        until = time.monotonic() + 0.5
        draft = None
        while time.monotonic() < until and draft != (draft := self.view()['draft']):
            time.sleep(0.06)

    def open_drawer(self):
        if self.view()['drawer_up']:
            return
        before = self.times_shown()
        self.input.chord('super+l')
        self.drawn_since(before)

    def focus_drawer(self):
        """Gives the drawer the keyboard if an app has it."""
        self.open_drawer()
        if self.view().get('popped_out'):
            if self.windows()[0] != AGENT_WINDOW:
                raise LookupError('The drawer is a window without the keyboard. Click it first')
        elif self.windows()[0] not in ('', AGENT_WINDOW):
            self.input.chord('super+l')
            while self.windows()[0]:
                time.sleep(0.02)

    def do_new(self):
        def ready():
            view = self.view()
            state = view['state']
            return not state.get('thread') and not state.get('list_view') and any(
                control['id'] == 'send' for control in view['controls'])

        self.focus_drawer()
        while not ready():
            self.input.chord('ctrl+n')
            until = time.monotonic() + 1
            while time.monotonic() < until and not ready():
                time.sleep(0.02)
        while self.view()['draft']:
            self.input.chord('ctrl+a')
            self.input.chord('backspace')
            time.sleep(0.1)
        self.settled()

    def do_send(self, text):
        view = self.view()
        if view['draft']:
            raise ValueError(f"The message box already holds {view['draft']!r}. Send it with: key enter")
        self.focus_drawer()
        before, earlier = messages(view['state']), view['state'].get('error')
        self.input.text(text)
        until = time.monotonic() + DRAFT_LIMIT
        while (view := self.view())['draft'] != text:
            if time.monotonic() > until:
                raise RuntimeError(f"The message box holds {view['draft']!r} and nothing was sent")
            time.sleep(0.02)
        time.sleep(LIST_OPENS)
        if (view := self.view())['list']:
            raise RuntimeError(f"The message box holds {view['draft']!r} with a list open, where Enter chooses an entry. "
                               'Nothing was sent. Go on with: look, then key')
        self.input.chord('enter')
        until = time.monotonic() + ERROR_CLEARS
        while (view := self.view())['draft'] or messages(view['state']) == before:
            error = view['state'].get('error')
            if error and (error != earlier or time.monotonic() > until):
                raise RuntimeError(f'The drawer refused it: {error}')
            time.sleep(0.02)
        turn, steered, _ = messages(view['state'])
        return [f'started turn {turn}' if turn != before[0] else f'joined turn {turn}' if steered != before[1] else
                f'waits behind turn {turn}']

    def reached(self, what, *value):
        if what == 'window':
            return value[0] in self.windows()[1]
        if what == 'control':
            return value[0] in self.controls()
        if what == 'gone':
            return value[0] not in self.controls() and not any(
                value[0] in live_tree.named(controls) for _, _, controls in self.apps.open_windows())
        return reached(self.view(), what, *value)

    def do_wait(self, what, *value):
        if what not in WAITS:
            raise ValueError(f"Wait for one of: {', '.join(WAITS)}")
        if what == 'text':
            value = (' '.join(value),) if value else ()
        if len(value) != WAITS[what]:
            raise ValueError(f'wait {what} takes {WAITS[what]} values')
        began = time.monotonic()
        while not self.reached(what, *value):
            time.sleep(0.02)
        if what == 'window':
            self.settled()
        took = f'after {time.monotonic() - began:.2f} s'
        return [f"{outcome(self.view()['state']['turns'][-1])}, {took}" if what == 'idle' else took]

    def do_motion(self, seconds, *step):
        if self.view()['state'].get('mark') != 'working':
            self.settled()
        left, top, width, height = self.drawer(self.view()) or (0, 0, *self.input.size)
        area = ('-g', f'{left},{top} {width}x{height}', '-t', 'ppm', '-')
        seconds = float(seconds)
        frames, ended = [(0, self.grab(*area))], threading.Event()
        samples = 0
        began = time.monotonic()

        def sample():
            nonlocal samples
            while not ended.is_set() and len(frames) < MOST_FRAMES:
                now = self.grab(*area)
                samples += 1
                if now != frames[-1][1]:
                    frames.append((round((time.monotonic() - began) * 1000), now))

        sampler = threading.Thread(target=sample)
        sampler.start()
        try:
            said = self.act(step) or [] if step else []
            time.sleep(seconds)
        finally:
            ended.set()
            sampler.join()
        self.shots += 1
        folder = INSIDE / f'{self.shots:03}-motion'
        folder.mkdir()
        read = [(at, live_picture.ppm_rows(frame)) for at, frame in frames]
        for at, rows in read:
            (folder / f'{at:05}.png').write_bytes(live_picture.png(rows))
        rows, shown = live_picture.sheet(read)
        path = INSIDE / f'{self.shots:03}-motion.png'
        path.write_bytes(live_picture.png(rows))
        full = [f'Stopped watching after {MOST_FRAMES} changes'] if len(frames) == MOST_FRAMES else []
        return [*said, *live_picture.report(read), *full, f'{samples} samples. Every frame is in {folder}',
                f"{path} shows {', '.join(map(str, shown))} ms"]

    def choose(self, request, choice):
        """Saves a choice of the person's as the shell does, and waits until the shell draws with it."""
        before = self.times_logged('shell', THEMED)
        saved = ask_launcher(dict(op='appearance'))['revision']
        answer = ask_launcher(request)
        if answer['revision'] == saved:
            return [f'It was {choice} already']
        while self.times_logged('shell', THEMED) == before:
            time.sleep(0.02)
        self.settled()
        return [f'Now {choice}', *([answer['notice']] if answer.get('notice') else [])]

    def do_theme(self, name):
        known = [theme['id'] for theme in ask_launcher(dict(op='appearance'))['themes']]
        if name not in known:
            raise ValueError(f"No theme {name!r}. Themes: {' '.join(known)}")
        return self.choose(dict(op='apply_theme', id=name), name)

    def do_text_size(self, px):
        return self.choose(dict(op='set_text_size', px=int(px)), f'{px} px')

    def redraw(self):
        """Has the pointer cross the bar and a control and come back, since each writes the time anew only as it draws."""
        view, back = self.view(), self.input.at
        self.input.move(self.input.size[0] - 20, BAR)
        time.sleep(0.1)
        for control in view['controls'][:1]:
            with suppress(LookupError):
                self.do_hover(control['id'])
                time.sleep(0.1)
        self.input.move(*back)
        if view['state'].get('mark') == 'working':
            time.sleep(TICK)
        self.settled()

    def do_clock(self, ahead):
        if not self.clock:
            raise ValueError('A session with a real harness keeps the real time')
        if not re.fullmatch(r'[0-9]+[smhd]', ahead):
            raise ValueError('Move the clock by a number and s, m, h or d, as in 30m')
        self.set_clock(self.ahead + int(ahead[:-1]) * SECONDS[ahead[-1]])
        self.redraw()
        now = datetime.fromtimestamp(time.time() + self.ahead, timezone.utc)
        return [f'It is {now:%A %d %B %Y, %H:%M:%S}']

    def do_hold(self, name):
        if name not in HOLDS:
            raise ValueError(f"Hold one of: {', '.join(HOLDS)}")
        (INSIDE / 'released' / name).unlink(missing_ok=True)

    def do_release(self, name):
        if name not in HOLDS:
            raise ValueError(f"Release one of: {', '.join(HOLDS)}")
        (INSIDE / 'released' / name).touch()

    def do_run(self, command):
        with tempfile.TemporaryFile() as output:
            def said():
                output.seek(0)
                return output.read().decode(errors='replace').splitlines()

            child = subprocess.Popen(['sh', '-c', command], env=self.env, cwd=HOME, stdin=subprocess.DEVNULL,
                                     stdout=output, stderr=subprocess.STDOUT, start_new_session=True)
            try:
                child.wait()
            except TimeoutError as error:
                raise TimeoutError('\n'.join([f'{error}. It had said:', *said()])) from None
            finally:
                with suppress(ProcessLookupError):
                    os.killpg(child.pid, signal.SIGKILL)
                child.wait()
            if child.returncode:
                raise RuntimeError('\n'.join([f'exit {child.returncode}', *said()]))
            return said()

    def do_app(self, command):
        env = dict(self.env, WAYLAND_DISPLAY=str(APPS_SOCKET))
        if 'app' in self.children:
            self.stop('app')
        began = time.monotonic()
        log = INSIDE / 'app.log'
        log.unlink(missing_ok=True)
        self.read.pop(log.name, None)
        self.spawn('app', shlex.split(command), env, lambda: True)
        while time.monotonic() - began < APP_STARTS:
            if self.children['app'].poll() == 0:
                return ['It ended with 0. An app that is already open does so once it has told the first one']
            if self.children['app'].poll() is not None:
                said = log.read_text(errors='replace')[-1000:]
                raise RuntimeError(f"It ended with {self.children['app'].returncode} as it started. {said}".strip())
            time.sleep(0.02)

    def do_logs(self, lines='40'):
        if not lines.isdecimal() or not int(lines):
            raise ValueError('Give how many lines of each log to print, from 1')
        said = []
        for path in sorted(INSIDE.glob('*.log')):
            with path.open('rb') as log:
                log.seek(self.read.get(path.name, 0))
                fresh = log.read()
                self.read[path.name] = log.tell()
            times = Counter(line for line in reversed(fresh.decode(errors='replace').splitlines()) if line)
            fresh = [f'{path.stem}: {shortened(line, 300)}' + (f' ({count} times)' if count > 1 else '')
                     for line, count in reversed(times.items())]
            said += [f'{path.stem}: {len(fresh) - int(lines)} earlier lines are in {path}'] if len(fresh) > int(lines) else []
            said += fresh[-int(lines):]
        return said or ['Nothing was logged']

    def do_restart(self, *names):
        for name in names:
            if name not in ('launcher', 'lever', 'shell'):
                raise ValueError('Restart launcher, lever or shell')
        if self.children['fulcrum'].poll() is not None:
            raise RuntimeError('Fulcrum stopped, so the session has to start again: down, then up')
        opened = True
        with suppress(OSError):
            opened = self.view()['drawer_up']
        for name in names:
            if name in self.children:
                self.stop(name)
            getattr(self, f'start_{name}')()
        self.connected()
        if opened:
            self.open_drawer()

    def still_running(self):
        for program in WATCHED:
            child = self.children.get(program)
            if child is None or child.poll() is not None:
                after = 'down, then up' if program == 'fulcrum' else f'restart {program}'
                raise RuntimeError(f'{program} stopped. See {INSIDE}/{program}.log, then: {after}')

    def explain(self, error, before):
        """What a step that ran out of time leaves to see."""
        with suppress(Exception), time_limit(4, 'Looking at what is left'):
            same = self.grab('-t', 'ppm', '-') == before
            still = '. Nothing on the display changed meanwhile' if same else ''
            path = self.take('timeout')
            return TimeoutError('\n'.join([
                f'{error}{still}', *self.shown(), path,
                'If the picture does not show what these lines say, the shell stopped drawing: restart shell']))
        return error

    def act(self, step):
        name, *args = step
        if name not in {known for known, _, _ in STEPS}:
            raise ValueError(f'No step {name!r}')
        if name != 'restart':
            self.still_running()
        self.measure()
        return getattr(self, f"do_{name.replace('-', '_')}")(*args)

    def run(self, step, limit):
        before = self.grab('-t', 'ppm', '-')
        try:
            with time_limit(limit, ' '.join(step[:2])):
                return self.act(step) or []
        except TimeoutError as error:
            raise self.explain(error, before) from None


class Requests:
    """Takes steps from the socket, one after another. A client that goes away cancels its step."""

    def __init__(self, server):
        self.server = server
        self.waiting = queue.Queue()
        self.running = None
        self.unanswered = set()
        self.gone = set()
        self.lock = threading.Lock()
        self.main = threading.main_thread().ident
        signal.signal(signal.SIGUSR1, self.cancelled)
        threading.Thread(target=self.listen, daemon=True).start()

    def cancelled(self, *_):
        if self.running in self.gone:
            raise Cancelled('The step was cancelled')

    def listen(self):
        with selectors.DefaultSelector() as ready:
            ready.register(self.server, selectors.EVENT_READ)
            while True:
                for key, _ in ready.select():
                    if key.fileobj is self.server:
                        if link := self.accept():
                            ready.register(link, selectors.EVENT_READ)
                    else:
                        ready.unregister(key.fileobj)
                        self.left(key.fileobj)

    def left(self, link):
        with self.lock:
            if link not in self.unanswered:
                link.close()
                return
            self.gone.add(link)
        signal.pthread_kill(self.main, signal.SIGUSR1)

    def accept(self):
        link, _ = self.server.accept()
        link.settimeout(2)
        try:
            asked = link.makefile('r').readline()
            limit, step = json.loads(asked) if asked else (0, None)
        except (OSError, ValueError):
            step = None
        if step == ['down']:
            os.kill(os.getpid(), signal.SIGTERM)
        if not step or step == ['down']:
            link.close()
            return None
        self.unanswered.add(link)
        self.waiting.put((link, limit, step))
        return link

    def answer(self, session):
        link, limit, step = self.waiting.get(timeout=IDLE_LIMIT)
        answer = None
        try:
            self.running = link
            if link not in self.gone:
                answer = dict(ok=session.run(step, limit))
        except Exception as error:
            answer = dict(error=f'{type(error).__name__}: {error}')
        finally:
            with suppress(Cancelled):
                self.running = None
            self.running = None
            self.finish(link, answer)

    def finish(self, link, answer):
        if answer:
            with suppress(OSError):
                link.sendall(json.dumps(answer).encode() + b'\n')
        before = signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGUSR1})
        with self.lock:
            self.unanswered.discard(link)
            if link in self.gone:
                self.gone.discard(link)
                link.close()
            else:
                with suppress(OSError):
                    link.shutdown(socket.SHUT_RDWR)
        signal.pthread_sigmask(signal.SIG_SETMASK, before)


def display_socket(folder):
    return next((path for path in folder.glob('wayland-*') if path.is_socket()), None)


def serve(request):
    os.umask(0o077)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    session = Session.__new__(Session)
    session.children = {}
    try:
        with socket.socket(socket.AF_UNIX) as server:
            try:
                session.__init__(**request)
            except (OSError, RuntimeError) as error:
                print(error, flush=True)
                return
            path = INSIDE / 'drive'
            server.bind(str(path))
            server.listen()
            requests = Requests(server)
            while True:
                requests.answer(session)
    except queue.Empty:
        print(f'Stopped after {IDLE_LIMIT / 3600:g} hours without a step', flush=True)
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        session.close()


def connect(folder):
    """Connects through the folder's descriptor, since a socket's path may be no longer than 107 bytes."""
    link = socket.socket(socket.AF_UNIX)
    descriptor = os.open(folder, os.O_PATH | os.O_DIRECTORY)
    try:
        link.connect(f'/proc/self/fd/{descriptor}/drive')
    except OSError:
        link.close()
        raise
    finally:
        os.close(descriptor)
    return link


def ask(link, limit, step):
    """Sends a step. A session that has gone is an error here, not a signal that ends this program unheard."""
    link.sendall(json.dumps([limit, step]).encode() + b'\n', socket.MSG_NOSIGNAL)


def drive(folder, step, limit):
    with connect(folder) as link, link.makefile('r') as lines:
        try:
            ask(link, limit, step)
            answer = lines.readline()
        except OSError:
            answer = ''
    if not answer:
        raise SystemExit(f'The session ended during this step. See {folder}/session.log')
    answer = json.loads(answer)
    if 'error' in answer:
        raise SystemExit(answer['error'].replace(str(INSIDE), str(folder)))
    return [line.replace(str(INSIDE), str(folder)) for line in answer['ok']]


def etc(zone):
    """The options that give a sandbox the host's /etc, with `zone` for the time zone if there is one."""
    if not zone:
        return ['--ro-bind', '/etc', '/etc']
    options = ['--dir', '/etc', '--symlink', f'/usr/share/zoneinfo/{zone}', '/etc/localtime']
    for entry in sorted(Path('/etc').iterdir()):
        if entry.is_symlink() and entry.name != 'localtime':
            options += ['--symlink', os.readlink(entry), str(entry)]
        elif entry.name not in ('localtime', 'passwd'):
            options += ['--ro-bind-try', str(entry), str(entry)]
    return options


def sandbox(home=None, binds=(), files=(), network=True, zone=None, user=None):
    """A bubblewrap command that sees the system's programs, `home` and `binds`, and nothing else of the person's.

    Returns the command and the descriptors it reads `files` from. Start it with `OUTER` as its environment, which
    bubblewrap's own process keeps where the programs inside can read it.
    """
    command = ['bwrap', '--unshare-user', '--unshare-pid', '--unshare-ipc', '--unshare-uts', '--hostname', 'crowbaros',
               *([] if network else ['--unshare-net']),
               *(['--uid', str(user), '--gid', str(user)] if user else []),
               '--die-with-parent', '--clearenv', '--ro-bind', '/usr', '/usr', *etc(zone),
               '--ro-bind-try', '/opt', '/opt', '--ro-bind-try', '/var/cache/fontconfig', '/var/cache/fontconfig',
               '--ro-bind-try', '/run/systemd/resolve', '/run/systemd/resolve', '--proc', '/proc', '--dev', '/dev',
               '--tmpfs', '/tmp', '--perms', '0700', '--tmpfs', str(RUNTIME), '--dir', str(LAUNCHER_SOCKET.parent)]
    for path in sorted({Path(program).resolve() for program in UNUSED if Path(program).exists()}):
        command += ['--ro-bind', '/dev/null', str(path)]
    command += ['--bind', str(home), str(HOME)] if home else ['--perms', '0700', '--tmpfs', str(HOME)]
    for name in ('bin', 'sbin', 'lib', 'lib64'):
        link = Path('/') / name
        command += ['--symlink', os.readlink(link), str(link)] if link.is_symlink() else [
            '--ro-bind-try', str(link), str(link)]
    for kind, *paths in binds:
        command += [f'--{kind}', *map(str, paths)]
    descriptors = []
    person = ''.join(f'{name}:x:{user or os.getuid()}:{user or os.getgid()}::{HOME}:/bin/sh\n'
                     for name in ('person', 'crowbar-shell')).encode()
    for target, data in (('/etc/passwd', person), *files):
        reader, writer = os.pipe()
        with os.fdopen(writer, 'wb') as pipe:
            pipe.write(data)
        descriptors.append(reader)
        command += ['--perms', '0600' if str(target).startswith(str(HOME)) else '0644',
                    '--bind-data', str(reader), str(target)]
    for name, value in dict(PATH='/usr/local/bin:/usr/bin:/bin', HOME=HOME, TMPDIR='/tmp', LC_ALL='C.UTF-8',
                            XDG_RUNTIME_DIR=RUNTIME, DBUS_SESSION_BUS_ADDRESS=HIDDEN_BUS,
                            DBUS_SYSTEM_BUS_ADDRESS=HIDDEN_BUS).items():
        command += ['--setenv', name, str(value)]
    return command, descriptors


def start(command, descriptors, **options):
    try:
        return subprocess.Popen(command, env=OUTER, pass_fds=(*descriptors, *options.pop('pass_fds', ())), **options)
    finally:
        for descriptor in descriptors:
            os.close(descriptor)


def build():
    import guest

    capacity = guest.capacity
    gpui = ROOT / 'third_party/gpui/packaging/prepare-gpui.py'
    subprocess.run([sys.executable, str(gpui)], check=True)
    for folder, words in (
            (ROOT, ('-p', 'crowbar-lever', '-p', 'crowbaros-shell', '-p', 'crowbar-launcher',
                    '-p', 'crowbaros-lever-settings', '--bins', '--example', 'crowbar-stub-harness')),
            (ROOT / 'compositor', ('--features', 'nested', '--bin', 'crowbar-compositor'))):
        result = subprocess.run(capacity.command('build', 'cargo', 'build', '--locked', '--quiet', *words), cwd=folder)
        if result.returncode:
            raise SystemExit(result.returncode)


def alive(folder):
    try:
        connect(folder).close()
    except OSError:
        return False
    return True


def seed_home(home):
    project = home / 'Projects/Reading'
    project.mkdir(parents=True)
    (project / 'README.md').write_text('# Reading\n\nCounts the lines in a book.\n')
    (project / 'count.py').write_text('import sys\n\nprint(sum(1 for _ in open(sys.argv[1])))\n')
    git = ['git', '-c', 'user.name=Person', '-c', 'user.email=person@example.org', '-C', str(project)]
    for words in (['init', '-q', '-b', 'main'], ['add', '.'], ['commit', '-q', '-m', 'Count the lines in a book']):
        subprocess.run([*git, *words], check=True, env=dict(os.environ, GIT_CONFIG_GLOBAL='/dev/null'))


def watcher():
    """The display that WAYLAND_DISPLAY names, which shows the session in a window."""
    path = Path(os.environ.get('XDG_RUNTIME_DIR', '/')) / os.environ.get('WAYLAND_DISPLAY', '')
    if not path.is_socket():
        raise SystemExit('--window needs WAYLAND_DISPLAY to name a running display')
    return path


def unused(path):
    """`path`, or the first of `path-2`, `path-3` and on that nothing has."""
    names = itertools.chain([path], (path.with_name(f'{path.name}-{number}') for number in itertools.count(2)))
    return next(name for name in names if not name.exists())


def fresh(folder):
    if folder.exists():
        kept = unused(folder.with_name(f"{folder.name}-{time.strftime('%Y%m%dT%H%M%S')}"))
        folder.rename(kept)
        print(f'The last session is kept in {kept}')
    for name in ('home', 'released', 'display'):
        (folder / name).mkdir(parents=True, mode=0o700)
    seed_home(folder / 'home')


def show_display(folder, window, size):
    """Starts the session's display in a sandbox of its own, the only one a watching person's display enters."""
    (folder / 'display.conf').write_text(
        'swaybg_command -\nxwayland disable\n'
        f'output * mode {size}\ndefault_border none\n'
        'for_window [app_id="org.crowbaros.Fulcrum"] fullscreen enable\n')
    binds = [('bind', folder / 'display', DISPLAY), ('ro-bind', folder / 'display.conf', '/display.conf')]
    settings = dict(XDG_RUNTIME_DIR=DISPLAY, SWAYSOCK='/tmp/sway.sock', WLR_RENDERER='pixman', WLR_LIBINPUT_NO_DEVICES=1)
    if window:
        binds.append(('bind', window, WATCHER))
        settings.update(WLR_BACKENDS='wayland', WAYLAND_DISPLAY=WATCHER)
    else:
        settings.update(WLR_BACKENDS='headless', WLR_HEADLESS_OUTPUTS=1)
    command, descriptors = sandbox(binds=binds, network=False)
    words = [word for name, value in settings.items() for word in ('--setenv', name, str(value))]
    with (folder / 'display.log').open('wb') as log:
        display = start([*command, *words, 'sway', '-c', '/display.conf'], descriptors, stdin=subprocess.DEVNULL,
                        stdout=log, stderr=log)
    until = time.monotonic() + STEP_LIMIT
    while not display_socket(folder / 'display'):
        if display.poll() is not None or time.monotonic() > until:
            raise RuntimeError(f'The private display did not start. See {folder}/display.log')
        time.sleep(0.01)
    return display


def out_of_reach(folder):
    """Where a harness's own files go after a session: outside every folder a session can write to."""
    return unused(folder.parent / '.harness' / f"{folder.name}-{time.strftime('%Y%m%dT%H%M%S')}")


def local_programs():
    """The host's /usr/local/bin with this checkout's programs in it, as links, so that a new build is found."""
    links = [('symlink', PROGRAMS / name, LOCAL_PROGRAMS / name) for name in INSTALLED]
    if not LOCAL_PROGRAMS.is_dir():
        return [('tmpfs', LOCAL_PROGRAMS.parent), *links]
    options = [('tmpfs', LOCAL_PROGRAMS)]
    for entry in sorted(LOCAL_PROGRAMS.iterdir()):
        if entry.name not in INSTALLED:
            options.append(('symlink', os.readlink(entry), entry) if entry.is_symlink() else ('ro-bind', entry, entry))
    return options + links


def write_entry(folder, clock):
    """Writes the entry the launcher starts Lever Settings by, on the session's clock if it has one."""
    entry = LEVER_SETTINGS.read_text()
    if clock:
        preload = f"env LD_PRELOAD={INSIDE / 'clock.so'} LIVE_CLOCK={INSIDE / 'clock'} "
        entry = re.sub('^Exec=', f'Exec={preload}', entry, flags=re.MULTILINE)
    (folder / 'lever-settings.desktop').write_text(entry)


def leave_keyring():
    """Moves this process to an empty kernel session keyring, which the sandboxes inherit in place of the person's."""
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.syscall(KEYCTL[os.uname().machine], NEW_KEYRING, None) < 0:
        raise OSError(ctypes.get_errno(), 'Could not leave the kernel session keyring')


def keep(request):
    """Runs a session's two sandboxes, and cleans up when the session, or this process, ends."""
    folder = Path(request['folder'])
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    leave_keyring()
    logins = {name: Path(path) for name, path in request['logins'].items()}
    history = out_of_reach(folder)
    children = []
    try:
        for name, login in logins.items():
            live_accounts.keep_only_login(name, login, history / 'before' / name)
        write_entry(folder, clock=not request['network'])
        children.append(show_display(folder, request['window'], request['size']))
        binds = [('bind', folder, INSIDE), ('ro-bind', folder / 'display', DISPLAY)]
        binds += [*local_programs(), *(('tmpfs', path) for path in (APPS, LOCAL_APPS) if path.exists()),
                  ('ro-bind', folder / 'lever-settings.desktop', APPS / LEVER_SETTINGS.name)]
        binds += [('ro-bind', path, path) for path in (PROGRAMS, FULCRUM, Path(__file__).resolve().parent, *ASSETS)]
        binds += [('bind', login, HOME / live_accounts.HARNESSES[name].folder) for name, login in logins.items()]
        files = [(HOME / path, text.encode()) for path, text in request['files'].items()]
        command, descriptors = sandbox(folder / 'home', binds, files, network=request['network'],
                                       zone=None if request['network'] else 'UTC', user=PERSON)
        alive_until, held = os.pipe()
        driver = [*command, '/usr/bin/python3', '-B', str(Path(__file__).resolve()), 'serve', '--held', str(held),
                  json.dumps(request['session'])]
        children.append(start(driver, descriptors, stdin=subprocess.DEVNULL, pass_fds=(held,)))
        os.close(held)
        os.read(alive_until, 1)
        with suppress(subprocess.TimeoutExpired):
            children[-1].wait(timeout=10)
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        for child in reversed(children):
            child.kill()
            child.wait()
        for name, login in logins.items():
            try:
                live_accounts.keep_only_login(name, login, history / name)
            except OSError as error:
                print(f'{name}: could not clear what the session left beside its login: {error}', flush=True)


def build_library(source, library):
    subprocess.run(['cc', '-shared', '-fPIC', '-O1', '-o', str(library), str(source)], check=True)


def lock_session(folder):
    return live_accounts.lock(folder.with_name(f'.{folder.name}.lock'),
                              f'The session {folder.name} is already running. Use it, or stop it with: down')


def up(folder, options):
    names = list(dict.fromkeys(options.harness or [STUB]))
    scripted = names == [STUB]
    missing = [name for name in TOOLS if not shutil.which(name)]
    if missing:
        raise SystemExit(f"Missing on PATH: {', '.join(missing)}")
    harnesses, logins, files, locks = {}, {}, {}, []
    try:
        window = str(watcher()) if options.window else None
        locks.append(lock_session(folder))
        for name in names:
            if name == STUB:
                harnesses[name] = str(PROGRAMS / 'examples/crowbar-stub-harness')
                continue
            harnesses[name] = live_accounts.find_program(live_accounts.HARNESSES[name].program)
            signed = live_accounts.sign_in(name)
            if signed.folder:
                locks.append(live_accounts.lock_login(name))
                logins[name] = str(signed.folder)
            files.update({path: data.decode() for path, data in signed.files.items()})
            print(f'{live_accounts.HARNESSES[name].label}: {signed.how}')
    except live_accounts.NotSignedIn as error:
        raise SystemExit(str(error)) from None
    if not options.no_build:
        build()
    fresh(folder)
    folder.with_name(f'.{folder.name}.settings').unlink(missing_ok=True)
    shutil.copyfile(options.script or SCRIPT, folder / 'script.json')
    for name in set(HOLDS) - set(options.held or ()):
        (folder / 'released' / name).touch()
    for path in files:
        (folder / 'home' / path).parent.mkdir(mode=0o700, exist_ok=True)
    build_library(LAUNCHER, folder / 'launcher.so')
    if scripted:
        build_library(CLOCK, folder / 'clock.so')
    request = dict(folder=str(folder), window=window, size=options.size, logins=logins, files=files, network=not scripted,
                   session=dict(harnesses=harnesses, model=options.model, effort=options.effort, mode=options.mode))
    with (folder / 'session.log').open('wb') as log:
        keeper = subprocess.Popen([sys.executable, '-B', str(Path(__file__).resolve()), 'keep'], stdin=subprocess.PIPE,
                                  stdout=log, stderr=log, env=OUTER, pass_fds=locks, start_new_session=True)
    started = False
    try:
        with keeper.stdin as pipe:
            pipe.write(json.dumps(request).encode())
        for descriptor in locks:
            os.close(descriptor)
        until = time.monotonic() + START_LIMIT
        while not (started := alive(folder)) and keeper.poll() is None and time.monotonic() < until:
            time.sleep(0.05)
    finally:
        if not started:
            keeper.terminate()
            keeper.wait()
    if not started:
        raise SystemExit(f"The session did not start.\n{(folder / 'session.log').read_text()[-3000:]}")
    print(f'Running in {folder}')


def down(folder):
    with suppress(OSError), connect(folder) as link:
        ask(link, STEP_LIMIT, ['down'])
    until = time.monotonic() + STEP_LIMIT
    while time.monotonic() < until:
        with suppress(live_accounts.NotSignedIn):
            os.close(lock_session(folder))
            print(f'Stopped. Its captures and logs are in {folder}')
            return
        time.sleep(0.05)
    raise SystemExit(f'The session did not stop. See {folder}/session.log')


def reload(folder, limit):
    build()
    started = json.loads((folder / 'programs.json').read_text())
    changed = [name for name, path in WATCHED.items() if digest(path) != started.get(name)]
    if 'fulcrum' in changed:
        raise SystemExit('Fulcrum changed, so the session has to start again: down, then up')
    noted = folder.with_name(f'.{folder.name}.settings')
    settings = digest(SETTINGS)
    if settings != (noted.read_text() if noted.exists() else started['settings']):
        print('Lever Settings changed. Close it and open it again to see how')
        noted.write_text(settings)
    if changed:
        drive(folder, ['restart', *changed], limit)
    print(f"Restarted {' and '.join(changed)}" if changed else 'The drawer, Lever, the launcher and Fulcrum are unchanged')
    show(drive(folder, ['look'], limit))


def read_play(path):
    """The options of `up` and the steps in a file of one step a line, all read before anything starts."""
    lines = [line.strip() for line in path.read_text().splitlines()]
    lines = [line for line in lines if line and not line.startswith('#')]
    starts = split(lines.pop(0))[1:] if lines and lines[0].split()[0] == 'up' else []
    return starts, lines, read_steps(lines)


def play(folder, options):
    starts, lines, steps = read_play(options.file)
    start = command_line().parse_args(['up', *starts, *(['--no-build'] if options.no_build else [])])
    if 'session' in start or 'limit' in start:
        raise SystemExit('Give --session and --limit to play, not in its file. Nothing was started')
    up(folder, start)
    try:
        for line, (step, limit) in zip(lines, steps):
            print(f'> {line}', flush=True)
            show(drive(folder, step, limit or options.limit))
        drive(folder, ['state', 'connected'], options.limit)
    finally:
        down(folder)


def compare(before, after):
    for folder in (before, after):
        if not folder.is_dir():
            raise SystemExit(f'No session named {folder.name} has run')
    lines = live_compare.compare(before, after, unused(after / f'against-{before.name}'))
    show(lines)
    if len(lines) != 1 or lines[0].startswith('0 '):
        raise SystemExit(1)


def accounts():
    for name, harness in live_accounts.HARNESSES.items():
        try:
            program = live_accounts.find_program(harness.program)
            print(f'{name}: {live_accounts.sign_in(name).how} ({program})')
        except live_accounts.NotSignedIn as error:
            print(f'{name}: {error}')


def sign_in(name):
    harness = live_accounts.HARNESSES[name]
    if not harness.login:
        raise SystemExit(f'{harness.label} needs no login here: it uses free hosted Models')
    folder = live_accounts.lab_folder(name)
    folder.mkdir(parents=True, exist_ok=True, mode=0o700)
    try:
        lock = live_accounts.lock_login(name)
        program = live_accounts.find_program(harness.program)
    except live_accounts.NotSignedIn as error:
        raise SystemExit(str(error)) from None
    command, descriptors = sandbox(binds=[('bind', folder, HOME / harness.folder)])
    result = start([*command, program, *harness.login], descriptors).wait()
    os.close(lock)
    if result or not (folder / harness.saved).is_file():
        raise SystemExit(f'{harness.label} did not save a login')
    print(f'{harness.label} is signed in for lab sessions')


def command_line():
    everywhere = argparse.ArgumentParser(add_help=False, argument_default=argparse.SUPPRESS)
    everywhere.add_argument('--session', help='which session, when several run (default: main)')
    everywhere.add_argument('--limit', type=float, help=f'seconds a step may take (default: {STEP_LIMIT})')
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter,
                                     parents=[everywhere])
    steps = parser.add_subparsers(dest='step', required=True, metavar='step')

    def add(name, about):
        return steps.add_parser(name, help=about, parents=[everywhere])

    start = add('up', 'build and start a session')
    start.add_argument('--harness', action='append', choices=[STUB, *live_accounts.HARNESSES],
                       help='repeat for several; the first starts new threads (default: stub)')
    start.add_argument('--model', help='the Model new threads start with, in place of a low-cost one')
    start.add_argument('--effort')
    start.add_argument('--mode', help='how new threads begin: ask-first, plan or full-access for the scripted harness')
    start.add_argument('--script', type=Path, help='what the scripted harness does (default: live_script.json)')
    start.add_argument('--held', action='append', choices=HOLDS,
                       help='make the scripted harness wait there until `release`')
    start.add_argument('--size', default=SIZE, type=display_size, help='the size of the display (default: %(default)s)')
    start.add_argument('--window', action='store_true',
                       help='show the session in a window on the display WAYLAND_DISPLAY names')
    start.add_argument('--no-build', action='store_true')
    add('down', 'stop the session')
    add('reload', 'build, restart what changed, and look')
    add('accounts', 'say how each real harness would sign in')
    add('sign-in', 'sign a harness in for lab sessions').add_argument('name', choices=live_accounts.HARNESSES)
    saved = add('play', 'start a session, take the steps in a file, one a line, and stop')
    saved.add_argument('file', type=Path)
    saved.add_argument('--no-build', action='store_true')
    pair = add('compare', 'say where the pictures of two sessions that took the same steps differ, and exit 1 if any do')
    pair.add_argument('before', type=session_folder)
    pair.add_argument('after', type=session_folder)
    add('do', 'take several steps in one call').add_argument(
        'steps', nargs='+', metavar='step', help="each step quoted, as in: do 'press new-thread' 'type \"Hello\"' look")
    steps.add_parser('keep')
    inner = steps.add_parser('serve')
    inner.add_argument('--held', type=int)
    inner.add_argument('request')
    for name, words, about in STEPS:
        step = add(name, about)
        for word in words.split():
            count = word[0] if word[0] in '?*+' else None
            step.add_argument(word.lstrip('?*+'), **({'nargs': count} if count else {}))
    return parser


def step_words(options):
    names = next(words for name, words, _ in STEPS if name == options.step)
    values = [getattr(options, word.lstrip('?*+')) for word in names.split()]
    words = [options.step, *(word for value in values if value is not None
                             for word in (value if isinstance(value, list) else [value]))]
    typed = words[2:] if options.step == 'motion' else words
    return [word.replace('\\n', '\n') for word in words] if typed[:1] in (['type'], ['send']) else words


def display_size(text):
    if not re.fullmatch(r'[1-9][0-9]{2,3}x[1-9][0-9]{2,3}', text):
        raise argparse.ArgumentTypeError('give a width and a height, as in 900x700')
    return text


def session_folder(name):
    if not SESSION_NAME.fullmatch(name):
        raise SystemExit('A session name is letters, digits, dots, dashes and underscores')
    return SESSIONS / name


def limit_above_zero(limit):
    if limit is not None and limit <= 0:
        raise SystemExit('A limit is above 0 seconds')
    return limit


def split(line):
    try:
        return shlex.split(line)
    except ValueError as error:
        raise SystemExit(f'{line!r} cannot be read: {error}. Nothing was done') from None


def read_steps(lines):
    """The steps of `do`, each with its own limit or None, all read before the first is taken."""
    steps = []
    for line in lines:
        words = split(line)
        if not words or words[0] not in {name for name, *_ in STEPS}:
            raise SystemExit(f'{line!r} is no step. Nothing was done')
        step = command_line().parse_args(words)
        if 'session' in step:
            raise SystemExit(f'{line!r} names a session, which goes before or after all the steps. Nothing was done')
        steps.append((step_words(step), limit_above_zero(getattr(step, 'limit', None))))
    return steps


def show(lines):
    if lines:
        print('\n'.join(lines), flush=True)


def main(argv=None):
    options = command_line().parse_args(argv, argparse.Namespace(session='main', limit=STEP_LIMIT))
    limit_above_zero(options.limit)
    folder = session_folder(options.session)
    if options.step == 'serve':
        serve(json.loads(options.request))
        return
    if options.step == 'keep':
        keep(json.load(sys.stdin))
        return
    if options.step == 'up':
        up(folder, options)
    elif options.step == 'play':
        play(folder, options)
    elif options.step == 'compare':
        compare(options.before, options.after)
    elif options.step == 'accounts':
        accounts()
    elif options.step == 'sign-in':
        sign_in(options.name)
    elif not alive(folder):
        raise SystemExit(f'No session named {options.session} is running. Start one with: up')
    elif options.step == 'down':
        down(folder)
    elif options.step == 'reload':
        reload(folder, options.limit)
    elif options.step == 'do':
        for step, limit in read_steps(options.steps):
            show(drive(folder, step, limit or options.limit))
    else:
        show(drive(folder, step_words(options), options.limit))


if __name__ == '__main__':
    if sys.argv[1:2] not in (['serve'], ['keep']):
        signal.signal(signal.SIGPIPE, signal.SIG_DFL)
    main()
