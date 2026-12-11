"""Tests for DesktopSession, shared evidence/config-backup/framed-socket seams,
scenario modules, and the desktop_check CLI orchestrator."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import desktop_check
import desktop_session
import evidence
import guest
from scenarios import agent_threads, apps, notifications, portal, shell
import stub_model
import test_guest

base = guest.void_base


class FakeGuest:
    def __init__(self, work, responder):
        self.work = Path(work)
        self.responder = responder
        self.calls = []

    def ssh(self, command, check=True, timeout=120, user='root', input=None):
        self.calls.append((user, command))
        returncode, stdout, stderr = self.responder(user, command)
        return subprocess.CompletedProcess([], returncode, stdout, stderr)


class FakeQmp:
    """Keys go nowhere but to `pressed`."""

    def __init__(self, pressed):
        self.pressed = pressed

    def key(self, qcode, down):
        if down:
            self.pressed(qcode)

    def close(self):
        pass


class NotificationCardsReadTheirOwnLog(unittest.TestCase):
    """The cards scenario runs in Dark, and after a reboot in Light. The
    shell's log is kept across it, and the service's IDs start again, so a
    pass must not read the lines an earlier one caused."""

    class Log:
        def __init__(self, text):
            self.text = text

        def shell_log(self):
            return self.text

    def test_a_pass_reads_only_what_was_logged_after_it_began(self):
        dark = 'SHELL notification show id=5 app="Calculator" urgency=normal stays=8000ms\n'
        session = self.Log(dark)
        start = len(session.shell_log())
        session.text += 'SHELL notification dropped id=5 reason=locked\n'
        self.assertEqual(notifications.logged(session, 'SHELL notification show id=5'), 1)
        self.assertEqual(notifications.logged_since(session, start, 'SHELL notification show id=5'), 0)
        self.assertEqual(notifications.logged_since(session, start, 'SHELL notification dropped id=5'), 1)

    def test_the_scenario_counts_from_where_its_pass_began(self):
        source = Path(notifications.__file__).read_text()
        body = source[source.index('def notification_cards'):]
        self.assertIn('start = len(session.shell_log())', body)
        self.assertNotIn(' logged(session, ', body)
        self.assertNotIn('wait_logged(session, ', body)


class BaseBootChecks(unittest.TestCase):
    def make_session(self, responder):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = FakeGuest(temporary.name, responder)
        session = desktop_session.DesktopSession(vm)
        self.addCleanup(session.close)
        return vm, session

    def test_base_checks_runs_every_check_in_void_base_with_the_right_user(self):
        sample = [
            ('Void Linux', 'root', 'cat /etc/os-release', lambda out: 'ID=void' in out),
            ('person ssh', base.LAB_ACCOUNT['name'], 'id -u', lambda out: out.strip() == '1003'),
            ('booted with UEFI', 'root', 'test -d /sys/firmware/efi && echo efi', lambda out: 'efi' in out),
        ]

        def responder(user, command):
            if command == 'cat /etc/os-release':
                return 0, 'ID=void\n', ''
            if command == 'id -u':
                return 0, ('1003\n' if user == base.LAB_ACCOUNT['name'] else '0\n'), ''
            return 0, 'efi\n', ''

        vm, session = self.make_session(responder)
        with patch.object(base, 'boot_checks', return_value=sample):
            session.base_checks()
        self.assertEqual(vm.calls, [
            ('root', 'cat /etc/os-release'),
            (base.LAB_ACCOUNT['name'], 'id -u'),
            ('root', 'test -d /sys/firmware/efi && echo efi'),
        ])
        self.assertEqual(
            [(row['name'], row['passed']) for row in session.results],
            [('Void Linux', True), ('person ssh', True), ('booted with UEFI', True)],
        )
        log = (vm.work / 'desktop.log').read_text()
        for name, *_ in sample:
            self.assertIn(f'PASS: {name}', log)

    def test_base_checks_reports_every_check_even_when_one_fails(self):
        sample = [
            ('first passes', 'root', 'cmd1', lambda out: out == 'ok'),
            ('second fails on output', 'root', 'cmd2', lambda out: out == 'ok'),
            ('third fails on exit', 'root', 'cmd3', lambda out: True),
            ('fourth still runs', 'root', 'cmd4', lambda out: out == 'ok'),
        ]

        def responder(user, command):
            if command == 'cmd2':
                return 0, 'bad', ''
            if command == 'cmd3':
                return 1, '', 'boom'
            return 0, 'ok', ''

        vm, session = self.make_session(responder)
        with patch.object(base, 'boot_checks', return_value=sample):
            with self.assertRaises(AssertionError) as error:
                session.base_checks()
        self.assertEqual(
            [(row['name'], row['passed']) for row in session.results],
            [
                ('first passes', True),
                ('second fails on output', False),
                ('third fails on exit', False),
                ('fourth still runs', True),
            ],
        )
        self.assertIn('second fails on output', str(error.exception))
        self.assertIn('third fails on exit', str(error.exception))
        log = (vm.work / 'desktop.log').read_text()
        self.assertIn('FAIL: second fails on output', log)
        self.assertIn('FAIL: third fails on exit', log)
        self.assertIn('PASS: fourth still runs', log)


class ViewerAcceptanceFixturesAndConfigBackup(unittest.TestCase):
    def test_images_are_distinct_and_the_pdf_reaches_beyond_visible_thumbnails(self):
        fixtures = apps.viewer_fixtures()
        with tempfile.TemporaryDirectory() as directory:
            for name, size in [('sample.png', (320, 200)), ('sibling.png', (200, 320))]:
                path = Path(directory) / name
                path.write_bytes(fixtures[name])
                width, height, rows = guest.png_pixels(path)
                self.assertEqual((width, height), size)
                self.assertEqual(len(rows), height)
            self.assertNotEqual(fixtures['sample.png'], fixtures['sibling.png'])
        pdf = fixtures['sample.pdf']
        self.assertIn(b'/Count 12', pdf)
        self.assertEqual(len(re.findall(rb'/Type /Page\b', pdf)), 12)
        self.assertEqual(pdf.count(b'CrowbarOS'), 24)
        xref = int(re.search(rb'startxref\n(\d+)', pdf)[1])
        lines = pdf[xref:].splitlines()
        self.assertEqual(lines[0], b'xref')
        count = int(lines[1].split()[1])
        for number, line in enumerate(lines[3:count + 2], 1):
            offset = int(line.split()[0])
            self.assertTrue(pdf[offset:].startswith(f'{number} 0 obj\n'.encode()))
        for length, stream in re.findall(rb'/Length (\d+) >>\nstream\n(.*?)endstream', pdf, re.S):
            self.assertEqual(int(length), len(stream))

    def test_config_backup_restores_existing_files_and_removes_new_preferences(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory) / 'home'
            folder = home / '.config/crowbaros'
            folder.mkdir(parents=True)
            appearance = folder / 'appearance.json'
            appearance.write_bytes(b'{ "theme": "light" }\n')
            appearance.chmod(0o600)
            unrelated = folder / 'input.json'
            unrelated.write_bytes(b'keep this')
            paths = ('crowbaros/appearance.json', 'crowbaros/wallpaper.rgba')
            exec(desktop_session.config_backup_script(str(home), directory, paths), {})
            appearance.write_bytes(b'changed')
            appearance.chmod(0o644)
            (folder / 'wallpaper.rgba').write_bytes(b'fixture wallpaper')
            exec(desktop_session.config_backup_script(str(home), directory, paths, restore=True), {})
            self.assertEqual(appearance.read_bytes(), b'{ "theme": "light" }\n')
            self.assertEqual(appearance.stat().st_mode & 0o777, 0o600)
            self.assertFalse((folder / 'wallpaper.rgba').exists())
            self.assertEqual(unrelated.read_bytes(), b'keep this')

    def test_config_backup_preserves_custom_wallpaper_with_no_appearance_file(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory) / 'home'
            folder = home / '.config/crowbaros'
            folder.mkdir(parents=True)
            wallpaper = folder / 'wallpaper.rgba'
            wallpaper.write_bytes(b'original\x00\xff pixels')
            paths = ('crowbaros/appearance.json', 'crowbaros/wallpaper.rgba')
            exec(desktop_session.config_backup_script(str(home), directory, paths), {})
            wallpaper.unlink()
            (folder / 'appearance.json').write_text('{}')
            exec(desktop_session.config_backup_script(str(home), directory, paths, restore=True), {})
            self.assertEqual(wallpaper.read_bytes(), b'original\x00\xff pixels')
            self.assertFalse((folder / 'appearance.json').exists())

    def test_config_backup_restores_directories_and_removes_new_ones(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory) / 'home'
            foot_dir = home / '.config/foot'
            foot_dir.mkdir(parents=True)
            (foot_dir / 'foot.ini').write_text('original\n')
            paths = ('foot', 'gtk-4.0')
            exec(desktop_session.config_backup_script(str(home), directory, paths), {})
            (foot_dir / 'foot.ini').write_text('mutated\n')
            (foot_dir / 'extra.ini').write_text('extra\n')
            gtk4 = home / '.config/gtk-4.0'
            gtk4.mkdir(parents=True)
            (gtk4 / 'gtk.css').write_text('new\n')
            exec(desktop_session.config_backup_script(str(home), directory, paths, restore=True), {})
            self.assertEqual((foot_dir / 'foot.ini').read_text(), 'original\n')
            self.assertFalse((foot_dir / 'extra.ini').exists())
            self.assertFalse(gtk4.exists())


class StillDesktopAndBar(unittest.TestCase):
    """The checks that a still desktop draws nothing (#269), and that the bar
    follows the workspaces at once (#273), read Fulcrum's log."""

    def make_session(self, responder, qmp=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(FakeGuest(temporary.name, responder), qmp=qmp)
        self.addCleanup(session.close)
        sleep = patch.object(desktop_session.time, 'sleep')
        sleep.start()
        self.addCleanup(sleep.stop)
        return session

    def still(self, reports):
        counts = iter(reports)

        def responder(user, command):
            if command == 'date +%S':
                return 0, '10\n', ''
            if 'commits so far' in command:
                return 0, f'{next(counts)}\n', ''
            return 1, '', 'unexpected'

        session = self.make_session(responder)
        try:
            session.still('still')
        except AssertionError:
            pass
        return session.results

    def test_a_desktop_that_keeps_drawing_fails(self):
        self.assertEqual(self.still([4, 7]), [{'name': 'still', 'passed': False, 'detail': '3 reports in 12 s'}])

    def test_a_still_desktop_passes(self):
        self.assertEqual(self.still([4, 4]), [{'name': 'still', 'passed': True, 'detail': '0 reports in 12 s'}])

    def bar(self, delays):
        drawn, delays = [], iter(delays)

        def responder(user, command):
            if 'layer crowbaros-bar drew' in command:
                return 0, ''.join(f'INFO layer crowbaros-bar drew {ms} ms after the workspaces changed\n'
                                  for ms in drawn), ''
            if 'control.sock' in command:
                return 0, '{"workspace": 1}', ''
            return 1, '', 'unexpected'

        session = self.make_session(responder, qmp=FakeQmp(lambda key: key in '12' and drawn.append(next(delays))))
        try:
            shell.bar_follows_workspaces(session)
        except AssertionError:
            pass
        return session.results

    def test_a_bar_that_draws_within_two_frames_passes(self):
        [result] = self.bar([24.1, 23.5, 40.0, 25.6])
        self.assertTrue(result['passed'], result)
        self.assertEqual(result['detail'], '23.5, 24.1, 25.6, 40.0 ms; at most 33.3 ms')

    def test_a_bar_that_waits_for_a_poll_fails(self):
        [result] = self.bar([782.0, 838.0, 700.0, 95.0])
        self.assertFalse(result['passed'], result)


class DisplayUnplugged(unittest.TestCase):
    def test_layer_commits_reads_the_last_report(self):
        log = ('INFO crowbar_compositor: commits so far: layer crowbaros-bar: 3, layer crowbaros-dock: 3 frames=4\n'
               'INFO crowbar_compositor: output disconnected name=Virtual-1\n'
               'INFO crowbar_compositor: commits so far: layer crowbaros-bar: 9, layer crowbaros-dock: 8, '
               'layer crowbaros-wallpaper: 7, window 0x2d foot: 2 frames=12\n')

        def responder(user, command):
            if 'commits so far' in command:
                return 0, log.splitlines()[-1] + '\n', ''
            return 1, '', ''

        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(FakeGuest(temporary.name, responder))
        self.addCleanup(session.close)
        self.assertEqual(session.layer_commits(), {'bar': 9, 'dock': 8, 'wallpaper': 7})


class AgentSurface(unittest.TestCase):
    """What the Agent's surface checks read: a pixel of a screenshot, and
    how often a log says something."""

    def make_session(self, responder, qmp=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(FakeGuest(temporary.name, responder), qmp=qmp)
        self.addCleanup(session.close)
        return session

    def test_a_colour_is_like_another_only_within_what_a_renderer_rounds(self):
        light = desktop_session.CANVAS['light']
        self.assertEqual(light, (244, 247, 249))
        self.assertTrue(desktop_session.like((243, 249, 249), light))
        self.assertFalse(desktop_session.like((241, 247, 249), light))
        self.assertFalse(desktop_session.like(desktop_session.CANVAS['dark'], light))
        self.assertFalse(desktop_session.like((), light))

    def test_terminal_probe_emits_a_background_distinct_from_every_drawer_ground(self):
        output = subprocess.check_output(['sh', '-c', desktop_session.AGENT_TERMINAL_SETUP])
        match = re.fullmatch(rb'\x1b\]11;#([0-9a-f]{6})\x07', output)
        self.assertIsNotNone(match)
        colour = tuple(bytes.fromhex(match[1].decode()))
        for ground in [*desktop_session.CANVAS.values(), (0x11, 0x11, 0x11)]:
            self.assertFalse(desktop_session.like(colour, ground))
        self.assertTrue(desktop_session.qmp_keys_for_text(desktop_session.AGENT_TERMINAL_SETUP))

    def test_a_pixel_is_read_from_the_display_asked_for(self):
        class Screens:
            def screendump(self, path, head):
                Path(path).write_bytes(test_guest.Screendumps.RGB if head == 1 else b'no picture')

            def close(self):
                pass

        session = self.make_session(lambda user, command: (1, '', ''), qmp=Screens())
        self.assertEqual(session.pixel('second', 3, 2, head=1), (32, 157, 77))
        self.assertTrue((session.work / 'second.png').exists())
        with self.assertRaises(ValueError):
            session.pixel('first', 3, 2)
        for x, y in ((7, 2), (3, 5)):
            with self.assertRaises(ValueError):
                session.pixel('second', x, y, head=1)

    def test_region_distinguishes_a_drawer_with_the_same_ground_as_the_display(self):
        session = self.make_session(lambda user, command: (1, '', ''))
        ground = bytes(desktop_session.CANVAS['light'])
        empty = [ground * 4 for _ in range(3)]
        drawer = [ground + b'\x10\x20\x30' + ground * 2, *empty[1:]]
        self.assertEqual(empty[2], drawer[2])
        with patch.object(session, 'capture'), patch.object(guest, 'png_pixels') as pixels:
            pixels.return_value = (4, 3, empty)
            baseline = session.region('before', 1, 0, 2, 2, head=1)
            pixels.return_value = (4, 3, drawer)
            self.assertNotEqual(session.region('shown', 1, 0, 2, 2, head=1), baseline)
            pixels.return_value = (4, 3, empty)
            self.assertEqual(session.region('away', 1, 0, 2, 2, head=1), baseline)
            with self.assertRaises(ValueError):
                session.region('outside', 3, 0, 2, 2, head=1)

    def test_a_log_is_counted_by_its_lines_and_a_log_without_the_text_counts_none(self):
        asked = []

        def responder(user, command):
            asked.append(command)
            return (0, '3\n', '') if 'summon output=' in command else (1, '0\n', '')

        session = self.make_session(responder)
        self.assertEqual(session.count('summon output='), 3)
        self.assertEqual(session.count("agent's surface"), 0)
        self.assertEqual(asked[0], desktop_session.service_log('compositor') + " | grep -c -e 'summon output='")
        session.count('CALC mode=Standard', '/tmp/calc.log')
        self.assertEqual(asked[-1], "cat /tmp/calc.log | grep -c -e 'CALC mode=Standard'")
        session.count('op=act:software.install outcome=ok', service='root-helper')
        self.assertEqual(asked[-1], desktop_session.service_log('root-helper')
                         + " | grep -c -e 'op=act:software.install outcome=ok'")


class LockScreen(unittest.TestCase):
    """The password is typed only once the lock screen is drawn: keys sent
    while the session is locked and it is not yet up reach nothing."""

    @staticmethod
    def screen(ground, field=None):
        rows = [bytearray(bytes(ground) * 1280) for _ in range(960)]
        for x, y in desktop_session.LOCK_FIELD_INSIDE if field else ():
            rows[y][3 * x:3 * x + 3] = bytes(field)
        return 1280, 960, rows

    def make_session(self, pressed):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(
            FakeGuest(temporary.name, lambda user, command: (1, '', '')), qmp=FakeQmp(pressed.append))
        self.addCleanup(session.close)
        return session

    def test_the_password_waits_for_the_lock_screen_and_not_the_blank_ground_before_it(self):
        pressed = []
        session = self.make_session(pressed)
        blank = self.screen((0x03, 0x0b, 0x13))
        drawn = self.screen((0x03, 0x0b, 0x13), desktop_session.LOCK_FIELD)
        typed_while_blank = []

        def screens(path):
            typed_while_blank.append(len(pressed))
            return blank if len(typed_while_blank) < 3 else drawn

        with patch.object(session, 'capture'), patch.object(guest, 'png_pixels', side_effect=screens), \
                patch.object(desktop_session.time, 'sleep'):
            session.unlock()
        self.assertEqual(typed_while_blank, [0, 0, 0])
        self.assertEqual(pressed, [*'crowbar', 'ret'])

    def test_a_window_the_colour_of_the_field_is_not_the_lock_screen(self):
        session = self.make_session([])
        with patch.object(session, 'capture'), patch.object(guest, 'png_pixels') as pixels:
            pixels.return_value = self.screen(desktop_session.LOCK_FIELD)
            self.assertFalse(session.lock_screen_shown())
            pixels.return_value = self.screen((0x03, 0x0b, 0x13), desktop_session.LOCK_FIELD)
            self.assertTrue(session.lock_screen_shown())


class EvidenceAndStubSession(unittest.TestCase):
    def test_evidence_log_records_results_and_writes_json(self):
        with tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / 'run.log'
            ev = evidence.EvidenceLog(log_path)
            self.addCleanup(ev.close)
            ev.record('first', True)
            ev.record('second', False, 'bad value')
            self.assertEqual(ev.failed(), ['second'])
            self.assertEqual(ev.summary(), 'RESULT: 1 passed, 1 failed')
            self.assertEqual(ev.summary(not_evidence=True), 'RESULT (NOT EVIDENCE): 1 passed, 1 failed')
            out = Path(directory) / 'results.json'
            ev.write_json(out)
            self.assertEqual(json.loads(out.read_text()), [
                {'name': 'first', 'passed': True, 'detail': ''},
                {'name': 'second', 'passed': False, 'detail': 'bad value'},
            ])

    def test_stub_model_session_tears_down_even_if_body_raises(self):
        commands = []

        def responder(user, command):
            commands.append(command)
            if command.startswith('getent passwd'):
                return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n', ''
            if 'control.sock' in command:
                return 0, json.dumps({'clients': [], 'active': {}}), ''
            if 'cat /tmp/crowbar-drawer-check/clip.out' in command:
                return 0, 'copied\n', ''
            if 'cat /tmp/crowbar-drawer-check/port' in command:
                return 0, '43210\n', ''
            return 0, '', ''

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, responder))
            self.addCleanup(session.close)
            with self.assertRaises(RuntimeError):
                with agent_threads.StubModelSession(session) as stub:
                    self.assertEqual(stub.port, '43210')
                    raise RuntimeError('simulated failure')
            joined = '\n'.join(commands)
            self.assertIn('/usr/local/lib/crowbar-lab/stub-model.py', joined)
            self.assertIn("pkill -f '[s]tub-model.py'", joined)
            self.assertIn('sv start /var/service/crowbar-lever', joined)
            self.assertTrue((Path(directory) / 'agent-lever.log').exists())
            self.assertTrue((Path(directory) / 'agent-model.jsonl').exists())

    def test_stub_model_session_tears_down_if_enter_fails(self):
        commands = []

        def responder(user, command):
            commands.append(command)
            if command.startswith('getent passwd'):
                return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n', ''
            if 'control.sock' in command:
                return 0, json.dumps({'clients': [], 'active': {}}), ''
            if 'cat /tmp/crowbar-drawer-check/clip.out' in command:
                return 0, 'copied\n', ''
            if 'cat /tmp/crowbar-drawer-check/port' in command:
                return 1, '', 'missing'
            return 0, '', ''

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, responder))
            self.addCleanup(session.close)
            real_wait = session.wait

            def fast_wait(name, probe, timeout=40):
                if name == 'stub Model port ready':
                    raise TimeoutError('timed out waiting for stub Model port ready')
                return real_wait(name, probe, timeout=timeout)

            session.wait = fast_wait
            with self.assertRaises(TimeoutError):
                with agent_threads.StubModelSession(session):
                    self.fail('should not enter body when port wait fails')
            joined = '\n'.join(commands)
            self.assertIn('/usr/local/lib/crowbar-lab/stub-model.py', joined)
            self.assertIn("pkill -f '[s]tub-model.py'", joined)
            self.assertIn('sv start /var/service/crowbar-lever', joined)
            self.assertTrue((Path(directory) / 'agent-lever.log').exists())
            self.assertTrue((Path(directory) / 'agent-model.jsonl').exists())

    def test_stub_model_session_teardown_survives_diagnostic_failure(self):
        commands = []

        def responder(user, command):
            commands.append(command)
            if command.startswith('getent passwd'):
                return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n', ''
            if 'control.sock' in command:
                return 0, json.dumps({'clients': [], 'active': {}}), ''
            if 'cat /tmp/crowbar-drawer-check/clip.out' in command:
                return 0, 'copied\n', ''
            if 'lever.log' in command:
                raise OSError('ssh timed out reading lever.log')
            return 0, '', ''

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, responder))
            self.addCleanup(session.close)
            real_wait = session.wait

            def fast_wait(name, probe, timeout=40):
                if name == 'stub Model port ready':
                    raise TimeoutError('timed out waiting for stub Model port ready')
                return real_wait(name, probe, timeout=timeout)

            session.wait = fast_wait
            real_log = session.log

            def failing_log(message):
                if 'stub cleanup' in message:
                    raise OSError('no space left on device')
                real_log(message)

            session.log = failing_log
            with self.assertRaises(TimeoutError):
                with agent_threads.StubModelSession(session):
                    self.fail('should not enter body when port wait fails')
            joined = '\n'.join(commands)
            self.assertIn("pkill -f '[s]tub-model.py'", joined)
            self.assertIn('sv start /var/service/crowbar-lever', joined)
            self.assertTrue((Path(directory) / 'agent-model.jsonl').exists())

    def test_backup_config_preserves_backup_when_restore_fails_and_cleans_up_on_success(self):
        ok_commands = []

        def ok_responder(user, command):
            ok_commands.append(command)
            if command.startswith('getent passwd'):
                return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n', ''
            if 'tempfile.mkdtemp' in command:
                return 0, '/home/crowbar/.cache/crowbar-cfg-ok\n', ''
            return 0, '', ''

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, ok_responder))
            self.addCleanup(session.close)
            with session.backup_config(('crowbaros',)) as backup_dir:
                self.assertEqual(backup_dir, '/home/crowbar/.cache/crowbar-cfg-ok')
            self.assertTrue(any('tempfile.mkdtemp' in c and '/home/crowbar/.cache' in c for c in ok_commands))
            self.assertTrue(any('shutil.rmtree' in c and '/home/crowbar/.cache/crowbar-cfg-ok' in c for c in ok_commands))

        fail_commands = []

        def fail_responder(user, command):
            fail_commands.append(command)
            if command.startswith('getent passwd'):
                return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n', ''
            if 'tempfile.mkdtemp' in command:
                return 0, '/home/crowbar/.cache/crowbar-cfg-keep\n', ''
            if 'if True:' in command and 'manifest.json' in command:
                return 1, '', 'disk full during restore'
            return 0, '', ''

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, fail_responder))
            self.addCleanup(session.close)
            entered = False
            with self.assertRaises(RuntimeError):
                with session.backup_config(('crowbaros',)):
                    entered = True
            self.assertTrue(entered)
            self.assertFalse(any('ignore_errors=True' in c for c in fail_commands))
            log_text = (Path(directory) / 'desktop.log').read_text()
            self.assertIn('/home/crowbar/.cache/crowbar-cfg-keep', log_text)

        backup_fail_commands = []

        def backup_fail_responder(user, command):
            backup_fail_commands.append(command)
            if command.startswith('getent passwd'):
                return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n', ''
            if 'tempfile.mkdtemp' in command:
                return 0, '/home/crowbar/.cache/crowbar-cfg-abort\n', ''
            if 'if False:' in command and 'manifest.json' in command:
                return 1, '', 'permission denied during backup'
            return 0, '', ''

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, backup_fail_responder))
            self.addCleanup(session.close)
            with self.assertRaises(RuntimeError):
                with session.backup_config(('crowbaros',)):
                    self.fail('should not enter body when backup fails')
            self.assertTrue(any('ignore_errors=True' in c and '/home/crowbar/.cache/crowbar-cfg-abort' in c
                                for c in backup_fail_commands))

    def test_ask_framed_passes_user_and_strict_mode(self):
        seen = []

        def responder(user, command):
            seen.append(command)
            if command.endswith(' 1'):
                return 0, '{"ok": true}\n', ''
            return 0, 'refused\n', ''

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, responder))
            self.addCleanup(session.close)
            reply = session.ask_framed('/run/lever/person', '{"op":"status"}', user='crowbar')
            self.assertEqual(reply, {'ok': True})
            self.assertTrue(seen[0].startswith('chpst -u crowbar:crowbar '))
            self.assertTrue(seen[0].endswith(' 1'))

            raw = session.ask_framed('/run/lever/surface', '{"op":"status"}', parse_json=False)
            self.assertEqual(raw, 'refused\n')
            self.assertNotIn('chpst -u', seen[1])
            self.assertTrue(seen[1].endswith(' 0'))


