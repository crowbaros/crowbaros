#!/usr/bin/env python3
"""Measure CrowbarOS app launch and shell launcher open times from Fulcrum's
`first frame shown:` log lines.

Time app launches or opening the shell launcher in a fresh Base VM:
  lab/void/launch_timing.py --only editor,viewer
  lab/void/launch_timing.py --only launcher

Compare two saved reports offline:
  lab/void/launch_timing.py compare before.json after.json [--repeat baseline2.json] [--json]

Run all modes against a fresh Base VM:
  lab/void/launch_timing.py --apps chromium,calculator --runs 6

Run against an already-booted VM or hardware over SSH:
  CROWBAR_UNLOCK_PASSWORD=... lab/void/launch_timing.py --ssh root@example.org --apps chromium,calculator --runs 6

Writes `launch-timing.json` with the first sample, median, range and every
run for each selected mode. The default includes launcher service, direct
and cold app launches plus idle and stalled shell launcher opens.
"""
import argparse
from contextlib import redirect_stdout
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import desktop_session
import guest
from evidence import EvidenceLog
from launch_report import compare_reports, format_comparison, format_summary, read_reports, summarize_runs
import quiet

void_base = guest.void_base

FULCRUM_CONTROL = '/run/crowbar-trusted/compositor/control'
LAUNCHER_SOCKET = '/run/crowbar-launch/socket'
UNLOCK_SOCKET = '/run/crowbar-unlock/socket'
SHELL_CONTROL = '/run/user/1001/crowbaros-shell/control.sock'
SHELL_USER = 'crowbar-shell'
COMPOSITOR_LOG_DIR = '/var/log/crowbar-compositor'
LAUNCHER_LAYER_NAMESPACE = 'crowbaros-launcher'
UNLOCK_PASSWORD_ENV = 'CROWBAR_UNLOCK_PASSWORD'

APPS = {
    'chromium': {
        'desktop': '/usr/share/applications/chromium.desktop',
        'program': ['/usr/local/bin/chromium'],
        'app_id': 'chromium',
    },
    'calculator': {
        'desktop': '/usr/share/applications/com.crowbaros.Calc.desktop',
        'program': ['/usr/local/bin/crowbaros-calc'],
        'app_id': 'com.crowbaros.Calc',
    },
    'files': {
        'desktop': '/usr/share/applications/com.crowbaros.Files.desktop',
        'program': ['/usr/local/bin/crowbaros-files'],
        'app_id': 'com.crowbaros.Files',
    },
    'editor': {
        'desktop': '/usr/share/applications/com.crowbaros.Editor.desktop',
        'program': ['/usr/local/bin/crowbaros-editor'],
        'app_id': 'com.crowbaros.Editor',
    },
    'viewer': {
        'desktop': '/usr/share/applications/com.crowbaros.Viewer.desktop',
        'program': ['/usr/local/bin/crowbaros-viewer'],
        'app_id': 'com.crowbaros.Viewer',
    },
    'monitor': {
        'desktop': '/usr/share/applications/com.crowbaros.Monitor.desktop',
        'program': ['/usr/local/bin/crowbaros-monitor'],
        'app_id': 'com.crowbaros.Monitor',
    },
    'software': {
        'desktop': '/usr/share/applications/com.crowbaros.Software.desktop',
        'program': ['/usr/local/bin/crowbaros-software'],
        'app_id': 'com.crowbaros.Software',
    },
    'studio-settings': {
        'desktop': '/usr/share/applications/com.crowbaros.StudioSettings.desktop',
        'program': ['/usr/local/bin/crowbaros-studio-settings'],
        'app_id': 'com.crowbaros.StudioSettings',
    },
    'lever-settings': {
        'desktop': '/usr/share/applications/com.crowbaros.LeverSettings.desktop',
        'program': ['/usr/local/bin/crowbaros-lever-settings'],
        'app_id': 'com.crowbaros.LeverSettings',
    },
    'theme-studio': {
        'desktop': '/usr/share/applications/com.crowbaros.ThemeStudio.desktop',
        'program': ['/usr/local/bin/crowbaros-theme-studio'],
        'app_id': 'com.crowbaros.ThemeStudio',
    },
    'foot': {
        'desktop': '/usr/share/applications/foot.desktop',
        'program': ['/usr/bin/foot'],
        'app_id': 'foot',
    },
}

APP_ALIASES = {
    'calc': 'calculator',
    'packages': 'software',
    'terminal': 'foot',
}

ALL_MODES = ('launcher', 'direct', 'cold')

