import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import desktop_check
from scenarios import task_workspace as work, task_workspace_turn as script


PAIR = [dict(task='draft', child='one', access='parent'), dict(task='sources', child='two', access='parent')]
WINDOWS = [('0xa', 'one', work.EDITOR, 0), ('0xb', 'two', work.FILES, 4)]


class TaskWorkspace(unittest.TestCase):
    def test_the_lab_checks_the_actions_and_both_apps_as_well_as_the_drawer(self):
        with (patch.object(desktop_check, 'unlock_desktop') as unlock,
              patch.object(desktop_check, 'check_programs') as built, patch.object(work, 'run') as run):
            desktop_check.ONLY['task-workspace']('desktop', 'built')
            unlock.assert_called_once_with('desktop')
            self.assertLessEqual({'crowbar', 'crowbaros-files', 'crowbaros-editor', 'crowbar-lever',
                                  'crowbar-compositor', 'crowbaros-shell'}, set(built.call_args.args[2]))
            run.assert_called_once_with('desktop')

    def test_moving_one_window_changes_only_its_workspace(self):
        clients = [dict(address=i, thread=t, **{'class': app}, workspace=dict(id=place))
                   for i, t, app, place in WINDOWS]
        snapshot = dict(connected=True, locked=False, workspace=4, visiting=None, clients=clients)
        self.assertTrue(work.at(snapshot, 4, None, WINDOWS))
        for change in [dict(connected=False), dict(locked=True), dict(workspace=3), dict(visiting='one'),
                       dict(clients=clients[:1]), dict(clients=clients + clients[:1])]:
            self.assertFalse(work.at({**snapshot, **change}, 4, None, WINDOWS))
        for key, value in [('thread', 'one'), ('address', '0xc'), ('workspace', dict(id=0)), ('class', work.EDITOR)]:
            changed = [clients[0], dict(clients[1], **{key: value})]
            self.assertFalse(work.at(dict(snapshot, clients=changed), 4, None, WINDOWS))

    def test_each_thread_sees_only_its_own_windows_as_yours(self):
        for caller in ('parent', 'one', 'two'):
            windows = [dict(id=i, thread=t, app_id=app, workspace=place, yours=caller == t)
                       for i, t, app, place in WINDOWS]
            self.assertTrue(work.ownership(dict(windows=windows), WINDOWS, caller))
            for index in (0, 1):
                changed = list(windows)
                changed[index] = dict(changed[index], yours=not changed[index]['yours'])
                self.assertFalse(work.ownership(dict(windows=changed), WINDOWS, caller))

    def test_reading_position_only_counts_for_the_same_draft_assignments_and_grants(self):
        rows = [dict(id=r['task'], child=dict(thread=r['child']), state='done', access='parent') for r in PAIR]
        state = dict(thread='parent', loading=False, list_view=False, turns=[dict(tasks=rows)])
        button = dict(id='task-workspace:sources', y=480)
        view = dict(drawer_up=True, draft=work.NOTE, state=state, controls=[button])

        def place(current):
            return work.controls(current, 'parent', PAIR, work.NOTE)

        self.assertEqual(place(view), {button['id']: 480})
        toggles = [dict(id='task-preview:' + row['id'], y=450) for row in rows]
        self.assertEqual(place(dict(view, controls=[button, *toggles])), place(view))
        pictures = [dict(id='task-preview-visit:' + row['id'], y=y) for row, y in zip(rows, [225, 525], strict=True)]
        self.assertEqual(place(dict(view, controls=[button, *toggles, *pictures])),
                         {button['id']: 480, 'task-preview-visit:draft': 225, 'task-preview-visit:sources': 525})
        self.assertNotEqual(place(view), place(dict(view, controls=[dict(button, y=460)])))
        self.assertIsNone(place(dict(view, draft='')))
        for change in [dict(thread='two'), dict(list_view=True), dict(active_allowances=['window']),
                       dict(active_streams=['window']), dict(active_uses=['window'])]:
            self.assertIsNone(place(dict(view, state={**state, **change})))
        for change in [dict(independent=True), dict(child=dict(thread='one')), dict(access='commands')]:
            tasks = [rows[0], {**rows[1], **change}]
            self.assertIsNone(place(dict(view, state=dict(state, turns=[dict(tasks=tasks)]))))

    def test_the_script_uses_distinct_attached_children_and_their_actual_app_launches(self):
        calls = []

        def rpc(method, args):
            if method == 'initialize':
                return {}
            if method == 'tools/list':
                return dict(tools=[dict(name='apps_start'), dict(name='delegate')])
            self.assertEqual(method, 'tools/call')
            calls.append(args)
            answer = dict(thread='parent', tasks=PAIR) if args['name'] == 'delegate' else dict(started=True)
            return dict(content=[dict(text=json.dumps(answer))])

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            script.respond(root, 'parent', 'main', script.START, rpc)
            self.assertEqual(json.loads((root / 'chapter-tasks').read_text()), PAIR)
            for task, assignment in zip(PAIR, calls[0]['arguments']['assignments'], strict=True):
                self.assertEqual(assignment['access'], 'parent')
                script.respond(root, task['child'], task['child'], assignment['brief'], rpc)
        self.assertEqual([(call['_meta']['threadId'], call['arguments']['id']) for call in calls[1:]],
                         [('one', work.EDITOR + '.desktop'), ('two', work.FILES + '.desktop')])