class Runs(unittest.TestCase):
    """What a whole run leaves behind, on a guest that is not there."""

    class Guest:
        def __init__(self, work):
            self.work = Path(work)
            self.discarded = False

        def start(self):
            pass

        def wait_ssh(self):
            pass

        def running(self):
            return False

        def discard_disk(self):
            self.discarded = True
            return True

    def main(self, *arguments, passes=True, stopped=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = self.Guest(temporary.name)

        def run_suite(session, built):
            session.record('stub', passes)
            if stopped:
                raise stopped

        with patch.dict(os.environ, {}, clear=True), \
                patch.object(base, 'preflight'), patch.object(guest.Guest, 'create', return_value=vm), \
                patch.object(guest, 'build_base', return_value={}) as build_base, \
                patch.object(desktop_check, 'run_suite', run_suite), \
                patch('sys.argv', ['desktop_check.py', *arguments]):
            try:
                code = desktop_check.main()
            except BaseException as error:
                code = error
        log = (vm.work / 'desktop.log').read_text() if (vm.work / 'desktop.log').exists() else ''
        return vm, code, build_base, log

    def test_a_run_needs_no_model_key_in_the_environment(self):
        vm, code, build_base, log = self.main()
        self.assertEqual(code, 0)
        build_base.assert_called_once()
        self.assertNotIn('API_KEY', log)

    def test_a_run_that_passes_deletes_its_disk_and_one_that_fails_keeps_it(self):
        vm, code, build_base, log = self.main()
        self.assertEqual((code, vm.discarded), (0, True))
        build_base.assert_called_once_with(vm.work / 'build.log', build=True)
        self.assertIn('RESULT: 1 passed, 0 failed', log)
        self.assertNotIn('NOT EVIDENCE', log)
        self.assertTrue((vm.work / 'results.json').exists())
        vm, code, _, _ = self.main(passes=False)
        self.assertEqual((code, vm.discarded), (1, False))

    def test_a_run_stopped_partway_did_not_pass_and_keeps_its_disk(self):
        for stopped in (KeyboardInterrupt(), SystemExit(1), RuntimeError('the guest went away')):
            vm, code, _, log = self.main(stopped=stopped)
            self.assertFalse(vm.discarded, stopped)
            self.assertIn('RESULT: 1 passed, 1 failed', log)
            rows = json.loads((vm.work / 'results.json').read_text())
            self.assertEqual([row['passed'] for row in rows], [True, False])
            self.assertEqual(code, 1 if isinstance(stopped, Exception) else stopped)

    def test_a_run_with_no_build_leaves_nothing_that_reads_as_evidence(self):
        vm, code, build_base, log = self.main('--no-build')
        self.assertEqual(code, 0)
        build_base.assert_called_once_with(vm.work / 'build.log', build=False)
        self.assertFalse((vm.work / 'results.json').exists())
        self.assertTrue((vm.work / 'results-not-evidence.json').exists())
        self.assertIn('RESULT (NOT EVIDENCE): 1 passed, 0 failed', log)
        self.assertIn(f'Not evidence: {vm.work}', log)
        self.assertNotIn('] Evidence:', log)


class DrawerReachedLeverAndTyping(unittest.TestCase):
    def view(self, **changes):
        state = {
            'configured': True,
            'connected': True,
            'lever_version': '0.1.0',
            'harness_started': False,
            'harnesses': ['OpenCode'],
            'free_hosted_models': False,
            'no_harness': False,
            'sending': False,
            'model': None,
            'missing_model': None,
            'thread': None,
            'title': None,
            'turns': [],
            'error': None,
            'mark': 'idle',
        }
        state.update(changes.pop('state', {}))
        snapshot = {
            'drawer_up': True,
            'mark_overlay': False,
            'mark_overlay_output': None,
            'state': state,
        }
        snapshot.update(changes)
        return snapshot

    def test_an_open_drawer_connected_to_idle_lever_passes(self):
        self.assertTrue(desktop_session.drawer_reached_lever_idle(self.view()))

    def test_a_closed_disconnected_or_harness_started_drawer_fails(self):
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(drawer_up=False)))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'connected': False})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'configured': False})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'lever_version': None})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'harness_started': True})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'no_harness': True})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'model': 'stub/stub-1'})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'turns': [{'turn': 1}]})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(state={'mark': 'working'})))
        self.assertFalse(desktop_session.drawer_reached_lever_idle(self.view(mark_overlay=True)))

    def test_the_desktop_check_uses_no_retired_node_harness(self):
        sources = '\n'.join(
            path.read_text()
            for path in [
                Path(desktop_check.__file__),
                Path(desktop_session.__file__),
                *sorted((Path(desktop_check.__file__).parent / 'scenarios').glob('*.py')),
            ]
        )
        self.assertNotIn('HARNESS_NODE', sources)
        self.assertIn('/usr/local/lib/crowbar-lab/stub-model.py', sources)

    def test_qmp_types_calculator_operators(self):
        self.assertEqual(desktop_session.qmp_keys_for_text('(*)^%<>'),
                         [('shift', '9'), ('shift', '8'), ('shift', '0'),
                          ('shift', '6'), ('shift', '5'), ('shift', 'comma'), ('shift', 'dot')])

    def test_qmp_keys_for_text_maps_spaces_punctuation_and_case(self):
        self.assertEqual(
            desktop_session.qmp_keys_for_text('Hi app_id?'),
            [('shift', 'h'), ('i',), ('spc',), ('a',), ('p',), ('p',),
             ('shift', 'minus'), ('i',), ('d',), ('shift', 'slash')],
        )
        with self.assertRaises(ValueError):
            desktop_session.qmp_keys_for_text('bad\n')


