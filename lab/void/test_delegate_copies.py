import unittest
from unittest.mock import patch

import desktop_check
from scenarios import delegate_copies


def view(turns, **changes):
    return dict(state=dict(thread='parent', list_view=False, loading=False, turns=turns), controls=[], draft='', **changes)


def task(name, state, **changes):
    return dict(dict(id=name, state=state, copy=dict(copy_path='/copies/' + name)), **changes)


class DelegateCopies(unittest.TestCase):
    def test_the_scenario_uses_the_drawer_build(self):
        with patch.object(desktop_check, 'run_drawer') as run:
            desktop_check.ONLY['delegate-copies']('desktop', 'built')
            run.assert_called_once_with('desktop', 'built', delegate_copies)

    def test_every_task_must_have_a_copy_that_no_other_task_has(self):
        first, second = task('one', 'done'), task('two', 'working')

        def matches(*tasks, parent='parent'):
            return delegate_copies.in_own_copies(view([dict(tasks=list(tasks))]), parent, ['done', 'working'])

        self.assertEqual(matches(first, second), [first, second])
        for tasks in ([first], [first, second, second], [first, dict(second, copy=None)], [first, dict(second, copy={})],
                      [first, dict(second, copy=first['copy'])], [first, dict(second, state='done')]):
            self.assertIsNone(matches(*tasks))
        self.assertIsNone(matches(first, second, parent='other'))

    def test_a_copy_that_cannot_be_made_refuses_its_own_task_with_a_reason(self):
        beside = dict(id='three', state='done', excerpt=delegate_copies.FAILED, child=dict(thread='child'))
        given = dict(id='four', state='refused', error=delegate_copies.REFUSED + 'Guide. Nothing was sent.')

        def matches(*tasks, turn=2):
            return delegate_copies.one_refused(view([dict(tasks=[task('one', 'done')]), dict(tasks=list(tasks))]), 'parent', turn)

        self.assertTrue(matches(beside, given))
        self.assertFalse(matches(beside, given, turn=1))
        for changed in (dict(state='failed'), dict(error='Not now.'), dict(error=None), dict(child=dict(thread='child')),
                        dict(copy=dict(copy_path='/copies/four'))):
            self.assertFalse(matches(beside, dict(given, **changed)))
        for changed in (dict(state='working'), dict(excerpt=delegate_copies.PASSED), dict(copy=dict(copy_path='/copies/three'))):
            self.assertFalse(matches(dict(beside, **changed), given))
        self.assertFalse(matches(given))

    def test_a_stop_leaves_no_task_and_the_whole_draft(self):
        done, stopped = dict(state=dict(kind='done')), dict(state=dict(kind='stopped'))

        def matches(turns, draft='Keep these notes', turn=2):
            return delegate_copies.stopped_before_it_began(dict(view(turns), draft=draft), 'parent', turn, 'Keep these notes')

        self.assertTrue(matches([done, stopped]))
        self.assertFalse(matches([done, stopped], draft=''))
        self.assertFalse(matches([done, stopped], turn=3))
        self.assertFalse(matches([stopped, done]))
        self.assertFalse(matches([done, dict(stopped, tasks=[task('one', 'stopped')])]))