SVLOGD_STAMP_RE = re.compile(
    r'^(?P<date>\d{4}-\d{2}-\d{2})[_T ](?P<hms>\d{2}:\d{2}:\d{2})(?:\.(?P<frac>\d+))?Z?\s+'
)
FIRST_FRAME_WINDOW_RE = re.compile(
    r'first frame shown: window (?P<window_id>0x[0-9a-fA-F]+)(?: (?P<app_id>\S+))? '
    r'pid=(?P<pid>\d+) (?P<rest>.+)$'
)
FIRST_FRAME_LAYER_RE = re.compile(
    r'first frame shown: layer (?P<namespace>\S+) '
    r'pid=(?P<pid>\d+) (?P<rest>.+)$'
)
LAYER_SHOWN_AGAIN_RE = re.compile(
    r'layer (?P<namespace>\S+) shown again '
    r'pid=(?P<pid>\d+)(?: (?P<rest>.+))?$'
)
AFTER_CONNECT_RE = re.compile(r'(?P<ms>\d+(?:\.\d+)?) ms after its client connected')
AFTER_COMMIT_RE = re.compile(r'(?P<ms>\d+(?:\.\d+)?) ms after its first commit')
AFTER_LAUNCHING_RE = re.compile(r'(?P<ms>\d+(?:\.\d+)?) ms after the shell said it is launching')

GUEST_LOG_CURSOR = r"""
import json, os, sys

path = os.path.join(sys.argv[1], 'current')
try:
    st = os.stat(path)
    cursor = {'ino': st.st_ino, 'size': st.st_size}
except FileNotFoundError:
    cursor = {'ino': 0, 'size': 0}
print(json.dumps(cursor))
"""

GUEST_WAIT_FIRST_FRAME = r"""
import glob, os, re, sys, time

log_dir = sys.argv[1]
start_ino = int(sys.argv[2])
start_size = int(sys.argv[3])
kind = sys.argv[4]
target = sys.argv[5].lower()
require_launching = sys.argv[6] == '1'
timeout = float(sys.argv[7])

window_re = re.compile(
    r'first frame shown: window (?P<window_id>0x[0-9a-fA-F]+)(?: (?P<app_id>\S+))? '
    r'pid=(?P<pid>\d+) (?P<rest>.+)$'
)
layer_re = re.compile(
    r'first frame shown: layer (?P<namespace>\S+) '
    r'pid=(?P<pid>\d+) (?P<rest>.+)$'
)
layer_again_re = re.compile(
    r'layer (?P<namespace>\S+) shown again '
    r'pid=(?P<pid>\d+)(?: (?P<rest>.+))?$'
)

def matches(line):
    if kind == 'window':
        if 'first frame shown:' not in line:
            return False
        m = window_re.search(line)
        if not m or (m.group('app_id') or '').lower() != target:
            return False
        if require_launching and 'after the shell said it is launching' not in m.group('rest'):
            return False
        return True
    if 'first frame shown:' in line:
        m = layer_re.search(line)
        return bool(m and m.group('namespace').lower() == target)
    if 'shown again' in line:
        m = layer_again_re.search(line)
        return bool(m and m.group('namespace').lower() == target)
    return False

def read_range(path, offset):
    with open(path, 'rb') as handle:
        handle.seek(offset)
        data = handle.read()
        return data, handle.tell()

def find_rotated(directory, ino):
    if not ino:
        return None
    for candidate in sorted(glob.glob(os.path.join(directory, '@*'))):
        try:
            if os.stat(candidate).st_ino == ino:
                return candidate
        except OSError:
            continue
    return None

current_path = os.path.join(log_dir, 'current')
cur_ino = start_ino
cur_offset = start_size
checked_rotated = False
buf = b''
deadline = time.monotonic() + timeout

while True:
    chunks = []
    try:
        st = os.stat(current_path)
    except FileNotFoundError:
        st = None
    if st is not None:
        if st.st_ino != cur_ino:
            if cur_ino and not checked_rotated:
                rotated = find_rotated(log_dir, cur_ino)
                if rotated is not None:
                    try:
                        tail_data, _ = read_range(rotated, cur_offset)
                        if tail_data:
                            chunks.append(tail_data)
                    except OSError:
                        pass
                checked_rotated = True
            cur_ino = st.st_ino
            cur_offset = 0
        if st.st_size < cur_offset:
            cur_offset = 0
        if st.st_size > cur_offset:
            try:
                data, cur_offset = read_range(current_path, cur_offset)
                if data:
                    chunks.append(data)
            except OSError:
                pass
    for chunk in chunks:
        buf += chunk
        while b'\n' in buf:
            raw_line, buf = buf.split(b'\n', 1)
            line = raw_line.decode('utf-8', errors='replace').strip()
            if matches(line):
                print(line)
                sys.exit(0)
    if time.monotonic() >= deadline:
        sys.stderr.write(f'timed out waiting for first frame shown ({kind} {target})\n')
        sys.exit(1)
    time.sleep(0.05)
"""

