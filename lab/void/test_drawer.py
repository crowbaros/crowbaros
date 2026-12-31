from contextlib import redirect_stdout
import io
from itertools import combinations, pairwise
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, Mock, call, patch

import desktop_check
from desktop_session import AGENT_TERMINAL_SETUP, CANVAS
import guest
import project_gallery
import stub_model
from scenarios import agent_threads, drawer


class ProjectGallery(unittest.TestCase):
    def test_project_gallery_opens_change_icon_and_waits_for_show_more_before_paging(self):
        keys = []
        steps = {}

        def run(tool, *args):
            if tool == 'wtype':
                if 'show-more' in steps and 'older' not in steps:
                    self.assertEqual(args[:2], ('-s', '200'))
                keys.extend(key for flag, key in pairwise(args) if flag == '-k')

        def capture(number, name, **options):
            steps[name] = list(keys)
            keys.clear()

        with patch.object(project_gallery, 'gallery_scene') as scene:
            scene.return_value.__enter__.return_value = run, capture, 0, 0
            project_gallery.exercise()
        self.assertEqual(steps['project-menu'][-1], 'F10')
        self.assertEqual(steps['icons'], ['Down'] * 5 + ['Right'])
        self.assertEqual(steps['show-more'], ['End'])
        self.assertEqual(steps['older'], ['Return'])

    def test_missing_tools_stop_the_gallery_before_build_and_give_the_setup_commands(self):
        tools = ('sway', 'swaymsg', 'wtype', 'grim')
        with patch.object(project_gallery, 'build') as build:
            for count in range(1, len(tools) + 1):
                for missing in combinations(tools, count):
                    with self.subTest(missing=missing), tempfile.TemporaryDirectory() as folder:
                        for program in tools:
                            if program not in missing:
                                (Path(folder) / program).symlink_to(sys.executable)
                        for flags in ([], ['--check-tools']):
                            with patch.dict(os.environ, PATH=folder), self.assertRaises(SystemExit) as stopped:
                                project_gallery.main(flags)
                            message = str(stopped.exception)
                            self.assertEqual(message.splitlines()[0], f"Missing on PATH: {', '.join(missing)}")
                            self.assertIn('base/crowbar_dev.py setup gallery', message)
                            self.assertIn('pacman -S --needed sway wtype grim', message)
            build.assert_not_called()

    def test_check_tools_reports_success_without_building_or_starting_a_display(self):
        with (patch.object(project_gallery.shutil, 'which', side_effect=lambda name: '/bin/' + name),
              patch.object(project_gallery, 'build') as build,
              patch.object(project_gallery, 'display') as display,
              redirect_stdout(io.StringIO()) as output):
            project_gallery.main(['--check-tools'])
        build.assert_not_called()
        display.assert_not_called()
        self.assertIn('sway, swaymsg, wtype, grim', output.getvalue())

    def test_subagent_captures_reach_the_reader_stop_and_message_by_keyboard(self):
        for width, dividers in [(360, 0), (1024, 2)]:
            steps = []
            keys = []

            def run(tool, *args):
                self.assertEqual(tool, 'wtype')
                keys.extend(arg for arg in args if not arg.startswith('-') and not arg.isdigit())

            def capture(number, name, **options):
                self.assertEqual(number, len(steps))
                steps.append((name, list(keys)))
                keys.clear()

            def back(stops):
                return ['shift'] + ['Tab'] * stops + ['shift']

            with patch.object(project_gallery, 'gallery_scene') as scene:
                scene.return_value.__enter__.return_value = run, capture, 0, 0
                project_gallery.subagent_controls(None, 'dark', 'drawer', width)
            self.assertEqual(steps, [
                ('workflow', []), ('reader-focus', back(2)), ('reader', ['Return']),
                ('stop-focus', back(dividers + 1)), ('stopped', ['Return']), ('sibling', ['Escape']),
                ('message', []), ('message-focus', back(dividers + 2)), ('draft', ['Check the maps too.']),
                ('sent', ['Return']), ('read-only', []), ('waiting', []),
            ])

    def test_delegate_captures_follow_focus_selection_and_typing_back_in_the_draft(self):
        steps = []
        keys = []

        def run(tool, *args):
            self.assertEqual(tool, 'wtype')
            keys.extend(arg for arg in args if not arg.startswith('-') and not arg.isdigit())

        def capture(number, name, **options):
            self.assertEqual(number, len(steps))
            steps.append((name, list(keys)))
            keys.clear()

        with patch.object(project_gallery, 'gallery_scene') as scene:
            scene.return_value.__enter__.return_value = run, capture, 0, 0
            project_gallery.delegates()
        self.assertEqual(steps, [
            ('failed', []), ('task-focus', ['shift', 'Tab', 'Tab', 'shift']),
            ('failed-child', ['Return']), ('back', ['Escape']),
            ('parent-draft', ['Tab', 'Tab', 'Check this first']), ('details', []),
            ('picker', []), ('parent-access', ['Down']), ('less-access', ['Down']),
            ('selected', ['Up', 'Return']), ('draft', ['before merging']), ('empty', []),
            ('interrupted', []), ('retrying', []), ('retry-spent', []), ('child-retrying', []),
            ('nested', []), ('grandchild', []), ('project-queue', []),
        ])

    def test_role_and_team_captures_check_back_and_removal_before_returning_to_a_teammate(self):
        steps = []
        keys = []

        def run(tool, *args):
            self.assertEqual(tool, 'wtype')
            keys.extend(key for flag, key in pairwise(args) if flag == '-k')

        def capture(number, name, **options):
            self.assertEqual(number, len(steps))
            steps.append((name, list(keys)))
            keys.clear()

        with patch.object(project_gallery, 'gallery_scene') as scene:
            scene.return_value.__enter__.return_value = run, capture, 0, 0
            project_gallery.teams()
        self.assertEqual(steps, [
            ('role-and-file', []), ('role-targets', ['Return']), ('role-selected', ['Down', 'Return']),
            ('team', []), ('first-member', ['Return']), ('second-member', ['Return']),
            ('back-to-first', ['Escape']), ('team-selected', ['Return', 'Down', 'Return']), ('draft', []),
            ('current-team', []), ('change-reviewer', ['Down', 'Return']), ('back-to-team', ['Escape']),
            ('removed', ['Down', 'Return']), ('return-choice', []), ('return-selected', ['Return']),
        ])

    def test_system_copy_captures_follow_the_assignment_in_both_themes_and_at_each_text_size(self):
        shots = []

        def gallery_scene(scene, binary, theme, place, width, text, env, log, directory, start):
            def capture(number, name):
                shots.append((start + number, theme, place, width, text, scene, name))

            context = MagicMock()
            context.__enter__.return_value = Mock(), capture, 0, 0
            return context

        with (patch.object(project_gallery.shutil, 'which', return_value='tool'),
              patch.object(project_gallery, 'build'), patch.object(project_gallery, 'display'),
              patch.object(project_gallery, 'Path'), patch.object(project_gallery, 'gallery_scene', gallery_scene),
              redirect_stdout(io.StringIO())):
            project_gallery.main(['--system-copies'])
        steps = ('placement', 'selection', 'recovery', 'kept', 'child')
        expected = [(theme, 'drawer', width, text, f'delegate-system-{step}', step)
                    for theme in ('dark', 'light')
                    for width, text in ((360, 'default'), (360, 'large'), (760, 'large'))
                    for step in steps]
        self.assertEqual(shots, [(i, *shot) for i, shot in enumerate(expected, 1)])

    def test_open_delegate_captures_follow_both_editors_and_the_mode_keyboard_path(self):
        steps = []
        keys = []

        def run(tool, *args):
            self.assertEqual(tool, 'wtype')
            keys.extend(arg for arg in args if not arg.startswith('-') and not arg.isdigit())

        def capture(number, name, **options):
            if number is not None:
                self.assertEqual(number, len(steps))
                steps.append((name, list(keys)))
            else:
                self.assertEqual(name, 'independent')
            keys.clear()

        with patch.object(project_gallery, 'gallery_scene') as scene:
            scene.return_value.__enter__.return_value = run, capture, 0, 0
            project_gallery.open_delegate()
        self.assertEqual([args[0] for args, _ in scene.call_args_list], [
            'delegate-editing', 'delegate-test-editing', 'delegate-child',
            'delegate-mode', 'delegate-mode-refused', 'delegate-mode-independent',
            'delegate-question-editing', 'delegate-approval-editing',
        ])
        self.assertEqual(scene.call_args.kwargs, {'drawer_height': 700})
        self.assertEqual(steps, [
            ('first-editor', []), ('second-editor', []), ('files-only', []), ('finished', []),
            ('mode-focus', ['Tab']), ('modes', ['Return']), ('stricter-focus', ['shift', 'Tab', 'shift']),
            ('draft', ['Return', 'Check the count again']), ('refused', []),
            ('independent-modes', ['Tab', 'Return']), ('question', []), ('approval', []),
        ])

    def test_generated_image_captures_move_past_the_reply_actions_to_files_and_viewer(self):
        focus = iter(['reply-menu', 'copy-reply', 'files', 'viewer'])
        current = 'inline'
        shots = []

        def run(tool, *args):
            nonlocal current
            self.assertEqual(tool, 'wtype')
            self.assertEqual(args[:2], ('-M', 'shift'))
            self.assertEqual(args[-2:], ('-m', 'shift'))
            for _ in range(args.count('Tab')):
                current = next(focus)

        def capture(number, name, **options):
            if name != 'missing':
                self.assertEqual(name, current)
            shots.append((number, name))

        with patch.object(project_gallery, 'gallery_scene') as scene:
            scene.return_value.__enter__.return_value = run, capture, 0, 0
            project_gallery.generated_images()
        self.assertEqual(shots, list(enumerate(['inline', 'files', 'viewer', 'missing'])))

    def test_viewed_image_captures_open_a_thumbnail_step_to_the_third_and_return_to_it(self):
        scenes = {
            'viewed-image': ['reply-menu', 'copy-reply', '1', 'run'],
            'viewed-images': ['reply-menu', 'copy-reply', *map(str, range(16, 0, -1)), 'run'],
            'viewed-image-removed': ['reply-menu', 'copy-reply', '2', '1', 'run'],
            'viewed-images-subagent': [],
        }
        shots = []

        def gallery_scene(scene, *_):
            stops = scenes[scene]
            state = {'at': -1, 'view': None, 'tab': 0}

            def run(tool, *args):
                self.assertEqual(tool, 'wtype')
                for key in (after for flag, after in zip(args, args[1:]) if flag == '-k'):
                    if key == 'Tab' and state['view'] is None:
                        state['at'] += 1
                    elif key == 'Tab':
                        state['tab'] += 1
                    elif key == 'Escape':
                        state['view'] = None
                    elif key in ('Left', 'Right'):
                        state['view'] += 1 if key == 'Right' else -1
                    elif stops[state['at']] != 'run' and state['view'] is None:
                        state['view'] = int(stops[state['at']])

            def capture(number, name, **options):
                self.assertEqual(number, len(shots))
                place = stops[state['at']] if state['at'] >= 0 else None
                shots.append((name, place, state['view'], state['tab']))

            context = MagicMock()
            context.__enter__.return_value = run, capture, 0, 0
            return context

        with patch.object(project_gallery, 'gallery_scene', gallery_scene):
            project_gallery.viewed_images()
        self.assertEqual(shots, [
            ('one', None, None, 0), ('thumbnail', '1', None, 0), ('full-size', '1', 1, 0), ('viewer', '1', 1, 1),
            ('changed', '1', 1, 1), ('many', None, None, 0), ('last', '16', 16, 0), ('third', '16', 3, 0),
            ('back', '16', None, 0), ('unfolded', 'run', None, 0), ('icon', None, None, 0), ('removed', '1', 1, 0),
            ('unavailable', '1', 2, 0), ('subagent', None, None, 0),
        ])

    def test_capture_numbers_continue_across_layouts_and_themes(self):
        numbers = []

        def gallery_scene(scene, *args):
            start = args[-1]

            def capture(number, name, **options):
                if number is not None:
                    numbers.append(start + number)

            context = MagicMock()
            context.__enter__.return_value = Mock(), capture, 0, 0
            return context

        with (patch.object(project_gallery.shutil, 'which', return_value='tool'),
              patch.object(project_gallery, 'build'), patch.object(project_gallery, 'display'),
              patch.object(project_gallery, 'Path'), patch.object(project_gallery, 'gallery_scene', gallery_scene),
              redirect_stdout(io.StringIO())):
            for option, count in [('--quoted-images', 42), ('--paired-tasks', 56)]:
                with self.subTest(option=option):
                    numbers.clear()
                    project_gallery.main([option])
                    self.assertEqual(numbers, list(range(1, count + 1)))

    def test_quoted_image_captures_reach_quote_from_the_thumbnail_at_every_width(self):
        thread = ['reply-menu', 'copy-reply']
        scenes = {
            'viewed-images': (thread + ['picture'], ['previous', 'quote', 'close']),
            'viewed-image-full': (['remove', 'edit', *thread, 'picture'], ['viewer', 'quote', 'close']),
            'viewed-image-removed': (thread + ['unread', 'picture'], ['viewer', 'next', 'quote', 'close']),
            'viewed-images-subagent': (['picture'], ['viewer', 'previous', 'quote', 'close']),
        }
        for width, dividers in [(360, 0), (760, 1), (1024, 2)]:
            shots = []

            def gallery_scene(scene, *_, dividers=dividers, shots=shots):
                back, view = scenes[scene]
                if scene == 'viewed-images-subagent':
                    back = ['divider'] * dividers + back
                state = {'at': None, 'open': False, 'pressed': None}

                def run(tool, *args):
                    self.assertEqual(tool, 'wtype')
                    held = False
                    for flag, value in zip(args, args[1:]):
                        if flag in ('-M', '-m') and value == 'shift':
                            held = flag == '-M'
                        elif flag == '-k' and value == 'Tab':
                            self.assertNotEqual(held, state['open'])
                            state['at'] = 0 if state['at'] is None else state['at'] + 1
                        elif flag == '-k' and value == 'Return' and not state['open']:
                            self.assertEqual(back[state['at']], 'picture')
                            state.update(at=None, open=True)
                        elif flag == '-k' and value == 'Return':
                            state['pressed'] = view[state['at']]
                        elif flag == '-k' and value == 'Escape':
                            state['open'] = False

                def capture(number, name, **_):
                    if number is not None:
                        self.assertEqual(number, len(shots))
                        shots.append((name, view[state['at']] if state['open'] else None, state['pressed']))

                context = MagicMock()
                context.__enter__.return_value = run, capture, 0, 0
                return context

            with self.subTest(width=width), patch.object(project_gallery, 'gallery_scene', gallery_scene):
                project_gallery.quoted_images('shell', 'dark', 'drawer', width)
                self.assertEqual(shots, [
                    ('quote', 'quote', None), ('staged', 'quote', 'quote'), ('limit', 'quote', 'quote'),
                    ('unchanged', None, 'quote'), ('removed', 'quote', None),
                    ('pane', 'quote', None), ('pane-staged', 'quote', 'quote'),
                ])

    def test_video_captures_stop_at_the_only_still_and_at_the_first_of_two_videos(self):
        scenes = {
            'video': ['reply-menu', 'copy-reply', 'video-0'],
            'video-no-still': ['reply-menu', 'copy-reply', 'video-1', 'video-0'],
            'video-long-name': [],
            'video-failed': [],
        }
        shots = []

        def gallery_scene(scene, *_):
            tabs = []

            def run(tool, *args):
                self.assertEqual((tool, args[:2], args[-2:]), ('wtype', ('-M', 'shift'), ('-m', 'shift')))
                tabs.extend(arg for arg in args if arg == 'Tab')

            def capture(number, name, **options):
                self.assertEqual(number, len(shots))
                shots.append((name, scenes[scene][len(tabs) - 1] if tabs else None))

            context = MagicMock()
            context.__enter__.return_value = run, capture, 0, 0
            return context

        with patch.object(project_gallery, 'gallery_scene', gallery_scene):
            project_gallery.videos()
        self.assertEqual(shots, [
            ('still', None), ('still-focus', 'video-0'), ('no-still', None), ('no-still-focus', 'video-0'),
            ('long-name', None), ('failed', None),
        ])

    def test_large_text_paging_scrolls_the_last_label_in_from_below_the_window(self):
        blank = bytes(760 * 3)
        ink = bytes([255]) * 3

        def rows(centers):
            lines = [blank] * 400
            for center in centers:
                for y in range(center - 3, center + 3):
                    line = bytearray(blank)
                    line[264 * 3:272 * 3] = ink * 8
                    if center in (269, 315, 361):
                        line[48 * 3:96 * 3] = ink * 48
                    lines[y] = bytes(line)
            return lines

        before = rows([180, 226, 272, 318])
        focus_corner = blank[:280 * 3] + ink * 3 + blank[283 * 3:]
        before[342:347] = [focus_corner] * 5
        before[381:385] = [focus_corner] * 4
        after = rows([85, 131, 177, 223, 269, 315, 361])
        self.assertTrue(project_gallery.older_threads_visible(before, after, 760))
        self.assertFalse(project_gallery.older_threads_visible(before, before, 760))
        after[358:364] = [blank[:264 * 3] + ink * 8 + blank[272 * 3:]] * 6
        self.assertFalse(project_gallery.older_threads_visible(before, after, 760))

    def test_paging_requires_three_new_thread_labels_and_their_detail_controls(self):
        for theme, width in [('light', 360), ('dark', 760), ('light', 1024)]:
            edge = 360 if width == 360 else 288
            background = bytes(CANVAS[theme])
            ink = bytes([232 if theme == 'dark' else 28]) * 3
            before = [background * width] * 240

            def render(titles, controls, *, noise=False, scroll=0):
                rows = [background * width] * 240
                for y in range(240):
                    line = bytearray(rows[y])
                    for i, start in enumerate([140, 170, 200]):
                        top = start - scroll
                        if i in titles and top <= y < top + 8:
                            line[48 * 3:96 * 3] = ink * 48
                        if i in controls and top + 1 <= y < top + 7:
                            line[(edge - 24) * 3:(edge - 16) * 3] = ink * 8
                    if scroll and y + scroll < 140:
                        line[:] = before[y + scroll]
                    if noise and y < 24:
                        line[:] = ink * width
                    rows[y] = bytes(line)
                ppm = f'P6\n{width} 240\n255\n'.encode() + b''.join(rows)
                return project_gallery.changed_frame(ppm, width, 240, theme, before, older=True) is not None

            all_rows = {0, 1, 2}
            self.assertTrue(render(all_rows, all_rows))
            for missing in all_rows:
                self.assertFalse(render(all_rows - {missing}, all_rows, noise=True))
                self.assertFalse(render(all_rows, all_rows - {missing}, noise=True))
            self.assertFalse(render(set(), set(), noise=True))
            before[140:148] = [background * 40 + ink * 40 + background * (width - 80)] * 8
            self.assertFalse(render({1, 2}, all_rows))
            before[140:148] = [background * width] * 8
            for y in [80, 110]:
                for i in range(y + 1, y + 7):
                    before[i] = background * (edge - 24) + ink * 8 + background * (width - edge + 16)
            self.assertTrue(render(all_rows, all_rows, scroll=20))
            self.assertFalse(render(set(), set(), scroll=20))
            for missing in all_rows:
                self.assertFalse(render(all_rows - {missing}, all_rows, scroll=20))
                self.assertFalse(render(all_rows, all_rows - {missing}, scroll=20))
            before[140:148] = [background * 40 + ink * 40 + background * (width - 80)] * 8
            self.assertFalse(render({1, 2}, all_rows, scroll=20))

    def test_a_team_menu_can_cover_the_canvas_below_the_header_at_large_text(self):
        def frame(theme, rows):
            image = b'P6\n100 100\n255\n'
            return project_gallery.changed_frame(image + rows, 100, 100, theme, None, team_menu=True)

        for theme in ('dark', 'light'):
            canvas = bytes(CANVAS[theme]) * 100
            ink = bytes([232 if theme == 'dark' else 28]) * 300
            panel = bytes([72]) * 300
            self.assertIsNone(frame(theme, bytes(30000)))
            self.assertIsNone(frame(theme, canvas * 100))
            self.assertIsNone(frame(theme, panel * 90 + ink * 10))
            self.assertIsNotNone(frame(theme, canvas * 10 + panel * 80 + ink * 10))

    def test_a_blink_or_a_blank_display_does_not_stand_in_for_a_new_state(self):
        def frame(pixels, previous=None):
            return project_gallery.changed_frame(b'P6\n100 100\n255\n' + pixels, 100, 100, 'dark', previous)

        blank = bytes(30000)
        canvas = bytes(CANVAS['dark']) * 10000
        self.assertIsNone(frame(blank))
        folded = frame(canvas)
        self.assertIsNotNone(folded)
        self.assertIsNone(frame(canvas, folded))
        self.assertIsNone(frame(canvas[:-60] + bytes([255]) * 60, folded))
        self.assertIsNotNone(frame(canvas[:-9000] + bytes([255]) * 9000, folded))
        with self.assertRaisesRegex(ValueError, 'complete RGB image'):
            frame(canvas[:-1])


