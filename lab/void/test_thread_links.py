import unittest
from unittest.mock import Mock, call, patch

import desktop_check
from scenarios import thread_links


class ThreadLinks(unittest.TestCase):
    def drive(self, *, stale=False, sends=2, second_target='t-a', rewritten=False):
        session = Mock()
        session.check.side_effect = lambda name, passed: self.assertTrue(passed, name)

        def wait(name, probe, **_):
            value = probe()
            self.assertTrue(value, name)
            return value

        session.wait.side_effect = wait
        stub = Mock(session=session)
        answer = 'See [Old name](crowbar-thread://t-a) and [Missing](crowbar-thread://t-missing)'
        saved = 'See Tables (t-a)' if rewritten else answer
        stub.lever_surface.side_effect = [
            dict(reply='sent', thread='t-a'), dict(reply='sent', thread='t-b'),
            dict(reply='ok'), dict(reply='deleted'),
            dict(reply='transcript', thread='t-b', markdown=f'**You**\n\n{answer}\n\n**Agent**\n\n{saved}\n'),
        ]
        stub.stub_requests.return_value = [dict(has_tools=True)] * sends
        target = dict(thread='t-a', title='Pear count for chapter two', state='done')
        source = dict(thread='t-b', state='done')

        def view(thread='t-b', draft='keep these notes', deleted=False):
            active = thread == 't-b' and (not deleted or stale)
            return dict(draft=draft, controls=[dict(id='thread-link:t-a')] if active else [],
                        state=dict(thread=thread, threads=[source] if deleted else [source, target],
                                   turns=[dict(message='Count the pears', answer=answer)]))

        session.agent_view.side_effect = [
            view(), view(), view(draft=''), view(draft=''), view(), view('t-a'),
            view(), view(second_target), view(), view(deleted=True),
        ]
        with patch.object(thread_links, 'frame') as capture:
            thread_links.exercise(stub)
        self.assertEqual([c.args[1] for c in capture.call_args_list],
                         ['links-01-answer', 'links-02-focused', 'links-03-open', 'links-04-unavailable'])
        self.assertEqual(session.key.call_args_list, [
            call('ctrl', 'l'), call('shift', 'tab'), call('shift', 'tab'), call('shift', 'tab'),
            call('ret'), call('ctrl', 'l'), call('ctrl', 'l'),
        ])
        stub.click_control.assert_any_call('thread-link:t-a', click=session.click)
        stub.lever_surface.assert_called_with({'op': 'transcript', 'thread': 't-b'})

    def test_the_focused_route_uses_the_real_link_and_checks_both_jumps(self):
        self.assertIs(desktop_check.ONLY['thread-links'], desktop_check.run_thread_links)
        self.drive()
        with self.assertRaisesRegex(AssertionError, 'clicking opens the same thread'):
            self.drive(second_target='t-c')

    def test_a_stale_control_or_a_third_message_fails_the_check(self):
        with self.assertRaisesRegex(AssertionError, 'deleted thread loses its link'):
            self.drive(stale=True)
        with self.assertRaisesRegex(AssertionError, 'another message'):
            self.drive(sends=3)
        with self.assertRaisesRegex(AssertionError, 'transcript keeps the original Markdown'):
            self.drive(rewritten=True)
