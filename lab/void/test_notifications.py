import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, call, patch

import desktop_check
import desktop_session
import guest
from scenarios import compact_notifications


class FocusedNotifications(unittest.TestCase):
    def test_compact_needs_the_notification_scenario_before_building(self):
        for args in ([], ['--only', 'portal']):
            with self.subTest(args=args), patch('sys.argv', ['desktop_check.py', *args, '--profile', 'compact']), \
                    patch.object(desktop_check.void_base, 'preflight') as preflight, \
                    contextlib.redirect_stderr(io.StringIO()) as error, self.assertRaises(SystemExit) as exit:
                desktop_check.main()
            self.assertEqual(exit.exception.code, 2)
            self.assertIn('requires --only notifications', error.getvalue())
            preflight.assert_not_called()

    def test_a_single_case_requires_the_compact_profile_and_a_real_scale(self):
        for options in (['--case', 'dark-300'], ['--profile', 'compact', '--case', 'light-301']):
            argv = ['desktop_check.py', '--only', 'notifications', *options]
            with self.subTest(options=options), patch('sys.argv', argv), patch('sys.stderr'), \
                    patch.object(desktop_check.void_base, 'preflight') as preflight, self.assertRaises(SystemExit):
                desktop_check.main()
            preflight.assert_not_called()

    def test_a_card_click_uses_the_captured_display(self):
        qmp = Mock()
        session = desktop_session.DesktopSession(Mock(), qmp=qmp, evidence=Mock())
        session.click(480, 100, size=(640, 400))
        qmp.pointer.assert_called_once_with(.75, .25)
        qmp.click.assert_called_once_with()
        session.click(640, 480)
        qmp.pointer.assert_called_with(.5, .5)

    def test_every_theme_and_scale_restores_the_display_even_on_failure(self):
        original = dict(name='Virtual-1', width=1280, height=960, refresh=60000, scale=120, x=0, y=0)
        for fail, case in ((False, None), (True, None), (False, 'dark-300')):
            current = original.copy()

            def displays(request):
                if request['op'] == 'outputs':
                    return {'outputs': [dict(current, modes=[dict(width=640, height=400)])]}
                self.assertEqual(request['op'], 'configure_output')
                current.update({k: v for k, v in request.items() if k != 'op'})
                return {'reply': 'ok'}

            seen = []

            def examine(session, theme, scale):
                self.assertEqual((current['width'], current['height'], current['scale']), (640, 400, scale))
                seen.append((theme, scale))
                if fail:
                    raise RuntimeError('bad replacement')

            session = Mock()
            session.displays.side_effect = displays
            session.backup_config.return_value = contextlib.nullcontext()

            def wait(name, probe):
                self.assertTrue(probe(), name)

            session.wait.side_effect = wait
            with patch.object(compact_notifications, 'examine_stack', examine), \
                    patch.object(compact_notifications, 'use_theme'):
                if fail:
                    with self.assertRaisesRegex(RuntimeError, 'bad replacement'):
                        compact_notifications.compact(session, case)
                else:
                    compact_notifications.compact(session, case)
                    all_cases = [(theme, s) for theme in ('light', 'dark') for s in range(120, 361, 30)]
                    self.assertCountEqual(seen, [('dark', 360)] if case else all_cases)
            self.assertEqual(current, original)
            self.assertEqual(session.guest.plug_monitor.call_args_list, [call(0, 640, 400), call(0, 1280, 960)])

    def test_pixel_measurements_ignore_the_clock_and_distinguish_a_one_row_gap_from_a_merged_stack(self):
        background = bytes(3 * 40)
        before = [background] * 20
        after = before.copy()
        after[0] = b'xyz' * 4 + background[12:]
        for y in (5, 6, 8, 9, 11, 12):
            after[y] = background[:30] + b'xyz' * 28 + background[114:]
        self.assertEqual(compact_notifications.card_bounds(before, after), [(10, 5, 38, 7), (10, 8, 38, 10), (10, 11, 38, 13)])
        after[7] = after[6]
        self.assertEqual(len(compact_notifications.card_bounds(before, after)), 2)
        self.assertFalse(compact_notifications.card_bounds(before, before))

    def test_a_card_does_not_split_where_its_canvas_matches_the_dock(self):
        background = bytes(3 * 640)
        border = b'xyz' * 12
        edge = bytes(3 * 36) + border + bytes(3 * 544) + border + bytes(3 * 36)
        solid = bytes(3 * 36) + b'xyz' * 568 + bytes(3 * 36)
        specks = b'abc' + bytes(3 * 638) + b'def'
        after = [edge, background, solid, edge, specks, solid, background]
        self.assertEqual(compact_notifications.card_bounds([background] * len(after), after),
                         [(36, 2, 604, 4), (36, 5, 604, 6)])

    def test_a_dark_frame_cannot_pass_for_light_and_only_the_replaced_card_counts(self):
        dark = bytes(desktop_session.CANVAS['dark'])
        light = bytes(desktop_session.CANVAS['light'])
        rows = [dark * 20] * 10 + [light * 20] * 10
        first, second = (0, 0, 20, 10), (0, 10, 20, 20)
        self.assertTrue(compact_notifications.has_canvas(rows, first, 'dark'))
        self.assertFalse(compact_notifications.has_canvas(rows, first, 'light'))
        self.assertTrue(compact_notifications.has_canvas(rows, second, 'light'))
        blurred = rows.copy()
        blurred[2] = bytes((80, 82, 84)) * 20
        self.assertFalse(compact_notifications.changed_inside(rows, blurred, first))
        changed = rows.copy()
        changed[12] = dark * 20
        self.assertFalse(compact_notifications.changed_inside(rows, changed, first))
        self.assertTrue(compact_notifications.changed_inside(rows, changed, second))

    def test_card_measurements_reject_the_default_monitor_and_a_clipped_stack(self):
        session = Mock()
        session.work = Path('unused')
        with patch.object(guest, 'png_pixels', return_value=(1280, 960, [])):
            with self.assertRaisesRegex(ValueError, 'expected'):
                compact_notifications.pixels(session, 'desktop')
        session.wait.return_value = ([], [(150, 25, 628, 353)])
        session.check.side_effect = lambda name, passed, detail: self.assertTrue(passed, name)
        with self.assertRaisesRegex(AssertionError, 'dock'):
            compact_notifications.measure(session, [], 'stack', 1, 120)

    def test_the_cli_routes_to_notifications_and_marks_cached_runs(self):
        for build, case in ((True, None), (True, 'light-225'), (False, 'dark-300')):
            with self.subTest(build=build, case=case), tempfile.TemporaryDirectory() as folder:
                vm = Mock(work=Path(folder), revision='test-revision', dirty=False)
                vm.running.return_value = False
                args = ['desktop_check.py', '--only', 'notifications', '--profile', 'compact']
                if case:
                    args.extend(['--case', case])
                if not build:
                    args.append('--no-build')
                run = Mock(return_value=[{'theme': 'dark'}])
                with patch.dict(desktop_check.ONLY, notifications=run), patch('sys.argv', args), \
                        patch.object(desktop_check.void_base, 'preflight'), \
                        patch.object(desktop_check.guest.Guest, 'create', return_value=vm), \
                        patch.object(desktop_check.guest, 'build_base', return_value={}), \
                        patch.object(desktop_check, 'run_suite') as full:
                    self.assertEqual(desktop_check.main(), 0)
                full.assert_not_called()
                self.assertEqual(run.call_args.kwargs, {'profile': 'compact', 'case': case})
                self.assertEqual(run.call_count, 1)
                name = 'measurements.json' if build else 'measurements-not-evidence.json'
                self.assertEqual((vm.work / 'measurements.json').exists(), build)
                self.assertEqual(json.loads((vm.work / name).read_text()), {
                    'profile': 'compact', 'built': build, 'dirty': False,
                    'revision': vm.revision, 'cases': run.return_value,
                })
