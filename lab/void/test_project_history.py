from contextlib import closing
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import project_history as history
import stub_model


class ProjectHistory(unittest.TestCase):
    def test_the_person_must_be_able_to_open_each_thread_in_the_list(self):
        everyone = {history.BOOK, history.ROUTE, history.OTHER, 'home', 'caller'}
        state = dict(list_view=True, threads=[dict(thread=t) for t in everyone])
        controls = [dict(id='thread:' + t) for t in everyone]
        view = dict(state=state, controls=controls)
        self.assertTrue(history.person_sees(view, everyone))
        for hidden in [controls[1:], controls + controls[:1], [dict(id='project-heading:book')]]:
            self.assertFalse(history.person_sees(dict(view, controls=hidden), everyone))
        state['threads'].pop()
        self.assertFalse(history.person_sees(view, everyone))

    def test_the_short_route_checks_the_build_and_runs_only_the_scripted_history_scenario(self):
        session = Mock()
        built = Mock()
        session.snapshot.return_value = {'active': {'class': 'foot'}}
        state = {'connected': True, 'list_view': True, 'models_chosen': True, 'models': [{'id': 'stub/stub-1'}]}
        session.agent_view.return_value = {'drawer_up': True, 'state': state}
        session.wait.side_effect = lambda _, probe: self.assertTrue(probe())
        with (patch.object(desktop_check, 'unlock_desktop') as unlock,
              patch.object(desktop_check, 'check_programs') as check,
              patch.object(history, 'StubModelSession') as factory,
              patch.object(history, 'seed') as seed,
              patch.object(history, 'exercise') as exercise):
            stub = factory.return_value.__enter__.return_value
            stub.control.return_value = None
            seed.return_value = ('repo', 'project', 'book')
            desktop_check.ONLY['project-history'](session, built)
        unlock.assert_called_once_with(session)
        self.assertEqual(check.call_args.args[:2], (session, built))
        self.assertIn('crowbar-lever', check.call_args.args[2])
        factory.assert_called_once_with(session, seed_clipboard=False, rules=history.rules(), forbidden=history.PRIVATE)
        stub.write_opencode_cfg.assert_called_once_with(include_spare=False)
        stub.refresh_lever_models.assert_called_once_with()
        exercise.assert_called_once_with(stub, *seed.return_value)

    def test_the_disposable_fixture_keeps_the_selected_line_between_two_private_sentences(self):
        with tempfile.TemporaryDirectory() as tmp:
            stub = Mock(home=tmp, person='person', tmp=tmp)
            stub.session.wait.side_effect = lambda _, probe: self.assertTrue(probe())
            stub.session.python.side_effect = lambda code, person: exec(code, {})
            folder = Path(tmp) / '.local/state/crowbaros/lever'
            folder.mkdir(parents=True)

            def lever_store():
                stub.lever_surface.assert_any_call({'op': 'status'})
                stub.session.run.assert_not_called()
                return str(folder / 'store.sqlite')

            stub.lever_store.side_effect = lever_store
            with closing(sqlite3.connect(folder / 'store.sqlite')) as db:
                db.executescript('''
                    CREATE TABLE threads (id PRIMARY KEY,title,cwd,created_at,updated_at,title_by,harness_instance,harness_name,mode,model);
                    CREATE TABLE turns (thread_id,turn_number,message,answer,state,created_at,ended_at);
                ''')
                projects = []

                def reply(request):
                    if request['op'] == 'open-project':
                        projects.append(dict(primary=request['path'], id=f'p-{len(projects)}'))
                        return {'reply': 'project-saved'}
                    return {'reply': request['op'], 'projects': projects}

                stub.lever_surface.side_effect = reply
                repo, project, book = history.seed(stub)
                self.assertNotEqual(project, book)
                rows = db.execute('SELECT id,cwd,answer FROM threads JOIN turns ON id=thread_id').fetchall()
                by_id = {t: (Path(path), answer) for t, path, answer in rows}
                self.assertEqual(set(by_id), {history.BOOK, history.ROUTE, history.OTHER})
                self.assertEqual(by_id[history.ROUTE][0], Path(repo) / 'src/ui')
                self.assertEqual(by_id[history.OTHER][0], Path(tmp))
                source, answer = by_id[history.BOOK]
                self.assertEqual(source.resolve(), Path(tmp) / 'Folders/Manuscript/Chapters')
                self.assertNotEqual(source, source.resolve())
                self.assertEqual(answer.splitlines()[3], history.LINE)
                self.assertIn('Before the selected line', answer)
                self.assertIn('After the selected line', answer)

    def test_the_script_requests_the_actual_link_target_and_distinguishes_each_tool_call(self):
        def decide(prompt, output=None):
            messages = [{'role': 'user', 'content': prompt}]
            if output is not None:
                messages.append({'role': 'tool', 'content': output})
            return stub_model.decide_response({'rules': history.rules()}, {'messages': messages, 'tools': [{}]})

        self.assertIn(history.LINK, decide('Suggest a reference')['text'])
        self.assertEqual(decide('List my work')['name'], 'crowbar_list_threads')
        for prompt, thread in [(history.LINE, history.BOOK), ('Check the route', history.ROUTE),
                               ('Check the other question', history.OTHER)]:
            call = decide(prompt)
            self.assertEqual(call['name'], 'crowbar_read_thread')
            self.assertEqual(json.loads(call['arguments']), {'thread_id': thread, 'turn': 1, 'view': 'activity'})
        self.assertIn(history.DENIED, decide(history.LINE, history.DENIED)['text'])

    def test_a_wrong_total_row_or_extra_title_invalidates_the_list(self):
        row = {'thread_id': 'caller', 'title': 'Question'}
        good = dict(total=1, has_more=False, threads=[row])
        self.assertTrue(history.listed('Tool output: ' + json.dumps(good), {'caller'}))
        for changes in [dict(total=3), dict(has_more=True), dict(threads=[row, row]),
                        dict(threads=[{'thread_id': history.OTHER}]), dict(note='Chapter notes'),
                        dict(note=history.ROUTE), dict(next_cursor='1')]:
            self.assertFalse(history.listed(json.dumps(good | changes), {'caller'}))
        route = dict(thread_id=history.ROUTE, title='Route through the drawer', turns=1)
        for changes, valid in [({}, True), (dict(title='Nothing'), False), (dict(turns=2), False)]:
            payload = dict(total=2, has_more=False, threads=[row, route | changes])
            self.assertEqual(history.listed(json.dumps(payload), {'caller', history.ROUTE}), valid)

    def test_a_quote_must_reach_the_new_turn_without_adjacent_text_or_access(self):
        first = dict(prompt=history.LINE, has_tools=True, decision='tool_call', tool_output=None, forbidden_found=False)
        second = first | dict(decision='text', tool_output=history.DENIED)
        self.assertTrue(history.selected_only([first, second]))
        for extra in ['Before the selected line', 'After the selected line', 'Chapter notes', history.BOOK]:
            self.assertFalse(history.selected_only([first | dict(prompt=extra + history.LINE), second]))
        self.assertFalse(history.selected_only([first, second | dict(forbidden_found=True)]))
        self.assertFalse(history.selected_only([first, second | dict(tool_output=history.SOURCE)]))
        for incomplete in [[first], [second], [second, first], [first, second, second]]:
            with self.assertRaisesRegex(AssertionError, 'tool call'):
                history.selected_only(incomplete)
