from pathlib import Path
import unittest
from unittest.mock import MagicMock, Mock, call, patch

import desktop_check
from desktop_session import AGENT_TERMINAL_SETUP, CANVAS
import guest
from scenarios import agent_threads, drawer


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

    def drive(self, *, sends=1, reopened='one', leave=True, late=False):
        session = self.session
        programs = ['crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-launcher']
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
        row = view('thread:one', list_view=True)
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
                patch.object(desktop_check, 'unlock_desktop') as unlock:
            factory.return_value.__enter__.return_value = stub
            desktop_check.ONLY['drawer'](session, built)
        session.run.assert_called_once_with('sha256sum ' + ' '.join('/usr/local/bin/' + name for name in programs))
        unlock.assert_called_once_with(session)
        factory.assert_called_once_with(session, seed_clipboard=False)
        stub.write_opencode_cfg.assert_called_once_with(include_spare=False)
        return [c.args[1] for c in capture.call_args_list]

    def test_the_short_path_types_a_draft_and_clicks_the_row_and_close_on_one_display(self):
        self.assertEqual(self.drive(), ['01-first', '02-ready', '03-draft', '04-away', '05-resumed',
                                        '06-answer', '07-list', '08-reopened', '09-closed'])
        self.assertEqual(self.session.key.call_args_list, [
            call('meta_l', 'ret'), call('ret'), call('meta_l', 'spc'), call('shift', 'ret'), call('meta_l', 'spc'),
            call('meta_l', 'spc'), call('ret'), call('ctrl', 'n'), call('ctrl', 'l'),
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