GUEST_SHELL_LAUNCH = r"""
import json, socket, struct, sys

control_path, launcher_path, desktop = sys.argv[1], sys.argv[2], sys.argv[3]

def send_frame(sock, payload):
    data = payload.encode()
    sock.sendall(struct.pack('>I', len(data)) + data)

def read_frame(stream):
    header = stream.read(4)
    if len(header) < 4:
        raise EOFError('peer closed before frame length')
    size = struct.unpack('>I', header)[0]
    body = stream.read(size)
    if len(body) < size:
        raise EOFError('peer closed mid-frame')
    return body

with socket.socket(socket.AF_UNIX) as ctrl:
    ctrl.settimeout(5.0)
    ctrl.connect(control_path)
    ctrl_in = ctrl.makefile('rb')
    send_frame(ctrl, '{"version":1}')
    if read_frame(ctrl_in) != b'{"version":1}':
        raise RuntimeError('unexpected control version handshake')
    send_frame(ctrl, '{"op":"launching"}')
    while True:
        reply = json.loads(read_frame(ctrl_in).decode())
        if 'reply' in reply:
            if reply.get('reply') != 'launching':
                raise RuntimeError(f'launching refused: {reply}')
            token = reply['token']
            break

with socket.socket(socket.AF_UNIX) as launch:
    launch.settimeout(15.0)
    launch.connect(launcher_path)
    launch.sendall((json.dumps({'op': 'launch', 'desktop': desktop, 'activation_token': token}) + '\n').encode())
    line = launch.makefile('rb').readline().decode()
    reply = json.loads(line)
    if not reply.get('ok'):
        raise RuntimeError(f'launch refused: {reply}')
"""

GUEST_DIRECT_LAUNCH = r"""
import subprocess, sys, time

program = sys.argv[1:]
started = time.time()
subprocess.Popen(
    ['/usr/local/bin/crowbar-launcher', 'as-app', *program],
    start_new_session=True,
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
)
print(f'{started:.6f}')
"""

GUEST_UNLOCK_STDIN = r"""
import json, socket, sys

password = sys.stdin.read().rstrip('\r\n')
with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(10.0)
    sock.connect(sys.argv[1])
    sock.sendall((json.dumps({'password': password}) + '\n').encode())
    reply = json.loads(sock.makefile('rb').readline().decode())
if not reply.get('ok'):
    raise SystemExit(f'unlock failed: {reply}')
"""

GUEST_TEMP_UNLOCK = r"""
import os, pwd, secrets, signal, subprocess, sys

uid = int(sys.argv[1])
unlock_sock = sys.argv[2]
shell_user = sys.argv[3]
unlock_script = sys.argv[4]
shadow_path = sys.argv[5] if len(sys.argv) > 5 else '/etc/shadow'
unlock_bin = sys.argv[6] if len(sys.argv) > 6 else '/usr/local/bin/crowbar-unlock'

user = pwd.getpwuid(uid).pw_name
original = open(shadow_path, 'rb').read()
stat_info = os.stat(shadow_path)

def on_signal(signum, _frame):
    raise SystemExit(128 + signum)

for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
    signal.signal(sig, on_signal)

def write_shadow(data):
    tmp = f'{shadow_path}.crowbar-timing-{os.getpid()}'
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        try:
            os.fchown(fd, stat_info.st_uid, stat_info.st_gid)
        except PermissionError:
            pass
        os.fchmod(fd, stat_info.st_mode & 0o7777)
        with os.fdopen(fd, 'wb') as handle:
            fd = -1
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp, shadow_path)
    except BaseException:
        if fd >= 0:
            os.close(fd)
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise

password = secrets.token_hex(24)
pw_hash = subprocess.check_output(
    [unlock_bin, 'hash', password],
    text=True,
).strip()

lines = original.decode('utf-8').splitlines(keepends=True)
replaced = False
updated = []
prefix = f'{user}:'
for line in lines:
    if line.startswith(prefix):
        fields = line.split(':')
        fields[1] = pw_hash
        updated.append(':'.join(fields))
        replaced = True
    else:
        updated.append(line)
if not replaced:
    raise SystemExit(f'{user} not found in {shadow_path}')

written = False
try:
    write_shadow(''.join(updated).encode('utf-8'))
    written = True
    cmd = ['python3', '-c', unlock_script, unlock_sock]
    if shell_user:
        cmd = ['chpst', '-u', f'{shell_user}:{shell_user}', *cmd]
    proc = subprocess.run(
        cmd,
        input=password + '\n',
        text=True,
        capture_output=True,
        check=False,
    )
    if proc.returncode != 0:
        raise SystemExit(proc.stderr or proc.stdout or f'unlock exited {proc.returncode}')
finally:
    if written:
        for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            signal.signal(sig, signal.SIG_IGN)
        write_shadow(original)
"""

