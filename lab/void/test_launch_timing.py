"""Unit tests for `lab/void/launch_timing.py`."""
from contextlib import redirect_stderr, redirect_stdout
from datetime import datetime, timezone
import io
import json
import os
from pathlib import Path
import pwd
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

if (here := str(Path(__file__).resolve().parent)) not in sys.path:
    sys.path.insert(0, here)

import desktop_session
import launch_timing


class FakeGuest:
    """In-memory guest adapter recording SSH calls and feeding scripted logs."""

    def __init__(self, work, target_kind='vm', revision='deadbeef', dirty=False):
        self.work = Path(work)
        self.target_kind = target_kind
        self.revision = revision
        self.dirty = dirty
        self.commands = []
        self.inputs = []
        self.compositor_lines = []
        self.locked = True
        self.lock_shown = True
        self.clients = []
        self.shell_launcher_opens = 0
        self.shell_launcher_closes = 0
        self.next_window_num = 1
        self.base_epoch = 1765470000.0
        self.fail_wait_first_frame = False

    def _ok(self, stdout=''):
        return subprocess.CompletedProcess(['ssh'], 0, stdout=stdout, stderr='')

    def _err(self, stderr='error'):
        return subprocess.CompletedProcess(['ssh'], 1, stdout='', stderr=stderr)

    def _append_window_frame(self, app_id, after_connect, after_commit, after_launching=None, offset_s=0.5):
        win_id = f'0x{self.next_window_num:x}'
        self.next_window_num += 1
        pid = 10000 + self.next_window_num
        ts = self._format_stamp(self.base_epoch + offset_s)
        line = (
            f'{ts} INFO crowbar_compositor: first frame shown: '
            f'window {win_id} {app_id} pid={pid} '
            f'{after_connect:.1f} ms after its client connected, '
            f'{after_commit:.1f} ms after its first commit'
        )
        if after_launching is not None:
            line += f', {after_launching:.1f} ms after the shell said it is launching'
        self.compositor_lines.append(line)
        self.clients.append({'address': win_id, 'class': app_id})
        return win_id

    def _append_layer_frame(self, namespace, after_connect, after_commit, offset_s=0.25):
        ts = self._format_stamp(self.base_epoch + offset_s)
        line = (
            f'{ts} INFO crowbar_compositor: first frame shown: '
            f'layer {namespace} pid=29425 '
            f'{after_connect:.1f} ms after its client connected, '
            f'{after_commit:.1f} ms after its first commit'
        )
        self.compositor_lines.append(line)

    @staticmethod
    def _format_stamp(epoch):
        dt = datetime.fromtimestamp(epoch, tz=timezone.utc)
        frac = f'{dt.microsecond:06d}'[:5]
        return dt.strftime('%Y-%m-%d_%H:%M:%S') + '.' + frac

    def ssh(self, command, check=True, timeout=120, user=None, input=None):
        self.commands.append(command)
        self.inputs.append(input)
        if 'getent passwd' in command:
            return self._ok('crowbar:x:1003:1003::/home/crowbar:/bin/sh\n')
        if 'control.sock' in command and 'snapshot' in command:
            return self._ok(json.dumps({
                'connected': True,
                'locked': self.locked,
                'clients': list(self.clients),
            }))
        if 'session locked by=' in command:
            return self._ok('lock screen shown\n' if self.lock_shown else '')
        if 'SHELL launcher open=true' in command and 'grep -c' in command:
            return self._ok(f'{self.shell_launcher_opens}\n')
        if 'SHELL launcher open=false' in command and 'grep -c' in command:
            return self._ok(f'{self.shell_launcher_closes}\n')
        if 'find_rotated' in command:
            if self.fail_wait_first_frame:
                return self._err('timed out waiting for first frame shown')
            return self._ok(self.compositor_lines[-1] + '\n')
        if "cursor = {'ino'" in command or 'st_ino' in command:
            return self._ok(json.dumps({'ino': 101, 'size': len(self.compositor_lines)}) + '\n')
        if launch_timing.UNLOCK_SOCKET in command:
            self.locked = False
            return self._ok('')
        if 'close_window' in command:
            for item in list(self.clients):
                if item['address'] in command:
                    self.clients.remove(item)
            return self._ok('{"reply":"ok"}\n')
        if 'drop_caches' in command:
            return self._ok('')
        if launch_timing.LAUNCHER_SOCKET in command and '/usr/share/applications/' in command:
            if 'chromium.desktop' in command:
                self._append_window_frame('chromium', 415.7, 52.0, after_launching=1650.0)
            elif 'com.crowbaros.Calc.desktop' in command:
                self._append_window_frame('com.crowbaros.Calc', 520.0, 45.7, after_launching=610.0)
            return self._ok('')
        if '/usr/local/bin/crowbar-launcher' in command and 'as-app' in command:
            t0 = self.base_epoch
            if '/usr/local/bin/chromium' in command:
                self._append_window_frame('chromium', 410.0, 50.0, offset_s=1.500)
            elif '/usr/local/bin/crowbaros-calc' in command:
                self._append_window_frame('com.crowbaros.Calc', 500.0, 44.0, offset_s=0.580)
            self.base_epoch += 5.0
            return self._ok(f'{t0:.6f}\n')
        if launch_timing.SHELL_CONTROL in command and 'stall_socket' in command:
            t0 = self.base_epoch
            stalled = launch_timing.LAUNCHER_SOCKET in command
            if not self.fail_wait_first_frame:
                self.shell_launcher_opens += 1
                self._append_layer_frame(
                    launch_timing.LAUNCHER_LAYER_NAMESPACE,
                    400.0,
                    110.0,
                    offset_s=2.150 if stalled else 0.265,
                )
            self.base_epoch += 5.0
            return self._ok(json.dumps({'t0': t0, 'stall_pid': 4242 if stalled else None}) + '\n')
        if launch_timing.SHELL_CONTROL in command:
            self.shell_launcher_closes += 1
            return self._ok('')
        return self._ok('')


