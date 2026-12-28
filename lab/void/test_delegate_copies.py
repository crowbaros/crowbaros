import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import desktop_check
from scenarios import copy_integration, delegate_copies, goal_integration


def view(turns, **changes):
    return dict(state=dict(thread='parent', list_view=False, loading=False, turns=turns), controls=[], draft='', **changes)


def task(name, state, **changes):
    return dict(dict(id=name, state=state, copy=dict(copy_path='/copies/' + name)), **changes)


class Header:
    """A header whose tooltips each start 10 pixels under the pointer, with 19 pixels to a line."""

    def __init__(self, **labels):
        self.labels, self.at, self.qmp = labels, (0, 0), self

    def agent_view(self):
        return dict(controls=[dict(id='change-view', x=1160, y=64, w=32, h=24)])

    def pointer(self, x, y):
        self.at = round(x * 1280), round(y * 960)

    def shown(self):
        return next((name for name, (left, right, _) in self.labels.items() if left <= self.at[0] <= right), None)

    def region(self, _, x, y, width, height):
        lines = self.labels[self.shown()][2] if self.shown() else 0
        end = self.at[1] + 10 + 19 * lines if lines else 0
        return b''.join((b'\xff' if row < end else b'\x00') * 3 * width for row in range(y, y + height))


class DelegateCopies(unittest.TestCase):
    def test_only_the_tooltip_about_the_copy_is_accepted(self):
        model, access, place = (870, 962, 1), (975, 1052, 2), (1065, 1136, 5)

        def reveal(**labels):
            header = Header(**labels)
            stub = SimpleNamespace(session=header, control=lambda view, name: next(c for c in view['controls'] if c['id'] == name))
            with patch.object(delegate_copies.time, 'sleep'):
                delegate_copies.reveal_copy(stub)
            return header.shown()

        self.assertEqual(reveal(model=model, access=access, place=place), 'place')
        self.assertEqual(reveal(model=model, access=access, place=(1100, 1112, 5)), 'place')
        for labels in (dict(), dict(model=model), dict(model=model, access=access), dict(model=model, access=place[:2] + (2,))):
            with self.assertRaisesRegex(AssertionError, 'no tooltip about the copy'):
                reveal(**labels)

    def test_a_repair_changes_one_file_of_one_copy_and_nothing_else(self):
        original = {'.git': 'a', 'chapter.txt': 'noon', 'check': 'c', 'ideas.txt': 'i'}
        repaired, beside = dict(original, **{'.git': 'b', 'chapter.txt': 'nine'}), dict(original, **{'.git': 'd'})
        self.assertTrue(delegate_copies.repaired_alone(original, repaired, beside))
        self.assertFalse(delegate_copies.repaired_alone(original, beside, beside))
        for name in ('chapter.txt', 'check', 'ideas.txt', 'stray'):
            self.assertFalse(delegate_copies.repaired_alone(original, repaired, dict(beside, **{name: 'other'})))
        for name in ('check', 'ideas.txt', 'stray'):
            self.assertFalse(delegate_copies.repaired_alone(original, dict(repaired, **{name: 'other'}), beside))
        for name in ('chapter.txt', 'check', 'ideas.txt'):
            repaired_less, beside_less = ({key: kept for key, kept in copy.items() if key != name} for copy in (repaired, beside))
            self.assertFalse(delegate_copies.repaired_alone(original, repaired_less, beside))
            self.assertFalse(delegate_copies.repaired_alone(original, repaired, beside_less))

    def test_the_two_ferry_times_stay_separate_and_only_the_selected_edits_count_as_applied(self):
        first = dict(copy='first', path='chapter.txt', line=1)
        second = dict(copy='second', path='chapter.txt', line=3)
        alternate = dict(second, line=1)
        for edits, wanted in (([first, alternate, second], [True, False, True]),
                              ([alternate, second, first], [False, True, True])):
            self.assertEqual(copy_integration.selection(edits, 'first', 'second'), wanted)
        for wrong in ([], [first, second, first], [first, alternate, dict(second, blocked='hold')]):
            with self.assertRaises(AssertionError):
                copy_integration.selection(wrong, 'first', 'second')

        def saved(**changes):
            result = dict(state='applied', project='p', destination=dict(path='/Guide'), written=['chapter.txt'],
                          left=[], sources=[dict(copy='first'), dict(copy='second')], selected=[first, second])
            return copy_integration.combined(dict(result, **changes), 'p', '/Guide', 'first', 'second')

        self.assertTrue(saved())
        for wrong in [dict(state='interrupted'), dict(destination=dict(path='/Copy')), dict(left=['file']),
                      dict(selected=[first, alternate]), dict(selected=[first, second, alternate]), dict(sources=[])]:
            self.assertFalse(saved(**wrong))

    def test_the_handout_uses_the_latest_edit_from_each_chosen_copy(self):
        chapter = dict(copy='words', path='chapter.txt', id='chapter')
        other = dict(copy='words', path='map.ppm', id='other')
        image = dict(copy='picture', path='map.ppm', id='chosen')
        copies = ['words', 'picture']
        self.assertEqual(goal_integration.handout_selection([image, other, chapter], copies), ['chapter', 'chosen'])
        edited = dict(chapter, id='new')
        self.assertEqual(goal_integration.handout_selection([other, edited, image], copies), ['new', 'chosen'])
        for rows in ([chapter, other], [chapter, edited, image], [chapter, dict(image, blocked='hold')]):
            with self.assertRaises(AssertionError):
                goal_integration.handout_selection(rows, copies)

    def test_verification_requires_the_matching_goal_destination_and_saved_command(self):
        work = dict(goal='g', expected_revision=2)
        link = dict(goal='g', state='open', current_revision=2)
        check = dict(status='succeeded', exit_code=0, script='proof', revision='project', goal_revision=2,
                     changed=False, files='combined')
        receipt = dict(state='applied', destination=dict(path='/Guide'), point='p', goal=link, check=check)
        view = dict(current=True, check_current=True, verified=True, revision='project', receipt=receipt)

        def matches(**changes):
            return goal_integration.verified(dict(view, **changes), work, 'p', '/Guide', 'proof')

        self.assertTrue(matches())
        for field in ('current', 'check_current', 'verified'):
            self.assertFalse(matches(**{field: False}))
        for wrong in [dict(goal=dict(link, state='stopped')), dict(goal=dict(link, current_revision=3)),
                      dict(goal=dict(link, goal='other')), dict(point='other'), dict(state='interrupted'),
                      dict(destination=dict(path='/Copy')), dict(check=None)]:
            self.assertFalse(matches(receipt=dict(receipt, **wrong)))
        for wrong in [dict(status='failed'), dict(exit_code=1), dict(changed=True), dict(script='other'),
                      dict(revision='old'), dict(goal_revision=1), dict(files=None)]:
            self.assertFalse(matches(receipt=dict(receipt, check=dict(check, **wrong))))

    def test_a_new_file_or_folder_shows_among_the_files(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'notes').mkdir()
            (root / 'notes/one').write_text('one')

            def files():
                script = delegate_copies.DIGESTS.format(root=folder)
                return json.loads(subprocess.run([sys.executable, '-c', script], check=True, capture_output=True).stdout)

            seen = [files()]
            for add in ((root / 'notes/empty').mkdir, (root / 'empty').mkdir, (root / 'notes/two').touch, (root / 'two').touch):
                add()
                seen.append(files())
            self.assertEqual(seen[0].keys(), {'notes'})
            self.assertEqual(seen[2].keys(), {'notes', 'empty'})
            self.assertTrue(all(before != after for before, after in zip(seen, seen[1:])))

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

    def test_removal_keeps_both_finished_tasks_and_marks_each_copy(self):
        one, two = task('one', 'done'), task('two', 'done')

        def matches(*tasks):
            return delegate_copies.removed_group(view([dict(tasks=list(tasks))]), 'parent', ['one', 'two'])

        self.assertFalse(matches(one, two))
        one['copy']['copy_removed'] = True
        self.assertFalse(matches(one, two))
        two['copy']['copy_removed'] = True
        self.assertTrue(matches(one, two))
        self.assertFalse(matches(one))
        self.assertFalse(matches(one, dict(two, id='three')))
        self.assertFalse(matches(one, dict(two, state='working')))

    def test_a_changed_file_is_the_tasks_own_and_a_copy_is_being_made_only_when_the_view_says_so(self):
        changes = dict(unattributed=['chapter.txt'], unattributed_count=1)
        self.assertTrue(delegate_copies.told_as_its_own(dict(changes=dict(changes, alone=True))))
        for task in ({}, dict(changes=None), dict(changes=changes), dict(changes=dict(changes, unattributed=[], alone=True))):
            self.assertFalse(delegate_copies.told_as_its_own(task))
        making = dict(text=delegate_copies.PREPARING, progress=True)
        said = delegate_copies.progress(view([dict(notes=[dict(text='Cache warm')]), dict(notes=[making]), dict()]))
        self.assertEqual(said, [delegate_copies.PREPARING])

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