class PortalScenario(unittest.TestCase):
    """The portal's scenario: what it reads from captures and the portal."""

    def test_luminance_tells_a_dark_window_from_a_light_one(self):
        self.assertAlmostEqual(portal.luminance(bytes([255, 255, 255] * 4)), 1.0)
        self.assertAlmostEqual(portal.luminance(bytes([0, 0, 0] * 4)), 0.0)
        self.assertLess(portal.luminance(bytes([0x24, 0x24, 0x24] * 4)), 0.35)
        self.assertGreater(portal.luminance(bytes([0xfa, 0xfa, 0xfa] * 4)), 0.5)
        self.assertEqual(portal.luminance(b''), 0.0)

    def test_the_portals_answer_is_read_as_the_asking_app_prints_it(self):
        monitor = (
            "(objectpath '/org/freedesktop/portal/desktop/request/1_42/t',)\n"
            "/org/freedesktop/portal/desktop/request/1_42/t: org.freedesktop.portal.Request.Response "
            "(uint32 0, {'uris': <['file:///home/crowbar/portal-pick.txt']>, "
            "'choices': <@a(ss) []>, 'current_filter': <('All Files', [(0, '*')])>})\n")
        self.assertEqual(portal.response_uris(monitor), ('0', ['file:///home/crowbar/portal-pick.txt']))
        cancelled = "/r: org.freedesktop.portal.Request.Response (uint32 1, @a{sv} {})\n"
        self.assertEqual(portal.response_uris(cancelled), ('1', []))
        self.assertIsNone(portal.response_uris("(objectpath '/r',)\n"))

    @staticmethod
    def screen(width, height, paint=()):
        """A dark screen, with each (x, y, w, h, rgb) in `paint` drawn on it."""
        pixels = bytearray(bytes([10, 14, 20]) * (width * height))
        for x, y, w, h, rgb in paint:
            for row in range(y, y + h):
                start = (row * width + x) * 3
                pixels[start:start + w * 3] = bytes(rgb) * w
        return bytes(pixels)

    def test_the_window_is_found_by_what_its_opening_changed(self):
        desktop = self.screen(400, 300)
        shown = self.screen(400, 300, [(150, 2, 40, 10, (200, 200, 200)),
                                       (60, 50, 220, 180, (0x24, 0x24, 0x24))])
        self.assertEqual(portal.window_area(desktop, shown, 400, 300, least=50, inset=6),
                         (66, 56, 208, 168))
        area = portal.window_area(desktop, shown, 400, 300, least=50)
        inside = portal.crop(shown, 400, area)
        self.assertEqual(len(inside), area[2] * area[3] * 3)
        self.assertEqual(set(inside), {0x24})

    def test_the_shell_and_wallpaper_are_not_read_as_the_window(self):
        desktop = self.screen(400, 300)
        window = (60, 50, 220, 180, (0x24, 0x24, 0x24))
        area = portal.window_area(desktop, self.screen(400, 300, [window]), 400, 300, least=50)
        later = self.screen(400, 300, [(0, 0, 400, 20, (250, 250, 250)), (0, 250, 400, 50, (250, 250, 250)),
                                       window])
        self.assertLess(portal.luminance(portal.crop(later, 400, area)), portal.DARK)
        self.assertGreater(portal.luminance(later), 0.15)

    def test_no_window_is_found_where_nothing_opened(self):
        desktop = self.screen(400, 300)
        self.assertIsNone(portal.window_area(desktop, desktop, 400, 300))
        title = self.screen(400, 300, [(150, 2, 40, 10, (200, 200, 200))])
        self.assertIsNone(portal.window_area(desktop, title, 400, 300, least=50))

    def test_the_app_is_one_process_only_when_pgrep_prints_one(self):
        self.assertEqual(portal.one_pid('1088\n'), '1088')
        self.assertEqual(portal.one_pid(''), '')
        self.assertEqual(portal.one_pid('1088\n1090\n'), '')
        self.assertEqual(portal.one_pid('pgrep: bad\n'), '')

    def test_only_portal_runs_the_portal_scenario_alone(self):
        self.assertIs(desktop_check.ONLY['portal'], desktop_check.run_portal)

    def test_only_lever_settings_install_runs_the_install_scenario_alone(self):
        self.assertIs(desktop_check.ONLY['lever-settings-install'], desktop_check.run_lever_settings_install)

    def test_the_lab_image_has_libadwaitas_demo(self):
        self.assertIn('libadwaita-demo', base.CFG['lab_packages'])
        self.assertEqual(portal.APP, '/usr/bin/adwaita-1-demo')