GUEST_LAUNCHER_OPEN = r"""
import json, socket, subprocess, sys, time

shell_control = sys.argv[1]
stall_socket = sys.argv[2] if len(sys.argv) > 2 else ''
stall_hold_secs = float(sys.argv[3]) if len(sys.argv) > 3 else 4.0

stall_pid = None
if stall_socket:
    holder = '\n'.join([
        'import socket, sys, time',
        's = socket.socket(socket.AF_UNIX)',
        's.settimeout(5.0)',
        's.connect(sys.argv[1])',
        'print("ready", flush=True)',
        'time.sleep(float(sys.argv[2]))',
        's.close()',
    ])
    proc = subprocess.Popen(
        ['python3', '-c', holder, stall_socket, str(stall_hold_secs)],
        start_new_session=True,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    ready = proc.stdout.readline()
    proc.stdout.close()
    if ready.strip() != b'ready':
        proc.kill()
        raise SystemExit('failed to open stalled launcher-service connection')
    stall_pid = proc.pid

started = time.time()
with socket.socket(socket.AF_UNIX) as ctrl:
    ctrl.settimeout(5.0)
    ctrl.connect(shell_control)
    ctrl.sendall(b'launcher')

print(json.dumps({'t0': started, 'stall_pid': stall_pid}))
"""

GUEST_LAUNCHER_TOGGLE = r"""
import socket, sys

with socket.socket(socket.AF_UNIX) as ctrl:
    ctrl.settimeout(5.0)
    ctrl.connect(sys.argv[1])
    ctrl.sendall(b'launcher')
"""

GUEST_WAIT_PID_EXIT = r"""
import os, signal, sys, time

pid = int(sys.argv[1])
grace = float(sys.argv[2])

def alive(target):
    try:
        os.kill(target, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True

def managed_by_runsv(target):
    try:
        stat_text = open(f'/proc/{target}/stat', 'r', encoding='utf-8').read()
        rest = stat_text.rsplit(')', 1)[1].split()
        ppid = int(rest[1])
        comm = open(f'/proc/{ppid}/comm', 'r', encoding='utf-8').read().strip()
        return comm == 'runsv'
    except OSError:
        return False

def wait_until_gone(target, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not alive(target):
            return True
        time.sleep(0.1)
    return not alive(target)

if wait_until_gone(pid, grace):
    sys.exit(0)
if managed_by_runsv(pid):
    sys.exit(0)
try:
    os.kill(pid, signal.SIGTERM)
except ProcessLookupError:
    sys.exit(0)
if wait_until_gone(pid, 2.0):
    sys.exit(0)
try:
    os.kill(pid, signal.SIGKILL)
except ProcessLookupError:
    sys.exit(0)
wait_until_gone(pid, 1.0)
"""


def parse_svlogd_timestamp(line):
    """Parse a leading `svlogd -tt` UTC timestamp into Unix epoch seconds."""
    match = SVLOGD_STAMP_RE.match(line)
    if not match:
        return None
    dt = datetime.strptime(
        f"{match.group('date')} {match.group('hms')}",
        '%Y-%m-%d %H:%M:%S',
    ).replace(tzinfo=timezone.utc)
    frac = match.group('frac')
    return dt.timestamp() + (float(f'0.{frac}') if frac else 0.0)


def parse_first_frame_line(line):
    """Parse one Fulcrum `first frame shown:` or `layer ... shown again` log line, or return None."""
    stripped = line.strip()
    stamp = parse_svlogd_timestamp(stripped)
    if 'first frame shown:' in stripped:
        window_match = FIRST_FRAME_WINDOW_RE.search(stripped)
        layer_match = None if window_match else FIRST_FRAME_LAYER_RE.search(stripped)
        if window_match:
            rest = window_match.group('rest')
            record = {
                'kind': 'window',
                'window_id': window_match.group('window_id'),
                'app_id': window_match.group('app_id') or '',
                'namespace': None,
                'pid': int(window_match.group('pid')),
            }
        elif layer_match:
            rest = layer_match.group('rest')
            record = {
                'kind': 'layer',
                'window_id': None,
                'app_id': None,
                'namespace': layer_match.group('namespace'),
                'pid': int(layer_match.group('pid')),
            }
        else:
            return None
        connect_match = AFTER_CONNECT_RE.search(rest)
        if not connect_match:
            return None
        commit_match = AFTER_COMMIT_RE.search(rest)
        launching_match = AFTER_LAUNCHING_RE.search(rest)
        record['after_connect_ms'] = float(connect_match.group('ms'))
        record['after_first_commit_ms'] = float(commit_match.group('ms')) if commit_match else None
        record['after_launching_ms'] = float(launching_match.group('ms')) if launching_match else None
        record['svlogd_epoch'] = stamp
        record['line'] = stripped
        return record
    if 'shown again' in stripped:
        again_match = LAYER_SHOWN_AGAIN_RE.search(stripped)
        if not again_match:
            return None
        rest = again_match.group('rest') or ''
        commit_match = AFTER_COMMIT_RE.search(rest)
        return {
            'kind': 'layer',
            'window_id': None,
            'app_id': None,
            'namespace': again_match.group('namespace'),
            'pid': int(again_match.group('pid')),
            'after_connect_ms': None,
            'after_first_commit_ms': float(commit_match.group('ms')) if commit_match else None,
            'after_launching_ms': None,
            'svlogd_epoch': stamp,
            'line': stripped,
        }
    return None


