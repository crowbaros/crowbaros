import unittest
from unittest.mock import Mock, call, patch

import desktop_check
from desktop_session import CANVAS
from scenarios import agent_threads, drawer


class FocusedDrawer(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.check.side_effect = lambda name, passed: self.assertTrue(passed, name)
        self.session.person.return_value = ('person', '/home/person')
        self.session.snapshot.return_value = {'active': {'class': 'foot', 'address': 'terminal'}}

    def test_waits_through_a_blank_drawer_stale_content_and_cursor_blink(self):
        dark = bytes(CANVAS['dark'])
        text = bytes((250, 250, 250))
        old = dark * 3500 + text * 500
        new = dark * 2500 + text * 1500
        self.session.region.side_effect = [dark * 4000, old, text * 10 + old[30:], new]
        self.session.snapshot.return_value = {'active': {'address': ''}}
        self.session.agent_view.return_value = {'drawer_up': True, 'drawer_output': 'Virtual-1'}

        def wait(name, probe, timeout):
            for _ in range(3):
                self.assertFalse(probe(), name)
            return probe()

        self.session.wait.side_effect = wait
        self.assertEqual(drawer.frame(self.session, '03-draft', previous=old), new)

    def test_dismissing_the_drawer_must_return_focus_to_the_same_window(self):
        self.session.wait.side_effect = lambda name, probe, timeout: probe()
        self.session.region.return_value = bytes((40, 44, 50)) * 100
        self.session.agent_view.return_value = {'drawer_up': False}
        with self.assertRaisesRegex(AssertionError, 'same terminal'):
            drawer.frame(self.session, '04-away', terminal='another-window')

    def drive(self, *, sends=1, reopened='one'):
        session = self.session
        session.run.return_value = ''
        session.wait.side_effect = lambda name, probe, **kwargs: probe()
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
        row = view('thread:one', list_view=True)
        session.agent_view.side_effect = [
            view('open-lever-settings'), view('send', models=[{'id': 'stub/stub-1'}]),
            draft, away, draft, answer('one'), row, row, answer(reopened), view('close'), away,
        ]
        stub = agent_threads.StubModelSession(session)
        stub.write_opencode_cfg = Mock()
        stub.refresh_lever_models = Mock()
        request = dict(has_tools=True, model='stub-1', prompt=drawer.DRAFT)
        stub.stub_requests = Mock(side_effect=[[], [dict(has_tools=False)] + [request] * sends])
        with patch.object(drawer, 'frame') as capture, patch.object(drawer, 'StubModelSession') as factory, \
                patch.object(desktop_check, 'unlock_desktop') as unlock, patch.object(desktop_check, 'check_programs'):
            factory.return_value.__enter__.return_value = stub
            desktop_check.ONLY['drawer'](session, {})
        unlock.assert_called_once_with(session)
        factory.assert_called_once_with(session, seed_clipboard=False)
        stub.write_opencode_cfg.assert_called_once_with(include_spare=False)
        return [c.args[1] for c in capture.call_args_list]

    def test_the_short_path_types_a_draft_and_clicks_the_row_and_close_on_one_display(self):
        self.assertEqual(self.drive(), ['01-first', '02-ready', '03-draft', '04-away', '05-resumed',
                                        '06-answer', '07-list', '08-reopened', '09-closed'])
        self.assertEqual(self.session.key.call_args_list, [
            call('meta_l', 'ret'), call('meta_l', 'spc'), call('shift', 'ret'), call('meta_l', 'spc'),
            call('meta_l', 'spc'), call('ret'), call('ctrl', 'l'),
        ])
        self.assertEqual(self.session.type.call_args_list, [call('please'), call('show-markdown')])
        self.assertEqual(self.session.click.call_args_list, [call(960, 150), call(960, 150)])
        self.session.click_v1.assert_not_called()

    def test_a_duplicate_send_fails_even_when_one_answer_is_visible(self):
        with self.assertRaisesRegex(AssertionError, 'one message'):
            self.drive(sends=2)

    def test_opening_another_thread_with_the_same_answer_fails(self):
        with self.assertRaisesRegex(AssertionError, 'same thread'):
            self.drive(reopened='two')
