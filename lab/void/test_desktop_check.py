"""Tests for DesktopSession, shared evidence/config-backup/framed-socket seams,
scenario modules, and the desktop_check CLI orchestrator."""
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import string
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop_check
import desktop_session
import evidence
import guest
from scenarios import agent_threads, apps, default_apps, launcher_entries, notifications, portal, shell, text_size, time_format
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

    def command(self, name, *, events):
        if name != 'input-send-event':
            raise AssertionError(name)
        for event in events:
            data = event['data']
            self.key(data['key']['data'], data['down'])

    def close(self):
        pass


class PlaybackChecks(unittest.TestCase):
    @patch('scenarios.default_apps.time.sleep')
    def test_only_a_moving_viewer_with_the_selected_title_counts_as_playback(self, _sleep):
        session = Mock()
        session.person.return_value = ('person', '/home/person')
        for title, status, end, expected in (
            ('Other.wav', 'Playing', 800000, None),
            ('Tone.wav', 'Paused', 800000, None),
            ('Tone.wav', 'Playing', 100000, None),
            ('Tone.wav', 'Playing', 800000, (100000, 800000)),
        ):
            session.run.side_effect = [f'variant array [ xesam:title variant {title} ]', f'variant {status}',
                                       'variant int64 100000', f'variant int64 {end}']
            self.assertEqual(default_apps.playback_sample(session, 'Tone.wav'), expected)
        self.assertIn('--dest=org.mpris.MediaPlayer2.crowbaros_viewer', session.run.call_args.args[0])
        session.run.side_effect = ['boolean true', 'boolean false']
        self.assertFalse(default_apps.player_absent(session))
        self.assertTrue(default_apps.player_absent(session))


class ScreenshotChecks(unittest.TestCase):
    def test_pin_recording_catches_a_drag_that_loses_the_card_between_its_endpoints(self):
        session = Mock()
        black = bytes(8 * 8 * 3)
        session.region.side_effect = lambda _, x, *_rest: black if x != 196 else bytes([255]) * len(black)
        with tempfile.TemporaryDirectory() as folder, patch.object(desktop_check.screenshot, 'encode_recording') as record:
            session.work = Path(folder)
            desktop_check.screenshot.drag_pin(session, 'pin', (100, 100), (300, 300))
            record.assert_called_once_with(session.work / 'pin-motion', session.work / 'pin-motion.mp4')
        self.assertFalse(session.check.call_args.args[1])
        self.assertEqual([call.args for call in session.button.call_args_list], [(True,), (False,)])

    def test_interrupted_slide_releases_space_and_the_mouse(self):
        session = Mock()
        session.qmp.pointer.side_effect = [None, None, RuntimeError('interrupted slide')]
        with self.assertRaisesRegex(RuntimeError, 'interrupted slide'):
            desktop_check.screenshot.drag(session, (100, 100), (400, 400), slide=(410, 390))
        self.assertEqual([call.args for call in session.qmp.key.call_args_list], [('spc', True), ('spc', False)])
        self.assertEqual([call.args for call in session.button.call_args_list], [(True,), (False,)])

    def test_recall_after_unlock_waits_for_a_fresh_notice_and_rejects_an_editor(self):
        session = Mock()
        notice = 'first frame shown: layer crowbaros-capture-status pid=7\n'
        editor = 'first frame shown: layer crowbaros-capture pid=7\n'
        old = editor + notice
        session.compositor_log.side_effect = [old, old, old + notice, old + notice + editor]
        session.snapshot.return_value = {'locked': False}
        def wait(name, probe):
            if 'notice' in name:
                self.assertFalse(probe())
            self.assertTrue(probe())
        session.wait.side_effect = wait
        desktop_check.screenshot.empty_recall(session, 'dark')
        session.key.assert_called_once_with('shift', 'sysrq')
        session.check.assert_called_once_with('empty recall opens no editor', False)

    def test_screenshot_shortcuts_wait_for_a_new_frame_before_sending_input(self):
        session = Mock()
        frame = 'first frame shown: layer crowbaros-capture pid=7'
        session.compositor_log.side_effect = [frame, frame, frame + '\n' + frame]
        session.shell_log.side_effect = ['', 'SHELL screenshot open=true']
        def wait(name, probe):
            if 'frame' in name:
                self.assertFalse(probe())
            self.assertTrue(probe())
        session.wait.side_effect = wait
        desktop_check.screenshot.opened(session, 'sysrq')
        session.key.assert_called_once_with('sysrq')
        self.assertEqual(session.compositor_log.call_count, 3)

    def test_screenshot_alone_checks_matching_binaries_and_capture_paths_in_both_themes(self):
        session = Mock()
        programs = ['crowbaros-shell', 'crowbar-compositor', 'crowbaros-calc', 'crowbar-launcher']
        built = {name: f'digest-{name}' for name in programs}
        session.run.return_value = '\n'.join(f'{built[name]}  /usr/local/bin/{name}' for name in programs)
        session.check.side_effect = lambda name, passed, *_: self.assertTrue(passed, name)
        events = []
        with (patch.object(desktop_check, 'unlock_desktop') as unlock,
              patch.object(notifications, 'use_theme', side_effect=lambda _, theme: events.append(('theme', theme))),
              patch.object(desktop_check.screenshot, 'captures', side_effect=lambda _, theme: events.append(('capture', theme)))):
            desktop_check.ONLY['screenshot'](session, built)
        unlock.assert_called_once_with(session)
        session.run.assert_called_once_with('sha256sum ' + ' '.join('/usr/local/bin/' + name for name in programs))
        self.assertEqual(events, [('theme', 'dark'), ('capture', 'dark'), ('theme', 'light'), ('capture', 'light')])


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