def resolve_app_names(raw):
    """Parse a comma-separated `--apps` list and return canonical app names."""
    names = []
    for item in raw.split(','):
        key = item.strip().lower()
        if not key:
            continue
        canonical = APP_ALIASES.get(key, key)
        if canonical not in APPS:
            known = ', '.join(sorted(APPS))
            raise ValueError(f'unknown app {item.strip()!r}; choose from: {known}')
        if canonical not in names:
            names.append(canonical)
    if not names:
        raise ValueError('at least one app must be named')
    return names


def resolve_modes(raw):
    """Parse a comma-separated `--modes` list and validate non-empty known modes."""
    modes = tuple(m.strip().lower() for m in raw.split(',') if m.strip())
    if not modes:
        raise ValueError(f"at least one mode must be named; choose from: {', '.join(ALL_MODES)}")
    unknown = [m for m in modes if m not in ALL_MODES]
    if unknown:
        raise ValueError(f"unknown modes: {', '.join(unknown)}; choose from: {', '.join(ALL_MODES)}")
    return modes


def resolve_password(password_arg, password_stdin, environ=None, stdin_stream=None):
    """Resolve the unlock password from stdin, CLI flag, or environment variable."""
    env = os.environ if environ is None else environ
    stream = sys.stdin if stdin_stream is None else stdin_stream
    if password_stdin or password_arg == '-':
        return stream.readline().rstrip('\r\n')
    if password_arg is not None:
        return password_arg
    return env.get(UNLOCK_PASSWORD_ENV)


class SshTarget:
    """Adapter exposing an already-running SSH target with `DesktopSession`'s VM surface."""

    def __init__(self, target, work, port=None, identity=None):
        self.target = target
        self.work = Path(work)
        self.work.mkdir(parents=True, exist_ok=True)
        self.port = port
        self.identity = identity
        self.target_kind = 'ssh'
        self.revision = None
        self.dirty = None

    def ssh(self, command, check=True, timeout=120, user=None, input=None):
        destination = self.target
        if user and '@' not in destination:
            destination = f'{user}@{destination}'
        elif user and destination.split('@', 1)[0] != user:
            destination = f'{user}@{destination.split("@", 1)[1]}'
        args = ['ssh', '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=accept-new', '-o', 'LogLevel=ERROR']
        if self.port is not None:
            args.extend(['-p', str(self.port)])
        if self.identity is not None:
            args.extend(['-i', str(self.identity)])
        args.extend([destination, command])
        result = subprocess.run(args, input=input, text=True, capture_output=True, timeout=timeout)
        if check and result.returncode != 0:
            raise RuntimeError(
                f'guest command failed ({result.returncode}): {command}\n'
                f'{result.stdout}{result.stderr}'
            )
        return result


def compositor_log_cursor(session):
    """Capture the current inode and byte offset of Fulcrum's active svlogd file."""
    out = session.guest.ssh(
        'python3 -c ' + shlex.quote(GUEST_LOG_CURSOR) + ' ' + shlex.quote(COMPOSITOR_LOG_DIR),
        check=True,
        timeout=15,
    ).stdout
    data = json.loads(out.strip().splitlines()[-1])
    return int(data['ino']), int(data['size'])


def wait_first_frame(session, cursor, kind, target, require_launching=False, timeout=30.0):
    """Watch Fulcrum's log inside the guest until a matching `first frame shown:` line arrives."""
    ino, size = cursor
    cmd = (
        'python3 -c '
        + shlex.quote(GUEST_WAIT_FIRST_FRAME)
        + ' '
        + ' '.join(
            shlex.quote(str(arg))
            for arg in (
                COMPOSITOR_LOG_DIR,
                ino,
                size,
                kind,
                target,
                '1' if require_launching else '0',
                f'{timeout:.1f}',
            )
        )
    )
    result = session.guest.ssh(cmd, check=False, timeout=max(int(timeout) + 15, 20))
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip() or f'{kind} {target}'
        raise TimeoutError(f'timed out waiting for first frame shown: {detail}')
    line = result.stdout.strip().splitlines()[-1]
    parsed = parse_first_frame_line(line)
    if parsed is None:
        raise RuntimeError(f'could not parse first frame line: {line!r}')
    return parsed


