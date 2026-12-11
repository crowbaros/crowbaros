#!/usr/bin/env python3
"""Measure CrowbarOS app launch and shell launcher open times from Fulcrum's
`first frame shown:` log lines.

Run against a fresh Base VM:
  lab/void/launch_timing.py --apps chromium,calculator --runs 6

Run against an already-booted VM or hardware over SSH:
  lab/void/launch_timing.py --ssh root@example.org --apps chromium,calculator --runs 6 --password ...

Writes `launch-timing.json` with median, min, max, and every run for each app
in three modes (through the launcher service, directly via `crowbar-launcher
as-app`, and cold with the guest page cache dropped), plus the shell launcher's
open time idle and with a stalled launcher-service connection.
"""
import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import shlex
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import desktop_session  # noqa: E402
import guest  # noqa: E402

void_base = guest.void_base

FULCRUM_CONTROL = '/run/crowbar-trusted/compositor/control'
LAUNCHER_SOCKET = '/run/crowbar-launch/socket'
UNLOCK_SOCKET = '/run/crowbar-unlock/socket'
SHELL_CONTROL = '/run/user/1001/crowbaros-shell/control.sock'
SHELL_USER = 'crowbar-shell'
LAUNCHER_LAYER_NAMESPACE = 'crowbaros-launcher'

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
AFTER_CONNECT_RE = re.compile(r'(?P<ms>\d+(?:\.\d+)?) ms after its client connected')
AFTER_COMMIT_RE = re.compile(r'(?P<ms>\d+(?:\.\d+)?) ms after its first commit')
AFTER_LAUNCHING_RE = re.compile(r'(?P<ms>\d+(?:\.\d+)?) ms after the shell said it is launching')

GUEST_SHELL_LAUNCH = """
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
            if reply.get('reply') != 'ok':
                raise RuntimeError(f'launching refused: {reply}')
            break

with socket.socket(socket.AF_UNIX) as launch:
    launch.settimeout(15.0)
    launch.connect(launcher_path)
    launch.sendall((json.dumps({'op': 'launch', 'desktop': desktop}) + '\\n').encode())
    line = launch.makefile('rb').readline().decode()
    reply = json.loads(line)
    if not reply.get('ok'):
        raise RuntimeError(f'launch refused: {reply}')
"""

GUEST_DIRECT_LAUNCH = """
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

GUEST_UNLOCK_STDIN = """
import json, socket, sys

password = sys.stdin.read().rstrip('\\r\\n')
with socket.socket(socket.AF_UNIX) as sock:
    sock.settimeout(10.0)
    sock.connect(sys.argv[1])
    sock.sendall((json.dumps({'password': password}) + '\\n').encode())
    reply = json.loads(sock.makefile('rb').readline().decode())
if not reply.get('ok'):
    raise SystemExit(f'unlock failed: {reply}')
"""

GUEST_TEMP_UNLOCK = """
import json, os, pwd, secrets, socket, subprocess, sys

uid = int(sys.argv[1])
unlock_sock = sys.argv[2]
shell_user = sys.argv[3]
shadow_path = '/etc/shadow'
user = pwd.getpwuid(uid).pw_name
original = open(shadow_path, 'rb').read()
stat_info = os.stat(shadow_path)

def write_shadow(data):
    tmp = f'{shadow_path}.crowbar-timing-{os.getpid()}'
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, stat_info.st_mode & 0o7777)
    try:
        os.fchown(fd, stat_info.st_uid, stat_info.st_gid)
        os.write(fd, data)
        os.fsync(fd)
    finally:
        os.close(fd)
    os.replace(tmp, shadow_path)

