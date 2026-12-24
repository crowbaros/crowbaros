import base64
from itertools import product
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop_check
import guest
from scenarios import apps, visual_turn as turn, visual_work as work


OWN = dict(id='0x2', app_id=turn.APP, workspace=0, thread='drawing', yours=True)


def rows(ppm):
    pixels = ppm.split(b'\n', 3)[3]
    stride = turn.WIDTH * 3
    return [pixels[i:i + stride] for i in range(0, len(pixels), stride)]


def frame(sky, hills):
    return turn.WIDTH, turn.HEIGHT, rows(turn.landscape(sky, hills))


class VisualWork(unittest.TestCase):
    def test_the_walkthrough_checks_the_same_build_as_the_drawer(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['visual-work']('desktop', 'built')
            run.assert_called_once_with('desktop', 'built', work)

    def test_each_stage_accepts_only_its_own_sky_and_hills(self):
        before = frame(turn.BLUE, turn.GREEN)
        for sky, hills in product((turn.BLUE, turn.GOLD), (turn.GREEN, turn.BROWN)):
            image = frame(sky, hills)
            for stage, expected, verdict in [('before', (turn.BLUE, turn.GREEN), 'edit'),
                                              ('defect', (turn.GOLD, turn.BROWN), 'restore'),
                                              ('corrected', (turn.GOLD, turn.GREEN), 'verified')]:
                with self.subTest(sky=sky, hills=hills, stage=stage):
                    result = work.compare(stage, image, None if stage == 'before' else before)
                    self.assertEqual(result, verdict if (sky, hills) == expected else 'retry')

    def test_no_missing_row_or_single_pixel_change_can_pass_as_corrected(self):
        before = frame(turn.BLUE, turn.GREEN)
        width, height, corrected = frame(turn.GOLD, turn.GREEN)
        for x, y in product(range(width), range(height)):
            altered = corrected.copy()
            row = bytearray(altered[y])
            row[x * 3] ^= 1
            altered[y] = bytes(row)
            self.assertEqual(work.compare('corrected', (width, height, altered), before), 'retry')
        for image in [(width, height, []), (width, height, corrected[:-1]), (width + 1, height, corrected)]:
            self.assertEqual(work.compare('before', image, None), 'retry')
            self.assertEqual(work.compare('corrected', image, before), 'retry')

    def test_a_single_owned_landscape_on_the_thread_workspace_is_required(self):
        for field, wrong in [('thread', 'other'), ('workspace', 1), ('app_id', 'other'), ('yours', False)]:
            other = {**OWN, 'id': '0x1', field: wrong}
            self.assertIsNone(turn.own_window([other], 'drawing'))
            self.assertEqual(turn.own_window([other, OWN], 'drawing'), '0x2')
        self.assertIsNone(turn.own_window([OWN, dict(OWN, id='0x3')], 'drawing'))

    def test_only_the_same_window_and_undisturbed_personal_workspace_count(self):
        picture = {'class': turn.APP, 'address': '0x2', 'workspace': {'id': 0}, 'thread': 'drawing'}
        snap = dict(workspace=1, active={'address': '0x1'}, locked=False, clients=[picture])
        self.assertTrue(work.undisturbed(snap, '0x1', 'drawing', '0x2'))
        for change in [dict(workspace=2), dict(visiting='drawing'), dict(locked=True), dict(active={'address': '0x2'}),
                       dict(clients=[]), dict(clients=[picture, picture]), dict(clients=[dict(picture, thread='other')]),
                       dict(clients=[dict(picture, address='0x3')]), dict(clients=[dict(picture, workspace={'id': 1})])]:
            self.assertFalse(work.undisturbed({**snap, **change}, '0x1', 'drawing', '0x2'))

    def test_a_child_is_kept_out_only_when_it_asked_for_that_window_and_its_key_was_refused(self):
        card = {'kind': 'use_window', 'target': '0x2'}
        refused = {'error': 'Not shared'}

        def kept_out(replies, **change):
            return work.kept_out({**card, **change}, {'answer': json.dumps({'replies': replies})}, '0x2')

        self.assertTrue(kept_out([refused]))
        for replies in [], [{'text': 'Pressed Return'}], [refused, refused]:
            self.assertFalse(kept_out(replies))
        for change in {'target': '0x3'}, {'kind': 'window'}:
            self.assertFalse(kept_out([refused], **change))

    def test_pointer_baseline_waits_for_late_motion(self):
        reads = iter([[], ['MouseMove'], ['MouseMove', 'MouseMove'], ['MouseMove', 'MouseMove']])
        probe = work.settled(lambda: next(reads), [])
        self.assertEqual([probe() for _ in range(4)], [None, None, None, ['MouseMove', 'MouseMove']])
        self.assertIsNone(work.settled(lambda: ['MouseMove'], ['MouseMove'])())


class ScriptedEdit(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.picture = self.root / 'landscape.ppm'
        self.popen = self.enterContext(patch.object(turn.subprocess, 'Popen'))
        self.enterContext(patch.dict(turn.os.environ, WAYLAND_DISPLAY='thread-display'))
        self.calls = []
        self.windows = [dict(OWN, id='0x1', yours=False, workspace=1, thread=None), OWN]
        self.tools = ['desktop_context', 'key', 'capture_window', 'viewer_compare', 'capture_display']

    def rpc(self, method, params):
        if method == 'initialize':
            return {'instructions': 'When you create or change a UI, image, document or video'}
        if method == 'tools/list':
            return {'tools': [{'name': name} for name in self.tools]}
        self.assertEqual(method, 'tools/call')
        self.assertEqual(params['_meta'], {'threadId': 'native', 'sessionId': 'native'})
        name, args = params['name'], params['arguments']
        self.calls.append([name, args])
        if name == 'desktop_context':
            body = [{'type': 'text', 'text': json.dumps({'windows': self.windows})}]
        elif name == 'key':
            turn.paint(self.picture, args['key'])
            body = []
        elif name == 'capture_window':
            data = b''.join(b'\0' + row for row in rows(self.picture.read_bytes()))
            png = apps.rgb_png(turn.WIDTH, turn.HEIGHT, data)
            body = [{'type': 'image', 'mimeType': 'image/png', 'data': base64.b64encode(png).decode()}]
        else:
            self.fail(name)
        return {'isError': False, 'content': body}

    def respond(self, text):
        return turn.respond(self.root, 'drawing', 'native', text, self.rpc)

    def test_only_fresh_verified_pixels_complete_an_ordinary_edit(self):
        stages = iter(['before', 'defect', 'corrected'])
        stub = Mock(tmp=str(self.root))
        stub.session.work = self.root
        stub.session.wait.side_effect = lambda _, probe: probe()
        before = None

        def advance(probe):
            nonlocal before
            if ready := probe():
                return ready
            stage = next(stages)
            png = (self.root / f'{stage}-0.png').read_bytes()
            stub.session.guest.ssh.return_value.stdout = base64.b64encode(png).decode()
            image, name, verdict = work.inspect(stub, stage, 'test', before)
            if stage == 'before':
                before = image
            (self.root / f'{name}.txt').write_text(verdict)
            return probe()

        with patch.object(turn, 'wait_for', advance):
            self.assertIn('restored the green', self.respond(turn.EDIT))
        self.assertEqual(self.picture.read_bytes(), turn.landscape(turn.GOLD, turn.GREEN))
        self.assertEqual(guest.png_pixels(self.root / 'corrected-0.png'), frame(turn.GOLD, turn.GREEN))
        self.assertTrue(work.calls_match(self.calls, '0x2'))
        self.assertFalse(work.calls_match(self.calls, '0x1'))
        self.assertFalse(work.calls_match(self.calls[:-1], '0x2'))
        self.calls[-1][1]['fresh'] = False
        self.assertFalse(work.calls_match(self.calls, '0x2'))
        self.popen.return_value.__enter__.return_value.terminate.assert_called_once()

    def test_stale_frames_exhaust_the_budget_without_sending_a_key(self):
        for attempt in range(turn.ATTEMPTS):
            (self.root / f'before-{attempt}.txt').write_text('retry')
        with self.assertRaisesRegex(AssertionError, 'No usable before'):
            self.respond(turn.EDIT)
        actions = [name for name, _ in self.calls if name != 'desktop_context']
        self.assertEqual(actions, ['capture_window'] * turn.ATTEMPTS)

    def test_losing_ownership_before_input_stops_the_edit(self):
        def moved(root, stage, capture):
            capture()
            self.windows = [dict(OWN, workspace=1)]
            return 'edit'

        with patch.object(turn, 'inspect', moved), self.assertRaisesRegex(AssertionError, 'left this thread'):
            self.respond(turn.EDIT)
        self.assertEqual([name for name, _ in self.calls if name != 'desktop_context'], ['capture_window'])

    def test_a_refused_capture_ends_the_script_without_another_attempt(self):
        def refuse(method, params):
            reply = self.rpc(method, params)
            if params.get('name') == 'capture_window':
                return {'isError': True, 'content': []}
            return reply

        with self.assertRaisesRegex(AssertionError, 'capture_window failed'):
            turn.respond(self.root, 'drawing', 'native', turn.EDIT, refuse)
        self.assertEqual([name for name, _ in self.calls if name != 'desktop_context'], ['capture_window'])
        self.popen.return_value.__enter__.return_value.terminate.assert_called_once()

    def test_the_personal_display_cannot_substitute_for_the_thread_display(self):
        for display in ['', 'wayland-0', '/run/example/wayland-0', 'wayland-1']:
            with patch.dict(turn.os.environ, WAYLAND_DISPLAY=display), self.assertRaisesRegex(AssertionError, 'display'):
                self.respond(turn.EDIT)
        self.assertEqual(self.calls, [])
        self.popen.assert_not_called()

    def test_opt_out_nonvisual_work_and_unavailable_images_never_use_the_desktop(self):
        self.assertIn('skipped the visual check', self.respond(turn.SKIP))
        self.assertEqual(self.picture.read_bytes(), turn.landscape(turn.BLUE, turn.GREEN))
        self.assertEqual(self.respond(turn.COUNT), '576 pixels.')
        (self.root / 'text-only').touch()
        self.assertIn('32 by 18. The colors remain visually unverified', self.respond(turn.EDIT))
        (self.root / 'text-only').unlink()
        for missing in sorted(turn.DESKTOP_TOOLS):
            self.tools.remove(missing)
            self.assertIn('32 by 18. The colors remain visually unverified', self.respond(turn.EDIT))
            self.tools.append(missing)
        self.assertEqual(self.picture.read_bytes(), turn.landscape(turn.GOLD, turn.GREEN))
        self.assertEqual(self.calls, [])
        self.popen.assert_not_called()