def unlock_session(session, password=None, temp_password=False, allow_default_lab_password=True):
    """Unlock the desktop if locked, using a supplied password or a temporary shadow hash."""
    session.ready()
    if not session.snapshot().get('locked'):
        return
    session.wait('the lock screen is shown', session.lock_screen_shown)
    if temp_password:
        session.guest.ssh(
            'python3 -c ' + shlex.quote(GUEST_TEMP_UNLOCK) + ' '
            + ' '.join(
                shlex.quote(arg)
                for arg in (str(void_base.PERSON_UID), UNLOCK_SOCKET, SHELL_USER, GUEST_UNLOCK_STDIN)
            ),
            check=True,
            timeout=30,
        )
    else:
        if password is None:
            if not allow_default_lab_password:
                raise RuntimeError(
                    f'desktop is locked; pass --password-stdin or set {UNLOCK_PASSWORD_ENV}'
                )
            secret = 'crowbar'
        else:
            secret = password
        session.guest.ssh(
            f'chpst -u {SHELL_USER}:{SHELL_USER} python3 -c '
            + shlex.quote(GUEST_UNLOCK_STDIN) + ' ' + shlex.quote(UNLOCK_SOCKET),
            input=secret + '\n',
            check=True,
            timeout=20,
        )
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))


def close_window_and_wait(session, window_id, pid=None):
    """Close `window_id` through Fulcrum's control channel and wait for its process to exit."""
    session.ask_framed(
        FULCRUM_CONTROL,
        {'op': 'close_window', 'id': window_id},
        user=SHELL_USER,
        timeout=10,
    )
    session.wait(
        f'window {window_id} closes',
        lambda: all(c.get('address') != window_id for c in session.snapshot().get('clients', [])),
        timeout=15,
    )
    if pid:
        session.guest.ssh(
            'python3 -c ' + shlex.quote(GUEST_WAIT_PID_EXIT) + f' {int(pid)} 3.0',
            check=False,
            timeout=15,
        )


def close_all_app_windows(session, app_id):
    """Close any open windows matching `app_id` before starting a timed series."""
    for client in session.snapshot().get('clients', []):
        if client.get('class', '').lower() == app_id.lower():
            address = client.get('address')
            if address:
                close_window_and_wait(session, address)


def drop_page_cache(session):
    """Flush and drop the guest Linux page cache to approximate a cold start."""
    session.run('sync && echo 3 > /proc/sys/vm/drop_caches', timeout=20)


def run_launcher_launch(session, app_spec, cold=False):
    """Launch an app as the shell does and measure to Fulcrum's launching duration."""
    app_id = app_spec['app_id']
    if cold:
        drop_page_cache(session)
    cursor = compositor_log_cursor(session)
    session.run(
        f'chpst -u {SHELL_USER}:{SHELL_USER} python3 -c '
        + shlex.quote(GUEST_SHELL_LAUNCH)
        + ' '
        + ' '.join(shlex.quote(arg) for arg in (FULCRUM_CONTROL, LAUNCHER_SOCKET, app_spec['desktop'])),
        timeout=30,
    )
    event = wait_first_frame(
        session,
        cursor,
        'window',
        app_id,
        require_launching=True,
        timeout=45.0,
    )
    try:
        return {
            'ms': round(event['after_launching_ms'], 1),
            'after_connect_ms': event['after_connect_ms'],
            'after_first_commit_ms': event['after_first_commit_ms'],
            'after_launching_ms': event['after_launching_ms'],
            'window_id': event['window_id'],
            'app_id': event['app_id'],
            'pid': event['pid'],
            'line': event['line'],
        }
    finally:
        close_window_and_wait(session, event['window_id'], event['pid'])


def run_direct_launch(session, app_spec):
    """Launch an app directly via `crowbar-launcher as-app` and measure from guest timestamp."""
    app_id = app_spec['app_id']
    person, _home = session.person()
    cursor = compositor_log_cursor(session)
    out = session.run(
        f'chpst -u "{person}:$(id -Gn {person} | tr " " :)" python3 -c '
        + shlex.quote(GUEST_DIRECT_LAUNCH)
        + ' '
        + ' '.join(shlex.quote(arg) for arg in app_spec['program']),
        timeout=30,
    )
    t0 = float(out.strip().splitlines()[-1])
    event = wait_first_frame(
        session,
        cursor,
        'window',
        app_id,
        require_launching=False,
        timeout=45.0,
    )
    if event['svlogd_epoch'] is None:
        raise RuntimeError(f'missing svlogd timestamp on line: {event["line"]!r}')
    elapsed_ms = round((event['svlogd_epoch'] - t0) * 1000.0, 1)
    try:
        return {
            'ms': elapsed_ms,
            'after_connect_ms': event['after_connect_ms'],
            'after_first_commit_ms': event['after_first_commit_ms'],
            'window_id': event['window_id'],
            'app_id': event['app_id'],
            'pid': event['pid'],
            'line': event['line'],
        }
    finally:
        close_window_and_wait(session, event['window_id'], event['pid'])