class LaunchTimingParseTests(unittest.TestCase):
    def test_all_guest_scripts_compile_cleanly(self):
        guest_scripts = {
            name: value
            for name, value in vars(launch_timing).items()
            if name.startswith('GUEST_') and isinstance(value, str)
        }
        self.assertGreaterEqual(len(guest_scripts), 7)
        for name, source in guest_scripts.items():
            with self.subTest(script=name):
                compile(source, name, 'exec')

    def test_parse_svlogd_timestamp_handles_ten_microsecond_and_iso_formats(self):
        stamp = launch_timing.parse_svlogd_timestamp('2026-12-10_18:41:47.12345 INFO crowbar_compositor: hi')
        self.assertAlmostEqual(stamp, 1796928107.12345, places=5)

        stamp_us = launch_timing.parse_svlogd_timestamp('2026-12-10T18:41:47.123456Z INFO hi')
        self.assertAlmostEqual(stamp_us, 1796928107.123456, places=6)

        self.assertIsNone(launch_timing.parse_svlogd_timestamp('INFO crowbar_compositor: no stamp'))

    def test_parse_first_frame_line_for_window_with_all_clauses(self):
        line = (
            '2026-12-10_18:41:47.12345 INFO crowbar_compositor: '
            'first frame shown: window 0x95 chromium pid=29627 '
            '415.7 ms after its client connected, 45.7 ms after its first commit, '
            '591.3 ms after the shell said it is launching'
        )
        parsed = launch_timing.parse_first_frame_line(line)
        self.assertIsNotNone(parsed)
        self.assertEqual(parsed['kind'], 'window')
        self.assertEqual(parsed['window_id'], '0x95')
        self.assertEqual(parsed['app_id'], 'chromium')
        self.assertIsNone(parsed['namespace'])
        self.assertEqual(parsed['pid'], 29627)
        self.assertEqual(parsed['after_connect_ms'], 415.7)
        self.assertEqual(parsed['after_first_commit_ms'], 45.7)
        self.assertEqual(parsed['after_launching_ms'], 591.3)
        self.assertAlmostEqual(parsed['svlogd_epoch'], 1796928107.12345, places=5)

    def test_parse_first_frame_line_for_direct_window_and_empty_app_id(self):
        direct = (
            '2026-12-10_18:41:47.50000 INFO crowbar_compositor: '
            'first frame shown: window 0x5aa com.crowbaros.Calc pid=10024 '
            '632.8 ms after its client connected, 45.7 ms after its first commit'
        )
        parsed = launch_timing.parse_first_frame_line(direct)
        self.assertEqual(parsed['window_id'], '0x5aa')
        self.assertEqual(parsed['app_id'], 'com.crowbaros.Calc')
        self.assertEqual(parsed['after_connect_ms'], 632.8)
        self.assertEqual(parsed['after_first_commit_ms'], 45.7)
        self.assertIsNone(parsed['after_launching_ms'])

        anonymous = (
            'INFO crowbar_compositor: first frame shown: window 0x7 pid=55 '
            '10.0 ms after its client connected, 2.0 ms after its first commit'
        )
        parsed_anon = launch_timing.parse_first_frame_line(anonymous)
        self.assertEqual(parsed_anon['window_id'], '0x7')
        self.assertEqual(parsed_anon['app_id'], '')
        self.assertEqual(parsed_anon['pid'], 55)

    def test_parse_first_frame_line_for_layer_and_unrelated_lines(self):
        layer = (
            '2026-12-10_18:41:47.10000 INFO crowbar_compositor: '
            'first frame shown: layer crowbaros-launcher pid=29425 '
            '419.0 ms after its client connected, 113.2 ms after its first commit'
        )
        parsed = launch_timing.parse_first_frame_line(layer)
        self.assertEqual(parsed['kind'], 'layer')
        self.assertEqual(parsed['namespace'], 'crowbaros-launcher')
        self.assertIsNone(parsed['window_id'])
        self.assertEqual(parsed['pid'], 29425)
        self.assertEqual(parsed['after_connect_ms'], 419.0)
        self.assertEqual(parsed['after_first_commit_ms'], 113.2)
        self.assertIsNone(parsed['after_launching_ms'])

        self.assertIsNone(
            launch_timing.parse_first_frame_line(
                '2026-12-10_18:41:47.10000 INFO crowbar_compositor: commits so far: frames=1'
            )
        )

    def test_parse_first_frame_line_for_kept_layer_shown_again(self):
        again = (
            '2026-12-10_18:41:49.25000 INFO crowbar_compositor: '
            'layer crowbaros-launcher shown again pid=29425 '
            '4.2 ms after its first commit'
        )
        parsed = launch_timing.parse_first_frame_line(again)
        self.assertEqual(parsed['kind'], 'layer')
        self.assertEqual(parsed['namespace'], 'crowbaros-launcher')
        self.assertIsNone(parsed['window_id'])
        self.assertEqual(parsed['pid'], 29425)
        self.assertIsNone(parsed['after_connect_ms'])
        self.assertEqual(parsed['after_first_commit_ms'], 4.2)
        self.assertIsNone(parsed['after_launching_ms'])
        self.assertIsNotNone(parsed['svlogd_epoch'])

        without_commit = (
            '2026-12-10_18:41:50.00000 INFO crowbar_compositor: '
            'layer crowbaros-launcher shown again pid=29425'
        )
        parsed_no_commit = launch_timing.parse_first_frame_line(without_commit)
        self.assertEqual(parsed_no_commit['namespace'], 'crowbaros-launcher')
        self.assertIsNone(parsed_no_commit['after_first_commit_ms'])

    def test_resolve_app_names_modes_password_and_summarize_runs(self):
        self.assertEqual(
            launch_timing.resolve_app_names('chromium, calc, calculator, terminal'),
            ['chromium', 'calculator', 'foot'],
        )
        with self.assertRaises(ValueError):
            launch_timing.resolve_app_names('does-not-exist')
        with self.assertRaises(ValueError):
            launch_timing.resolve_app_names(' , ')

        self.assertEqual(launch_timing.resolve_modes('launcher, cold'), ('launcher', 'cold'))
        with self.assertRaises(ValueError):
            launch_timing.resolve_modes('')
        with self.assertRaises(ValueError):
            launch_timing.resolve_modes('bogus')

        self.assertEqual(
            launch_timing.resolve_password(None, False, environ={launch_timing.UNLOCK_PASSWORD_ENV: 'from-env'}),
            'from-env',
        )
        self.assertEqual(
            launch_timing.resolve_password(None, True, environ={}, stdin_stream=io.StringIO('from-stdin\n')),
            'from-stdin',
        )
        self.assertEqual(
            launch_timing.resolve_password('-', False, environ={}, stdin_stream=io.StringIO('dash-stdin\n')),
            'dash-stdin',
        )

        summary = launch_timing.summarize_runs([{'ms': 100.0}, {'ms': 120.0}, {'ms': 140.0}, {'ms': 160.0}])
        self.assertEqual(summary['median_ms'], 130.0)
        self.assertEqual(summary['min_ms'], 100.0)
        self.assertEqual(summary['max_ms'], 160.0)
        self.assertEqual(len(summary['runs']), 4)

        with self.assertRaises(ValueError):
            launch_timing.summarize_runs([])