class StudioSettingsNavigation(unittest.TestCase):
    pages = ['displays', 'windows', 'network', 'sound', 'bluetooth', 'input', 'power', 'date-time', 'defaults', 'about', 'storage']

    def setUp(self):
        self.enterContext(patch.object(apps.time, 'sleep'))
        self.session = Mock(spec=desktop_session.DesktopSession)
        self.actions = []
        self.session.key.side_effect = lambda *keys: self.actions.append('+'.join(keys))
        self.session.tap.side_effect = lambda key: self.actions.append('tap ' + key)
        self.session.capture.side_effect = self.actions.append
        self.session.click.side_effect = lambda x, y: self.actions.append((x, y))
        self.session.app_log.return_value = ''
        self.session.shell_log.return_value = ''
        self.session.snapshot.return_value = {'clients': [{'class': 'foot'}], 'active': {'address': ''}}
        self.session.person.return_value = ('person', '/home/person')
        self.session.run.return_value = ''
        self.session.wait.return_value = {
            'class': 'com.crowbaros.StudioSettings', 'theme': 'light', 'selected_background': 'hoarfrost.png',
        }

    def visits(self, theme):
        prefix = '05' if theme == 'light' else '06'
        steps = []
        for suffix, page in zip(['', *'0abcde', 'e0', *'fgh'], self.pages, strict=True):
            steps.extend(['ctrl+l', 'tab', 'ret', f'{prefix}{suffix}-settings-{page}-{theme}'])
            if theme == 'light' and page == 'sound':
                steps.extend(['tab'] * 8 + ['left', 'tab', 'spc'])
        return steps

    def test_windows_route_checks_all_participating_programs_before_input(self):
        built = {name: 'digest' for name in ('crowbaros-studio-settings', 'crowbaros-shell', 'crowbar-compositor',
                                            'crowbar-launcher', 'crowbar', 'crowbaros-editor', 'crowbaros-files')}
        self.session.run.return_value = ''.join(f'digest  /usr/local/bin/{name}\n' for name in built)
        with patch.object(desktop_check, 'unlock_desktop') as unlock, patch.object(desktop_check.windows, 'run') as run:
            desktop_check.ONLY['windows'](self.session, built)
        unlock.assert_called_once_with(self.session)
        self.session.check.assert_called_once()
        self.assertTrue(self.session.check.call_args.args[1])
        run.assert_called_once_with(self.session)

    def test_each_page_waits_for_its_own_new_load_before_capture(self):
        events = ['system' if page == 'about' else page for page in self.pages]
        self.session.app_log.return_value = ''.join(f'STUDIO event={event}-loaded old\n' for event in events)
        loaded = []

        def wait(name, probe):
            event = events[len(loaded)]
            self.assertEqual(self.actions[-1], 'ret')
            self.assertEqual(len(loaded), self.session.capture.call_count)
            self.assertFalse(probe(), name)
            self.session.app_log.return_value += 'STUDIO event=other-loaded new\n'
            self.assertFalse(probe(), name)
            self.session.app_log.return_value += f'STUDIO event={event}-loaded new\n'
            self.assertTrue(probe(), name)
            loaded.append(event)

        self.session.wait.side_effect = wait
        apps.visit_settings_pages(self.session, 'dark')
        self.assertEqual(loaded, events)
        self.assertEqual(self.actions, self.visits('dark'))
        self.session.run.assert_not_called()

    def test_launch_waits_for_a_fresh_theme_and_the_focused_settings_window(self):
        active = {'class': 'com.crowbaros.StudioSettings', 'address': 'settings'}
        self.session.app_log.return_value = 'STUDIO event=opened theme=Dark studio=false\n'

        def wait(name, probe):
            self.assertFalse(probe(), name)
            if self.session.wait.call_count == 1:
                self.session.app_log.return_value += 'STUDIO event=opened theme=Light studio=false\n'
                self.assertFalse(probe(), name)
                self.session.app_log.return_value += 'STUDIO event=opened theme=Dark studio=false\n'
            else:
                self.session.snapshot.return_value = {'active': active}
            result = probe()
            self.assertTrue(result, name)
            return result

        self.session.wait.side_effect = wait
        self.assertEqual(apps.launch_settings(self.session, 'Dark'), active)
        self.assertEqual(self.actions, [(720, 935)])

    def test_the_light_pass_gets_back_to_the_sidebar_from_mute_before_bluetooth(self):
        events = iter([
            'opened theme=Light studio=false', 'displays-loaded count=1', 'windows-loaded live=true',
            'network-loaded ethernet=1 wifi=unavailable', 'sound-loaded sinks=1 sources=0',
            'sound-synced sinks=1 sources=0', 'sound-updated id=1 op=volume', 'sound-updated id=1 op=mute',
            'bluetooth-loaded state=unavailable devices=0', 'input-loaded live=true',
            'power-loaded live=true', 'date-time-loaded zones=419', 'defaults-loaded count=6', 'system-loaded hostname=example',
            'storage-loaded volumes=1',
        ])

        def wait(name, probe):
            result = probe()
            if not result:
                self.session.app_log.return_value += 'STUDIO event=' + next(events) + '\n'
                result = probe()
            self.assertTrue(result, name)
            return result

        self.session.wait.side_effect = wait
        self.session.snapshot.return_value = {'active': {'class': 'com.crowbaros.StudioSettings'}}
        self.session.run.side_effect = ['digest  settings', '', 'Volume: 0.60', 'Volume: 0.60 [MUTED]', '', 'btrfs']
        self.session.check.side_effect = lambda name, result, *_: self.assertTrue(result, name)
        apps.studio_settings_pages_flow(self.session, {'class': 'com.crowbaros.StudioSettings'},
                                        {'crowbaros-studio-settings': 'digest'})
        self.assertIsNone(next(events, None))
        self.assertEqual(self.actions, [(720, 935), '04-restored-after-reboot', *self.visits('light')])

    def test_save_and_undo_wait_for_fresh_events_in_the_active_session(self):
        settings = {'class': 'com.crowbaros.StudioSettings', 'address': 'settings'}
        terminal = {'class': 'foot', 'address': 'terminal'}
        saved = {'theme': 'light', 'selected_background': 'hoarfrost.png'}
        events = [
            'preview theme=Light studio=false', 'saved theme=Light studio=false',
            'preview theme=WarmPaper studio=false', 'undo',
        ]
        self.session.app_log.return_value = ''.join(f'STUDIO event={event}\n' for event in events)
        self.session.shell_log.return_value = 'SHELL appearance theme=Light\n'
        self.session.preferences.return_value = None
        self.session.check.side_effect = lambda name, result, *_: self.assertTrue(result, name)

        def click(x, _y):
            active = {680: terminal, 80: {'address': ''}, 60: terminal, 720: settings}[x]
            self.session.snapshot.return_value = {
                'clients': [terminal], 'active': active, 'workspace': 2 if x == 80 else 1,
            }

        def wait(name, probe):
            result = probe()
            if not result:
                event = events.pop(0)
                self.session.app_log.return_value += f'STUDIO event={event}\n'
                result = probe()
                if event.startswith('saved '):
                    self.session.preferences.return_value = saved
                elif event.startswith('preview theme=Light') or event == 'undo':
                    self.session.shell_log.return_value += 'SHELL appearance theme=Light\nSHELL wallpaper=custom\n'
                else:
                    self.session.shell_log.return_value += 'SHELL appearance theme=WarmPaper\n'
            self.assertTrue(result, name)
            return result

        self.session.click.side_effect = click
        self.session.wait.side_effect = wait
        with patch.object(apps, 'launch_settings', return_value=settings), \
                patch.object(apps, 'visit_settings_pages'), patch.object(shell, 'bar_follows_workspaces'):
            self.assertEqual(apps.studio_settings_appearance_flow(self.session, terminal), (settings, saved))
        self.assertEqual(events, [])

    def test_dark_captures_precede_the_first_save_and_the_gallery_has_keyboard_focus(self):
        with patch.object(shell, 'bar_follows_workspaces'):
            apps.studio_settings_appearance_flow(self.session, {'address': 'terminal'})
        self.assertIn('ctrl+l', self.actions)
        first = self.actions.index('ctrl+l')
        self.assertEqual(self.actions[first:], [
            *self.visits('dark'), 'ctrl+l', *(['shift+tab'] * len(self.pages)), 'ret',
            'ctrl+f', 'ret', 'tap right', 'ctrl+s', '03-settings-saved', 'tap right', 'ctrl+z', 'ctrl+q', (720, 935),
        ])
        self.session.run.assert_not_called()

    def test_gallery_arrows_press_and_release_in_one_guest_command(self):
        self.session.qmp = Mock()
        self.session.tap.side_effect = lambda key: desktop_session.DesktopSession.tap(self.session, key)
        apps.settings_key(self.session, 'preview theme=Light ', 'right')
        self.session.qmp.command.assert_called_once_with('input-send-event', events=[
            {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': 'right'}}}
            for down in (True, False)])
        self.session.key.assert_not_called()

    def test_appearance_alone_visits_eleven_states_by_keyboard(self):
        programs = ['crowbaros-studio-settings', 'crowbaros-shell', 'crowbar-compositor', 'crowbar-launcher', 'crowbar']
        built = {name: f'digest-{name}' for name in programs}
        self.session.run.return_value = '\n'.join(f'{built[name]}  /usr/local/bin/{name}' for name in programs)
        opened = {'address': 'first', 'class': 'com.crowbaros.StudioSettings'}
        reopened = dict(opened, address='second')
        saved = {'theme': 'light', 'selected_background': 'hoarfrost.png'}
        changed = dict(saved, theme_id='nullkeel-light', apps={
            'editor': {'choice': 'always-dark', 'theme_id': 'nullkeel-dark', 'available': True},
        })
        changed['revision'] = 2
        paper = dict(changed, theme='warm-paper', theme_id='warm-paper', revision=3,
                     selected_background='paper.png', wallpaper_revision='paper')
        applied = dict(changed, revision=4, wallpaper_revision='light')
        undone = dict(paper, revision=5)
        self.session.preferences.side_effect = [
            None, saved, saved, saved, saved, saved, changed, changed, paper, paper, applied, undone,
        ]
        preview = {'from': {'appearance': paper}, 'to': {'appearance': changed}, 'differences': [{'label': 'Theme'}]}
        self.session.run.side_effect = [self.session.run.return_value, json.dumps(preview)]
        self.session.type.side_effect = lambda name: self.actions.append('type ' + name)
        self.session.check.side_effect = lambda name, result, *_: self.assertTrue(result, name)
        windows = iter([opened, reopened])

        def wait(name, probe):
            if name == 'Settings has keyboard focus':
                return next(windows)
            if name == 'Settings Save':
                return probe()
            return True

        def frame(session, window, stage, pane, bar, *, preview=None):
            self.assertEqual(preview, '02-preview-light' if stage == '03-saved-light' else None)
            self.assertEqual(window, reopened if stage >= '06-reopened' else opened)
            self.actions.append((stage, pane, bar))
            return stage

        self.session.wait.side_effect = wait
        with patch.object(desktop_check, 'unlock_desktop') as unlock, patch.object(apps, 'appearance_frame', frame):
            desktop_check.ONLY['appearance'](self.session, built)
        unlock.assert_called_once_with(self.session)
        self.session.crowbar_command.assert_called_once_with('profile', 'compare', 'Paper', 'Day', '--json')
        self.assertEqual(self.actions, [
            'meta_l+shift+a', ('01-dark', 'dark', 'dark'),
            'ctrl+f', 'ret', 'tap right', ('02-preview-light', 'light', 'light'),
            'ctrl+s', ('03-saved-light', 'light', 'light'),
            'tap right', ('04-preview-warm-paper', 'warm-paper', 'warm-paper'),
            'ctrl+z', ('05-undo', 'light', 'light'),
            'ctrl+q', 'meta_l+shift+a', ('06-reopened', 'light', 'light'),
            'ctrl+shift+a', 'ret', 'down', 'ret', ('07-editor-dark-draft', 'light', 'light'),
            'ctrl+s', ('08-editor-dark-saved', 'light', 'light'),
            'ctrl+p', 'type Day', 'ret', 'esc', 'ctrl+f', 'ret', 'tap right', 'ctrl+s',
            'ctrl+p', 'type Paper', 'ret', 'esc',
            'ctrl+p', 'ret', 'ret', 'down', 'ret', ('09-profile-comparison', 'warm-paper', 'warm-paper'), 'esc',
            'ctrl+p', 'ret', 'ret', 'down', 'ret', 'ctrl+ret', ('10-profile-applied', 'light', 'light'),
            'ctrl+z', ('11-profile-undone', 'warm-paper', 'warm-paper'), 'esc',
        ])

    def test_program_checks_reject_a_partial_digest_match(self):
        self.session.run.return_value = 'wrong-digest  /usr/local/bin/crowbar'
        desktop_check.check_programs(self.session, {'crowbar': 'digest'}, ('crowbar',), 'guest program')
        self.session.check.assert_called_once_with('guest program', False)

    def test_save_waits_for_settings_even_if_the_bar_and_dock_are_already_light(self):
        dark = bytes(desktop_session.CANVAS['dark']) * 1280
        light = bytes(desktop_session.CANVAS['light']) * 1280
        preview = [light] * 24 + [light] * 400 + [dark] * 536
        stale = [light] * 24 + preview[24:-40] + [light] * 40
        saved = [*stale[:240], dark, *stale[241:]]
        self.session.work = Path('run')
        self.session.snapshot.return_value = {'active': {'address': 'settings'}}

        def wait(name, probe, timeout):
            for _ in range(3 if '03-saved' in name else 1):
                self.assertFalse(probe(), name)
            return probe()

        self.session.wait.side_effect = wait
        settings = {'address': 'settings'}
        frames = [preview, preview, stale, stale, saved, saved]
        with patch.object(guest, 'png_pixels', side_effect=[(1280, 960, rows) for rows in frames]):
            gallery = apps.appearance_frame(self.session, settings, '02-preview-light', 'light', 'light')
            apps.appearance_frame(self.session, settings, '03-saved-light', 'light', 'light', preview=gallery)
        self.assertTrue(self.session.check.call_args.args[1])

    def test_save_waits_for_the_bar_to_repaint_even_if_the_gallery_has_settled(self):
        dark = bytes(desktop_session.CANVAS['dark']) * 1280
        light = bytes(desktop_session.CANVAS['light']) * 1280
        gallery = [light] * 400 + [dark] * 536
        early = [dark] * 24 + gallery
        ready = [light] * 24 + gallery
        blink = [*ready[:-1], light[:60] + dark[60:]]
        self.session.work = Path('run')
        self.session.snapshot.return_value = {'active': {'address': 'settings'}}

        def wait(name, probe, timeout):
            self.assertFalse(probe())
            self.assertFalse(probe())
            self.assertFalse(probe())
            return probe()

        self.session.wait.side_effect = wait
        with patch.object(guest, 'png_pixels', side_effect=[(1280, 960, rows) for rows in [early, early, ready, blink]]):
            apps.appearance_frame(self.session, {'address': 'settings'}, '03-saved-light', 'light', 'light')
        self.assertTrue(self.session.check.call_args.args[1])

    def test_appearance_needs_a_settled_gallery_the_saved_bar_and_the_same_focus(self):
        dark = bytes(desktop_session.CANVAS['dark']) * 1280
        light = bytes(desktop_session.CANVAS['light']) * 1280
        gallery = [light] * 400 + [dark] * 536
        self.session.work = Path('run')
        self.session.snapshot.return_value = {'active': {'address': 'settings'}}

        def wait(name, probe, timeout):
            self.assertFalse(probe())
            self.assertFalse(probe())
            result = probe()
            if not result:
                raise TimeoutError(name)
            return result

        self.session.wait.side_effect = wait
        for bar, body, focus, passes in [
            (light, gallery, 'settings', True),
            (dark, gallery, 'settings', False),
            (light, [dark] * 936, 'settings', False),
            (light, [light] * 936, 'settings', False),
            (light, gallery, 'other', False),
        ]:
            rows = [bar] * 24 + body
            loading = [*rows[:-1], light]
            with self.subTest(bar=bar[:3], focus=focus, passes=passes), patch.object(
                    guest, 'png_pixels', side_effect=[(1280, 960, frame) for frame in [loading, rows, rows]]):
                if not passes and focus == 'settings':
                    with self.assertRaisesRegex(TimeoutError, 'light in Settings and light in the bar'):
                        apps.appearance_frame(self.session, {'address': focus}, '02-preview-light', 'light', 'light')
                else:
                    apps.appearance_frame(self.session, {'address': focus}, '02-preview-light', 'light', 'light')
                    self.assertEqual(self.session.check.call_args.args[1], passes)


class StudioPicker(unittest.TestCase):
    def test_waits_for_files_and_for_each_decoded_picture_before_continuing(self):
        session = Mock()
        studio = 'com.crowbaros.ThemeStudio'
        files = 'com.crowbaros.Files'
        actions = []

        def wait(name, probe):
            self.assertFalse(probe(), name)
            self.assertTrue(probe(), name)
            actions.append('ready')

        session.wait.side_effect = wait
        session.key.side_effect = lambda *keys: actions.append('+'.join(keys))
        session.type.side_effect = actions.append
        session.snapshot.side_effect = [
            {'active': {'class': kind, 'title': title}} for kind, title in [
                (studio, 'Theme Studio'), (files, 'Open File'),
                (studio, 'Theme Studio'), (studio, 'Untitled — Theme Studio'),
                (studio, 'Untitled — Theme Studio'), (files, 'Open File'),
                (studio, 'Untitled — Theme Studio'), (studio, 'Native Palette — Theme Studio'),
            ]
        ]
        apps.choose_studio_pictures(session, '/pictures/Day.png', '/pictures/Night sky.png')
        self.assertEqual(actions, [
            'ctrl+o', 'ready', 'ctrl+l', '/pictures/Day.png', 'ret', 'ready',
            'Native Palette', 'ctrl+shift+o', 'ready', 'ctrl+l', '/pictures/Night sky.png', 'ret', 'ready',
        ])
        session.click.assert_not_called()

    def save_palette(self, appearance, *, early=None, reversed_pictures=False):
        session = Mock(spec=desktop_session.DesktopSession)
        session.person.return_value = ('person', '/tmp/profile')
        session.snapshot.return_value = {'active': {'class': 'com.crowbaros.ThemeStudio'}}
        steps = []
        session.key.side_effect = lambda *keys: steps.append('+'.join(keys))
        session.check.side_effect = lambda name, ok: self.assertTrue(ok, name)
        draft = {'id': 'native-palette', 'revision': 1, 'variant': appearance, 'pictures': 2, 'selected': 1}
        pictures = ['nightwatch.png', 'wallpaper.png']
        theme = {'id': 'native-palette', 'appearance': appearance, 'colors': {'canvas': '#123456'},
                 'backgrounds': pictures[::-1] if reversed_pictures else pictures}
        before = {'revision': 6, 'theme_id': 'lab-palette'}
        after = {'revision': 7, 'theme_id': 'native-palette', 'background': pictures[0], 'colors': theme['colors']}

        def run(command):
            self.assertTrue(command.startswith('chpst -u person env HOME=/tmp/profile '))
            if command.endswith('crowbar theme drafts --json'):
                self.assertEqual(steps[-1], 'ctrl+s')
                return json.dumps({'drafts': [draft]})
            self.assertTrue(command.endswith('crowbaros-theme-studio --list-themes'))
            return json.dumps([theme] if 'ctrl+shift+s' in steps else [])

        def read():
            stage = 'apply' if 'tab' in steps else 'theme' if 'ctrl+shift+s' in steps else 'draft'
            steps.append('read-' + stage)
            if stage == early:
                return {**before, 'revision': 7}
            return after if stage == 'apply' else before

        session.wait.side_effect = lambda name, probe: probe()
        session.run.side_effect = run
        session.published_theme.side_effect = read
        apps.save_studio_palette(session, appearance, before)
        return steps

    def test_both_saves_leave_the_desktop_alone_until_apply(self):
        for appearance in ('dark', 'light'):
            with self.subTest(appearance=appearance):
                self.assertEqual(self.save_palette(appearance), [
                    *(['ctrl+l'] if appearance == 'light' else []), 'ctrl+q', 'esc',
                    'ctrl+s', 'read-draft', 'ctrl+shift+s', 'ret', 'read-theme',
                    'tab', 'tab', 'ret', 'read-apply',
                ])

    def test_detects_an_early_revision_even_when_the_active_theme_id_stays_the_same(self):
        for stage in ('draft', 'theme'):
            with self.subTest(stage=stage), self.assertRaisesRegex(AssertionError, 'desktop'):
                self.save_palette('dark', early=stage)

    def test_rejects_a_theme_that_leads_with_the_unselected_picture(self):
        with self.assertRaisesRegex(AssertionError, 'selected picture'):
            self.save_palette('light', reversed_pictures=True)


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
    def test_signing_uses_a_synthetic_ink_stroke_with_a_clean_paper_border(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'paper.png'
            path.write_bytes(apps.paper_signature())
            width, height, rows = guest.png_pixels(path)
        self.assertEqual((width, height), (240, 60))
        self.assertTrue(all(row[:36] == row[-36:] == bytes([248]) * 36 for row in rows))
        self.assertEqual(sum(row.count(18) for row in rows), 216 * 5 * 3)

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
        self.assertRegex(pdf, rb'/Title \(Opening\)[^>]+/Dest \[3 0 R /Fit\]')
        self.assertRegex(pdf, rb'/Title \(Final chapter\)[^>]+/Dest \[14 0 R /Fit\]')
        xref = int(re.search(rb'startxref\n(\d+)', pdf)[1])
        lines = pdf[xref:].splitlines()
        self.assertEqual(lines[0], b'xref')
        count = int(lines[1].split()[1])
        for number, line in enumerate(lines[3:count + 2], 1):
            offset = int(line.split()[0])
            self.assertTrue(pdf[offset:].startswith(f'{number} 0 obj\n'.encode()))
        for length, stream in re.findall(rb'/Length (\d+) >>\nstream\n(.*?)endstream', pdf, re.S):
            self.assertEqual(int(length), len(stream))

    def test_launcher_uses_the_same_appearance_backup_as_the_portal(self):
        session = Mock(spec=desktop_session.DesktopSession)
        session.backup_config.side_effect = EOFError
        with self.assertRaises(EOFError):
            launcher_entries.launcher_entries(session)
        session.backup_config.assert_called_once_with(desktop_session.APPEARANCE_CONFIG)

    def test_preferences_read_the_published_choice_as_the_person_and_detect_a_fresh_account(self):
        with tempfile.TemporaryDirectory() as directory:
            vm = FakeGuest(directory, lambda user, command: (0, '', ''))
            session = desktop_session.DesktopSession(vm)
            self.addCleanup(session.close)
            session._person = ('person', '/home/person')
            self.assertIsNone(session.preferences())
            vm.responder = lambda user, command: (0, '{"theme":"warm-paper","studio":true}', '')
            self.assertEqual(session.preferences(), {'theme': 'warm-paper', 'studio': True})
            for _, command in vm.calls:
                self.assertIn('appearance/active.json', command)
                self.assertIn('chpst -u person', command)
                self.assertIn('crowbar appearance get --json', command)

    def test_theme_studio_reads_the_verified_published_record_as_the_person(self):
        def as_person(code, user):
            self.assertEqual(user, 'person')
            output = []
            exec(code, {'print': output.append})
            return output[0]

        with tempfile.TemporaryDirectory() as directory:
            session = desktop_session.DesktopSession(FakeGuest(directory, None))
            self.addCleanup(session.close)
            session._person = ('person', directory)
            folder = Path(directory) / '.config/crowbaros/appearance'
            folder.mkdir(mode=0o700, parents=True)
            active = folder / 'active.json'
            design = {'theme_id': 'nord', 'colors': {'canvas': '#123456'}}

            def publish(background, version=2):
                choice = {'revision': 2, 'schema_version': version, 'design': design,
                          'background': {'filename': background, 'revision': None},
                          'before': {'design': {'theme_id': 'nullkeel-light'}}}
                data = json.dumps(choice).encode()
                record = hashlib.sha256(data).hexdigest()
                published = folder / f'revision-{record}.json'
                published.write_bytes(data)
                head = {'record': record, 'revision': 2, 'schema_version': 2, 'pins': {}}
                active.write_text(json.dumps(head))
                return published, head

            with patch.object(session, 'python', side_effect=as_person):
                publish(None)
                self.assertEqual(session.published_theme(), {**design, 'revision': 2, 'background': None})
                for version in (1, 3):
                    publish('first.png', version)
                    with self.assertRaisesRegex(ValueError, 'Unsupported appearance version'):
                        session.published_theme()
                published, head = publish('first.png')
                self.assertEqual(session.published_theme(), {**design, 'revision': 2, 'background': 'first.png'})
                data = published.read_bytes()
                published.write_bytes(data + b' ')
                with self.assertRaisesRegex(ValueError, 'Damaged appearance record'):
                    session.published_theme()
                published.write_bytes(data)
                active.write_text(json.dumps({**head, 'schema_version': 3}))
                with self.assertRaisesRegex(ValueError, 'Unsupported appearance version'):
                    session.published_theme()
                active.write_text(json.dumps({**head, 'revision': 3}))
                with self.assertRaisesRegex(ValueError, 'does not match'):
                    session.published_theme()
                active.write_text(json.dumps({**head, 'record': '../outside'}))
                with self.assertRaisesRegex(ValueError, 'Invalid appearance record ID'):
                    session.published_theme()

    def test_theme_scenarios_commit_as_the_person_and_restore_the_private_revision(self):
        with tempfile.TemporaryDirectory() as directory:
            vm = FakeGuest(directory, lambda user, command: (0, '', ''))
            session = desktop_session.DesktopSession(vm)
            self.addCleanup(session.close)
            session._person = ('person', '/home/person')
            portal._save_dark(session)
            with patch.object(session, 'preferences', return_value=None), \
                    patch.object(session, 'shell_log', return_value=''), patch.object(notifications, 'wait_logged'):
                notifications.use_theme(session, 'light')
            for (_, command), theme, reduced in zip(vm.calls, ['dark', 'light'], ['true', 'false'], strict=True):
                self.assertIn('chpst -u person', command)
                self.assertIn('HOME=/home/person', command)
                self.assertIn(f'crowbar appearance set --theme {theme} --wallpaper signal-feather '
                              f'--studio false --reduced-motion {reduced}', command)
            paths = desktop_session.APPEARANCE_CONFIG
            home = Path(directory) / 'home'
            store = home / '.config/crowbaros/appearance'
            store.mkdir(mode=0o700, parents=True)
            (store / 'active.json').write_bytes(b'original')
            (store / 'revision-old.json').write_bytes(b'original preferences')
            (store / 'wallpaper-old.rgba').write_bytes(b'original\x00\xff pixels')
            exec(desktop_session.config_backup_script(str(home), directory, paths), {})
            (store / 'active.json').write_bytes(b'new')
            (store / 'wallpaper-new.rgba').write_bytes(b'new')
            (store / 'revision-old.json').unlink()
            (store / 'wallpaper-old.rgba').unlink()
            (store.parent / 'ghostty.conf').write_bytes(b'new')
            exec(desktop_session.config_backup_script(str(home), directory, paths, restore=True), {})
            self.assertEqual((store / 'active.json').read_bytes(), b'original')
            self.assertEqual(store.stat().st_mode & 0o777, 0o700)
            self.assertFalse((store / 'wallpaper-new.rgba').exists())
            self.assertEqual((store / 'revision-old.json').read_bytes(), b'original preferences')
            self.assertEqual((store / 'wallpaper-old.rgba').read_bytes(), b'original\x00\xff pixels')
            self.assertFalse((store.parent / 'ghostty.conf').exists())

    def test_config_backup_restores_existing_files_and_removes_the_first_saved_revision(self):
        with tempfile.TemporaryDirectory() as directory:
            home = Path(directory) / 'home'
            folder = home / '.config/crowbaros'
            folder.mkdir(parents=True)
            generated = folder / 'ghostty.conf'
            generated.write_bytes(b'original')
            generated.chmod(0o600)
            unrelated = folder / 'input.json'
            unrelated.write_bytes(b'keep this')
            paths = desktop_session.APPEARANCE_CONFIG
            exec(desktop_session.config_backup_script(str(home), directory, paths), {})
            generated.write_bytes(b'changed')
            generated.chmod(0o644)
            (folder / 'appearance').mkdir(mode=0o700)
            (folder / 'appearance/active.json').write_bytes(b'first save')
            (folder / 'appearance.lock').touch()
            exec(desktop_session.config_backup_script(str(home), directory, paths, restore=True), {})
            self.assertEqual(generated.read_bytes(), b'original')
            self.assertEqual(generated.stat().st_mode & 0o777, 0o600)
            self.assertFalse((folder / 'appearance').exists())
            self.assertFalse((folder / 'appearance.lock').exists())
            self.assertEqual(unrelated.read_bytes(), b'keep this')

    def test_launcher_check_restores_history_without_touching_other_state(self):
        for present in (False, True):
            with self.subTest(present=present), tempfile.TemporaryDirectory() as directory:
                home = Path(directory) / 'home'
                folder = home / '.local/state/crowbaros'
                folder.mkdir(parents=True)
                history = folder / 'launcher.json'
                other = folder / 'other'
                other.write_bytes(b'keep')
                if present:
                    history.write_bytes(b'original')
                    history.chmod(0o600)
                paths = ('crowbaros/launcher.json',)
                for restore in (False, True):
                    if restore:
                        history.write_bytes(b'sample')
                    exec(desktop_session.config_backup_script(
                        str(home), directory, paths, restore, under='.local/state'), {})
                self.assertEqual(other.read_bytes(), b'keep')
                self.assertEqual(history.exists(), present)
                if present:
                    self.assertEqual(history.read_bytes(), b'original')
                    self.assertEqual(history.stat().st_mode & 0o777, 0o600)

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
    def test_layer_commits_reads_the_last_report_that_names_each_layer(self):
        log = ('INFO crowbar_compositor: commits so far: layer crowbaros-bar: 3, layer crowbaros-dock: 3 frames=4\n'
               'INFO crowbar_compositor: output disconnected name=Virtual-1\n'
               'INFO crowbar_compositor: commits so far: layer crowbaros-bar: 9, '
               'layer crowbaros-wallpaper: 7, window 0x2d foot: 2 frames=12\n')

        def responder(user, command):
            if 'commits so far' in command:
                return 0, ''.join(line + '\n' for line in log.splitlines() if 'commits so far' in line), ''
            return 1, '', ''

        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(FakeGuest(temporary.name, responder))
        self.addCleanup(session.close)
        self.assertEqual(session.layer_commits(), {'bar': 9, 'dock': 3, 'wallpaper': 7})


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
    """The password is typed only once Fulcrum has shown the lock screen:
    keys sent while the session is locked and it is not yet up reach
    nothing."""

    LOCKED = 'INFO crowbar_compositor: session locked by=authority\n'
    SHOWN = 'INFO crowbar_compositor: lock screen shown\n'
    UNLOCKED = 'INFO crowbar_compositor: session unlocked\n'

    def make_session(self, responder, pressed):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        session = desktop_session.DesktopSession(FakeGuest(temporary.name, responder), qmp=FakeQmp(pressed.append))
        self.addCleanup(session.close)
        return session

    def test_locking_over_the_drawer_does_not_send_a_keyboard_shortcut(self):
        pressed = []
        session = self.make_session(lambda user, command: (0, '', ''), pressed)
        session.lock()
        self.assertEqual(session.guest.calls, [('root', '/etc/zzz.d/suspend/50-crowbar-lock')])
        self.assertEqual(pressed, [])

    def test_the_password_waits_for_the_lock_screen_to_be_shown(self):
        pressed = []
        typed_before_shown = []

        def responder(user, command):
            typed_before_shown.append(len(pressed))
            log = self.SHOWN + self.LOCKED + (self.SHOWN if len(typed_before_shown) >= 3 else '')
            return 0, log, ''

        session = self.make_session(responder, pressed)
        with patch.object(desktop_session.time, 'sleep'):
            session.unlock()
        self.assertEqual(typed_before_shown, [0, 0, 0])
        self.assertEqual(pressed, [*'crowbar', 'ret'])
        self.assertIn("grep -e 'session locked by=' -e 'session unlocked' -e 'lock screen shown'",
                      session.guest.calls[0][1])

    def test_only_a_lock_screen_shown_since_the_last_lock_counts(self):
        for log, shown in (('', False), (self.LOCKED, False), (self.SHOWN + self.LOCKED, False),
                           (self.LOCKED + self.SHOWN + self.UNLOCKED, False),
                           (self.LOCKED + self.SHOWN, True), (self.SHOWN, True)):
            session = self.make_session(lambda user, command, log=log: (0 if log else 1, log, ''), [])
            self.assertEqual(session.lock_screen_shown(), shown, log)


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

    def test_termination_stops_the_guest_and_records_an_incomplete_run(self):
        previous = signal.getsignal(signal.SIGTERM)

        def terminate():
            handler = signal.getsignal(signal.SIGTERM)
            if handler is not previous:
                handler(signal.SIGTERM, None)

        with patch.object(self.Guest, 'wait_ssh', side_effect=terminate), \
                patch.object(self.Guest, 'running', return_value=True), \
                patch.object(self.Guest, 'stop', create=True) as stop, \
                patch.object(desktop_session.DesktopSession, 'diagnostics') as diagnostics:
            vm, code, _, log = self.main()
        self.assertIs(signal.getsignal(signal.SIGTERM), previous)
        self.assertIsInstance(code, SystemExit)
        self.assertEqual(code.code, 128 + signal.SIGTERM)
        stop.assert_called_once_with()
        diagnostics.assert_not_called()
        self.assertFalse(vm.discarded)
        self.assertIn('RESULT: 0 passed, 1 failed', log)
        self.assertEqual(json.loads((vm.work / 'results.json').read_text()), [
            {'name': 'smoke run completed', 'passed': False, 'detail': 'SIGTERM'},
        ])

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

    @patch('desktop_session.time.sleep', return_value=None)
    def test_typing_presses_and_releases_each_character_in_one_command(self, _sleep):
        session = desktop_session.DesktopSession(Mock(), qmp=Mock(), evidence=Mock())
        text = string.ascii_letters + string.digits + ''.join(desktop_session.QMP_PUNCTUATION)
        session.type(text)
        session.qmp.key.assert_not_called()
        self.assertEqual(len(session.qmp.command.call_args_list), len(text))
        for call, keys in zip(session.qmp.command.call_args_list, desktop_session.qmp_keys_for_text(text), strict=True):
            self.assertEqual(call.args, ('input-send-event',))
            events = call.kwargs['events']
            self.assertTrue(all(e['type'] == 'key' and e['data']['key']['type'] == 'qcode' for e in events))
            self.assertEqual([e['data']['down'] for e in events], [True] * len(keys) + [False] * len(keys))
            self.assertEqual([e['data']['key']['data'] for e in events], [*keys, *reversed(keys)])

    def test_qmp_types_calculator_operators(self):
        self.assertEqual(desktop_session.qmp_keys_for_text('(*)^%<>'),
                         [('shift', '9'), ('shift', '8'), ('shift', '0'),
                          ('shift', '6'), ('shift', '5'), ('shift', 'comma'), ('shift', 'dot')])

    def test_qmp_keys_for_text_maps_spaces_punctuation_and_case(self):
        self.assertEqual(
            desktop_session.qmp_keys_for_text('Hi @app_id?'),
            [('shift', 'h'), ('i',), ('spc',), ('shift', '2'), ('a',), ('p',), ('p',),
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

    def test_the_scaling_factor_is_the_double_the_bus_printed(self):
        self.assertAlmostEqual(portal.scaling_factor('   variant       double 1.54545\n'), 17 / 11, places=4)
        self.assertEqual(portal.scaling_factor('   variant       double 1\n'), 1.0)
        self.assertIsNone(portal.scaling_factor(''))
        self.assertIsNone(portal.scaling_factor('Error org.freedesktop.portal.Error.NotFound: No setting\n'))

    def test_the_share_of_changed_pixels_counts_whole_pixels_of_the_shared_area(self):
        dark, light = bytes([10, 14, 20]), bytes([200, 200, 200])
        self.assertEqual(portal.changed_share(dark * 8, dark * 8), 0.0)
        self.assertEqual(portal.changed_share(dark * 8, dark * 6 + light * 2), 0.25)
        self.assertEqual(portal.changed_share(dark * 4, light * 4 + light * 4), 1.0)
        self.assertEqual(portal.changed_share(b'', b''), 0.0)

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

    def test_only_date_time_runs_the_clock_scenario_alone(self):
        self.assertIs(desktop_check.ONLY['date-time'], desktop_check.run_date_time)

    def test_only_text_size_runs_the_text_size_scenario_alone(self):
        self.assertIs(desktop_check.ONLY['text-size'], desktop_check.run_text_size)

    def time_format_session(self, clock, *, turns=False):
        """A session whose timer ticks at every look, and whose clock shows `clock(choice)`."""
        state = {'choice': '12-hour', 'looks': 0, 'date': 600_010}

        def run(command, timeout=20):
            if command.startswith('date '):
                state['date'] += 1
                now = state['date'] + 60 * (turns and state['looks'] > 0)
                return f'{now}\n'
            if ' set ' in command:
                state['choice'] = command.split()[-1]
            return json.dumps({'format': state['choice']})

        def region(name, x, y, width, height, head=0):
            state['looks'] += 1
            row = bytearray(1280)
            row[400:440] = bytes([state['looks'] % 251]) * 40
            row[580:700] = bytes([clock(state['choice'], state['looks'])]) * 120
            return bytes(row[x:x + width])

        def wait(name, probe, timeout=40):
            for _ in range(5):
                if value := probe():
                    return value
            raise TimeoutError(name)

        session = Mock(spec=desktop_session.DesktopSession)
        session.run.side_effect = run
        session.region.side_effect = region
        session.wait.side_effect = wait
        session.check.side_effect = lambda name, condition, detail='': self.assertTrue(condition, name)
        session.person.return_value = ('alex', '/home/alex')
        return session

    def test_the_time_format_check_needs_the_clock_itself_to_follow(self):
        with patch.object(time_format.time, 'sleep'):
            follows = self.time_format_session(lambda choice, look: len(choice) + (choice == '24-hour'))
            time_format._set(follows, '24-hour', 1280)
            with self.assertRaises(TimeoutError):
                time_format._set(self.time_format_session(lambda choice, look: 7), '24-hour', 1280)
            with self.assertRaisesRegex(AssertionError, 'no minute turning'):
                time_format._set(self.time_format_session(lambda choice, look: look, turns=True), '24-hour', 1280)

    def test_only_time_format_runs_the_time_format_scenario_alone(self):
        self.assertIs(desktop_check.ONLY['time-format'], desktop_check.run_time_format)

    @staticmethod
    def window(width, height, text):
        """A dark window's RGB bytes with a light bar `text` pixels wide in its middle row."""
        rows = [bytes([36, 36, 36]) * width for _ in range(height)]
        left = (width - text) // 2
        rows[height // 2] = bytes([36, 36, 36]) * left + bytes([230, 230, 230]) * text + bytes([36, 36, 36]) * (width - left - text)
        rows[0] = bytes([230, 230, 230]) * width
        return b''.join(rows)

    def test_the_width_of_text_leaves_out_the_title_bar_and_an_empty_window(self):
        self.assertEqual(text_size.text_width(self.window(100, 20, 40), 100), 40)
        self.assertEqual(text_size.text_width(self.window(100, 20, 0), 100), 0)
        self.assertEqual(text_size.text_width(b'', 100), 0)

    def test_a_window_is_drawn_larger_when_it_grows_or_its_text_is_wider_at_the_same_size(self):
        small, large = self.window(100, 20, 40), self.window(100, 20, 60)
        self.assertTrue(text_size.drawn_larger(((10, 10, 100, 20), small), ((10, 23, 100, 20), large)))
        self.assertFalse(text_size.drawn_larger(((10, 10, 100, 20), small), ((10, 23, 100, 20), small)))
        self.assertFalse(text_size.drawn_larger(((10, 10, 100, 20), large), ((10, 10, 100, 20), small)))
        self.assertTrue(text_size.drawn_larger(((10, 10, 100, 20), small), ((5, 5, 150, 22), small)))
        self.assertFalse(text_size.drawn_larger(((5, 5, 150, 22), small), ((10, 10, 100, 20), large)))

    def test_foot_font_lines_are_read_from_the_generated_settings(self):
        theme = '[main]\ninitial-color-theme=dark\nfont=IBM Plex Mono:size=16\n\n[colors-dark]\nbackground=080d12\n'
        self.assertEqual(text_size.foot_font(theme), ['font=IBM Plex Mono:size=16'])
        self.assertEqual(text_size.foot_font('[main]\ninitial-color-theme=dark\n'), [])
        self.assertEqual(text_size.foot_font(''), [])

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
