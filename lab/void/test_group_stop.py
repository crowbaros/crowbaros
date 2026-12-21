import unittest
from unittest.mock import patch

import desktop_check
from scenarios import group_stop


class GroupStop(unittest.TestCase):
    def test_the_scenario_uses_the_same_build_checks_as_the_drawer(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['group-stop']('desktop', 'built')
            run.assert_called_once_with('desktop', 'built', group_stop)

    def test_terminal_outcomes_belong_to_the_exact_group_and_task(self):
        expected = {'t-1': ('g-1', 'done', True, 'Answer'), 't-2': ('g-1', 'stopped', True, None),
                    't-3': ('g-10', 'working', False, None)}
        text = """Review · g-1 · turn 2 · Group stopped
  Check · t-1  fixture · fixture · high · done · child turn 1
  t-2  fixture · fixture · high · stopped
g-10 · turn 1
  t-3  fixture · fixture · high · working · other turn 1"""
        self.assertTrue(group_stop.in_terminal(text, expected))
        for altered in (text.replace('t-1 ', 't-10 '), text.replace('g-10', 'g-1'),
                        text.replace('Group stopped', 'Stopping group'), text.replace('working', 'done'),
                        text.replace('stopped\n', 'done\n'), text + '\n  t-3  fixture · working'):
            with self.subTest(altered=altered):
                self.assertFalse(group_stop.in_terminal(altered, expected))

    def test_the_drawer_must_keep_the_answer_and_expose_no_duplicate_tasks(self):
        task = dict(id='t-1', group='g-1', state='done', group_stopped=True, excerpt='Answer')
        expected = {'t-1': ('g-1', 'done', True, 'Answer')}

        def matches(items):
            state = dict(list_view=False, loading=False, thread='parent', turns=[{'tasks': items}])
            return group_stop.in_drawer({'state': state}, 'parent', expected)

        self.assertTrue(matches([task]))
        self.assertFalse(matches([task, task]))
        self.assertFalse(matches([dict(task, excerpt='')]))
        self.assertFalse(matches([dict(task, group_stopped=False)]))