class FocusedTimingTests(unittest.TestCase):
    def run_focus(self, name):
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeGuest(tmp, target_kind='ssh', revision=None, dirty=None)
            out = Path(tmp) / 'timings.json'
            with mock.patch.object(launch_timing, 'SshTarget', return_value=fake), redirect_stdout(io.StringIO()) as stdout:
                result = launch_timing.main(['--ssh', 'root@example.org', '--only', name,
                                             '--runs', '2', '--output', str(out), '--password', 'lab'])
            self.assertEqual(result, 0)
            self.assertIn('n=2', stdout.getvalue())
            self.assertNotIn('guest$', stdout.getvalue())
            self.assertIn('guest$', (Path(tmp) / 'desktop.log').read_text())
            return json.loads(out.read_text())

    def test_only_apps_times_the_launcher_service_in_the_requested_order(self):
        report = self.run_focus('calc,chromium')
        self.assertEqual(list(report['apps']), ['calculator', 'chromium'])
        self.assertEqual(list(report['apps']['calculator']), ['launcher'])
        self.assertEqual(report['launcher_open'], {})
        self.assertEqual(report['build'], 'external')
        self.assertEqual(report['host_pressure']['state'], 'unknown')

    def test_only_launcher_skips_all_apps(self):
        report = self.run_focus('launcher')
        self.assertEqual(report['apps'], {})
        self.assertEqual(list(report['launcher_open']), ['idle', 'stalled'])

    def test_conflicting_or_unknown_focus_fails_before_build(self):
        with mock.patch.object(launch_timing.void_base, 'preflight') as build, redirect_stderr(io.StringIO()):
            for args in [['--only', 'no-such-app'], ['--only', 'editor', '--modes', 'cold'],
                         ['--only', 'launcher', '--skip-launcher-open'], ['--only', 'calc', '--apps', 'viewer']]:
                with self.subTest(args=args), self.assertRaises(SystemExit):
                    launch_timing.main(args)
            build.assert_not_called()


