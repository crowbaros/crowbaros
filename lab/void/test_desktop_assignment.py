import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import desktop_assignment as assignment


class DesktopAssignment(unittest.TestCase):
    def test_the_check_verifies_the_whole_path_before_driving_the_guest(self):
        session = Mock()
        with patch.object(desktop_check, 'unlock_desktop') as unlock, \
                patch.object(desktop_check, 'check_programs') as check, patch.object(assignment, 'run') as run:
            desktop_check.ONLY['desktop-assignment'](session, 'build')
        unlock.assert_called_once_with(session)
        self.assertEqual(set(check.call_args.args[2]), {'crowbaros-shell', 'crowbar-compositor', 'crowbar-lever',
                         'crowbar-agent', 'crowbar-launcher', 'crowbar', 'crowbaros-editor', 'crowbaros-calc'})
        run.assert_called_once_with(session)

    def test_a_window_matches_its_thread_and_app_only_on_the_agent_workspace(self):
        window = {'thread': 'child', 'address': '0x2', 'class': 'com.crowbaros.Calc', 'workspace': {'id': 0}}
        for field, value in [('thread', 'parent'), ('thread', None), ('workspace', {'id': 2}),
                             ('class', 'com.crowbaros.Editor')]:
            other = {**window, field: value, 'address': '0x1'}
            self.assertIsNone(assignment.owned({'clients': [other]}, 'child', 'Calc'))
            self.assertEqual(assignment.owned({'clients': [other, window]}, 'child', 'Calc'), '0x2')

    def test_the_locked_result_needs_both_refusals_the_exact_window_and_all_input(self):
        window = {'thread': 'child', 'id': '0x2', 'yours': True}
        context = {'locked': True, 'windows': [window]}
        launched = {'started': True, 'id': 'com.crowbaros.Calc.desktop', 'for': 'agent'}
        replies = [{'error': 'outside the assignment'}, {'error': 'This desktop task'}, launched,
                   {'window': window}, context, {'text': 'key'}, {'text': 'typed'}, {'text': 'key'}]
        result = {'tools': ['key', 'type'], 'replies': replies}

        def checked(**change):
            return assignment.restricted({**result, **change}, 'child', '0x2')

        self.assertTrue(checked())
        self.assertFalse(checked(tools=['run_as_root']))
        self.assertFalse(checked(replies=replies[:-1]))
        for index, other in [(0, {}), (1, {}), (2, {**launched, 'for': 'person'}), (2, {**launched, 'id': 'other'}),
                             (3, {'window': {'id': '0x1'}}), (4, {**context, 'locked': False}),
                             (4, {**context, 'active': {'thread': 'parent'}}),
                             (4, {**context, 'windows': [window, window]}),
                             (4, {**context, 'windows': [{**window, 'thread': 'parent'}]}),
                             (5, {'error': 'input refused'})]:
            self.assertFalse(checked(replies=replies[:index] + [other] + replies[index + 1:]))
