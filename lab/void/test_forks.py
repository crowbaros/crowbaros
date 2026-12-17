import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import desktop_check
import stub_model
from scenarios import forks


class Forks(unittest.TestCase):
    def test_forks_uses_the_drawer_build_and_the_local_script(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['forks']('session', 'build')
            run.assert_called_once_with('session', 'build', forks)

        def decide(prompt, result=None):
            messages = [dict(role='user', content=prompt)]
            if result is not None:
                messages.append(dict(role='tool', content=result))
            return stub_model.decide_response(dict(rules=forks.rules()), dict(messages=messages, tools=[{}]))

        for text in [forks.FIRST, forks.LATE, forks.STOP]:
            self.assertEqual(decide(text)['kind'], 'tool_call')
        self.assertEqual(decide(forks.FIRST, 'checked')['text'], forks.MONDAY)
        self.assertEqual(decide(forks.CORRECT)['text'], forks.TUESDAY)
        self.assertEqual(decide(forks.LATE, 'checked')['text'], forks.FRIDAY)
        self.assertEqual(decide(forks.FIRST + forks.EARLY)['text'], 'Monday it is.')
        self.assertEqual(decide(forks.CORRECT + forks.LATEST)['text'], 'Tuesday it is.')

    def test_the_boundary_needs_the_right_source_folder_and_text_and_no_live_work(self):
        for turn in (1, 2):
            origin = dict(thread='source', point=dict(turn=turn, message='reply'))
            row = dict(thread='fork', project='site', fork=origin)
            turns = [dict(answer=a, state=dict(kind='done')) for a in (forks.MONDAY, forks.TUESDAY)[:turn]]
            state = dict(thread='fork', threads=[row], list_view=False, turns=turns)

            def inherited(draft='', **updates):
                view = dict(state={**state, **updates}, draft=draft)
                return forks.inherited(view, 'source', 'site', turn)

            self.assertTrue(inherited())
            self.assertFalse(inherited(draft='from source'))
            self.assertFalse(inherited(threads=[dict(row, project=None)]))
            self.assertFalse(inherited(threads=[dict(row, fork=dict(origin, thread='other'))]))
            self.assertFalse(inherited(threads=[dict(row, fork=dict(origin, point=dict(turn=turn, message='message')))]))
            self.assertFalse(inherited(turns=[*turns, dict(answer=forks.FRIDAY)]))
            for key in ('queued', 'requests', 'shares', 'acts'):
                self.assertFalse(inherited(turns=[dict(turns[0], **{key: ['carried']}), *turns[1:]]))

    def test_the_model_must_get_only_one_bounded_disclosed_handoff(self):
        def check(body, turn=2, count=1, closed=True):
            prompt = '<thread-history>\n' + body + ('</thread-history>' if closed else '') + forks.LATEST
            return forks.handed_off([dict(prompt=prompt, has_tools=True)] * count, forks.LATEST, turn)

        first = forks.MONDAY + ' Activity omitted.'
        corrected = first + forks.TUESDAY
        self.assertTrue(check(first, 1))
        self.assertTrue(check(corrected))
        self.assertFalse(check(corrected, 1))
        self.assertFalse(check(first))
        self.assertFalse(check(forks.MONDAY + forks.TUESDAY))
        self.assertFalse(check(corrected, count=2))
        self.assertFalse(check(corrected, closed=False))
        for extra in (forks.FRIDAY, forks.LATE, forks.DRAFT, forks.STOP, 'echo checking', 'é' * 32768):
            self.assertFalse(check(corrected + extra))

    def test_the_source_must_retain_exclusive_access(self):
        clip = dict(thread='source', kind='clipboard')
        state = dict(root_allowances=['source'], active_allowances=[clip])

        def owns(**updates):
            return forks.owns_allowances(dict(state={**state, **updates}), 'source')

        self.assertTrue(owns())
        self.assertFalse(owns(root_allowances=[]))
        self.assertFalse(owns(root_allowances=['source', 'fork']))
        self.assertFalse(owns(active_allowances=[clip, dict(clip, thread='fork')]))
        self.assertFalse(owns(active_allowances=[]))
        self.assertFalse(owns(yolo_mode=True))

    def test_the_new_branch_belongs_only_to_the_copy(self):
        stub = Mock()
        copy = dict(source=dict(path='source'), working=dict(path='copy'), git=dict(branch='idea'))
        stub.session.python.side_effect = ['branch refs/heads/idea', 'original', 'branch refs/heads/main',
                                           'branch refs/heads/idea', 'changed']
        self.assertTrue(forks.copy_matches(stub, [dict(copy=copy)], 'source', 'copy', 'original'))
        self.assertFalse(forks.copy_matches(stub, [dict(copy=copy)], 'source', 'copy', 'original'))
        self.assertFalse(forks.copy_matches(stub, [dict(copy=copy)], 'source', 'copy', 'original'))
        self.assertFalse(forks.copy_matches(stub, [], 'source', 'copy', 'original'))

    def test_the_file_check_catches_content_and_branch_changes_independently(self):
        with tempfile.TemporaryDirectory() as folder:
            stub = Mock()
            stub.session.python.side_effect = lambda script, _: subprocess.check_output([sys.executable, '-c', script])

            def git(*args):
                subprocess.run(['git', '-c', 'user.name=Guest', '-c', 'user.email=test@example.org',
                                '-c', 'core.hooksPath=/dev/null', *args], cwd=folder, check=True,
                               env={'PATH': '/usr/bin:/bin', 'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'})

            git('init', '-q', '--template=')
            file = Path(folder) / 'agenda'
            file.write_text('draft')
            git('add', 'agenda')
            git('commit', '-qm', 'Initial')
            original = forks.tree(stub, folder)
            file.write_text('changed')
            self.assertNotEqual(forks.tree(stub, folder), original)
            file.write_text('draft')
            self.assertEqual(forks.tree(stub, folder), original)
            git('branch', 'separate')
            self.assertNotEqual(forks.tree(stub, folder), original)