class TimingComparisonTests(unittest.TestCase):
    def report(self, values):
        return {'target': 'vm', 'revision': 'abc123', 'dirty': False, 'build': 'fresh',
                'runs': len(values), 'apps': {'editor': {'launcher': {'runs': [{'ms': ms} for ms in values]}}},
                'launcher_open': {}}

    def test_compare_uses_samples_offline_and_keeps_first_launch_and_range(self):
        with tempfile.TemporaryDirectory() as tmp:
            paths = [Path(tmp) / name for name in ('before.json', 'after.json')]
            before, after = self.report([300, 100, 90]), self.report([240, 80, 70])
            after['revision'] = 'def456'
            for path, data in zip(paths, [before, after]):
                path.write_text(json.dumps(data))
            args = ['compare', *map(str, paths)]
            with mock.patch.object(launch_timing.void_base, 'preflight') as build, redirect_stdout(io.StringIO()) as stdout:
                self.assertEqual(launch_timing.main(args + ['--json']), 0)
                result = json.loads(stdout.getvalue())
                self.assertEqual(result['after']['revision'], 'def456')
                row, = result['series']
                self.assertEqual((row['name'], row['mode'], row['n']), ('editor', 'launcher', 3))
                self.assertEqual(row['before']['first_ms'], 300)
                self.assertEqual(row['after']['min_ms'], 70)
                self.assertEqual(row['after']['max_ms'], 240)
                self.assertEqual(row['delta_ms'], -20)
                self.assertEqual(row['delta_pct'], -20)
                with redirect_stdout(io.StringIO()) as plain:
                    self.assertEqual(launch_timing.main(args), 0)
                self.assertIn('-20.0%', plain.getvalue())
                self.assertIn('abc123', plain.getvalue())
                build.assert_not_called()

    def test_rejects_unmatched_workloads_and_invalid_samples(self):
        before = self.report([100, 200])
        for mismatch in [{'target': 'ssh'}, {'build': 'reused'}, {'apps': {}}, {'runs': 3},
                         {'launcher_open': {'idle': {'runs': [{'ms': 5}]}}},
                         self.report([100]), self.report([100, -1]), self.report([100, float('nan')])]:
            with self.subTest(mismatch=mismatch), self.assertRaises(ValueError):
                launch_timing.compare_reports(before, before | mismatch)

    def test_repeat_shows_observed_baseline_variation(self):
        before, after, repeat = self.report([100]), self.report([96]), self.report([106])
        result = launch_timing.compare_reports(before, after, repeat)
        self.assertEqual(result['series'][0]['baseline_spread_ms'], 6)
        self.assertIn('same revision', launch_timing.format_comparison(result))
        for mismatch in [{'revision': 'different'}, {'dirty': True}, {'build': 'unknown'}, {'runs': 2}]:
            with self.subTest(mismatch=mismatch), self.assertRaises(ValueError):
                launch_timing.compare_reports(before, after, repeat | mismatch)

    def test_inconsistent_idle_and_stalled_counts_are_rejected(self):
        report = self.report([100])
        report['launcher_open'] = {'idle': {'runs': [{'ms': 10}]}, 'stalled': {'runs': [{'ms': 20}] * 2}}
        with self.assertRaisesRegex(ValueError, 'counts'):
            launch_timing.compare_reports(report, report)

    def test_app_order_matters_for_cache_state(self):
        before = self.report([100])
        before['apps']['viewer'] = before['apps']['editor']
        after = before | {'apps': dict(reversed(before['apps'].items()))}
        with self.assertRaisesRegex(ValueError, 'same order'):
            launch_timing.compare_reports(before, after)

    def test_legacy_and_dirty_reports_are_labelled(self):
        report = self.report([100])
        del report['build']
        self.assertIn('unverified build', launch_timing.format_summary(report))
        self.assertIn('tree=dirty', launch_timing.format_summary(report | {'build': 'fresh', 'dirty': True}))

    def test_launcher_open_and_zero_baseline(self):
        before, after = self.report([0]), self.report([1])
        for report in (before, after):
            report['launcher_open'] = {'idle': report['apps'].pop('editor')['launcher']}
        row, = launch_timing.compare_reports(before, after)['series']
        self.assertEqual(row['name'], 'launcher-open')
        self.assertEqual(row['delta_ms'], 1)
        self.assertIsNone(row['delta_pct'])


