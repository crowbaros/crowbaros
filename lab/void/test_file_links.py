import unittest
from unittest.mock import Mock, call, patch

import desktop_check
from scenarios import file_links as links
from scenarios.agent_threads import StubModelSession


class FileLinks(unittest.TestCase):
    def setUp(self):
        self.session = Mock()
        self.session.wait.side_effect = self.wait
        self.session.check.side_effect = lambda name, passed: self.assertTrue(passed, name)
        self.stub = Mock(session=self.session)
        self.stub.control = StubModelSession.control

    def wait(self, name, probe, **_):
        value = probe()
        self.assertTrue(value, name)
        return value

    def test_the_focused_route_verifies_the_drawer_launcher_and_document_apps(self):
        programs = ['crowbaros-shell', 'crowbar-compositor', 'crowbar-lever', 'crowbar-agent',
                    'crowbar-launcher', 'crowbaros-files', 'crowbaros-editor']
        built = {program: 'digest-' + program for program in programs}
        self.session.run.return_value = '\n'.join(f'{built[p]}  /usr/local/bin/{p}' for p in programs)
        run = desktop_check.ONLY['file-links']
        with patch.object(desktop_check, 'unlock_desktop'), patch.object(links, 'run') as exercise:
            run(self.session, built)
            exercise.assert_called_once_with(self.session)
            self.session.run.return_value = self.session.run.return_value.replace('digest-crowbaros-files', 'old')
            with self.assertRaisesRegex(AssertionError, 'match the build'):
                run(self.session, built)

    def drive(self, ran=False, extracted=False, copied='lost page.txt'):
        self.stub.lever_surface.return_value = dict(reply='sent', thread='t-source')
        self.stub.stub_requests.return_value = [dict(has_tools=True)]
        self.session.clipboard_history.return_value = [links.WORK + '/' + copied]
        self.session.python.side_effect = [str(ran), str(extracted)]
        controls = [dict(id=f'link:md-7:{i}:0', y=i * 50) for i in reversed(range(6))]
        controls += [dict(id='thread-menu:' + item) for item in ['open-link', 'show-in-files', 'copy-link']]
        controls.append(dict(id='copy-unopened-link'))
        self.session.agent_view.return_value = dict(
            draft=links.DRAFT, controls=controls, drawer_up=True,
            state=dict(thread='t-source', threads=[dict(thread='t-source', state='done')],
                       turns=[dict(answer=links.ANSWER)]))
        with patch.object(links, 'frame'), patch.object(links, 'check_window') as check:
            links.exercise(self.stub)
        self.assertEqual([c.args[0] for c in self.stub.click_control.call_args_list],
                         ['thread:t-source', 'link:md-7:4:0', 'link:md-7:0:0', 'link:md-7:1:0',
                          'link:md-7:2:0', 'link:md-7:3:0', 'copy-unopened-link'])
        self.assertEqual([c.args[2] for c in check.call_args_list], ['Files', 'Editor', 'Files', 'Files', 'Files'])
        self.session.key.assert_has_calls([call('shift', 'tab')] * 3 + [call('shift', 'f10'), call('down'), call('ret')])

    def test_only_the_original_answer_actions_and_clean_path_pass(self):
        self.drive()
        with self.assertRaisesRegex(AssertionError, 'did not run'):
            self.drive(ran=True)
        with self.assertRaisesRegex(AssertionError, 'archive intact'):
            self.drive(extracted=True)
        with self.assertRaisesRegex(AssertionError, 'resolved path'):
            self.drive(copied='lost%20page.txt:9')

    def test_files_must_select_the_requested_item_on_the_persons_desktop(self):
        title = 'Files — ' + links.WORK
        for thread, selection, error in [(None, 'review.sh', None), ('t-source', 'review.sh', 'for the person'),
                                         (None, 'other', 'Files selected')]:
            with self.subTest(thread=thread, selection=selection):
                app = dict(address='file-window', title=title, thread=thread, **{'class': 'com.crowbaros.Files'})
                self.session.snapshot.side_effect = [dict(clients=[app]), dict(active=app), dict(clients=[])]
                self.session.clipboard_history.return_value = [links.WORK + '/' + selection]
                self.session.agent_view.return_value = dict(drawer_up=True, draft=links.DRAFT)
                with patch.object(links, 'close_drawer'):
                    if error:
                        with self.assertRaisesRegex(AssertionError, error):
                            links.check_window(self.stub, '06-program', 'Files', title, 'review.sh')
                    else:
                        links.check_window(self.stub, '06-program', 'Files', title, 'review.sh')
