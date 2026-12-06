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

import argparse
import contextlib
import io

import desktop_check
import desktop_session
import desktop_suite
import evidence
import guest
import scorecard
from scenarios import (agent_surface, agent_threads, apps, default_apps, fulcrum, launcher_entries, lever_settings,
                       notifications, portal, screenshot, shell, snapshots)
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

    def prepare_reboot(self):
        """As the VM: its own firmware variables boot its own disk."""

    def plug_monitor(self, head, width, height):
        self.calls.append(('qemu', f'plug {head} {width}x{height}'))


class FakeQmp:
    """Keys go nowhere but to `pressed`."""

    def __init__(self, pressed):
        self.pressed = pressed

    def key(self, qcode, down):
        if down:
            self.pressed(qcode)

    def close(self):
        pass


class RecordingQmp(guest.Qmp):
    """QEMU's own QMP client, on no socket: every command it would send is
    kept, in order, as `(name, arguments)`."""

    def __init__(self):
        self.sent = []

    def command(self, name, **arguments):
        self.sent.append((name, arguments))
        if name == 'screendump':
            Path(arguments['filename']).write_bytes(test_guest.Screendumps.RGB)

    def close(self):
        pass


def abs_events(x, y):
    """What QEMU's tablet is sent for a move to `x`, `y`: fractions of the desktop."""
    return ('input-send-event', {'events': [{'type': 'abs', 'data': {'axis': 'x', 'value': int(x * 0x7fff)}},
                                            {'type': 'abs', 'data': {'axis': 'y', 'value': int(y * 0x7fff)}}]})


def btn_event(down, button='left'):
    return ('input-send-event', {'events': [{'type': 'btn', 'data': {'down': down, 'button': button}}]})


def key_event(qcode, down):
    return ('input-send-event', {'events': [{'type': 'key', 'data': {'down': down,
                                                                     'key': {'type': 'qcode', 'data': qcode}}}]})


