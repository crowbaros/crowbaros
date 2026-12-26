from contextlib import closing
from pathlib import Path
import sqlite3
import tempfile
import unittest

from unittest.mock import Mock, patch

import desktop_check
from scenarios import project_moves as moves
import stub_model


class ProjectMoves(unittest.TestCase):
    def test_a_folder_instruction_must_come_from_the_harness_even_if_the_prompt_quotes_it(self):
        script = {'rules': [
            {'match': 'location', 'match_system': 'Folder guidance', 'reply': 'Matched'},
            {'match': 'location', 'reply': 'Missing'},
        ]}
        message = {'role': 'user', 'content': 'Find the location. Folder guidance'}
        body = {'messages': [message], 'tools': [{}]}
        self.assertEqual(stub_model.decide_response(script, body)['text'], 'Missing')
        body['messages'].insert(0, {'role': 'system', 'content': 'Folder guidance'})
        self.assertEqual(stub_model.decide_response(script, body)['text'], 'Matched')

    def test_opening_the_saved_thread_unfolds_its_current_project_first(self):
        for project in ('p-1', 'p-2'):
            with self.subTest(project=project):
                stub = Mock()
                driver = moves.DrawerMoves(stub, 'source', 'dest', {'source': 'p-1', 'dest': 'p-2'})
                stub.session.agent_view.return_value = {'state': {'list_view': True}}
                stub.lever_surface.return_value = {'threads': [{'thread': moves.BOOK, 'project': project}]}
                actions = []
                stub.click_control.side_effect = lambda name, click: actions.append(name)
                with patch.object(moves.drawer, 'expand_project', side_effect=lambda _, p: actions.append(p)):
                    driver.open_book()
                self.assertEqual(actions, [project, 'thread:' + moves.BOOK])

    def test_the_short_route_runs_only_the_scripted_drawer_check(self):
        with patch.object(desktop_check, 'run_drawer') as drawer:
            desktop_check.ONLY['project-moves']('guest', 'built')
        drawer.assert_called_once_with('guest', 'built', moves)

    def test_only_the_right_folder_guidance_permits_a_working_directory_probe(self):
        for prompt, expected in moves.PROBES.items():
            for instructions in ([], [expected], list(moves.GUIDANCE), ['Different folder']):
                with self.subTest(prompt=prompt, instructions=instructions):
                    body = {'tools': [{}], 'messages': [{'role': 'system', 'content': ' '.join(instructions)},
                                                        {'role': 'user', 'content': prompt}]}
                    response = stub_model.decide_response({'rules': moves.rules()}, body)
                    if instructions == [expected]:
                        self.assertEqual(response['name'], 'shell')
                        self.assertIn('pwd', response['arguments'])
                    else:
                        self.assertEqual(response['kind'], 'text')

    def test_fresh_and_moved_probes_require_the_right_history_and_actual_working_folder(self):
        calls = [{'has_tools': True, 'prompt': moves.FRESH + ' ' + moves.LINE, 'decision': decision,
                  'forbidden_hit_count': 0, 'tool_output': output}
                 for decision, output in [('tool_call', None), ('text', '/work/Edition\n')]]
        self.assertTrue(moves.verified(calls, moves.FRESH, '/work/Edition'))
        self.assertFalse(moves.verified(calls, moves.FRESH, '/work'))
        self.assertFalse(moves.verified(calls * 2, moves.FRESH, '/work/Edition'))
        calls[0]['forbidden_hit_count'] = 1
        self.assertFalse(moves.verified(calls, moves.FRESH, '/work/Edition'))
        for call in calls:
            call['prompt'] = moves.CONTINUE
        self.assertFalse(moves.verified(calls, moves.CONTINUE, '/work/Edition'))
        calls[0]['forbidden_hit_count'] = 2
        self.assertTrue(moves.verified(calls, moves.CONTINUE, '/work/Edition'))

    def test_the_guest_answers_only_the_expected_pwd_request_once_on_the_current_turn(self):
        stub = Mock()
        driver = moves.DrawerMoves(stub, 'source', 'dest', {'source': 'p-1', 'dest': 'p-2'})
        row = {'thread': moves.BOOK, 'turns': 2, 'waiting': True, 'state': 'working'}
        request = {'kind': 'command', 'detail': 'pwd', 'request': 'r-1', 'state': 'waiting'}
        for prompt, turn, detail in [(moves.CONTINUE, 2, 'pwd'), (moves.CONTINUE, 2, 'pwd && echo unexpected'),
                                     (moves.READ, 2, 'pwd'), (moves.CONTINUE, 1, 'pwd')]:
            with self.subTest(prompt=prompt, turn=turn, detail=detail):
                operations = []
                messages = {'turns': [{'turn': turn, 'requests': [dict(request, detail=detail)]}]}

                def respond(op):
                    operations.append(op)
                    return {'list': {'threads': [row]}, 'resume': messages, 'answer': {'reply': 'ok'}}[op['op']]

                stub.lever_surface.side_effect = respond
                if prompt == moves.CONTINUE and turn == 2 and detail == 'pwd':
                    self.assertFalse(driver.finished(moves.BOOK, 2, prompt))
                    self.assertEqual(operations[-1], {'op': 'answer', 'thread': moves.BOOK,
                                                      'request': 'r-1', 'answer': 'once'})
                    self.assertEqual(sum(op['op'] == 'answer' for op in operations), 1)
                else:
                    with self.assertRaises(AssertionError):
                        driver.finished(moves.BOOK, 2, prompt)
                    self.assertFalse(any(op['op'] == 'answer' for op in operations))
        row.update(state='done', waiting=False)
        self.assertTrue(driver.finished(moves.BOOK, 2, moves.CONTINUE))

    def test_the_interrupted_move_requires_an_unchanged_set_of_threads_and_turn_counts(self):
        rows = [{'thread': moves.BOOK, 'turns': 1}, {'thread': 'observer', 'turns': 3}]
        expected = moves.saved_turns(rows)
        self.assertEqual(moves.saved_turns(rows[::-1]), expected)
        self.assertNotEqual(moves.saved_turns(rows + [rows[0]]), expected)
        self.assertNotEqual(moves.saved_turns([rows[0], dict(rows[1], turns=4)]), expected)
        self.assertNotEqual(moves.saved_turns([rows[0], dict(rows[1], thread='duplicate')]), expected)

    def test_the_fixture_has_one_saved_thread_and_uses_existing_project_registration(self):
        with tempfile.TemporaryDirectory() as tmp:
            stub = Mock(home=tmp, person='person', tmp=tmp)
            stub.session.wait.side_effect = lambda _, probe: self.assertTrue(probe())
            stub.session.python.side_effect = lambda code, person: exec(code, {})
            state = Path(tmp) / '.local/state/crowbaros/lever'
            state.mkdir(parents=True)

            def lever_store():
                stub.lever_surface.assert_any_call({'op': 'status'})
                stub.session.run.assert_not_called()
                return str(state / 'store.sqlite')

            stub.lever_store.side_effect = lever_store
            with closing(sqlite3.connect(state / 'store.sqlite')) as db:
                db.executescript('''
                    CREATE TABLE threads (id PRIMARY KEY,title,cwd,created_at,updated_at,title_by,harness_instance,harness_name,mode,model);
                    CREATE TABLE turns (thread_id,turn_number,message,answer,state,created_at,ended_at);
                ''')
                projects = []

                def reply(request):
                    if request['op'] == 'open-project':
                        projects.append({'primary': request['path'], 'id': f'p-{len(projects)}'})
                        return {'reply': 'project-saved'}
                    return {'reply': request['op'], 'projects': projects}

                stub.lever_surface.side_effect = reply
                source, dest, ids = moves.seed(stub)
                self.assertNotEqual(ids[source], ids[dest])
                for folder, marker in [(source, moves.FIRST), (dest, moves.SECOND)]:
                    self.assertIn(marker, (Path(folder) / 'AGENTS.md').read_text())
                    self.assertTrue((Path(folder) / 'Pages').is_dir())
                rows = db.execute('SELECT id,cwd,answer FROM threads JOIN turns ON id=thread_id').fetchall()
                self.assertEqual(rows, [(moves.BOOK, source + '/Pages', moves.SOURCE)])