password = secrets.token_hex(24)
pw_hash = subprocess.check_output(
    ['/usr/local/bin/crowbar-unlock', 'hash', password],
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

try:
    write_shadow(''.join(updated).encode('utf-8'))
    proc = subprocess.run(
        ['chpst', '-u', f'{shell_user}:{shell_user}', 'python3', '-c', sys.argv[4], unlock_sock],
        input=password + '\\n',
        text=True,
        capture_output=True,
        check=False,
    )
    if proc.returncode != 0:
        raise SystemExit(proc.stderr or proc.stdout or f'unlock exited {proc.returncode}')
finally:
    write_shadow(original)
"""

GUEST_LAUNCHER_OPEN = """
import json, os, socket, subprocess, sys, time

shell_control = sys.argv[1]
stall_socket = sys.argv[2] if len(sys.argv) > 2 else ''
stall_hold_secs = float(sys.argv[3]) if len(sys.argv) > 3 else 4.0

stall_pid = None
if stall_socket:
    holder = (
        'import socket, sys, time\\n'
        's = socket.socket(socket.AF_UNIX)\\n'
        's.settimeout(5.0)\\n'
        's.connect(sys.argv[1])\\n'
        'sys.stdout.write("ready\\n")\\n'
        'sys.stdout.flush()\\n'
        'time.sleep(float(sys.argv[2]))\\n'
        's.close()\\n'
    )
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

GUEST_LAUNCHER_TOGGLE = """
import socket, sys

with socket.socket(socket.AF_UNIX) as ctrl:
    ctrl.settimeout(5.0)
    ctrl.connect(sys.argv[1])
    ctrl.sendall(b'launcher')
"""

GUEST_WAIT_PID_EXIT = """
import os, sys, time

pid = int(sys.argv[1])
deadline = time.monotonic() + float(sys.argv[2])
while time.monotonic() < deadline:
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        break
    except PermissionError:
        pass
    time.sleep(0.1)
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
    """Parse one Fulcrum `first frame shown:` log line, or return None."""
    stripped = line.strip()
    if 'first frame shown:' not in stripped:
        return None
    stamp = parse_svlogd_timestamp(stripped)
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


def summarize_runs(runs):
    """Compute median, min, max, and full run list for a series of timed runs."""
    values = [run['ms'] for run in runs]
    if not values:
        raise ValueError('cannot summarize an empty list of runs')
    return {
        'median_ms': round(statistics.median(values), 1),
        'min_ms': round(min(values), 1),
        'max_ms': round(max(values), 1),
        'runs': runs,
    }


class SshTarget:
    """Adapter exposing an already-running SSH target with `DesktopSession`'s VM surface."""

    def __init__(self, target, work, port=None, identity=None):
        self.target = target
        self.work = Path(work)
        self.work.mkdir(parents=True, exist_ok=True)
        self.port = port
        self.identity = identity
        self.revision = git_revision()
        self.dirty = git_dirty()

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


def git_revision():
    try:
        return subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=void_base.ROOT, text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        return ''


def git_dirty():
    try:
        return bool(subprocess.check_output(['git', 'status', '--porcelain'], cwd=void_base.ROOT))
    except (OSError, subprocess.CalledProcessError):
        return False


def compositor_log_lines(session):
    """Return all lines currently in Fulcrum's svlogd log."""
    out = session.guest.ssh(desktop_session.service_log('compositor'), check=False, timeout=20).stdout
    return out.splitlines()


def wait_first_frame(session, start_index, predicate, description, timeout=30.0):
    """Poll Fulcrum's log from `start_index` until a matching `first frame shown:` line arrives."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        lines = compositor_log_lines(session)
        for line in lines[start_index:]:
            parsed = parse_first_frame_line(line)
            if parsed is not None and predicate(parsed):
                return parsed
        time.sleep(0.1)
    raise TimeoutError(f'timed out waiting for first frame shown: {description}')


def unlock_session(session, password=None, temp_password=False):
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
        secret = 'crowbar' if password is None else password
        session.guest.ssh(
            f'chpst -u {SHELL_USER}:{SHELL_USER} python3 -c '
            + shlex.quote(GUEST_UNLOCK_STDIN) + ' ' + shlex.quote(UNLOCK_SOCKET),
            input=secret + '\n',
            check=True,
            timeout=20,
        )
    session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))


def close_window_and_wait(session, window_id, pid=None):
    """Close `window_id` through Fulcrum's control channel and wait for it to leave."""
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
            timeout=10,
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
    start_index = len(compositor_log_lines(session))
    session.run(
        f'chpst -u {SHELL_USER}:{SHELL_USER} python3 -c '
        + shlex.quote(GUEST_SHELL_LAUNCH)
        + ' '
        + ' '.join(shlex.quote(arg) for arg in (FULCRUM_CONTROL, LAUNCHER_SOCKET, app_spec['desktop'])),
        timeout=30,
    )
    event = wait_first_frame(
        session,
        start_index,
        lambda item: (
            item['kind'] == 'window'
            and item['app_id'].lower() == app_id.lower()
            and item['after_launching_ms'] is not None
        ),
        f'{app_id} via launcher',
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
    start_index = len(compositor_log_lines(session))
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
        start_index,
        lambda item: (
            item['kind'] == 'window'
            and item['app_id'].lower() == app_id.lower()
            and item['svlogd_epoch'] is not None
        ),
        f'{app_id} direct',
        timeout=45.0,
    )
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
    start_index = len(compositor_log_lines(session))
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
    try:
        event = wait_first_frame(
            session,
            start_index,
            lambda item: (
                item['kind'] == 'layer'
                and item['namespace'] == LAUNCHER_LAYER_NAMESPACE
                and item['svlogd_epoch'] is not None
            ),
            f'layer {LAUNCHER_LAYER_NAMESPACE}',
            timeout=20.0,
        )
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
        if stall_pid:
            session.guest.ssh(f'kill {int(stall_pid)} 2>/dev/null || true', check=False, timeout=5)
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


def measure_all(session, app_names, runs, modes=ALL_MODES, include_launcher_open=True, launcher_runs=None):
    """Run all requested app launch modes and launcher-open timings and return the report dict."""
    report = {
        'revision': getattr(session.guest, 'revision', ''),
        'dirty': getattr(session.guest, 'dirty', False),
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


def format_summary(report):
    """Format a compact plain-text summary of a timing report."""
    lines = []
    for app_name, modes in report.get('apps', {}).items():
        for mode, stats in modes.items():
            lines.append(
                f"{app_name:16s} {mode:10s} "
                f"median={stats['median_ms']:7.1f} ms  "
                f"min={stats['min_ms']:7.1f} ms  "
                f"max={stats['max_ms']:7.1f} ms"
            )
    for kind, stats in report.get('launcher_open', {}).items():
        lines.append(
            f"{'launcher-open':16s} {kind:10s} "
            f"median={stats['median_ms']:7.1f} ms  "
            f"min={stats['min_ms']:7.1f} ms  "
            f"max={stats['max_ms']:7.1f} ms"
        )
    return '\n'.join(lines)


def build_parser():
    """Build the CLI argument parser."""
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    guest.add_arguments(parser)
    parser.add_argument(
        '--apps',
        default='chromium,calculator',
        help='comma-separated apps to time (default: chromium,calculator)',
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
        default=','.join(ALL_MODES),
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
        help="person's password for unlocking a locked desktop (default: lab password on a VM)",
    )
    parser.add_argument(
        '--temp-password',
        action='store_true',
        help='unlock with a temporary /etc/shadow hash and restore the original entry immediately',
    )
    return parser


def main(argv=None):
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.runs < 1:
        parser.error('--runs must be at least 1')
    if args.launcher_runs is not None and args.launcher_runs < 1:
        parser.error('--launcher-runs must be at least 1')
    try:
        app_names = resolve_app_names(args.apps)
    except ValueError as error:
        parser.error(str(error))
    modes = tuple(m.strip().lower() for m in args.modes.split(',') if m.strip())
    unknown_modes = [m for m in modes if m not in ALL_MODES]
    if unknown_modes:
        parser.error(f"unknown modes: {', '.join(unknown_modes)}; choose from: {', '.join(ALL_MODES)}")

    vm = None
    if args.ssh:
        work_dir = args.output.resolve().parent if args.output else Path(tempfile.mkdtemp(prefix='crowbar-launch-timing-'))
        target = SshTarget(args.ssh, work_dir, port=args.port, identity=args.identity)
        session = desktop_session.DesktopSession(target)
    else:
        void_base.preflight(vm=True, build=args.build)
        vm = guest.Guest.create(guest.ROOT / '.lab/void-launch-timing', 'crowbaros-launch-timing')
        session = desktop_session.DesktopSession(vm)
        session.log(f'Launch timing run directory: {vm.work}')

    failed = False
    try:
        if vm is not None:
            build_log = vm.work / 'build.log'
            if not args.build:
                session.log(guest.NOT_EVIDENCE)
            guest.build_base(build_log, build=args.build)
            vm.start()
            vm.wait_ssh()
        unlock_session(session, password=args.password, temp_password=args.temp_password)
        report = measure_all(
            session,
            app_names,
            args.runs,
            modes=modes,
            include_launcher_open=not args.skip_launcher_open,
            launcher_runs=args.launcher_runs,
        )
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
