from contextlib import closing
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop_check
import search_timing
from scenarios import project_search as search
from scenarios import project_timing


class ProjectSearch(unittest.TestCase):
    def test_offline_changes_affect_only_the_selected_fixture_and_require_a_local_record(self):
        with tempfile.TemporaryDirectory() as tmp:
            database = str(Path(tmp) / 'store.sqlite')
            with closing(sqlite3.connect(database)) as db:
                db.executescript('''
                    CREATE TABLE threads (id PRIMARY KEY,title,harness_session_id,session_instance,needs_history,cwd,project_id);
                    INSERT INTO threads (id,title) VALUES ('timing-0000','Route notes 0000'),('timing-0001','Other');
                ''')
                with self.assertRaises(AssertionError):
                    exec(search.offline_change(database, 'remove'), {})
                exec(search.offline_change(database, 'import'), {})
                self.assertEqual(db.execute('SELECT id,needs_history,session_instance FROM threads ORDER BY id').fetchall(),
                                 [('timing-0000', 1, 'opencode'), ('timing-0001', None, None)])
                exec(search.offline_change(database, 'remove'), {})
                self.assertEqual(db.execute('SELECT id FROM threads').fetchall(), [('timing-0001',)])
                db.executescript('''
                    UPDATE threads SET cwd='second', project_id='two' WHERE id='timing-0001';
                    INSERT INTO threads (id,title,cwd,project_id) VALUES ('timing-0002','Route notes 0002','first','one');
                ''')
                exec(search.offline_change(database, 'move'), {})
                self.assertEqual(db.execute('SELECT id,cwd,project_id,needs_history FROM threads ORDER BY id').fetchall(),
                                 [('timing-0001', 'second', 'two', None), ('timing-0002', 'second', 'two', 1)])
                with self.assertRaises(AssertionError):
                    exec(search.offline_change(database, 'move'), {})

    def test_the_only_two_matching_messages_are_in_separate_projects_and_one_precedes_two_pages(self):
        for size, history in [('small', False), ('large', False), ('large', True)]:
            with self.subTest(size=size, history=history), tempfile.TemporaryDirectory() as tmp:
                folders, rows = project_timing.fixture(size, tmp)
                database = str(Path(tmp) / 'store.sqlite')
                with closing(sqlite3.connect(database)) as db:
                    db.executescript('''
                        CREATE TABLE threads (id PRIMARY KEY,title,cwd,created_at,updated_at,
                                              title_by,harness_instance,harness_name,mode,model);
                        CREATE TABLE turns (thread_id,turn_number,message,answer,state,created_at,ended_at,
                                            PRIMARY KEY (thread_id, turn_number));
                    ''')
                    exec(search.seed_script(database, folders, rows, history=history), {})
                    saved = db.execute('''SELECT cwd,thread_id,turn_number,answer FROM threads JOIN turns ON id=thread_id
                                          WHERE message LIKE '%heron%' OR answer LIKE '%heron%' ORDER BY id''').fetchall()
                    self.assertEqual(len(saved), 2)
                    self.assertEqual(saved[0][:3], (folders[0], 'timing-0000', 2))
                    self.assertEqual(saved[1], (folders[1], 'timing-0001', 1, 'Another blue heron.'))
                    answer = saved[0][3]
                    if history:
                        self.assertGreater(answer.index(search.PASSAGE), 65536)
                        self.assertEqual(answer.lower().count('heron'), 1)
                        self.assertGreater(db.execute('SELECT sum(length(answer)) FROM turns').fetchone()[0], 8_000_000)
                    else:
                        self.assertEqual(answer, search.PASSAGE)
                    depth = 16 if history else 1
                    self.assertEqual(db.execute('SELECT count(*) FROM turns').fetchone()[0], 160 + depth * (len(rows) - 1))
                    self.assertFalse(db.execute("""SELECT 1 FROM turns WHERE message LIKE '%egret%'
                                                   OR answer LIKE '%egret%'""").fetchone())
                    projects = {folder: str(i) for i, folder in enumerate(folders)}
                    threads = [dict(thread=key, title=title, cwd=folder, project=projects[folder],
                                    turns=160 if index == 0 else depth, state='done')
                               for index, (key, title, folder, _) in enumerate(rows)]
                    search.verify(threads, rows, projects, history=history)
                    threads[0]['turns'] = 1
                    with self.assertRaises(AssertionError):
                        search.verify(threads, rows, projects, history=history)

    def test_search_timing_requires_an_idle_lever_with_valid_settings(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(search_timing.subprocess, 'Popen') as spawn, \
                patch.object(search_timing.subprocess, 'check_output') as ask:
            root = Path(tmp)
            (root / 'state').mkdir()
            surface = root / 'surface/search-fixture'
            (root / 'state/lever.log').write_text(f'start: process 42, listening: {surface},')
            child = spawn.return_value.__enter__.return_value
            child.pid = 42
            child.poll.return_value = None
            status = dict(reply='status', harness_started=False, settings_error='Unsupported version')
            ask.side_effect = [json.dumps(status), AssertionError('opened the store after a settings error')]
            with self.assertRaisesRegex(RuntimeError, 'Unsupported version'):
                search_timing.measure('lever', 'shell', 'small', root)
            self.assertEqual(json.loads((root / 'settings.json').read_text()), {'version': 8, 'instances': []})

    def test_measurements_need_both_scopes_and_the_exact_fixture(self):
        values = list(range(1000, 21000, 1000))
        data = dict(projects=2, threads=20, turns=179, text_bytes=8000, global_us=values,
                    scoped_us=list(reversed(values)), no_match_us=values)
        metrics = search_timing.summarize('small', data)
        for key in ('global_ms', 'scoped_ms', 'no_match_ms'):
            self.assertEqual(metrics[key], {'n': 20, 'median': 10.5, 'p95': 19, 'max': 20})
        for changes in [dict(projects=1), dict(threads=600), dict(global_us=values[:-1]),
                        dict(scoped_us=values + [1]), dict(scoped_us=[0] * 20), dict(global_us=[True] * 20),
                        dict(turns=20), dict(no_match_us=[]), dict(text_bytes=0)]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                search_timing.summarize('small', dict(data, **changes))

    def test_the_desktop_check_uses_the_disposable_drawer_and_first_fixture_folder(self):
        session = Mock()
        built = Mock()
        folders, rows = project_timing.fixture('small')
        projects = dict(zip(folders, ['one', 'two'], strict=True))
        threads = [dict(thread=key, title=title, cwd=folder, project=projects[folder],
                        turns=160 if index == 0 else 1, state='done')
                   for index, (key, title, folder, _) in enumerate(rows)]
        session.agent_view.return_value = dict(drawer_up=True, projects=[{}, {}], state=dict(
            connected=True, threads=threads, models_chosen=True, models=[dict(id='stub/stub-1')]))
        session.wait.side_effect = lambda _, probe: self.assertTrue(probe())
        with (patch.object(desktop_check, 'unlock_desktop') as unlock,
              patch.object(desktop_check, 'check_programs') as check,
              patch.object(search, 'StubModelSession') as factory,
              patch.object(project_timing, 'seed_store', return_value=(projects, threads)) as seed,
              patch.object(search, 'exercise') as exercise):
            desktop_check.ONLY['project-search'](session, built)
            stub = factory.return_value.__enter__.return_value
        unlock.assert_called_once_with(session)
        self.assertIn('crowbar-lever', check.call_args.args[2])
        factory.assert_called_once_with(session, tmp=project_timing.ROOT, seed_clipboard=False)
        stub.write_opencode_cfg.assert_called_once_with(include_spare=False)
        stub.refresh_lever_models.assert_called_once_with()
        self.assertEqual(seed.call_args.args[:2], (stub, folders))
        self.assertEqual(seed.call_args.args[2]('store'), search.seed_script('store', folders, rows))
        exercise.assert_called_once_with(stub, folders[0], 'one')