class FocusedDrawer(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.work = Path('run')
        self.session.check.side_effect = lambda name, passed, *_: self.assertTrue(passed, name)
        self.session.person.return_value = ('person', '/home/person')
        self.session.snapshot.return_value = {'active': {'class': 'foot', 'address': 'terminal'}}

    def capture(self, frames, **kwargs):
        def wait(name, probe, timeout):
            for _ in frames[:-1]:
                self.assertFalse(probe(), name)
            return probe()

        self.session.wait.side_effect = wait
        with patch.object(guest, 'png_pixels', side_effect=[(1280, 960, rows) for rows in frames]):
            return drawer.frame(self.session, 'stage', **kwargs)

    def test_waits_for_two_matching_frames_after_a_blank_stale_or_partial_drawer(self):
        dark = bytes(channel + 1 for channel in CANVAS['dark']) * 1280
        text = bytes((250, 250, 250)) * 1280
        old = [dark] * 800 + [text] * 160
        new = [dark] * 600 + [text] * 360
        partial = [dark] * 601 + [text] * 359
        blink = [*new[:-1], text[:-60] + dark[-60:]]
        self.session.snapshot.return_value = {'active': {'address': ''}}
        self.session.agent_view.return_value = {'drawer_up': True, 'drawer_output': 'Virtual-1'}
        result = self.capture([[dark] * 960, old, old, partial, new, blink],
                              previous=[row[853 * 3:] for row in old[24:]])
        self.assertEqual(result, [row[853 * 3:] for row in blink[24:]])

    def test_a_dialog_can_cover_the_canvas_but_its_control_must_be_present_for_both_frames(self):
        panel = [bytes((32, 45, 58)) * 1280] * 850 + [bytes((230, 237, 244)) * 1280] * 110
        view = dict(drawer_up=True, drawer_output='Virtual-1', controls=[dict(id='preview-selection')])
        self.session.snapshot.return_value = {'active': {'address': ''}}
        self.session.agent_view.side_effect = [dict(view, controls=[dict(id='apply-selection')]), view, view, view]
        shown = self.capture([panel, panel, panel], dialog_control='preview-selection')
        self.assertEqual(shown, [row[853 * 3:] for row in panel[24:]])

    def test_a_partly_dismissed_drawer_must_finish_sliding_away(self):
        dark = bytes(CANVAS['dark']) * 1280
        wall = bytes((120, 140, 150)) * 1280
        partial = [wall] * 900 + [dark] * 60
        away = [wall] * 960
        self.session.agent_view.return_value = {'drawer_up': False}
        result = self.capture([partial, partial, away, away], terminal='terminal')
        self.assertEqual(result, [wall[853 * 3:]] * 936)

    def test_a_done_turn_with_stop_still_on_screen_is_not_the_finished_answer(self):
        view = dict(drawer_up=True, controls=[dict(id='copy:md-1-3'), dict(id='stop')],
                    state=dict(thread='one', list_view=False, turns=[dict(state=dict(kind='done'))]))
        self.assertFalse(drawer.completed(view))
        view['controls'].pop()
        self.assertTrue(drawer.completed(view))

    def test_dismissing_the_drawer_must_return_focus_to_the_same_window(self):
        away = [bytes((40, 44, 50)) * 1280] * 960
        self.session.agent_view.return_value = {'drawer_up': False}
        with self.assertRaisesRegex(AssertionError, 'same terminal'):
            self.capture([away, away], terminal='another-window')

    def test_the_short_path_starts_the_stub_without_seeding_the_clipboard(self):
        self.session.snapshot.return_value = {'clients': []}
        self.session.wait.return_value = '1234'
        self.session.work = MagicMock()
        with agent_threads.StubModelSession(self.session, seed_clipboard=False) as stub:
            self.assertEqual(stub.port, '1234')
        self.session.as_app.assert_not_called()

    def drive(self, *, sends=1, reopened='one', leave=True, late=False, project=None):
        session = self.session
        programs = ['crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent', 'crowbar-launcher']
        built = {name: f'digest-{name}' for name in programs}
        session.run.return_value = '\n'.join(f'{built[name]}  /usr/local/bin/{name}' for name in programs)

        def wait(name, probe, **kwargs):
            value = probe()
            self.assertTrue(value, name)
            return value

        session.wait.side_effect = wait
        idle = dict(configured=True, connected=True, lever_version='1', harness_started=False,
                    no_harness=False, model=None, models_chosen=False, turns=[], mark='idle')
        reply = next(rule['reply'] for rule in agent_threads._default_stub_script('/tmp', '/home/person')['rules']
                     if rule['match'] == 'show-markdown')
        turn = {'state': {'kind': 'done'}, 'message': drawer.DRAFT, 'answer': reply}

        def view(control, draft='', **state):
            return dict(drawer_up=True, draft=draft, state={**idle, **state},
                        controls=[dict(id=control, x=910, y=130, w=100, h=40)])

        def answer(thread):
            return view('copy:md-1-3', turns=[turn], list_view=False, thread=thread)

        draft = view('send', drawer.DRAFT)
        away = dict(drawer_up=False)
        empty = view('send', thread=None, list_view=False) if leave else answer('one')
        row = view('thread:one', list_view=True, threads=[dict(thread='one', cwd='/home/person', project=project)])
        session.agent_view.side_effect = [
            view('open-lever-settings'), view('send', models=[{'id': 'stub/stub-1'}]),
            draft, away, draft, answer('one'), empty, row, row, answer(reopened), view('close'), away,
        ]
        stub = agent_threads.StubModelSession(session)
        stub.write_opencode_cfg = Mock()
        stub.refresh_lever_models = Mock()
        request = dict(has_tools=True, model='stub-1', prompt=drawer.DRAFT)
        sent = [dict(has_tools=False)] + [request] * sends
        stub.stub_requests = Mock(side_effect=[[], sent, sent + [request] if late else sent])
        with patch.object(drawer, 'frame') as capture, patch.object(drawer, 'StubModelSession') as factory, \
                patch.object(drawer, 'exercise_projects') as projects, patch.object(drawer, 'exercise_project_starts') as starts, \
                patch.object(drawer, 'exercise_project_requests') as waiting, \
                patch.object(drawer, 'exercise_private_requests') as private, \
                patch.object(desktop_check, 'unlock_desktop') as unlock:
            factory.return_value.__enter__.return_value = stub
            desktop_check.ONLY['drawer'](session, built)
        session.run.assert_called_once_with('sha256sum ' + ' '.join('/usr/local/bin/' + name for name in programs))
        unlock.assert_called_once_with(session)
        projects.assert_called_once_with(stub, capture.return_value)
        starts.assert_called_once_with(stub, "terminal")
        waiting.assert_called_once_with(stub, "terminal")
        private.assert_called_once_with(stub, "terminal")
        factory.assert_called_once_with(session, seed_clipboard=False, rules=drawer.PRIVATE_REQUESTS,
                                        forbidden=drawer.PRIVATE_INPUTS)
        stub.write_opencode_cfg.assert_called_once_with(include_spare=False, allow_spare=True)
        return [c.args[1] for c in capture.call_args_list]

    def test_the_short_path_types_a_draft_and_clicks_the_row_and_close_on_one_display(self):
        self.assertEqual(self.drive(), ['01-first', '02-ready', '03-draft', '04-away', '05-resumed',
                                        '06-answer', '07-list', '08-reopened', '09-closed'])
        self.assertEqual(self.session.key.call_args_list, [
            call('meta_l', 'ret'), call('ret'), call('meta_l', 'l'), call('shift', 'ret'), call('meta_l', 'l'),
            call('meta_l', 'l'), call('ret'), call('ctrl', 'n'), call('ctrl', 'l'),
        ])
        self.assertEqual(self.session.type.call_args_list,
                         [call(AGENT_TERMINAL_SETUP), call('please'), call('show-markdown')])
        self.assertEqual(self.session.click.call_args_list, [call(960, 150), call(960, 150)])
        self.session.click_v1.assert_not_called()

    def test_a_duplicate_send_fails_even_when_one_answer_is_visible(self):
        with self.assertRaisesRegex(AssertionError, 'one message'):
            self.drive(sends=2)

    def test_opening_another_thread_with_the_same_answer_fails(self):
        with self.assertRaisesRegex(AssertionError, 'same thread'):
            self.drive(reopened='two')

    def test_a_late_duplicate_send_fails(self):
        with self.assertRaisesRegex(AssertionError, 'no further message'):
            self.drive(late=True)

    def test_a_thread_left_open_cannot_prove_that_the_row_reopens_it(self):
        with self.assertRaisesRegex(AssertionError, 'empty composer'):
            self.drive(leave=False)

    def test_the_first_message_stays_outside_projects(self):
        with self.assertRaisesRegex(AssertionError, 'at home without a project'):
            self.drive(project='books')

    def test_the_project_fixture_includes_a_real_repository_and_detects_changes_to_files_and_links(self):
        stub = agent_threads.StubModelSession(self.session)
        self.session.python.side_effect = lambda code, user: subprocess.check_output([sys.executable, '-c', code], text=True)
        with tempfile.TemporaryDirectory() as tmp:
            stub.tmp = tmp
            root = Path(tmp) / 'Folders'
            drawer.project_fixture(stub, str(root))
            self.assertTrue((root / 'CrowbarOS/.git/HEAD').is_file())
            self.assertEqual((root / 'Alias').resolve(), root / 'Manuscript')
            self.assertTrue((root / 'Wait.git/config').is_fifo())
            before = drawer.project_files(stub, str(root))
            target = Path(tmp) / 'home/Projects/Reading'
            target.parent.mkdir(parents=True)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'absent')
            target.mkdir(mode=0o700)
            subprocess.run(['git', '-c', 'core.hooksPath=/dev/null', 'clone', '-q', '--no-local', '--template=',
                            str(root / 'CrowbarOS'), str(target)], check=True, env=dict(
                                PATH='/usr/bin:/bin', GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null'))
            self.assertEqual(drawer.clone_files(stub, str(target)), 'cloned')
            self.assertEqual(self.session.python.call_args.args[1], stub.person)
            target.chmod(0o755)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'not private')
            target.chmod(0o700)
            with patch.object(self.session, 'python', side_effect=lambda code, user: subprocess.check_output(
                    [sys.executable, '-c', 'import os\nos.geteuid = lambda: -1\n' + code], text=True)):
                self.assertEqual(drawer.clone_files(stub, str(target)), 'not private')
            (target / 'ran-setup').touch()
            self.assertEqual(drawer.clone_files(stub, str(target)), 'unexpected')
            target.rename(target.parent / '.crowbar-clone-leftover')
            (target.parent / '.crowbar-clone-leftover').chmod(0o755)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'unexpected staging')
            (target.parent / '.crowbar-clone-leftover').chmod(0o700)
            self.assertEqual(drawer.clone_files(stub, str(target)), 'staging')
            with subprocess.Popen(['git-upload-pack', str(root / 'Wait.git')], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as upload:
                try:
                    self.assertEqual(drawer.clone_files(stub, str(target)), 'cloning')
                finally:
                    upload.kill()
            self.assertEqual(drawer.clone_files(stub, str(target)), 'staging')
            self.assertEqual(drawer.project_files(stub, str(root)), before)
            (root / 'CrowbarOS/src/ui/drawer.txt').write_text('changed')
            after = drawer.project_files(stub, str(root))
            self.assertNotEqual(before, after)
            (root / 'Alias').unlink()
            (root / 'Alias').symlink_to(root / 'other/Manuscript')
            self.assertNotEqual(after, drawer.project_files(stub, str(root)))

    def drive_projects(self, *, duplicate=False, changed=False, restarted=True, early=False, harness=False,
                       selected='book', started=False, duplicate_clone=False, cancelled='absent', failed='absent',
                       checkout='cloned', occupied_changed=False, premature=False, missing_action=None):
        session = self.session
        stub = agent_threads.StubModelSession(session)
        stub.stub_requests = Mock(return_value=[])
        root = stub.tmp + '/Folders'
        repo = root + '/CrowbarOS'
        book = root + '/Manuscript'
        art = root + '/Drawings'
        other = root + '/other/Manuscript'
        created = stub.home + '/Projects/drawer-proj'
        repository = dict(id='repo', name='CrowbarOS', primary=repo)
        plain = dict(id='book', name='Manuscript', primary=book)
        extended = dict(plain, folders=[art])
        two = [repository, extended]
        alias = [*two, dict(plain, id='alias', primary=root + '/Alias')] if duplicate else two
        three = [*two, dict(plain, id='second', primary=other)]
        four = [*three, dict(id='new', name='drawer-proj', primary=created)]
        target = stub.home + '/Projects/Reading'
        clone = dict(id='clone', name='Reading', primary=target)
        five = [*four, clone]
        if duplicate_clone:
            five.append(dict(clone, id='extra'))
        stub.lever_surface = Mock(side_effect=[{'harness_started': started}, {'projects': five[::-1] if restarted else four}])
        session.python.side_effect = ['', 'same', 'different' if changed else 'same',
                                      'absent', 'cloning', cancelled, 'absent', failed, 'cloned' if premature else 'absent',
                                      checkout, 'different' if occupied_changed else 'same']
        session.guest.ssh.side_effect = [Mock(returncode=1 if early else 0), Mock(returncode=0)]
        idle = dict(configured=True, connected=True, lever_version='1', harness_started=harness,
                    no_harness=False, model=None, models_chosen=False, turns=[], threads=[], mark='idle')

        def view(control, projects=()):
            return dict(drawer_up=True, state=idle, projects=projects,
                        controls=[dict(id=control, x=910, y=130, w=100, h=40)])

        def go(path, listed):
            return [view('project-use-folder'), view('project-dir:' + path), view('project-dir:' + listed)]

        def details(projects, selected=None):
            project = selected or projects[-1]['id']
            result = dict(view('project-source:add-folder', projects), inspected_project=project)
            for app in ['files', 'terminal']:
                for index in range(2):
                    control = f'project-{app}:{project}:{index}'
                    if control != missing_action:
                        result['controls'].append(dict(id=control))
            return result

        choose = view('project-source:folder')
        use = view('project-use-folder')
        close = view('project-close')
        remote = view('project-clone-remote')
        confirm = view('project-clone-confirm')
        error = view('project-clone-error', four)
        session.agent_view.side_effect = [
            choose, *go(repo + '/src/ui', repo), view('project-dir:' + root), details([repository]),
            choose, *go(book, book + '/Chapters'), use, details([repository, plain]),
            view('project-source:add-folder'), *go(art, art + '/Sketches'), use, details(two),
            close, view('add-project'), choose, *go(root + '/Alias', book + '/Chapters'), details(alias, 'book'),
            choose, *go(other, other + '/Chapters'), details(three),
            view('project-source:new'), view('project-name'), details(four),
            view('project:book'), view('project:second'), view('project-source:clone'),
            remote, confirm, view('project-clone-review'), confirm, view('project-clone-cancel'),
            view('project-clone-status', four),
            remote, error, error, remote, confirm, error, remote, confirm, confirm, details(five),
            close, view('add-project'), view('add-project'),
            view('project:book'), details(five, selected), close, view('open-lever-settings'),
        ]

        def wait(name, probe, **kwargs):
            value = probe()
            self.assertTrue(value, name)
            return value

        session.wait.side_effect = wait
        with patch.object(drawer, 'frame') as capture:
            drawer.exercise_projects(stub, 'first')
        session.run.assert_called_once_with('sv restart /var/service/crowbar-lever')
        self.assertEqual(stub.lever_surface.call_args_list, [call({'op': 'status'}), call({'op': 'projects'})])
        session.click_v1.assert_not_called()
        self.assertIn(call('ctrl', 'ret'), session.key.call_args_list)
        self.assertIn(call('ctrl', 'p'), session.key.call_args_list)
        self.assertEqual(session.type.call_args_list, [call(repo + '/src/ui'), call(book), call(art),
                                                      call(root + '/Alias'), call(other), call('drawer-proj'),
                                                      call(root + '/Wait.git'), call(stub.home + '/Projects'), call('Reading'),
                                                      call(repo), call(root), call('Occupied'), call(root + '/Missing'),
                                                      call(stub.home + '/Projects'), call('Reading'), call(repo)])
        for captured in capture.call_args_list:
            if captured.args[1] in ('01d-folders', '01g-restored'):
                self.assertTrue(0.20 <= captured.kwargs.get('min_canvas', 0.50) < 0.30, captured)
            if captured.args[1] == '01f5-cloned':
                self.assertTrue(0.20 <= captured.kwargs.get('min_canvas', 0.50) < 0.50, captured)
        return [c.args[1] for c in capture.call_args_list]

    def test_the_two_folder_panel_needs_the_additional_terminal_action(self):
        with self.assertRaisesRegex(AssertionError, 'folder actions'):
            self.drive_projects(missing_action='project-terminal:book:1')

    def test_the_project_walkthrough_uses_both_keys_and_pointer_before_the_first_message(self):
        self.assertEqual(self.drive_projects(), ['01a-add', '01b-repository', '01c-folder', '01d-folders',
                                                 '01e-create', '01f-projects', '01f1-cancelled', '01f2-occupied',
                                                 '01f3-failed', '01f4-review', '01f5-cloned', '01g-restored'])

    def test_the_walkthrough_rejects_a_partial_or_premature_checkout(self):
        with self.assertRaisesRegex(AssertionError, 'cancelling the running clone'):
            self.drive_projects(cancelled='staging')
        with self.assertRaisesRegex(AssertionError, 'a failed clone'):
            self.drive_projects(failed='staging')
        with self.assertRaisesRegex(AssertionError, 'before Git creates anything'):
            self.drive_projects(premature=True)

    def test_the_walkthrough_rejects_a_duplicate_clone_or_changed_files(self):
        with self.assertRaisesRegex(AssertionError, 'exactly one project'):
            self.drive_projects(duplicate_clone=True)
        with self.assertRaisesRegex(AssertionError, 'ran no supplied action'):
            self.drive_projects(checkout='unexpected')
        with self.assertRaisesRegex(AssertionError, 'person owns the 0700 checkout'):
            self.drive_projects(checkout='not private')
        with self.assertRaisesRegex(AssertionError, 'including the occupied folder'):
            self.drive_projects(occupied_changed=True)

    def test_the_walkthrough_rejects_an_alias_duplicate(self):
        with self.assertRaisesRegex(AssertionError, 'opening an alias'):
            self.drive_projects(duplicate=True)

    def test_the_walkthrough_checks_which_same_named_project_reopened(self):
        with self.assertRaisesRegex(AssertionError, 'shows its saved folders'):
            self.drive_projects(selected='second')

    def test_the_walkthrough_rejects_a_changed_fixture(self):
        with self.assertRaisesRegex(AssertionError, 'preserves the files'):
            self.drive_projects(changed=True)

    def test_the_walkthrough_rejects_a_missing_project_after_restart(self):
        with self.assertRaisesRegex(AssertionError, 'restores all five projects'):
            self.drive_projects(restarted=False)

    def test_the_walkthrough_rejects_creating_the_folder_before_confirmation(self):
        with self.assertRaisesRegex(AssertionError, 'before confirmation'):
            self.drive_projects(early=True)

    def test_the_walkthrough_rejects_a_harness_started_by_opening_a_folder(self):
        with self.assertRaisesRegex(AssertionError, 'leave the harness idle'):
            self.drive_projects(harness=True)

    def test_the_walkthrough_asks_lever_even_when_the_drawer_still_reports_idle(self):
        with self.assertRaisesRegex(AssertionError, 'Lever has started no harness'):
            self.drive_projects(started=True)

    def test_only_the_original_project_turn_waits_for_release_before_running_pwd(self):
        script = agent_threads._default_stub_script('/tmp/fixture', '/home/person')
        for prompt, held in [('project-hold original', True), ('project-pwd-check child-0', False)]:
            messages = [dict(role='user', content=prompt)]
            body = dict(model='spare-1', tools=[dict(name='shell')], messages=messages)
            call = stub_model.decide_response(script, body)
            self.assertEqual(call['kind'], 'tool_call')
            self.assertEqual(json.loads(call['arguments'])['command'], 'pwd')
            self.assertEqual(call['hold_until'], '/tmp/fixture/project-release' if held else None)
            messages.append(dict(role='tool', content='/work/Book'))
            self.assertEqual(stub_model.decide_response(script, body)['text'], 'PROJECT_PWD=/work/Book')

    def test_each_first_prompt_has_one_message_and_no_extra_turn_can_mask_a_missing_one(self):
        messages = ['project-hold original', 'project-pwd-check child-0', 'project-pwd-check child-1',
                    'project-pwd-check child-2']
        starts = [dict(has_tools=True, prompt='Context ' + m) for m in messages]
        rest = [dict(has_tools=False, prompt=messages[0]),
                dict(has_tools=True, prompt=messages[-1], tool_output='/work/Books')]
        self.assertTrue(drawer.separate_starts(starts + rest, messages))
        self.assertFalse(drawer.separate_starts(starts[:-1] + rest, messages))
        self.assertFalse(drawer.separate_starts(starts + [starts[1]], messages))
        self.assertFalse(drawer.separate_starts(starts[:-1] + [starts[1]], messages))
        leaked = dict(starts[1], prompt=messages[1] + ' ' + messages[0])
        self.assertFalse(drawer.separate_starts([starts[0], leaked, *starts[2:]], messages))

    def test_the_first_turn_checks_the_harness_directory_as_well_as_the_thread_record(self):
        turn = dict(message='probe', answer='PROJECT_PWD=/work/Books', state=dict(kind='done'))
        row = dict(thread='t', cwd='/work/Books', project='book')
        state = dict(thread='t', turns=[turn], threads=[row])
        view = dict(state=state, draft='')

        def ran_here():
            return drawer.project_turn(view, 'probe', '/work/Books', 'book')

        self.assertTrue(ran_here())
        for field, wrong in [('cwd', '/home/person'), ('project', 'other'), ('thread', 'another')]:
            state['threads'] = [{**row, field: wrong}]
            self.assertFalse(ran_here())
        state['threads'] = [row]
        for changed in [dict(answer='PROJECT_PWD=/work/Books/Drafts'), dict(message='another'),
                        dict(state=dict(kind='stopped'))]:
            state['turns'] = [{**turn, **changed}]
            self.assertFalse(ran_here())
        state['turns'] = [turn, turn]
        self.assertFalse(ran_here())

    def test_the_home_config_allows_the_repository_provider_without_defining_it(self):
        stub = agent_threads.StubModelSession(self.session)
        stub.write_opencode_cfg(include_spare=False, allow_spare=True)
        stub.write_opencode_cfg(include_spare=True, folder='/work/Book')
        home, book = [json.loads(command.args[0].split('\n', 1)[1].rsplit('\n', 1)[0])
                      for command in self.session.run.call_args_list if command.args[0].startswith('cat > ')]
        self.assertEqual(set(home['provider']), {'stub'})
        self.assertEqual(set(book['provider']), {'stub', 'spare'})
        self.assertEqual(set(home['enabled_providers']), set(book['provider']))

    def test_the_start_walkthrough_exercises_the_folded_heading_retarget_retry_and_terminal(self):
        s = self.session
        stub = agent_threads.StubModelSession(s)
        root = stub.tmp + '/Folders'
        repo, book, other = root + '/CrowbarOS', root + '/Manuscript', root + '/other/Manuscript'
        checkout = stub.home + '/Projects/Reading'
        projects = [dict(id=key, name=Path(path).name, primary=path)
                    for key, path in [('book', book), ('repo', repo), ('other', other), ('clone', checkout)]]
        stub.lever_surface = Mock(return_value=dict(projects=projects))
        stub.write_opencode_cfg = Mock()
        anchor = 'project-hold original'
        messages = [anchor] + [f'project-pwd-check child-{index}' for index in range(3)]
        original = dict(thread='0', working=True)
        starts = [dict(has_tools=True, prompt=m, model='spare-1', effort='high', decision='tool_call') for m in messages]
        sent = [dict(has_tools=True, prompt=drawer.DRAFT)]
        stub.stub_requests = Mock(side_effect=[sent, sent, starts[:1], starts])
        models = [dict(id='stub/stub-1'), dict(id='spare/spare-1')]

        def view(*controls, draft='', **state):
            return dict(drawer_up=True, draft=draft, projects=projects,
                        state=dict(dict(turns=[], threads=[original], list_view=False, thread=None), **state),
                        controls=[dict(id=c, x=892, y=144, w=56, h=20) for c in controls])

        def pick(key, path):
            row = view('destination:' + key)
            return [row, row, view('draft-destination', draft=anchor, cwd=path,
                                   models=models if key == 'repo' else models[:1])]

        def answer(i):
            turn = dict(message=messages[i], state=dict(kind='done'), answer='PROJECT_PWD=' + repo)
            thread = dict(thread=str(i), cwd=repo, project='repo')
            return view(thread=str(i), turns=[turn], threads=[thread, original] if i else [thread])

        listed = view('project-disclosure:repo', 'new-thread-in:repo', 'new-thread-in:clone', 'stop-all', 'new-thread',
                      list_view=True)
        active = view('project-disclosure:repo', 'project-working:repo', 'new-thread-in:repo', 'stop-all', list_view=True)
        expanded = view('project-disclosure:repo', 'project-details:repo', 'new-thread-in:repo', 'stop-thread:0',
                        'thread-details:0', *(f'thread:{i}' for i in range(4)), list_view=True)
        for control in expanded['controls']:
            control['x'] = {'stop-thread:0': 969, 'thread-details:0': 1030}.get(control['id'], 892)
        home = view('copy:md-1', thread='home', turns=[dict(state=dict(kind='done'))])
        fresh = view('draft-destination', cwd=checkout, models=[], threads=[dict(thread='home')])
        warning = view('draft-destination', 'recover-draft-folder', error='Missing folder', draft=anchor, cwd=other)
        recover = view('confirm-recovery', 'locate-folder', 'change-folder', draft=anchor, cwd=other)
        hidden = dict(warning, projects=[p for p in projects if p['id'] != 'other'])
        returned = view('draft-destination', draft=anchor, cwd=other, models=models[:1], pending_model='spare/spare-1')
        views = [home, listed, listed, fresh,
                 listed, listed, view('draft-destination', cwd=repo, models=models),
                 dict(view(), list=dict(items=['choice:spare/spare-1'])),
                 dict(view(pending_model='spare/spare-1', draft='/effort '), list=dict(items=['choice:high', 'choice:low'])),
                 dict(view(), list=dict(items=['choice:high'])), view(pending_model='spare/spare-1', pending_effort='high'),
                 view('draft-destination', draft=anchor, cwd=repo, models=models), *pick('book', book),
                 view(error='Model spare/spare-1 unavailable'), view('draft-destination', draft=anchor, cwd=book),
                 *pick('other', other), hidden, hidden, hidden, hidden, recover, hidden, hidden, recover, recover,
                 returned, returned, view(error='Model spare/spare-1 unavailable'),
                 view('draft-destination', draft=anchor, cwd=other, models=models[:1]),
                 home, *pick('repo', repo), answer(0), active, view('stop', thread='0')]
        for index in range(1, 4):
            views.append(active)
            if index > 1:
                views.append(active)
            views.append(view('draft-destination', cwd=repo, models=models))
            views.extend([view('draft-destination', draft=messages[index], cwd=repo, models=models),
                          answer(index), answer(index)])
        views.extend([active, active, expanded, expanded, expanded, expanded, view('stop', thread='0'),
                      answer(0), expanded, expanded, listed, listed,
                      view('draft-destination', models=models[:1]), view('close'), dict(drawer_up=False)])
        for path, project in [(stub.home, None), (repo + '/src/ui', 'repo')]:
            views.extend([home, view(threads=[dict(thread='new', cwd=path, project=project)])])
        s.agent_view.side_effect = views
        s.guest.ssh.side_effect = [Mock(stdout='Stub (stub-1): terminal-home'),
                                   Mock(stdout='Stub (spare-1): terminal-subfolder')]

        def wait(name, probe, **kwargs):
            result = probe()
            self.assertTrue(result, name)
            return result

        def paint(_session, stage, *, previous=None, **_options):
            visible = 'unavailable Model' if stage in ('13b-returned', '13c-rechecked') else stage
            self.assertNotEqual(previous, visible, stage)
            return visible

        s.wait.side_effect = wait
        with patch.object(drawer, 'frame', side_effect=paint) as capture:
            drawer.exercise_project_starts(stub, 'terminal')
        self.assertEqual([c.args[1] for c in capture.call_args_list],
                         ['10-folded', '10a-checkout', '11-project', '12-model', '13-unavailable',
                          '13a-recover', '13b-returned', '13c-rechecked', '14-working',
                          '15-concurrent', '15a-expanded', '16-complete', '17-no-project', '18-closed'])
        moved = s.mock_calls.index(call.run(f'mv {other} {other}.away'))
        restored = s.mock_calls.index(call.run(f'mv {other}.away {other}'))
        self.assertLess(s.mock_calls.index(call.type('other/manuscript')), moved)
        self.assertEqual(sum(c[0] == 'click' for c in s.mock_calls[moved:restored]), 2)
        self.assertEqual(s.key.call_args_list.count(call('down')), 7)
        self.assertEqual(s.key.call_args_list.count(call('ctrl', 'shift', 'p')), 3)
        self.assertEqual(s.as_app.call_count, 2)
        self.assertIn('cd ' + repo + '/src/ui && crowbar-agent', s.as_app.call_args.args[0])
        s.click_v1.assert_not_called()
        stub.write_opencode_cfg.assert_called_once_with(include_spare=True, folder=repo)

    def drive_requests(self, *, raised=False, selected='second', replies=1, stale=False, retained=True,
                       leaked=False, remaining='first'):
        session = self.session
        stub = agent_threads.StubModelSession(session)
        root = stub.tmp + '/Folders'
        repo, book = root + '/CrowbarOS', root + '/Manuscript'
        catalog = [dict(id=key, name=key, primary=path) for key, path in [('repo', repo), ('book', book)]]
        stub.lever_surface = Mock(side_effect=[
            dict(projects=catalog), dict(reply='sent', thread='first'), dict(reply='sent', thread='second'),
            dict(reply='sent', thread='gone'), dict(reply='ok'),
        ])
        stub.stub_requests = Mock(return_value=[dict(tool_output='PROJECT_REQUEST_OK')] * replies)

        def decision(thread):
            project = 'repo' if thread == 'first' else 'book'
            return (f'{project}\n  Waiting for an answer · Run a command\n'
                    f'    Thread {thread} · Turn 1 · request same\n    crowbar-agent --resume {thread}\n')

        stub.crowbar_agent = Mock(side_effect=[
            decision('first') + decision('second') + ('PROJECT_REQUEST_OK' if leaked else ''),
            decision(remaining), 'No decisions waiting.',
        ])

        def link(thread):
            return dict(thread=thread, turn=1, request='same')

        note = 'Keep these notes'
        text = note + ' here'

        def view(*controls, up=True, waiting=('first',), draft='', listed=False, thread=None, turns=()):
            threads = [dict(thread=t, project='repo' if t == 'first' else 'book', cwd=repo if t == 'first' else book,
                            waiting=True, pending=[dict(link=link(t))]) for t in waiting]
            return dict(drawer_up=up, draft=draft, state=dict(mark='waiting', threads=threads, turns=turns,
                                                             thread=thread, list_view=listed),
                        controls=[dict(id=c, x=900, y=i * 30, w=96, h=24) for i, c in enumerate(controls)])

        def choice(second, *, withdrawn=False):
            pending = ('first',) if withdrawn else ('first', second)
            return view('close-waiting', drawer.waiting_control(link('first')), drawer.waiting_control(link(second)),
                        waiting=pending)

        def command(owner):
            request = dict(request='same', state='waiting', detail='echo PROJECT_REQUEST_OK')
            return view('answer:same:once', 'request-back', thread=owner, turns=[dict(requests=[request])])

        def wait(name, probe, **kwargs):
            value = probe()
            self.assertTrue(value, name)
            return value

        session.wait.side_effect = wait
        both = ('first', 'second')
        hidden = view(up=raised, waiting=both)
        draft = view('send', draft=text)
        listed = view('waiting', 'stop-all', 'project-waiting:repo', 'project-waiting:book', listed=True, waiting=both)
        answer = dict(state=dict(kind='done'), answer='Chapter checked: PROJECT_REQUEST_OK',
                      message='project-request second')
        answered = view('request-back', thread='second', turns=[answer])
        withdrawn = choice('gone', withdrawn=True)
        stopped = view('close', waiting=(), listed=True)
        stopped['state']['threads'].append(dict(thread='first', state='stopped'))
        session.agent_view.side_effect = [
            view(up=False), hidden, hidden, view('send'), view('send'), view('send', draft=note),
            listed, listed, choice('second'), choice('second'), command(selected), command(selected), answered, answered,
            view('send', draft=note if retained else ''), draft, command('first'), draft,
            view('send', draft=text, waiting=('first', 'gone')), choice('gone'), withdrawn,
            command('first') if stale else withdrawn, draft, view('send', draft=text + ' too'),
            view('project-disclosure:repo', listed=True), view('stop-thread:first', listed=True),
            stopped, stopped, view(up=False, waiting=()),
        ]
        with patch.object(drawer, 'frame') as capture, (
                patch.object(drawer, 'preview_activity')) as preview, patch.object(drawer, 'finish_under_pointer') as finish:
            drawer.exercise_project_requests(stub, 'terminal')
        preview.assert_called_once_with(session, 'terminal')
        finish.assert_called_once()
        self.assertEqual(stub.crowbar_agent.call_args_list, [call('decisions')] * 3)
        self.assertEqual(stub.lever_surface.call_args_list[-1], call({'op': 'stop', 'thread': 'gone', 'turn': 1}))
        self.assertEqual([c.args[1] for c in capture.call_args_list], [
            '19-waiting-away', '20-folded-requests', '21-choose-request', '22-selected-request', '23-one-request',
            '24-before-withdrawal', '25-withdrawn', '26-returned', '27-stopped', '28-closed',
        ])
        self.assertEqual(session.key.call_args_list.count(call('ctrl', 'shift', 'l')), 2)
        session.key.assert_any_call('end')
        session.key.assert_any_call('alt', 'left')
        session.click.assert_any_call(948, 72)
        session.click_v1.assert_not_called()

    def test_the_script_opens_the_right_project_then_withdraws_a_highlighted_request(self):
        self.drive_requests()

    def test_the_waiting_walkthrough_rejects_focus_theft_wrong_answers_and_lost_drafts(self):
        for change in [dict(raised=True), dict(selected='first'), dict(replies=2), dict(stale=True), dict(retained=False),
                       dict(leaked=True), dict(remaining='second')]:
            with self.subTest(change=change), self.assertRaises(AssertionError):
                self.drive_requests(**change)

    def test_a_summary_must_appear_leave_and_keep_the_drawer_down(self):
        def drive(regions, up=False):
            session = Mock()
            session.region.side_effect = regions
            session.agent_view.return_value = {'drawer_up': up}
            session.snapshot.return_value = {'active': {'address': 'terminal'}}
            session.wait.side_effect = lambda name, probe: self.assertTrue(probe(), name)
            session.check.side_effect = lambda name, passed, *_: self.assertTrue(passed, name)
            with patch.object(drawer.launcher_entries, '_open_launcher'):
                drawer.preview_activity(session, 'terminal')
            session.type.assert_called_once_with('>agent activity')

        drive([b'bare', b'rest', b'summary', b'rest', b'bare'])
        for regions, up in [([b'bare', b'rest', b'bare', b'rest', b'bare'], False),
                            ([b'bare', b'rest', b'summary', b'wide', b'bare'], False),
                            ([b'bare', b'rest', b'summary', b'rest', b'summary'], False),
                            ([b'bare', b'rest', b'summary', b'rest', b'bare'], True)]:
            with self.subTest(regions=regions, up=up), self.assertRaises(AssertionError):
                drive(regions, up)

    def test_a_summary_must_leave_when_its_work_ends_under_the_pointer(self):
        def drive(regions):
            stub = Mock()
            stub.session.region.side_effect = regions
            stub.session.agent_view.return_value = {'drawer_up': False, 'state': {'mark': 'done'}}
            stub.session.wait.side_effect = lambda name, probe: self.assertTrue(probe(), name)
            drawer.finish_under_pointer(stub, lambda: {'thread': 'last'})
            stub.lever_surface.assert_called_once_with({'op': 'stop', 'thread': 'last', 'turn': 1})

        drive([b'clear', b'summary', b'clear'])
        for regions in ([b'clear', b'clear', b'clear'], [b'clear', b'summary', b'summary']):
            with self.subTest(regions=regions), self.assertRaises(AssertionError):
                drive(regions)

    def test_the_script_finishes_the_requesting_turn_then_answers_the_private_follow_up(self):
        script = {'rules': drawer.PRIVATE_REQUESTS}
        messages = [{'role': 'user', 'content': 'Check the sample deadline'}]
        body = {'messages': messages, 'tools': [{'function': {'name': 'crowbar_request_secret'}}]}
        call = stub_model.decide_response(script, body)
        self.assertEqual(call['name'], 'crowbar_request_secret')
        messages.append({'role': 'tool', 'tool_call_id': call['id'], 'content': '{"status":"pending"}'})
        self.assertEqual(stub_model.decide_response(script, body)['text'], 'The code request is still open.')
        messages.append({'role': 'user', 'content': 'Private input provided for turn 1.'})
        self.assertEqual(stub_model.decide_response(script, body)['text'], 'The reading list is ready.')

    def test_the_two_scripted_chapters_use_the_same_model_call_id(self):
        script = agent_threads._default_stub_script('/tmp', '/home/person')
        for chapter in ['first', 'second', 'withdrawn']:
            call = stub_model.decide_response(script, {
                'messages': [{'role': 'user', 'content': 'project-request ' + chapter}],
                'tools': [{'function': {'name': 'shell'}}],
            })
            self.assertEqual(call['id'], 'call_project_request')
            self.assertEqual(json.loads(call['arguments'])['command'], 'echo PROJECT_REQUEST_OK')
