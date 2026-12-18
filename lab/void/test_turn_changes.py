import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, call, patch

import desktop_check
from desktop_session import qmp_keys_for_text
from scenarios import turn_changes as changes
from scenarios.agent_threads import StubModelSession
import stub_model


class TurnChanges(unittest.TestCase):
    def drive(self, *, incomplete=False, outside=False, stale=False, extra_send=False):
        session = Mock()
        session.person.return_value = ('person', '/home/person')
        session.check.side_effect = lambda name, passed: self.assertTrue(passed, name)

        def wait(name, probe, **_):
            value = probe()
            self.assertTrue(value, name)
            return value

        session.wait.side_effect = wait
        stub = StubModelSession(session)
        stub.click_control = Mock()
        stub.stub_requests = Mock(side_effect=[[dict(has_tools=True)], [dict(has_tools=True)] * (2 if extra_send else 1)])
        files = dict(files=[dict(path=changes.CHAPTER, kind='modified', detail='text'),
                            dict(path='map.bin', kind='added', detail='binary')])
        diff = f'@@ -1 +1 @@\n-{changes.BEFORE}\n+{changes.AFTER}\n'
        stub.lever_surface = Mock(side_effect=[
            dict(project='book'), files, dict(diff=diff), files, dict(diff=diff + ('+Later edit\n' if stale else '')),
            dict(harness_started=False),
        ])
        chapter = 'change-file:1:0'

        def view(*ids, x=925, connected=True, draft=changes.DRAFT):
            turn = dict(changes=dict(files=2, incomplete=incomplete))
            empty = dict(changes=dict(files=0, incomplete=False))
            return dict(draft=draft, state=dict(thread='t-1', connected=connected, turns=[turn, empty]),
                        controls=[dict(id=key, x=x, w=100) for key in ids])

        summary = view('change-view', 'burst:act-1', 'changes:1')
        listing = view(chapter, 'change-binary:1:1', 'changes:2')
        opened = view('change-diff:1:0', x=1200 if outside else 925)
        layout = view('change-diff:3:0', 'change-file:3:1')
        last = view('change-file:3:10', 'change-diff:3:10')
        penultimate = view('change-file:3:9', 'change-diff:3:9')
        layout['state']['turns'].append(dict(changes=dict(files=11, incomplete=False)))
        with tempfile.TemporaryDirectory() as tmp:
            stub.tmp = tmp
            book = Path(tmp) / 'Book'
            session.python.side_effect = lambda code, user: exec(code, {})
            draft = view('send', draft=changes.PROMPT)
            draft['state']['cwd'] = str(book)
            session.agent_view.side_effect = [
                draft, draft, draft, view(draft=changes.QUESTION), summary, view('resize', x=902),
                view('resize', x=921), summary, summary, listing, view('changes:1'), listing, opened,
                summary, view(connected=False), summary, listing, opened, summary, layout, layout, layout, layout,
                view('change-file:3:10'), last, penultimate,
            ]

            def run_command(*args, **kwargs):
                if args[2] == changes.QUESTION:
                    self.assertTrue(qmp_keys_for_text(changes.QUESTION))
                    return
                if args[2] == changes.DRAFT:
                    self.assertEqual((book / changes.LAYOUT).read_text(), changes.PARAGRAPH + '\n')
                    subprocess.run(['/bin/sh', '-c', changes.PAGES], check=True, cwd=book)
                    self.assertEqual((book / changes.LAYOUT).read_text(), changes.REVISION + '\n')
                    self.assertEqual(len(list((book / 'pages').iterdir())), 9)
                    self.assertFalse((book / 'chapters/layout-draft.txt').exists())
                    return
                self.assertTrue(qmp_keys_for_text(changes.PROMPT))
                arguments = {'tools': ['shell'], 'messages': [dict(role='user', content=changes.PROMPT)]}
                decision = stub_model.decide_response({'rules': [changes.RULE]}, arguments)
                self.assertEqual(decision['name'], 'shell')
                self.assertEqual((book / changes.CHAPTER).read_text(), changes.BEFORE + '\n')
                subprocess.run(['/bin/sh', '-c', json.loads(decision['arguments'])['command']], check=True, cwd=book)
                self.assertEqual((book / changes.CHAPTER).read_text(), changes.AFTER + '\n')
                self.assertEqual((book / 'notes.txt').read_text(), 'Keep')
                self.assertEqual((book / 'map.bin').read_bytes(), b'\0west')

            stub.finish_pwd_turn = run_command
            with patch.object(changes, 'frame') as frame:
                changes.exercise(stub)
            self.assertEqual((book / changes.CHAPTER).read_text(), 'Later edit')
        self.assertEqual([c.args[1] for c in frame.call_args_list],
                         ['changes-01-thread', 'changes-02-files', 'changes-03-empty', 'changes-04-diff',
                          'changes-05-returned', 'changes-06-restored', 'changes-07-layout', 'changes-08-last',
                          'changes-09-keyboard'])
        self.assertIn(call('esc'), session.tap.call_args_list)
        self.assertIn(call('end'), session.tap.call_args_list)
        self.assertEqual(session.key.call_args_list[-1], call('shift', 'tab'))
        self.assertEqual(session.tap.call_args_list[-1], call('ret'))
        for key in ('spc', 's'):
            expected = (changes.PROMPT + changes.QUESTION + changes.DRAFT).count(' ' if key == 'spc' else key)
            self.assertEqual(session.tap.call_args_list.count(call(key)), expected)
        self.assertEqual(session.key.call_args_list.count(call('ctrl', 'alt', 'right')), 2)
        self.assertEqual([c.args[0] for c in stub.click_control.call_args_list],
                         ['new-thread-in:book', 'change-view', 'changes:2', 'changes:1', chapter,
                          'change-view', chapter, 'change-view', 'change-view', 'change-file:3:0', 'change-file:3:10'])
        self.assertEqual(session.run.call_args_list,
                         [call('sv stop /var/service/crowbar-lever'), call('sv start /var/service/crowbar-lever')])

    def test_the_focused_route_checks_the_narrow_drawer_and_reopens_the_saved_diff(self):
        self.assertIs(desktop_check.ONLY['turn-changes'], desktop_check.run_turn_changes)
        self.drive()

    def test_the_check_rejects_incomplete_clipped_or_recomputed_results_and_extra_messages(self):
        for error, name in [('incomplete', 'no details'), ('outside', 'change-diff'),
                            ('stale', 'original and final'), ('extra_send', 'sends no message')]:
            with self.subTest(error=error), self.assertRaisesRegex(AssertionError, name):
                self.drive(**{error: True})