def run_launcher_open(session, stalled=False):
    """Time opening the shell launcher via its control socket, idle or with a stalled launcher service."""
    cursor = compositor_log_cursor(session)
    open_count_before = session.count('SHELL launcher open=true', service='shell')
    close_count_before = session.count('SHELL launcher open=false', service='shell')
    args = [SHELL_CONTROL]
    if stalled:
        args.extend([LAUNCHER_SOCKET, '4.0'])
    out = session.run(
        f'chpst -u {SHELL_USER}:{SHELL_USER} python3 -c '
        + shlex.quote(GUEST_LAUNCHER_OPEN)
        + ' '
        + ' '.join(shlex.quote(arg) for arg in args),
        timeout=20,
    )
    info = json.loads(out.strip().splitlines()[-1])
    t0 = float(info['t0'])
    stall_pid = info.get('stall_pid')
    opened = False
    try:
        event = wait_first_frame(
            session,
            cursor,
            'layer',
            LAUNCHER_LAYER_NAMESPACE,
            require_launching=False,
            timeout=20.0,
        )
        opened = True
        if event['svlogd_epoch'] is None:
            raise RuntimeError(f'missing svlogd timestamp on line: {event["line"]!r}')
        elapsed_ms = round((event['svlogd_epoch'] - t0) * 1000.0, 1)
        return {
            'ms': elapsed_ms,
            'after_connect_ms': event['after_connect_ms'],
            'after_first_commit_ms': event['after_first_commit_ms'],
            'namespace': event['namespace'],
            'pid': event['pid'],
            'line': event['line'],
        }
    finally:
        try:
            if stall_pid:
                session.guest.ssh(f'kill {int(stall_pid)} 2>/dev/null || true', check=False, timeout=5)
            should_close = opened or session.count('SHELL launcher open=true', service='shell') > open_count_before
            if should_close:
                session.guest.ssh(
                    f'chpst -u {SHELL_USER}:{SHELL_USER} python3 -c '
                    + shlex.quote(GUEST_LAUNCHER_TOGGLE) + ' ' + shlex.quote(SHELL_CONTROL),
                    check=False,
                    timeout=10,
                )
                session.wait(
                    'launcher closes',
                    lambda: session.count('SHELL launcher open=false', service='shell') > close_count_before,
                    timeout=10,
                )
        except Exception as cleanup_error:
            session.log(f'launcher cleanup warning: {cleanup_error!r}')
            if opened:
                raise


def measure_all(session, app_names, runs, modes=ALL_MODES, include_launcher_open=True, launcher_runs=None):
    """Run all requested app launch modes and launcher-open timings and return the report dict."""
    report = {
        'target': getattr(session.guest, 'target_kind', 'vm'),
        'revision': getattr(session.guest, 'revision', None),
        'dirty': getattr(session.guest, 'dirty', None),
        'runs': runs,
        'apps': {},
        'launcher_open': {},
    }
    for name in app_names:
        spec = APPS[name]
        close_all_app_windows(session, spec['app_id'])
        app_report = {}
        if 'launcher' in modes:
            series = [run_launcher_launch(session, spec, cold=False) for _ in range(runs)]
            app_report['launcher'] = summarize_runs(series)
        if 'direct' in modes:
            series = [run_direct_launch(session, spec) for _ in range(runs)]
            app_report['direct'] = summarize_runs(series)
        if 'cold' in modes:
            series = [run_launcher_launch(session, spec, cold=True) for _ in range(runs)]
            app_report['cold'] = summarize_runs(series)
        report['apps'][name] = app_report
    if include_launcher_open:
        count = runs if launcher_runs is None else launcher_runs
        report['launcher_open']['idle'] = summarize_runs(
            [run_launcher_open(session, stalled=False) for _ in range(count)]
        )
        report['launcher_open']['stalled'] = summarize_runs(
            [run_launcher_open(session, stalled=True) for _ in range(count)]
        )
    return report


def compare(argv):
    parser = argparse.ArgumentParser(prog='launch_timing.py compare',
                                     description='Compare first-frame medians offline. Positive changes mean slower.')
    parser.add_argument('before', type=Path)
    parser.add_argument('after', type=Path)
    parser.add_argument('--repeat', type=Path, help='second clean run of the baseline to show variation')
    parser.add_argument('--json', action='store_true', help='print the comparison as JSON')
    args = parser.parse_args(argv)
    try:
        result = compare_reports(*read_reports(args))
        print(json.dumps(result, indent=2) if args.json else format_comparison(result))
    except (OSError, ValueError, KeyError, TypeError, AttributeError, OverflowError) as error:
        parser.error(f'cannot compare launch reports: {error}')
    return 0


