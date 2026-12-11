"""Unit tests for `lab/void/launch_timing.py`."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import desktop_session  # noqa: E402
import launch_timing  # noqa: E402


class FakeGuest:
    """In-memory guest adapter recording SSH calls and feeding scripted logs."""

    def __init__(self, work):
        self.work = Path(work)
        self.revision = 'deadbeef'
        self.dirty = False
        self.commands = []
        self.inputs = []
        self.compositor_lines = []
        self.locked = True
        self.lock_shown = True
        self.clients = []
        self.shell_launcher_closes = 0
        self.next_window_num = 1
        self.base_epoch = 1765470000.0

    def _ok(self, stdout=''):
        return subprocess.CompletedProcess(['ssh'], 0, stdout=stdout, stderr='')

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
        from datetime import datetime, timezone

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
        if 'SHELL launcher open=false' in command and 'grep -c' in command:
            return self._ok(f'{self.shell_launcher_closes}\n')
        if '/var/log/crowbar-compositor/' in command:
            return self._ok('\n'.join(self.compositor_lines) + ('\n' if self.compositor_lines else ''))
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

    def test_resolve_app_names_and_summarize_runs(self):
        self.assertEqual(
            launch_timing.resolve_app_names('chromium, calc, calculator, terminal'),
            ['chromium', 'calculator', 'foot'],
        )
        with self.assertRaises(ValueError):
            launch_timing.resolve_app_names('does-not-exist')
        with self.assertRaises(ValueError):
            launch_timing.resolve_app_names(' , ')

        summary = launch_timing.summarize_runs([{'ms': 100.0}, {'ms': 120.0}, {'ms': 140.0}, {'ms': 160.0}])
        self.assertEqual(summary['median_ms'], 130.0)
        self.assertEqual(summary['min_ms'], 100.0)
        self.assertEqual(summary['max_ms'], 160.0)
        self.assertEqual(len(summary['runs']), 4)

        with self.assertRaises(ValueError):
            launch_timing.summarize_runs([])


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

    def test_main_ssh_writes_launch_timing_json(self):
        with tempfile.TemporaryDirectory() as tmp:
            out_path = Path(tmp) / 'launch-timing.json'
            fake = FakeGuest(tmp)
            with mock.patch.object(launch_timing, 'SshTarget', return_value=fake):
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
            self.assertEqual(data['apps']['calculator']['launcher']['median_ms'], 610.0)
            self.assertEqual(data['launcher_open']['idle']['median_ms'], 265.0)
            self.assertEqual(data['launcher_open']['stalled']['median_ms'], 2150.0)


if __name__ == '__main__':
    unittest.main()