class TheVmsInput(unittest.TestCase):
    """What the session sends QEMU on the VM: the same input, and the same
    captures, as the desktop check sent before real hardware was a target."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.qmp = RecordingQmp()
        self.session = desktop_session.DesktopSession(FakeGuest(temporary.name, self.responder), devices=self.qmp)
        self.addCleanup(self.session.close)
        for module in (desktop_session, guest):
            sleep = patch.object(module.time, 'sleep')
            sleep.start()
            self.addCleanup(sleep.stop)
        self.outputs = [{'name': 'Virtual-1', 'x': 0, 'y': 0, 'width': 1280, 'height': 960, 'scale': 120}]

    def responder(self, user, command):
        if '/run/crowbar-displays/socket' in command:
            return 0, json.dumps({'reply': 'outputs', 'outputs': self.outputs}), ''
        if command.startswith('getent passwd'):
            return 0, 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n', ''
        return 1, '', ''

    def test_a_click_on_the_lab_display(self):
        self.session.click(680, 935)
        self.assertEqual(self.qmp.sent, [abs_events(680 / 1280, 935 / 960), btn_event(True), btn_event(False)])

    def test_a_click_on_the_first_display_with_the_second_to_its_right(self):
        self.session.click_v1(1015.5, 40)
        self.assertEqual(self.qmp.sent, [abs_events(1015.5 / (1280 + 1024), 40 / 960),
                                         btn_event(True), btn_event(False)])

    def test_keys_and_typing(self):
        self.session.key('ctrl', 'alt', 'ret')
        self.session.type('A.')
        self.assertEqual(self.qmp.sent, [
            key_event('ctrl', True), key_event('alt', True), key_event('ret', True),
            key_event('ret', False), key_event('alt', False), key_event('ctrl', False),
            key_event('shift', True), key_event('a', True), key_event('a', False), key_event('shift', False),
            key_event('dot', True), key_event('dot', False)])

    def test_a_button_held_and_the_wheel(self):
        self.session.button(True)
        self.session.button(False)
        self.session.scroll(300, 200, 'up', count=2)
        self.assertEqual(self.qmp.sent, [
            btn_event(True), btn_event(False), abs_events(300 / 1280, 200 / 960),
            btn_event(True, 'wheel-up'), btn_event(False, 'wheel-up'),
            btn_event(True, 'wheel-up'), btn_event(False, 'wheel-up')])

    # The scenarios once called QMP themselves; they now call the session,
    # which must send what they sent.

    def test_a_point_on_the_lab_display_is_the_tablet_move_the_scenarios_made(self):
        for x, y in ((640, 480), (960, 480), (290, 94), (240, 180), (600, 420), (320, 480)):
            self.qmp.sent.clear()
            self.session.point(x, y)
            self.assertEqual(self.qmp.sent, [abs_events(x / 1280, y / 960)])
        # `qmp.pointer(0.5, 0.5)` and `qmp.pointer(0.75, 0.5)`, as fractions.
        self.assertEqual(abs_events(640 / 1280, 480 / 960), abs_events(0.5, 0.5))
        self.assertEqual(abs_events(960 / 1280, 480 / 960), abs_events(0.75, 0.5))

    def test_a_point_found_on_the_desktop_spans_every_display_as_qemus_tablet_does(self):
        self.session.point_at(533, 300)
        self.session.click_at(1015.5, 40)
        self.assertEqual(self.qmp.sent, [abs_events(533 / 1280, 300 / 960), abs_events(1015.5 / 1280, 40 / 960),
                                         btn_event(True), btn_event(False)])
        # With the second display to the right, what `click_v1` and the
        # Agent's surface scenario's `x / (1280 + 1024)` sent.
        self.outputs.append({'name': 'Virtual-2', 'x': 1280, 'y': 0, 'width': 1024, 'height': 768, 'scale': 120})
        self.session.plug_display(1, 1024, 768)
        self.qmp.sent.clear()
        self.session.point_at(1280 + 500, 300)
        self.session.click_at(1015.5, 40)
        self.assertEqual(self.qmp.sent, [abs_events((1280 + 500) / (1280 + 1024), 300 / 960),
                                         abs_events(1015.5 / (1280 + 1024), 40 / 960),
                                         btn_event(True), btn_event(False)])

    def test_a_double_click_is_the_four_quick_presses_files_had(self):
        self.session.double_click()
        self.assertEqual(self.qmp.sent, [btn_event(True), btn_event(False), btn_event(True), btn_event(False)])

    def test_a_capture_in_a_folder_is_a_frame_of_a_recording_and_no_shot(self):
        frames = self.session.work / 'viewer-image-dark-motion'
        frames.mkdir()
        self.session.capture('viewer-image-dark-motion/frame-003')
        self.session.capture('09-drag-and-drop')
        self.assertEqual(self.qmp.sent[0], ('screendump', {'filename': str(frames / 'frame-003.png'),
                                                           'device': 'gpu0', 'head': 0, 'format': 'png'}))
        self.assertEqual(list(self.session.shots), ['09-drag-and-drop'])

    def test_a_reboot_is_the_command_the_scenarios_ran(self):
        commands = []
        self.session.run = commands.append
        self.session.reboot()
        self.session.reboot('/usr/bin/reboot')
        self.assertEqual(commands, ["nohup sh -c 'sleep 1; reboot' >/dev/null 2>&1 &",
                                    "nohup sh -c 'sleep 1; /usr/bin/reboot' >/dev/null 2>&1 &"])

    def test_a_region_of_a_capture_is_the_rows_the_scenarios_sliced(self):
        self.session.capture('first')
        _, _, rows = guest.png_pixels(self.session.work / 'first.png')
        self.assertEqual(self.session.region_of('first', 2, 1, 4, 3),
                         b''.join(row[3 * 2:3 * 6] for row in rows[1:4]))
        self.assertEqual(self.session.pixel_of('first', 3, 2), tuple(rows[2][9:12]))
        self.assertEqual(self.session.box('first', 2, 1, 4, 3), (2, 1, 4, 3))
        with self.assertRaises(ValueError):
            self.session.region_of('first', 5, 0, 3, 1)

    def test_the_drawer_is_where_fulcrum_puts_it_on_the_vms_display_and_on_another(self):
        self.assertEqual(agent_surface.drawer_place(self.outputs[0]), 'output=Virtual-1 at=853,0 size=427x960')
        self.assertEqual(agent_surface.drawer_place({'name': 'DP-1', 'x': 0, 'y': 0, 'width': 1280, 'height': 720}),
                         'output=DP-1 at=853,0 size=427x720')
        self.assertEqual(agent_surface.drawer_place({'name': 'DP-1', 'x': 0, 'y': 0, 'width': 1024, 'height': 768}),
                         'output=DP-1 at=683,0 size=341x768')

    def test_a_check_the_target_skips_is_recorded_skipped_with_its_reason(self):
        self.session.skip_checks = {'the network': "the VM's card"}
        self.assertTrue(self.session.check('the network', False))
        self.session.record('the sound', True)
        self.assertEqual([(r['name'], r['passed'], r.get('detail')) for r in self.session.results],
                         [('the network', None, "the VM's card"), ('the sound', True, '')])

    def test_the_layout_is_read_once_for_a_drag_and_again_after_a_display_changes(self):
        reads = lambda: sum('/run/crowbar-displays/socket' in c for _, c in self.session.guest.calls)
        self.session.layout()
        self.session.layout()
        self.assertEqual(reads(), 1)
        self.session.plug_display(1, 1024, 768)
        self.session.layout()
        self.assertEqual(reads(), 2)

    def test_diagnostics_end_even_when_the_last_capture_times_out(self):
        class Hung(RecordingQmp):
            def screendump(self, path, head):
                raise subprocess.TimeoutExpired('grim', 60)
        self.session.devices = Hung()
        self.session.diagnostics()
        self.assertIn('Could not capture final display', (self.session.work / 'desktop.log').read_text())

    def test_captures_and_pixels_are_qemus_screendumps(self):
        self.session.capture('first')
        self.assertEqual(self.session.pixel('second', 3, 2, head=1), (32, 157, 77))
        self.assertEqual(self.qmp.sent, [
            ('screendump', {'filename': str(self.session.work / 'first.png'), 'device': 'gpu0', 'head': 0,
                            'format': 'png'}),
            ('screendump', {'filename': str(self.session.work / 'second.png'), 'device': 'gpu0', 'head': 1,
                            'format': 'png'})])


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

    def make_session(self, responder, devices=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(FakeGuest(temporary.name, responder), devices=devices)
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
        self.assertEqual(self.still([4, 7]), [{'scenario': None, 'name': 'still', 'passed': False,
                                               'detail': '3 reports in 12 s'}])

    def test_a_still_desktop_passes(self):
        self.assertEqual(self.still([4, 4]), [{'scenario': None, 'name': 'still', 'passed': True,
                                               'detail': '0 reports in 12 s'}])

    def bar(self, delays):
        drawn, delays = [], iter(delays)

        def responder(user, command):
            if 'layer crowbaros-bar drew' in command:
                return 0, ''.join(f'INFO layer crowbaros-bar drew {ms} ms after the workspaces changed\n'
                                  for ms in drawn), ''
            if 'control.sock' in command:
                return 0, '{"workspace": 1}', ''
            return 1, '', 'unexpected'

        session = self.make_session(responder, devices=FakeQmp(lambda key: key in '12' and drawn.append(next(delays))))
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

    def make_session(self, responder, devices=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(FakeGuest(temporary.name, responder), devices=devices)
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

        session = self.make_session(lambda user, command: (1, '', ''), devices=Screens())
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
        self.assertEqual(asked[0], "grep -c -e 'summon output=' /var/log/crowbar-compositor.log")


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

    def test_a_skipped_check_records_its_reason_and_neither_passes_nor_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            ev = evidence.EvidenceLog(Path(directory) / 'run.log')
            self.addCleanup(ev.close)
            ev.record('first', True)
            ev.skip('Wi-Fi', 'the target has no Wi-Fi')
            self.assertEqual(ev.results[-1], {'name': 'Wi-Fi', 'passed': None, 'detail': 'the target has no Wi-Fi',
                                              'skipped': True})
            self.assertEqual(ev.failed(), [])
            self.assertEqual(ev.summary(), 'RESULT: 1 passed, 0 failed, 1 skipped')
            self.assertIn('SKIP: Wi-Fi — the target has no Wi-Fi', (Path(directory) / 'run.log').read_text())

    def test_a_skip_needs_a_reason(self):
        with tempfile.TemporaryDirectory() as directory:
            ev = evidence.EvidenceLog(Path(directory) / 'run.log')
            self.addCleanup(ev.close)
            with self.assertRaises(ValueError):
                ev.skip('Wi-Fi', '')

    def test_a_skip_in_the_desktop_check_names_its_scenario(self):
        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, lambda user, command: (1, '', '')))
            self.addCleanup(session.close)
            session.begin_scenario('boot-lock')
            session.skip('Wi-Fi', 'the target has no Wi-Fi')
            self.assertEqual(session.results, [{'scenario': 'boot-lock', 'name': 'Wi-Fi', 'passed': None,
                                                'detail': 'the target has no Wi-Fi', 'skipped': True}])
            self.assertEqual(session.evidence.begun, ['boot-lock'])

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
            # Also simulate a full evidence disk causing session.log() itself to raise during cleanup.
            real_log = session.log

            def failing_log(message):
                if 'stub cleanup' in message:
                    raise OSError('no space left on device')
                real_log(message)

            session.log = failing_log
            # Original setup TimeoutError is preserved even when both log collection and log writing fail.
            with self.assertRaises(TimeoutError):
                with agent_threads.StubModelSession(session):
                    self.fail('should not enter body when port wait fails')
            joined = '\n'.join(commands)
            self.assertIn("pkill -f '[s]tub-model.py'", joined)
            self.assertIn('sv start /var/service/crowbar-lever', joined)
            self.assertTrue((Path(directory) / 'agent-model.jsonl').exists())

    def test_backup_config_preserves_backup_when_restore_fails_and_cleans_up_on_success(self):
        # Success path: stores backup under persistent ~/.cache, restores, and removes it.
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

        # Restore failure path: keeps persistent backup directory intact and logs its path.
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

        # Initial backup failure path: removes empty temp directory and re-raises.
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
        revision = 'f' * 40
        dirty = False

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

    def main(self, *arguments, passes=True, stopped=None, scenario=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = self.Guest(temporary.name)

        def run_suite(session, built, skip):
            # The VM skips nothing.
            self.assertEqual(skip, {})
            if scenario:
                session.begin_scenario(scenario)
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

    def test_the_row_for_a_run_stopped_partway_names_the_scenario_it_stopped_in(self):
        vm, code, _, _ = self.main(stopped=RuntimeError('the guest went away'), scenario='apps-dark')
        rows = json.loads((vm.work / 'results.json').read_text())
        self.assertEqual([(row['scenario'], row['name'], row['passed']) for row in rows],
                         [('apps-dark', 'stub', True), ('apps-dark', 'smoke run completed', False)])

    def test_a_run_with_no_build_leaves_nothing_that_reads_as_evidence(self):
        vm, code, build_base, log = self.main('--no-build')
        self.assertEqual(code, 0)
        build_base.assert_called_once_with(vm.work / 'build.log', build=False)
        self.assertFalse((vm.work / 'results.json').exists())
        self.assertTrue((vm.work / 'results-not-evidence.json').exists())
        self.assertIn('RESULT (NOT EVIDENCE): 1 passed, 0 failed', log)
        self.assertIn(f'Not evidence: {vm.work}', log)
        self.assertNotIn('] Evidence:', log)


class Scorecards(unittest.TestCase):
    """Every run writes a scorecard beside its results (#620)."""

    def main(self, *arguments, harness=None, stopped=None):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = Runs.Guest(temporary.name)

        def run(session, built, name=None, skip=None):
            # What the run's diagnostics keep of the guest: Fulcrum's log, and
            # a capture.
            (vm.work / 'compositor.log').write_text(
                'INFO crowbar_compositor: renderer=gles gpu=virgl\n'
                'INFO crowbar_compositor: layer crowbaros-bar drew 12.5 ms after the workspaces changed\n')
            (vm.work / 'final-or-failure.png').write_bytes(b'')
            session.begin_scenario(name or 'boot-lock')
            session.record('stub', True)
            if harness:
                session.note_harness(*harness)
            if stopped:
                raise stopped

        with patch.object(base, 'preflight'), patch.object(guest.Guest, 'create', return_value=vm), \
                patch.object(guest, 'build_base', return_value={}), \
                patch.object(desktop_check, 'run_suite', run), \
                patch.object(desktop_check, 'run_alone', run), \
                patch('sys.argv', ['desktop_check.py', *arguments]), \
                contextlib.redirect_stdout(io.StringIO()):
            code = desktop_check.main()
        return vm, code

    def test_a_run_writes_its_scorecard_beside_results_json(self):
        vm, code = self.main()
        card = json.loads((vm.work / 'scorecard.json').read_text())
        self.assertTrue((vm.work / 'results.json').exists())
        self.assertEqual(card['scorecard'], scorecard.FORMAT)
        self.assertEqual((card['commit'], card['dirty'], card['evidence']), ('f' * 40, False, True))
        self.assertEqual(card['target'], {'kind': 'vm', 'renderer': 'gles', 'gpu': 'virgl',
                                          'how': scorecard.TARGET_HOW})
        self.assertEqual((card['only'], card['model']), (None, 'stub'))
        self.assertEqual(card['harness'], {'name': 'opencode', 'version': base.CFG['opencode_version'],
                                           'how': scorecard.PINNED_HOW})
        self.assertEqual(list(card['scenarios']), [s.name for s in desktop_suite.SUITE])
        self.assertEqual(card['scenarios']['boot-lock']['result'], 'pass')
        self.assertEqual(card['scenarios']['snapshots']['result'], 'not run')
        self.assertEqual(card['result'], 'fail')
        self.assertEqual(card['timings']['bar-after-workspaces-change']['value'], 12.5)
        self.assertEqual(card['shots'], ['final-or-failure'])
        self.assertIn(f'Scorecard: {vm.work / "scorecard.json"}', (vm.work / 'desktop.log').read_text())

    def test_a_run_of_one_scenario_scores_that_scenario_alone(self):
        vm, code = self.main('--only', 'portal')
        card = json.loads((vm.work / 'scorecard.json').read_text())
        self.assertEqual(card['only'], 'portal')
        self.assertEqual(list(card['scenarios']), ['portal'])
        self.assertEqual(card['result'], 'pass')

    def test_the_harness_a_scenario_installed_is_the_one_named(self):
        vm, _ = self.main('--only', 'lever-settings-install',
                          harness=('claude-code', '2.1.300', "Lever's harnesses line after the install"))
        card = json.loads((vm.work / 'scorecard.json').read_text())
        self.assertEqual(card['harness'], {'name': 'claude-code', 'version': '2.1.300',
                                           'how': "Lever's harnesses line after the install"})

    def test_a_run_with_no_build_writes_a_scorecard_that_says_it_is_not_evidence(self):
        vm, _ = self.main('--no-build')
        self.assertFalse((vm.work / 'scorecard.json').exists())
        card = json.loads((vm.work / 'scorecard-not-evidence.json').read_text())
        self.assertFalse(card['evidence'])

    def test_a_run_stopped_partway_still_writes_its_scorecard(self):
        vm, code = self.main(stopped=RuntimeError('the guest went away'))
        card = json.loads((vm.work / 'scorecard.json').read_text())
        self.assertEqual(card['scenarios']['boot-lock']['checks'][-1]['name'], 'smoke run completed')
        self.assertEqual(card['scenarios']['boot-lock']['result'], 'fail')
        self.assertEqual(code, 1)

    def test_a_scorecard_that_cannot_be_made_does_not_cut_the_run_short(self):
        def broken(*arguments, **keywords):
            raise ValueError('a broken scorecard')

        with patch.object(desktop_check, 'scorecard_of', broken):
            vm, code = self.main()
        log = (vm.work / 'desktop.log').read_text()
        self.assertIn("Could not write the scorecard: ValueError('a broken scorecard')", log)
        self.assertIn('RESULT: 1 passed, 0 failed', log)
        self.assertTrue(vm.discarded)
        self.assertEqual(code, 0)

    def test_lever_settings_names_the_claude_code_it_installed_from_levers_line(self):
        line = 'claude-code  Claude Code  claude-code  not-signed-in  (v2.1.300; run claude to sign in)'
        self.assertEqual(lever_settings.version_in(line), '2.1.300')
        self.assertEqual(lever_settings.version_in('claude-code  Claude Code  claude-code  not-signed-in'), None)
        source = Path(lever_settings.__file__).read_text()
        body = source[source.index('def install_claude_code'):]
        self.assertLess(body.index("s.note_harness('claude-code', None,"), body.index('s.check('),
                        'the harness is named before anything can fail')
        self.assertIn("s.note_harness('claude-code', version_in(after),", body)

    def test_a_run_whose_diagnostics_kept_no_log_scores_what_it_can(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        card = desktop_check.scorecard_of(SuiteSession(self), Runs.Guest(temporary.name), only=None,
                                          evidence=True)
        self.assertEqual((card['target']['renderer'], card['timings']['bar-after-workspaces-change']['value']),
                         (None, None))
        self.assertEqual(card['target']['kind'], 'vm')
        card = desktop_check.scorecard_of(SuiteSession(self), Runs.Guest(temporary.name), only=None,
                                          evidence=True, kind='hardware')
        self.assertEqual(card['target']['kind'], 'hardware')


# What `run_suite` called on `main` at 4182700a, in order, with the arguments
# after the session: the suite must still make these calls and no others.
# `BUILT`, `TERMINAL`, and `SAVED` stand for what Base's build and the earlier
# scenarios hand on. Only the Settings window, which the pages flow took and
# used for its class alone, is no longer passed.
TODAYS_SUITE = [
    ('boot-lock', shell, 'boot_lock_and_base_checks', ('BUILT',)),
    ('default-apps', default_apps, 'packages', ()),
    ('default-apps', default_apps, 'playback', ()),
    ('apps-dark', apps, 'run_theme_apps', ('dark',)),
    ('screenshot-dark', screenshot, 'captures', ('dark',)),
    ('notifications-dark', notifications, 'notification_cards', ('dark',)),
    ('popovers-and-locks', shell, 'launcher_popovers_and_locks', ()),
    ('compositor-restart', fulcrum, 'compositor_restart', ()),
    ('settings-appearance', apps, 'studio_settings_appearance_flow', ('TERMINAL',)),
    ('identities', fulcrum, 'identities', ()),
    ('socket-refusals', fulcrum, 'socket_refusals', ()),
    ('display-bridge', fulcrum, 'display_bridge', ()),
    ('between-apps', fulcrum, 'between_apps', ()),
    ('shell-restart', shell, 'shell_restart_check', ()),
    ('rendering-idle', fulcrum, 'rendering_and_idle', ()),
    ('display-unplugged', fulcrum, 'display_unplugged', ()),
    ('reboot-persistence', shell, 'reboot_persistence_and_light_popovers', ('SAVED',)),
    ('apps-light', apps, 'run_theme_apps', ('light',)),
    ('screenshot-light', screenshot, 'captures', ('light',)),
    ('notifications-light', notifications, 'notification_cards', ('light',)),
    ('settings-pages', apps, 'studio_settings_pages_flow', ('BUILT',)),
    ('files-archive', apps, 'files_archive_roundtrip', ()),
    ('files-transfers', apps, 'files_transfers', ()),
    ('files-and-browser', apps, 'files_and_browser_defaults', ()),
    ('agent-surface', agent_surface, 'agent_surface', ()),
    ('lever-idle', agent_surface, 'agent_reached_lever_idle', ()),
    ('agent-threads', agent_threads, 'agent_drawer_thread', ()),
    ('snapshots', snapshots, 'rollback', ()),
]
# What `--only` ran on `main` and the suite did not.
ALONE = [
    ('portal', portal, 'portal', ()),
    ('launcher', launcher_entries, 'launcher_entries', ()),
    ('lever-settings-install', lever_settings, 'install_claude_code', ()),
]
EVERY_CALL = TODAYS_SUITE + ALONE


class ScenarioCalls:
    """Every scenario function the registry may call, replaced by one that
    records the call and a check under the function's own name."""

    RETURNS = {'compositor_restart': 'TERMINAL', 'studio_settings_appearance_flow': ('SETTINGS', 'SAVED')}

    def __init__(self, test, fail=None):
        self.calls = []
        for module, function in {(module, function) for _, module, function, _ in EVERY_CALL}:
            replacement = self.recorder(module, function, fail)
            patcher = patch.object(module, function, replacement)
            patcher.start()
            test.addCleanup(patcher.stop)

    def recorder(self, module, function, fail):
        def call(session, *arguments):
            self.calls.append((module, function, arguments))
            session.record(f'{module.__name__}.{function}', True)
            if function == fail:
                raise AssertionError(function)
            return self.RETURNS.get(function)
        return call


class SuiteSession(desktop_session.DesktopSession):
    """A session on no guest: its shell is ready at once, and its devices
    are asked for once."""

    class Guest:
        def __init__(self, work):
            self.work = Path(work)
            self.connected = 0

        def devices(self, layout):
            self.connected += 1
            return FakeQmp(lambda key: None)

    def __init__(self, test):
        temporary = tempfile.TemporaryDirectory()
        test.addCleanup(temporary.cleanup)
        super().__init__(self.Guest(temporary.name))
        test.addCleanup(self.close)
        self.readied = 0

    def ready(self):
        self.readied += 1

    def layout(self):
        return [{'name': 'Virtual-1', 'x': 0, 'y': 0, 'width': 1280, 'height': 960}]


class ScenarioNames(unittest.TestCase):
    """Every scenario has a short, stable name that `--only` takes."""

    def test_the_suite_is_todays_scenarios_in_todays_order(self):
        expected = list(dict.fromkeys(name for name, *_ in TODAYS_SUITE))
        self.assertEqual([scenario.name for scenario in desktop_suite.SUITE], expected)

    def test_the_registry_is_the_suite_and_then_what_runs_only_alone(self):
        self.assertEqual([s.name for s in desktop_suite.SCENARIOS],
                         [s.name for s in desktop_suite.SUITE] + [name for name, *_ in ALONE])
        self.assertTrue(all(s.in_suite for s in desktop_suite.SUITE))
        self.assertFalse(any(desktop_suite.BY_NAME[name].in_suite for name, *_ in ALONE))

    def test_names_are_short_lowercase_words_joined_by_hyphens_and_unique(self):
        names = [scenario.name for scenario in desktop_suite.SCENARIOS]
        self.assertEqual(len(names), len(set(names)))
        for name in names:
            self.assertRegex(name, r'^[a-z]+(-[a-z]+)*$')
            self.assertLessEqual(len(name), 24, name)
        self.assertEqual(set(desktop_suite.BY_NAME), set(names))

    def test_the_names_only_took_before_are_kept(self):
        for name in ('default-apps', 'portal', 'launcher', 'lever-settings-install', 'snapshots'):
            self.assertIn(name, desktop_suite.BY_NAME)

    def test_each_scenario_says_what_it_is_and_needs_only_known_steps_in_their_order(self):
        order = list(desktop_suite.SETUP)
        for scenario in desktop_suite.SCENARIOS:
            self.assertTrue(scenario.about, scenario.name)
            self.assertTrue(set(scenario.needs) <= set(order), scenario.name)
            self.assertEqual(list(scenario.needs), sorted(scenario.needs, key=order.index), scenario.name)

    def test_only_boot_lock_starts_without_the_desktop_unlocked(self):
        self.assertEqual([s.name for s in desktop_suite.SCENARIOS if 'unlocked' not in s.needs], ['boot-lock'])

    def test_only_takes_every_name_and_refuses_any_other(self):
        parser = desktop_check.parser()
        for scenario in desktop_suite.SCENARIOS:
            self.assertEqual(parser.parse_args(['--only', scenario.name]).only, scenario.name)
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            parser.parse_args(['--only', 'no-such-scenario'])

    def test_help_lists_every_name_in_the_suites_order(self):
        text = desktop_check.parser().format_help()
        places = [text.index(f'\n  {scenario.name} ') for scenario in desktop_suite.SCENARIOS]
        self.assertEqual(places, sorted(places))

    def test_the_readme_lists_every_name_in_the_suites_order_with_what_it_needs(self):
        text = (Path(desktop_check.__file__).parent / 'README.md').read_text()
        text = text[text.index('### One scenario at a time'):]
        rows = re.findall(r'^\| `([a-z-]+)` \| ([^|]+) \|$', text, re.M)
        self.assertEqual(rows, [(s.name, ', '.join(s.needs) or 'nothing: it starts locked')
                                for s in desktop_suite.SCENARIOS])


class TheSuite(unittest.TestCase):
    """The whole suite: every scenario, on one boot, in today's order."""

    def run_suite(self, fail=None):
        calls = ScenarioCalls(self, fail)
        session = SuiteSession(self)
        steps = {name: self.never(name) for name in desktop_suite.SETUP}
        with patch.dict(desktop_suite.SETUP, steps):
            try:
                desktop_suite.run_suite(session, 'BUILT')
            except AssertionError as error:
                if str(error) != fail:
                    raise
        return calls, session

    def never(self, name):
        def step(session, state):
            self.fail(f'the suite ran the {name} setup step')
        return step

    def test_the_suite_makes_todays_calls_in_todays_order_on_one_boot(self):
        calls, session = self.run_suite()
        self.assertEqual(calls.calls, [(module, function, arguments)
                                       for _, module, function, arguments in TODAYS_SUITE])
        self.assertEqual((session.guest.connected, session.readied), (1, 1))

    def test_each_row_names_the_scenario_that_recorded_it(self):
        _, session = self.run_suite()
        self.assertEqual([(row['scenario'], row['name']) for row in session.results],
                         [(name, f'{module.__name__}.{function}') for name, module, function, _ in TODAYS_SUITE])

    def test_a_failed_check_still_ends_the_suite(self):
        calls, session = self.run_suite(fail='compositor_restart')
        self.assertEqual(calls.calls[-1][1], 'compositor_restart')
        self.assertEqual(len(calls.calls), 8)
        self.assertEqual(session.scenario, 'compositor-restart')

    def test_a_scenario_the_target_skips_records_its_reason_and_runs_nothing(self):
        calls = ScenarioCalls(self)
        session = SuiteSession(self)
        with patch.dict(desktop_suite.SETUP, {name: self.never(name) for name in desktop_suite.SETUP}):
            desktop_suite.run_suite(session, 'BUILT', skip={'snapshots': 'the target has one disk'})
        self.assertNotIn((snapshots, 'rollback', ()), calls.calls)
        self.assertEqual(session.results[-1], {'scenario': 'snapshots', 'name': desktop_suite.SCENARIO_SKIPPED,
                                               'passed': None, 'detail': 'the target has one disk', 'skipped': True})
        self.assertEqual(session.evidence.begun[-1], 'snapshots')

    def stand_ins(self, ran):
        """Setup steps that record their names, and hand on what the real
        ones do."""
        hands_on = {'terminal': ('terminal', 'A TERMINAL'), 'light': ('saved', 'SAVED LIGHT')}

        def step(name):
            def run(session, state):
                ran.append(name)
                if name in hands_on:
                    key, value = hands_on[name]
                    state[key] = value
            return run
        return {name: step(name) for name in desktop_suite.SETUP}

    def test_a_skipped_scenario_leaves_what_the_scenarios_after_it_count_on(self):
        # The compositor's restart hands on the Terminal it opens, and the
        # appearance flow what it saved: skipped, a setup step stands in.
        for skipped, steps, then, got in (
                ('compositor-restart', ['terminal'], 'studio_settings_appearance_flow', ('A TERMINAL',)),
                ('settings-appearance', ['settings', 'light'], 'reboot_persistence_and_light_popovers',
                 ('SAVED LIGHT',))):
            calls, ran = ScenarioCalls(self), []
            with patch.dict(desktop_suite.SETUP, self.stand_ins(ran)):
                desktop_suite.run_suite(SuiteSession(self), 'BUILT', skip={skipped: 'the target cannot'})
            self.assertEqual(ran, steps, skipped)
            self.assertEqual(next(a for _, function, a in calls.calls if function == then), got, skipped)

    def test_the_suite_runs_to_its_end_whichever_one_scenario_is_skipped(self):
        for scenario in desktop_suite.SUITE:
            ScenarioCalls(self)
            session = SuiteSession(self)
            with patch.dict(desktop_suite.SETUP, self.stand_ins([])):
                desktop_suite.run_suite(session, 'BUILT', skip={scenario.name: 'the target cannot'})
            self.assertEqual(session.evidence.begun[-1], desktop_suite.SUITE[-1].name, scenario.name)

    def test_what_a_scenario_leaves_is_setup_steps_and_only_where_the_suite_counts_on_it(self):
        leaves = {scenario.name: scenario.leaves for scenario in desktop_suite.SCENARIOS if scenario.leaves}
        self.assertEqual(leaves, {'boot-lock': ('unlocked',), 'compositor-restart': ('terminal',),
                                  'settings-appearance': ('settings', 'light'),
                                  'agent-surface': ('second-display',)})

    def install_on(self, width, height):
        calls = ScenarioCalls(self)
        session = SuiteSession(self)
        session.layout = lambda: [{'name': 'DP-1', 'x': 0, 'y': 0, 'width': width, 'height': height}]
        with patch.dict(desktop_suite.SETUP, self.stand_ins([])):
            desktop_suite.run_alone(session, 'BUILT', 'lever-settings-install')
        return calls, session

    def test_a_scenario_measured_in_a_window_on_the_labs_display_is_skipped_on_another(self):
        # Fulcrum centres Lever Settings' window, so on a display of another
        # size its controls are not where a point placed on the display lands.
        calls, session = self.install_on(1920, 1080)
        self.assertNotIn('install_claude_code', [function for _, function, _ in calls.calls])
        self.assertEqual(session.results[-1]['name'], desktop_suite.SCENARIO_SKIPPED)
        self.assertIn('1920 by 1080', session.results[-1]['detail'])
        calls, session = self.install_on(1280, 960)
        self.assertIn('install_claude_code', [function for _, function, _ in calls.calls])

    def test_a_skip_of_a_name_not_in_the_suite_is_refused(self):
        with self.assertRaises(KeyError):
            desktop_suite.run_suite(SuiteSession(self), 'BUILT', skip={'no-such-scenario': 'why'})

    def test_a_skip_with_no_reason_is_refused_before_the_guest_is_touched(self):
        for run in (lambda session: desktop_suite.run_suite(session, 'BUILT', skip={'snapshots': ''}),
                    lambda session: desktop_suite.run_alone(session, 'BUILT', 'portal', skip={'snapshots': ''}),
                    lambda session: desktop_suite.run_alone(session, 'BUILT', 'portal', skip={'no-such': 'why'})):
            session = SuiteSession(self)
            with self.assertRaises((KeyError, ValueError)):
                run(session)
            self.assertEqual((session.guest.connected, session.results), (0, []))


class OneScenarioAlone(unittest.TestCase):
    """`--only <name>`: one boot, its setup, and that scenario's checks alone."""

    def run_alone(self, name):
        calls = ScenarioCalls(self)
        session = SuiteSession(self)
        steps = []

        def step(setup):
            def run(session, state):
                steps.append(setup)
                state.update({'terminal': {'terminal': 'TERMINAL'}, 'light': {'saved': 'SAVED'}}.get(setup, {}))
            return run

        with patch.dict(desktop_suite.SETUP, {setup: step(setup) for setup in desktop_suite.SETUP}):
            desktop_suite.run_alone(session, 'BUILT', name)
        return calls, session, steps

    def test_each_scenario_runs_alone_after_its_own_setup_and_records_only_its_own_checks(self):
        for scenario in desktop_suite.SCENARIOS:
            with self.subTest(scenario.name):
                calls, session, steps = self.run_alone(scenario.name)
                expected = [(module, function, arguments)
                            for name, module, function, arguments in EVERY_CALL if name == scenario.name]
                self.assertEqual(calls.calls, expected)
                self.assertEqual(steps, list(scenario.needs))
                self.assertEqual((session.guest.connected, session.readied), (1, 1))
                self.assertTrue(session.results)
                self.assertEqual({row['scenario'] for row in session.results}, {scenario.name})

    def test_a_scenario_that_needs_what_an_earlier_one_made_gets_it_from_its_setup(self):
        self.assertEqual(desktop_suite.BY_NAME['settings-appearance'].needs, ('unlocked', 'terminal'))
        self.assertEqual(desktop_suite.BY_NAME['reboot-persistence'].needs, ('unlocked', 'light'))
        self.assertEqual(desktop_suite.BY_NAME['settings-pages'].needs, ('unlocked', 'light'))
        self.assertEqual(desktop_suite.BY_NAME['agent-threads'].needs,
                         ('unlocked', 'terminal', 'settings', 'second-display'))

    def test_a_scenario_the_target_skips_runs_no_setup_and_records_its_reason(self):
        calls = ScenarioCalls(self)
        session = SuiteSession(self)
        desktop_suite.run_alone(session, 'BUILT', 'agent-threads', skip={'agent-threads': 'one display'})
        self.assertEqual(calls.calls, [])
        self.assertEqual((session.guest.connected, session.readied), (0, 0))
        self.assertEqual([(row['scenario'], row['name'], row['passed']) for row in session.results],
                         [('agent-threads', desktop_suite.SCENARIO_SKIPPED, None)])

    def test_an_unknown_name_runs_nothing(self):
        calls = ScenarioCalls(self)
        with self.assertRaises(KeyError):
            desktop_suite.run_alone(SuiteSession(self), 'BUILT', 'no-such-scenario')
        self.assertEqual(calls.calls, [])

    def test_main_runs_the_scenario_only_names(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        vm = Runs.Guest(temporary.name)
        ran = []
        with patch.object(base, 'preflight'), patch.object(guest.Guest, 'create', return_value=vm), \
                patch.object(guest, 'build_base', return_value={}), \
                patch.object(desktop_check, 'run_alone', lambda session, built, name, skip: ran.append(name)), \
                patch.object(desktop_check, 'run_suite', lambda session, built, skip: ran.append('suite')), \
                patch('sys.argv', ['desktop_check.py', '--only', 'identities']), \
                contextlib.redirect_stdout(io.StringIO()):
            desktop_check.main()
        self.assertEqual(ran, ['identities'])


class FakeDesktop:
    """A desktop the setup steps drive, as both the guest and QMP: the
    shell's snapshot, the lock screen, the dock, the person's appearance,
    Fulcrum's log, and a second display."""

    DOCK = {680: 'foot', 720: 'com.crowbaros.StudioSettings'}

    def __init__(self, work, locked=True):
        self.work = Path(work)
        self.locked = locked
        self.clients = []
        self.active = {'address': ''}
        self.typed = ''
        self.appearance = None
        self.shell_text = ''
        self.compositor_text = ''
        self.at = (0, 0)
        self.second = None
        self.frames = 0
        self.commands = []
        # Fulcrum reports only as something commits or it draws a frame, and
        # no sooner than five seconds after its last report. Set, a window
        # that opens just after a report draws unreported, and the next
        # report comes when the pointer next moves.
        self.reported_just_before = False

    # QMP
    def pointer(self, x, y):
        if self.reported_just_before and (x, y) != self.at:
            self.report()
        self.at = (x, y)

    def click(self):
        x, y = round(self.at[0] * 1280), round(self.at[1] * 960)
        app = self.DOCK.get(x) if y == 935 and not self.locked else None
        if app:
            window = next((c for c in self.clients if c['class'] == app), None)
            if window is None:
                window = {'class': app, 'address': hex(0x40 + len(self.clients))}
                self.clients.append(window)
                if not self.reported_just_before:
                    self.report()
            self.active = window

    def key(self, qcode, down):
        if not down:
            return
        if qcode == 'ret':
            if self.locked and self.typed == 'crowbar':
                self.locked = False
                self.shell_text += 'SHELL lock open=false\n'
            self.typed = ''
        else:
            self.typed += qcode

    def close(self):
        pass

    # Fulcrum
    def report(self):
        self.frames += 4
        windows = ''.join(f', window {c["address"]} {c["class"]}: 3' for c in self.clients)
        self.compositor_text += (f'INFO commits so far: layer crowbaros-bar: {self.frames}{windows} '
                                 f'frames={self.frames}\n')

    def plug_monitor(self, head, width, height):
        self.second = {'name': 'Virtual-2', 'x': 1024, 'y': 0, 'width': width, 'height': height, 'scale': 120}
        self.compositor_text += 'INFO output connected name=Virtual-2\n'

    # SSH
    def ssh(self, command, check=True, timeout=120, user='root', input=None):
        self.commands.append(command)
        out, code = '', 0
        if 'control.sock' in command:
            out = json.dumps({'connected': True, 'locked': self.locked, 'clients': self.clients,
                              'active': self.active, 'workspace': 1})
        elif command.startswith('getent passwd'):
            out = 'crowbar:x:1003:1003::/home/crowbar:/bin/bash\n'
        elif 'appearance.json.tmp' in command:
            self.appearance = json.loads(re.search(r'\{"schema_version"[^}]*\}', command)[0])
            self.shell_text += f'SHELL appearance theme={self.appearance["theme"].capitalize()}\n'
        elif command.startswith('cat ') and command.endswith('/.config/crowbaros/appearance.json'):
            out, code = (json.dumps(self.appearance), 0) if self.appearance else ('', 1)
        elif command == 'cat /var/log/crowbar-shell.log':
            out = self.shell_text
        elif 'crowbar-compositor.log' in command and 'commits so far' in command:
            out = ([line for line in self.compositor_text.splitlines() if 'commits so far' in line] or [''])[-1]
        elif command.startswith('grep -c -e'):
            text = re.search(r"-e '([^']*)'", command)[1]
            out = f'{self.compositor_text.count(text)}\n'
        elif '/run/crowbar-displays/socket' in command:
            outputs = [{'name': 'Virtual-1', 'x': 0, 'y': 0, 'width': 1280, 'height': 960, 'scale': 120}]
            if 'configure_output' in command and 'Virtual-2' in command and self.second:
                self.second['x'] = 1280
                out = '{"reply": "ok"}'
            else:
                out = json.dumps({'reply': 'outputs', 'outputs': outputs + ([self.second] if self.second else [])})
        else:
            out, code = '', 1
        return subprocess.CompletedProcess([], code, out, '')


class SetupSteps(unittest.TestCase):
    """What each setup step leaves behind on a desktop that has just booted."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.desktop = FakeDesktop(temporary.name)
        self.session = desktop_session.DesktopSession(self.desktop, devices=self.desktop)
        self.addCleanup(self.session.close)
        for module in (desktop_session, desktop_suite):
            sleep = patch.object(module.time, 'sleep')
            sleep.start()
            self.addCleanup(sleep.stop)
        self.state = {'built': 'BUILT'}

    def setup(self, *steps):
        for step in steps:
            desktop_suite.SETUP[step](self.session, self.state)

    def test_the_steps_are_unlocked_then_light_then_terminal_then_settings_then_the_second_display(self):
        self.assertEqual(list(desktop_suite.SETUP), ['unlocked', 'light', 'terminal', 'settings', 'second-display'])

    def test_unlocked_waits_for_the_lock_screen_and_types_the_password(self):
        self.setup('unlocked')
        self.assertFalse(self.desktop.locked)

    def test_terminal_opens_the_terminal_from_the_dock_with_the_keyboard_and_hands_it_on(self):
        self.setup('unlocked', 'terminal')
        [terminal] = self.desktop.clients
        self.assertEqual(terminal['class'], 'foot')
        self.assertEqual(self.desktop.active, terminal)
        self.assertEqual(self.state['terminal'], terminal)

    def test_settings_opens_studio_settings_from_the_dock_and_waits_until_fulcrum_reports_it_drew(self):
        self.setup('unlocked', 'terminal', 'settings')
        self.assertEqual([c['class'] for c in self.desktop.clients], ['foot', 'com.crowbaros.StudioSettings'])
        self.assertEqual(self.desktop.active['class'], 'com.crowbaros.StudioSettings')
        self.assertIn('com.crowbaros.StudioSettings: 3', self.desktop.compositor_text)

    def test_settings_moves_the_pointer_so_a_still_desktop_reports_what_studio_settings_drew(self):
        self.desktop.reported_just_before = True
        self.setup('unlocked', 'terminal', 'settings')
        self.assertIn('com.crowbaros.StudioSettings: 3', self.desktop.compositor_text)

    def test_light_saves_the_light_appearance_and_hands_on_what_was_saved(self):
        self.setup('unlocked', 'light')
        self.assertEqual(self.desktop.appearance['theme'], 'light')
        self.assertIn('SHELL appearance theme=Light', self.desktop.shell_text)
        self.assertEqual(self.state['saved'], self.desktop.appearance)

    def test_second_display_plugs_a_display_in_to_the_right_of_the_first(self):
        self.setup('unlocked', 'second-display')
        self.assertEqual((self.desktop.second['x'], self.desktop.second['width']), (1280, 1024))

    def test_no_step_records_a_check(self):
        self.setup(*desktop_suite.SETUP)
        self.assertEqual(self.session.results, [])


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
        # The bar's title changes a little; the window, all of its area.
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
        # The bar turns light and a wide strip of wallpaper changes; inside
        # the window it is still dark.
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
        self.assertIn('FOOT_SCROLL_LINE_', rules['foot-scrollback-seed']['tool_call']['arguments']['text'])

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


if __name__ == '__main__':
    unittest.main()