def build_parser():
    """Build the CLI argument parser."""
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    guest.add_arguments(parser)
    quiet.add_argument(parser)
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument('--only', metavar='APPS|launcher',
                           help='time just these apps via the launcher service, or just opening the launcher')
    selection.add_argument(
        '--apps',
        default='chromium,calculator',
        help='comma-separated apps (default: chromium,calculator). Choices: ' + ', '.join(APPS),
    )
    parser.add_argument(
        '--runs',
        type=int,
        default=6,
        help='number of timed launches per mode (default: 6)',
    )
    parser.add_argument(
        '--launcher-runs',
        type=int,
        default=None,
        help='number of timed launcher opens per mode (default: same as --runs)',
    )
    parser.add_argument(
        '--modes',
        help='comma-separated app modes to run: launcher,direct,cold (default: all)',
    )
    parser.add_argument(
        '--skip-launcher-open',
        action='store_true',
        help='skip timing the shell launcher open (idle and stalled)',
    )
    parser.add_argument(
        '--output',
        type=Path,
        default=None,
        help='where to write launch-timing.json (default: <run-dir>/launch-timing.json)',
    )
    parser.add_argument(
        '--ssh',
        default=None,
        help='run against an already-booted VM or host over SSH (e.g. root@example.org)',
    )
    parser.add_argument(
        '--port',
        type=int,
        default=None,
        help='SSH port when --ssh is used',
    )
    parser.add_argument(
        '--identity',
        type=Path,
        default=None,
        help='SSH identity file when --ssh is used',
    )
    parser.add_argument(
        '--password',
        default=None,
        help=(
            f"person's password for unlocking a locked desktop (prefer {UNLOCK_PASSWORD_ENV} "
            "or --password-stdin to keep it off argv; pass '-' to read one line from stdin)"
        ),
    )
    parser.add_argument(
        '--password-stdin',
        action='store_true',
        help="read the person's unlock password from the first line of stdin",
    )
    parser.add_argument(
        '--temp-password',
        action='store_true',
        help='unlock a disposable VM with a temporary /etc/shadow hash and restore the original entry immediately',
    )
    return parser


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] == 'compare':
        return compare(argv[1:])
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.runs < 1:
        parser.error('--runs must be at least 1')
    if args.launcher_runs is not None and args.launcher_runs < 1:
        parser.error('--launcher-runs must be at least 1')
    if args.temp_password and args.ssh:
        parser.error(
            f'--temp-password cannot be used with --ssh; supply --password-stdin or {UNLOCK_PASSWORD_ENV}'
        )
    try:
        if args.only is not None:
            if args.modes is not None or args.skip_launcher_open or args.launcher_runs is not None:
                parser.error('--only takes --runs, omit --modes, --skip-launcher-open and --launcher-runs')
            app_names = [] if args.only == 'launcher' else resolve_app_names(args.only)
            modes = ('launcher',)
            include_launcher_open = not app_names
        else:
            app_names = resolve_app_names(args.apps)
            modes = ALL_MODES if args.modes is None else resolve_modes(args.modes)
            include_launcher_open = not args.skip_launcher_open
    except ValueError as error:
        parser.error(str(error))

    password = resolve_password(args.password, args.password_stdin)

    vm = None
    if args.ssh:
        work_dir = args.output.resolve().parent if args.output else Path(tempfile.mkdtemp(prefix='crowbar-launch-timing-'))
        target = SshTarget(args.ssh, work_dir, port=args.port, identity=args.identity)
    else:
        void_base.preflight(vm=True, build=args.build)
        vm = guest.Guest.create(guest.ROOT / '.lab/void-launch-timing', 'crowbaros-launch-timing')
        target = vm
    session = desktop_session.DesktopSession(target, evidence=EvidenceLog(target.work / 'desktop.log', echo=False))
    print(f'Launch timing run directory: {target.work}', flush=True)

    failed = False
    try:
        if vm is not None:
            build_log = vm.work / 'build.log'
            if not args.build:
                print(guest.NOT_EVIDENCE, flush=True)
                session.log(guest.NOT_EVIDENCE)
            guest.build_base(build_log, build=args.build)
            with redirect_stdout(session.logfile):
                vm.start()
            vm.wait_ssh()
        unlock_session(
            session,
            password=password,
            temp_password=args.temp_password,
            allow_default_lab_password=vm is not None,
        )
        read = quiet.unavailable if vm is None else quiet.read
        quiet.wait_until_quiet(args.wait_quiet, read=read)
        with quiet.Watch(read=read) as watch:
            report = measure_all(
                session,
                app_names,
                args.runs,
                modes=modes,
                include_launcher_open=include_launcher_open,
                launcher_runs=args.launcher_runs,
            )
        report['host_pressure'] = watch.summary()
        report['build'] = 'external' if vm is None else ('fresh' if args.build else 'reused')
        out_path = args.output or (session.work / 'launch-timing.json')
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
        summary = format_summary(report)
        session.log(summary)
        session.log(f'Wrote {out_path}')
        print(summary)
        print(f'Wrote {out_path}')
    except BaseException as error:
        failed = True
        session.log(f'FAIL: {error!r}')
        if not isinstance(error, Exception):
            raise
        print(f'FAIL: {error}', file=sys.stderr)
    finally:
        if vm is not None and vm.running():
            if failed:
                session.diagnostics()
            vm.stop()
        if vm is not None and not failed:
            vm.discard_disk()
        session.close()
    return int(failed)


if __name__ == '__main__':
    raise SystemExit(main())