class AgentThreadsReadTerminal(unittest.TestCase):
    """The agent_threads scenario wires real-foot read_terminal rules and a
    person-writable marker directory for commands run inside foot."""

    def test_stub_script_includes_foot_read_terminal_rules(self):
        script = agent_threads._default_stub_script(
            '/tmp/crowbar-drawer-check',
            '/home/crowbar',
            foot_id='0x5b',
            non_foot_id='0x45',
        )
        rules = {r['match']: r for r in script['rules']}
        self.assertEqual(
            rules['foot-read-visible']['tool_call'],
            {'name': 'crowbar_read_terminal', 'arguments': {'id': '0x5b', 'scope': 'visible'}},
        )
        self.assertEqual(
            rules['foot-read-scrollback']['tool_call'],
            {'name': 'crowbar_read_terminal', 'arguments': {'id': '0x5b', 'scope': 'scrollback'}},
        )
        self.assertEqual(
            rules['foot-read-non-foot']['tool_call'],
            {'name': 'crowbar_read_terminal', 'arguments': {'id': '0x45', 'scope': 'visible'}},
        )
        seed_text = rules['foot-scrollback-seed']['tool_call']['arguments']['text']
        self.assertIn('FOOT_SCROLL_LINE_', seed_text)
        self.assertTrue(seed_text.startswith("printf '\\033[3J"))

    def test_project_pwd_rule_precedes_seed_rules_when_history_present(self):
        script = agent_threads._default_stub_script('/tmp/crowbar-drawer-check', '/home/crowbar')
        order = [r['match'] for r in script['rules']]
        self.assertLess(order.index('project-pwd-check'), order.index('project-seed-ctrl'))
        self.assertLess(order.index('project-pwd-check'), order.index('project-tool-make'))
        decision = stub_model.decide_response(script, {
            'model': 'stub-1',
            'messages': [{
                'role': 'user',
                'content': '<thread-history>\nplease project-seed-ctrl\nplease project-tool-make\n</thread-history>\nplease project-pwd-check',
            }],
            'tools': [{'type': 'function', 'function': {'name': 'shell'}}],
        })
        self.assertEqual(decision['kind'], 'tool_call')
        self.assertEqual(decision['name'], 'shell')
        self.assertEqual(json.loads(decision['arguments'])['command'], 'pwd')

    def test_stub_temp_dir_is_writable_by_the_person(self):
        commands = []

        class StubSession:
            class Guest:
                @staticmethod
                def ssh(cmd, check=True):
                    if 'clip.out' in cmd:
                        return subprocess.CompletedProcess([], 0, 'copied\n', '')
                    if 'port' in cmd:
                        return subprocess.CompletedProcess([], 0, '42424\n', '')
                    return subprocess.CompletedProcess([], 0, '', '')

            guest = Guest()

            def person(self):
                return 'crowbar', '/home/crowbar'

            def run(self, cmd):
                commands.append(cmd)
                return ''

            def snapshot(self):
                return {'clients': [{'class': 'com.crowbaros.StudioSettings', 'address': '0x45'}], 'active': {}}

            def as_app(self, _cmd, _out):
                pass

            def wait(self, _name, predicate, timeout=10):
                return predicate()

            def log(self, _msg):
                pass

        stub = agent_threads.StubModelSession(StubSession(), tmp='/tmp/crowbar-test-perm')
        with patch.object(stub, '_cleanup'):
            with stub:
                pass
        self.assertTrue(
            any('mkdir -p /tmp/crowbar-test-perm && chmod 1777 /tmp/crowbar-test-perm' in c for c in commands),
            commands,
        )
        self.assertEqual(stub.non_foot['address'], '0x45')

    def test_canvas_palette_matches_crowbar_theme_builtins(self):
        builtin_rs = (guest.ROOT / 'libs/crowbar-theme/src/builtin.rs').read_text()
        expected_fns = {'dark': 'nullkeel_dark', 'light': 'nullkeel_light', 'warm-paper': 'warm_paper'}
        for key, fn_name in expected_fns.items():
            block = builtin_rs.split(f'pub fn {fn_name}()', 1)[1].split('\n}\n', 1)[0]
            match = re.search(r'canvas:\s*0x([0-9a-fA-F]{6})', block)
            self.assertIsNotNone(match, fn_name)
            rgb = tuple(int(match.group(1)[i:i + 2], 16) for i in (0, 2, 4))
            self.assertEqual(desktop_session.CANVAS[key], rgb, key)


if __name__ == '__main__':
    unittest.main()
