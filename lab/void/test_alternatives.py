from copy import deepcopy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import alternatives as route, alternatives_turn as script


def example():
    receipt = dict(thread='parent', group='endings', tasks=[])
    review = dict(thread='parent', group='endings', versions=[])
    rows = []
    for i, purpose in enumerate(script.ENDINGS):
        name = f'c-{i}'
        child = f'child-{i}'
        alternative = dict(working_identity=name, basis='common', start_revision='start', source_identity='guide')
        copy = dict(copy_path='/copies/' + name, copy_id=name, alternative=alternative)
        receipt['tasks'].append(dict(task=purpose, child=child, copy=deepcopy(copy)))
        rows.append(dict(id=purpose, group='endings', child=dict(thread=child), copy=deepcopy(copy),
                         state='done', access='parent'))
        review['versions'].append(dict(task=purpose, child=dict(thread=child), copy=copy,
                                       alternative=alternative, revision=f'edit-{i}'))
    state = dict(thread='parent', connected=True, list_view=False, loading=False, turns=[dict(tasks=rows)])
    return receipt, review, dict(drawer_up=True, draft=route.NOTE, state=state, controls=[])


class Alternatives(unittest.TestCase):
    def test_the_desktop_scenario_prepares_the_chapter_the_assignments_expect(self):
        session = Mock()
        env = dict(PATH=os.environ['PATH'], GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL=os.devnull)
        session.python.side_effect = lambda code, _: subprocess.run([sys.executable, '-c', code], check=True, env=env)
        with (tempfile.TemporaryDirectory() as folder,
              patch.object(route.side, 'scripted_codex') as scripted, patch.object(route.side, 'fixture_file'),
              patch.object(route.side, 'person', return_value=dict(reply='project-saved', project='guide')),
              patch.object(route.drafts, 'open_drawer'), patch.object(route.copies, 'open_parent'),
              patch.object(route, 'exercise') as exercise):
            scripted.return_value.__enter__.return_value.tmp = folder
            route.run(session)
            guide = Path(exercise.call_args.args[-1])
            self.assertEqual((guide / 'chapter.txt').read_text(), script.ORIGINAL)

    def test_the_pointer_waits_for_the_resized_button_and_follows_it_after_scrolling(self):
        session = Mock()
        session.person.return_value = 'reader', '/home/reader'
        stub = route.side.StubModelSession(session, seed_clipboard=False)
        name = 'compare-versions:endings'
        small = dict(id=name, y=250, h=26)
        large = dict(id=name, y=370, h=40)
        session.agent_view.side_effect = [dict(controls=[small]), dict(controls=[]), dict(controls=[large])]
        with patch.object(route.time, 'sleep'):
            self.assertEqual(route.reveal(stub, name, taller_than=small['h']), large)
        session.scroll.assert_called_once()

    def test_the_lab_checks_both_clients_and_the_windows_the_versions_open(self):
        with (patch.object(desktop_check, 'unlock_desktop') as unlock,
              patch.object(desktop_check, 'check_programs') as built, patch.object(route, 'run') as run):
            desktop_check.ONLY['alternatives']('desktop', 'built')
            unlock.assert_called_once_with('desktop')
            self.assertLessEqual({'crowbar', 'crowbaros-editor', 'crowbar-lever', 'crowbar-agent',
                                  'crowbar-compositor', 'crowbaros-shell'}, set(built.call_args.args[2]))
            run.assert_called_once_with('desktop')

    def test_the_draft_belongs_to_the_same_parent_and_each_workspace_keeps_its_owner(self):
        receipt, _, view = example()

        def accepted(current):
            return route.matches(current, receipt, route.NOTE)

        self.assertTrue(accepted(view))
        for change in [dict(drawer_up=False), dict(draft=''), dict(controls=[dict(id='work-folder-close')])]:
            self.assertFalse(accepted({**view, **change}))
        for change in [dict(thread='child-1'), dict(loading=True), dict(list_view=True),
                       dict(active_uses=['editor']), dict(active_streams=['files']), dict(active_allowances=['editor'])]:
            self.assertFalse(accepted(dict(view, state={**view['state'], **change})))
        rows = view['state']['turns'][0]['tasks']
        for change in [dict(group='other'), dict(access='files-only'), dict(independent=True),
                       dict(child=dict(thread='child-0')), dict(copy=rows[0]['copy']), dict(state='working')]:
            current = deepcopy(view)
            current['state']['turns'][0]['tasks'][1].update(change)
            self.assertFalse(accepted(current))

    def test_the_record_must_match_the_receipt_and_the_choice_must_match_the_reviewed_turn(self):
        receipt, review, view = example()
        self.assertTrue(route.agreement(review, receipt))
        for field in ('working_identity', 'basis', 'start_revision', 'source_identity'):
            changed = deepcopy(review)
            changed['versions'][1]['alternative'][field] = 'different'
            self.assertFalse(route.agreement(changed, receipt))
        for change in [dict(group='other'), dict(thread='child-2'), dict(versions=[]),
                       dict(versions=list(reversed(review['versions'])))]:
            self.assertFalse(route.agreement({**review, **change}, receipt))
        choice = dict(revision='edit-0', turn=2, outcome='done')
        first = review['versions'][0]['alternative']
        rows = view['state']['turns'][0]['tasks']
        self.assertFalse(route.saved_in(view, receipt, 'edit-0'))
        rows[0]['copy']['alternative']['chosen'] = choice
        self.assertTrue(route.saved_in(view, receipt, 'edit-0'))
        self.assertFalse(route.saved_in(view, receipt, 'edit-1'))
        view['state']['connected'] = False
        self.assertFalse(route.saved_in(view, receipt, 'edit-0'))
        view['state']['connected'] = True
        rows[2]['copy']['alternative']['chosen'] = choice
        self.assertFalse(route.saved_in(view, receipt, 'edit-0'))
        self.assertFalse(route.chosen(review, 'edit-0'))
        for change in [dict(revision='edit-1'), dict(turn=1), dict(outcome='failed')]:
            first['chosen'] = {**choice, **change}
            self.assertFalse(route.chosen(review, 'edit-0'))
        first['chosen'] = choice
        self.assertTrue(route.chosen(review, 'edit-0'))
        self.assertFalse(route.chosen(review, 'edit-1'))
        review['versions'][1]['alternative']['chosen'] = choice
        self.assertFalse(route.chosen(review, 'edit-0'))

    def test_only_the_assigned_copy_is_edited_or_opened_and_a_revision_keeps_the_other_two(self):
        receipt, _, _ = example()
        calls = []

        def rpc(method, arguments):
            if method == 'initialize':
                return {}
            if method == 'tools/list':
                return dict(tools=[dict(name='apps_start'), dict(name='delegate')])
            self.assertEqual(method, 'tools/call')
            calls.append(arguments)
            answer = receipt if arguments['name'] == 'delegate' else dict(started=True)
            return dict(content=[dict(text=json.dumps(answer))])

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            original = root / 'chapter.txt'
            original.write_text(script.ORIGINAL)
            script.respond(root, 'parent', 'main', script.START, rpc)
            self.assertEqual(json.loads((root / 'endings').read_text()), receipt)
            group = calls[0]['arguments']
            self.assertTrue(group['alternatives'])
            self.assertEqual(group['report'], 'group')
            pages = []
            for task, assignment in zip(receipt['tasks'], group['assignments'], strict=True):
                self.assertEqual(assignment['access'], 'parent')
                self.assertEqual(assignment['files'], ['chapter.txt'])
                child = task['child']
                cwd = root / f'{child}.cwd'
                cwd.write_text(str(root))
                with self.assertRaises(AssertionError):
                    script.respond(root, child, child, assignment['brief'], rpc)
                copy = root / 'copies' / task['copy']['copy_id']
                copy.mkdir(parents=True)
                page = copy / 'chapter.txt'
                pages.append(page)
                page.write_text(script.ORIGINAL)
                cwd.write_text(str(copy))
                script.respond(root, child, child, assignment['brief'], rpc)
                self.assertEqual(calls[-1]['_meta']['threadId'], child)
                self.assertEqual(calls[-1]['arguments'], dict(id=script.EDITOR + '.desktop', files=[str(page)]))
            expected = [script.ORIGINAL + ending + '\n' for ending in script.ENDINGS.values()]
            self.assertEqual([p.read_text() for p in pages], expected)
            script.respond(root, 'child-0', 'child-0', script.REVISE, rpc)
            expected[0] = script.ORIGINAL + script.REVISED + '\n'
            self.assertEqual([p.read_text() for p in pages], expected)
            self.assertEqual(original.read_text(), script.ORIGINAL)
            self.assertEqual(len(calls), 4)
            with self.assertRaises(AssertionError):
                script.respond(root, 'child-1', 'child-1', script.REVISE, rpc)