class GuestHelperExecutionTests(unittest.TestCase):
    def test_guest_launcher_open_runs_stalled_holder_against_real_unix_sockets(self):
        with tempfile.TemporaryDirectory() as tmp:
            ctrl_path = os.path.join(tmp, 'control.sock')
            stall_path = os.path.join(tmp, 'launcher.sock')
            received = []
            accepted_stall = []

            ctrl_srv = socket.socket(socket.AF_UNIX)
            ctrl_srv.bind(ctrl_path)
            ctrl_srv.listen(2)
            stall_srv = socket.socket(socket.AF_UNIX)
            stall_srv.bind(stall_path)
            stall_srv.listen(2)

            def accept_ctrl():
                conn, _ = ctrl_srv.accept()
                with conn:
                    received.append(conn.recv(64))

            def accept_stall():
                conn, _ = stall_srv.accept()
                accepted_stall.append(conn)

            t1 = threading.Thread(target=accept_ctrl, daemon=True)
            t2 = threading.Thread(target=accept_stall, daemon=True)
            t1.start()
            t2.start()

            proc = subprocess.run(
                [sys.executable, '-c', launch_timing.GUEST_LAUNCHER_OPEN, ctrl_path, stall_path, '2.0'],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            try:
                self.assertEqual(proc.returncode, 0, proc.stderr)
                payload = json.loads(proc.stdout.strip())
                self.assertIsInstance(payload['t0'], float)
                self.assertIsInstance(payload['stall_pid'], int)
                t1.join(timeout=2)
                t2.join(timeout=2)
                self.assertEqual(received, [b'launcher'])
                self.assertEqual(len(accepted_stall), 1)
            finally:
                if proc.returncode == 0:
                    pid = json.loads(proc.stdout.strip()).get('stall_pid')
                    if pid:
                        try:
                            os.kill(pid, signal.SIGTERM)
                        except ProcessLookupError:
                            pass
                for conn in accepted_stall:
                    conn.close()
                ctrl_srv.close()
                stall_srv.close()

    def test_guest_wait_first_frame_follows_append_and_svlogd_rotation(self):
        with tempfile.TemporaryDirectory() as tmp:
            current = Path(tmp) / 'current'
            old_line = (
                '2026-12-10_18:41:40.00000 INFO crowbar_compositor: '
                'first frame shown: window 0x1 chromium pid=10 10.0 ms after its client connected, '
                '1.0 ms after its first commit, 20.0 ms after the shell said it is launching\n'
            )
            current.write_text(old_line, encoding='utf-8')
            cursor_out = subprocess.check_output(
                [sys.executable, '-c', launch_timing.GUEST_LOG_CURSOR, tmp],
                text=True,
            )
            cursor = json.loads(cursor_out)

            new_line = (
                '2026-12-10_18:41:47.12345 INFO crowbar_compositor: '
                'first frame shown: window 0x2 chromium pid=20 40.0 ms after its client connected, '
                '5.0 ms after its first commit, 120.0 ms after the shell said it is launching\n'
            )

            def rotate_and_append():
                time.sleep(0.1)
                rotated = Path(tmp) / '@400000006900000000000000.s'
                current.rename(rotated)
                current.write_text(new_line, encoding='utf-8')

            writer = threading.Thread(target=rotate_and_append, daemon=True)
            writer.start()
            proc = subprocess.run(
                [
                    sys.executable,
                    '-c',
                    launch_timing.GUEST_WAIT_FIRST_FRAME,
                    tmp,
                    str(cursor['ino']),
                    str(cursor['size']),
                    'window',
                    'chromium',
                    '1',
                    '3.0',
                ],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            writer.join(timeout=2)
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(proc.stdout.strip(), new_line.strip())

    def test_guest_temp_unlock_restores_shadow_on_failure_and_sigterm(self):
        uid = os.getuid()
        user = pwd.getpwuid(uid).pw_name
        original_shadow = f'root:!:19000:0:99999:7:::\n{user}:ORIGINAL_HASH:19000:0:99999:7:::\n'

        with tempfile.TemporaryDirectory() as tmp:
            shadow = Path(tmp) / 'shadow'
            shadow.write_text(original_shadow, encoding='utf-8')
            os.chmod(shadow, 0o600)

            fake_unlock = Path(tmp) / 'fake-unlock'
            fake_unlock.write_text("#!/bin/sh\nprintf '%s\\n' '$6$salt$temp_hash'\n", encoding='utf-8')
            os.chmod(fake_unlock, 0o755)

            failing_client = 'import sys; sys.exit(1)'
            proc = subprocess.run(
                [
                    sys.executable,
                    '-c',
                    launch_timing.GUEST_TEMP_UNLOCK,
                    str(uid),
                    '/nonexistent/sock',
                    '',
                    failing_client,
                    str(shadow),
                    str(fake_unlock),
                ],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            self.assertNotEqual(proc.returncode, 0)
            self.assertEqual(shadow.read_text(encoding='utf-8'), original_shadow)
            self.assertEqual(stat.S_IMODE(shadow.stat().st_mode), 0o600)

            marker = Path(tmp) / 'swapped'
            sleeping_client = (
                f'from pathlib import Path; import time; '
                f'Path({str(marker)!r}).write_text("ready"); time.sleep(10)'
            )
            child = subprocess.Popen(
                [
                    sys.executable,
                    '-c',
                    launch_timing.GUEST_TEMP_UNLOCK,
                    str(uid),
                    '/nonexistent/sock',
                    '',
                    sleeping_client,
                    str(shadow),
                    str(fake_unlock),
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            try:
                deadline = time.monotonic() + 20.0
                while not marker.exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue(marker.exists(), 'temp shadow should be active before SIGTERM')
                self.assertIn('$6$salt$temp_hash', shadow.read_text(encoding='utf-8'))
            finally:
                child.terminate()
                child.communicate(timeout=5)
            self.assertEqual(shadow.read_text(encoding='utf-8'), original_shadow)
            self.assertEqual(stat.S_IMODE(shadow.stat().st_mode), 0o600)


class LaunchTimingSessionTests(unittest.TestCase):
    def test_unlock_session_passes_password_via_stdin_never_argv(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeGuest(tmp)
            session = desktop_session.DesktopSession(fake)
            try:
                launch_timing.unlock_session(session, password='secret-test-value')
            finally:
                session.close()
            self.assertFalse(fake.locked)
            self.assertTrue(all('secret-test-value' not in cmd for cmd in fake.commands))
            self.assertIn('secret-test-value\n', fake.inputs)

    def test_unlock_session_refuses_default_lab_password_when_disallowed(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeGuest(tmp, target_kind='ssh', revision=None, dirty=None)
            session = desktop_session.DesktopSession(fake)
            try:
                with self.assertRaises(RuntimeError):
                    launch_timing.unlock_session(
                        session,
                        password=None,
                        temp_password=False,
                        allow_default_lab_password=False,
                    )
            finally:
                session.close()

    def test_unlock_session_temp_password_uses_shadow_restore_script(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeGuest(tmp)
            session = desktop_session.DesktopSession(fake)
            try:
                launch_timing.unlock_session(session, temp_password=True)
            finally:
                session.close()
            self.assertFalse(fake.locked)
            self.assertTrue(any('/etc/shadow' in cmd and 'finally:' in cmd for cmd in fake.commands))

    def test_run_launcher_open_timeout_does_not_toggle_unopened_launcher(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeGuest(tmp)
            fake.locked = False
            fake.fail_wait_first_frame = True
            session = desktop_session.DesktopSession(fake)
            try:
                with self.assertRaises(TimeoutError):
                    launch_timing.run_launcher_open(session, stalled=True)
            finally:
                session.close()
            self.assertTrue(any('kill 4242' in cmd for cmd in fake.commands))
            self.assertEqual(fake.shell_launcher_closes, 0)

    def test_measure_all_runs_all_three_app_modes_and_launcher_open_idle_and_stalled(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeGuest(tmp)
            fake.locked = False
            session = desktop_session.DesktopSession(fake)
            try:
                report = launch_timing.measure_all(
                    session,
                    ['chromium', 'calculator'],
                    runs=2,
                )
            finally:
                session.close()

            self.assertEqual(report['target'], 'vm')
            self.assertEqual(report['revision'], 'deadbeef')
            self.assertEqual(report['runs'], 2)
            self.assertEqual(set(report['apps'].keys()), {'chromium', 'calculator'})

            chrom = report['apps']['chromium']
            self.assertEqual(chrom['launcher']['median_ms'], 1650.0)
            self.assertEqual(chrom['direct']['median_ms'], 1500.0)
            self.assertEqual(chrom['cold']['median_ms'], 1650.0)
            self.assertEqual(len(chrom['launcher']['runs']), 2)

            calc = report['apps']['calculator']
            self.assertEqual(calc['launcher']['median_ms'], 610.0)
            self.assertEqual(calc['direct']['median_ms'], 580.0)
            self.assertEqual(calc['cold']['median_ms'], 610.0)

            self.assertEqual(report['launcher_open']['idle']['median_ms'], 265.0)
            self.assertEqual(report['launcher_open']['stalled']['median_ms'], 2150.0)
            self.assertEqual(sum(1 for cmd in fake.commands if 'drop_caches' in cmd), 4)
            self.assertTrue(any('kill 4242' in cmd for cmd in fake.commands))
            self.assertEqual(fake.clients, [])

            summary = launch_timing.format_summary(report)
            self.assertIn('chromium', summary)
            self.assertIn('launcher-open', summary)

    def test_main_ssh_writes_launch_timing_json_and_cli_rejects_bad_flags(self):
        with self.assertRaises(SystemExit) as temp_ssh:
            launch_timing.main(['--ssh', 'root@example.org', '--temp-password'])
        self.assertEqual(temp_ssh.exception.code, 2)

        with self.assertRaises(SystemExit) as empty_modes:
            launch_timing.main(['--ssh', 'root@example.org', '--modes', ''])
        self.assertEqual(empty_modes.exception.code, 2)

        with tempfile.TemporaryDirectory() as tmp:
            out_path = Path(tmp) / 'launch-timing.json'
            fake = FakeGuest(tmp, target_kind='ssh', revision=None, dirty=None)
            with mock.patch.object(launch_timing, 'SshTarget', return_value=fake), mock.patch.dict(
                os.environ,
                {launch_timing.UNLOCK_PASSWORD_ENV: 'env-pass'},
                clear=False,
            ):
                code = launch_timing.main([
                    '--ssh',
                    'root@example.org',
                    '--apps',
                    'calculator',
                    '--runs',
                    '1',
                    '--output',
                    str(out_path),
                ])
            self.assertEqual(code, 0)
            self.assertTrue(out_path.exists())
            data = json.loads(out_path.read_text(encoding='utf-8'))
            self.assertEqual(data['target'], 'ssh')
            self.assertIsNone(data['revision'])
            self.assertIsNone(data['dirty'])
            self.assertEqual(data['apps']['calculator']['launcher']['median_ms'], 610.0)
            self.assertEqual(data['launcher_open']['idle']['median_ms'], 265.0)
            self.assertEqual(data['launcher_open']['stalled']['median_ms'], 2150.0)

    def test_guest_wait_first_frame_matches_layer_shown_again(self):
        with tempfile.TemporaryDirectory() as tmp:
            current = Path(tmp) / 'current'
            current.write_text('2026-12-10_18:41:47.00000 INFO crowbar_compositor: ready\n', encoding='utf-8')
            st = current.stat()
            expected = (
                '2026-12-10_18:41:48.12000 INFO crowbar_compositor: '
                'layer crowbaros-launcher shown again pid=29425 4.2 ms after its first commit'
            )
            with current.open('a', encoding='utf-8') as handle:
                handle.write(expected + '\n')

            proc = subprocess.run(
                [
                    sys.executable,
                    '-c',
                    launch_timing.GUEST_WAIT_FIRST_FRAME,
                    tmp,
                    str(st.st_ino),
                    str(st.st_size),
                    'layer',
                    launch_timing.LAUNCHER_LAYER_NAMESPACE,
                    '0',
                    '2.0',
                ],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            self.assertEqual(proc.stdout.strip(), expected)

    def test_run_launcher_open_accepts_shown_again_log_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake = FakeGuest(tmp)
            original_append = fake._append_layer_frame

            def append_shown_again(namespace, _after_connect, after_commit, offset_s=0.25):
                ts = fake._format_stamp(fake.base_epoch + offset_s)
                fake.compositor_lines.append(
                    f'{ts} INFO crowbar_compositor: layer {namespace} shown again '
                    f'pid=29425 {after_commit:.1f} ms after its first commit'
                )

            fake._append_layer_frame = append_shown_again
            session = desktop_session.DesktopSession(fake)
            try:
                result = launch_timing.run_launcher_open(session, stalled=False)
            finally:
                fake._append_layer_frame = original_append
                session.close()

            self.assertEqual(result['namespace'], launch_timing.LAUNCHER_LAYER_NAMESPACE)
            self.assertIsNone(result['after_connect_ms'])
            self.assertEqual(result['after_first_commit_ms'], 110.0)
            self.assertEqual(result['ms'], 265.0)


if __name__ == '__main__':
    unittest.main()
