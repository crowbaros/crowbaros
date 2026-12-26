from contextlib import closing
from pathlib import Path
import json
import sqlite3
import tempfile
import unittest
from unittest.mock import Mock, patch

import desktop_check
from scenarios import project_archive as archive


class ProjectArchive(unittest.TestCase):
    def test_the_focused_check_uses_the_drawer_and_two_distinct_projects(self):
        session, built = Mock(), Mock()
        session.wait.side_effect = lambda _, probe: self.assertTrue(probe())
        session.agent_view.return_value = {'state': {'models_chosen': True, 'models': [{'id': 'stub/stub-1'}]}}
        with (patch.object(desktop_check, 'unlock_desktop') as unlock,
              patch.object(desktop_check, 'check_programs') as check,
              patch.object(archive.drafts, 'open_drawer'),
              patch.object(archive, 'StubModelSession') as factory,
              patch.object(archive.project_timing, 'seed_store') as seed,
              patch.object(archive, 'exercise') as exercise):
            stub = factory.return_value.__enter__.return_value
            stub.tmp = '/tmp/fixture'
            seed.return_value = ({'/tmp/fixture/Routes': 'one', '/tmp/fixture/News': 'two'}, [])
            desktop_check.ONLY['project-archive'](session, built)
        unlock.assert_called_once_with(session)
        self.assertIn('crowbar-lever', check.call_args.args[2])
        self.assertIn('crowbaros-shell', check.call_args.args[2])
        self.assertFalse(factory.call_args.kwargs['seed_clipboard'])
        exercise.assert_called_once_with(stub, 'one', 'two', '/tmp/fixture/News')

    def test_the_idle_project_has_no_wait_and_the_other_has_a_timer_and_a_separate_wait(self):
        with tempfile.TemporaryDirectory() as tmp:
            database = tmp + '/store.sqlite'
            folders = [tmp + '/Routes', tmp + '/News']
            with closing(sqlite3.connect(database)) as db:
                db.executescript('''
                    CREATE TABLE threads (id PRIMARY KEY,title,cwd,created_at,updated_at,title_by,harness_instance,harness_name,mode,model);
                    CREATE TABLE turns (thread_id,turn_number,message,answer,state,created_at,ended_at);
                    CREATE TABLE waits (id PRIMARY KEY,thread_id,kind,spec,what,repeat,next_at,created_at);
                ''')
                exec(archive.seed_script(database, folders), {})
                self.assertEqual(db.execute("SELECT id,cwd FROM threads ORDER BY id DESC").fetchall(),
                                 [(archive.IDLE, folders[0]), (archive.WATCH, folders[1])])
                waits = db.execute('SELECT thread_id,kind FROM waits ORDER BY id').fetchall()
                self.assertEqual(waits, [(archive.WATCH, 'time'), (archive.WATCH, 'notification_arrived')])
                clock = db.execute("SELECT spec FROM waits WHERE kind='time'").fetchone()[0]
                self.assertEqual(json.loads(clock), {'every': 3600, 'note': archive.WAIT_NOTE})
                spec = db.execute("SELECT spec FROM waits WHERE kind='notification_arrived'").fetchone()[0]
                self.assertEqual(json.loads(spec), {'app': 'Archive fixture news'})
                self.assertEqual(Path(folders[1], 'chapter.txt').read_text(), 'Chapter one')
                with self.assertRaisesRegex(ValueError, 'empty lab'):
                    exec(archive.seed_script(database, folders), {})

    def test_the_drawer_can_omit_empty_waits_and_list_other_threads(self):
        self.assertEqual(archive.drawer_waits({'state': {}}), [])
        clock = dict(thread=archive.WATCH, on='time', note=archive.WAIT_NOTE)
        waits = [dict(clock, thread=archive.IDLE), clock]
        self.assertEqual(archive.drawer_waits({'state': {'waits': waits}}), [clock])

    def test_both_holds_and_the_same_stopped_records_are_required_on_restore(self):
        for reason in (None, 'stop'):
            waits = [{'on': 'time', 'held': reason, 'note': archive.WAIT_NOTE},
                     {'on': 'notification_arrived', 'held': reason}]
            self.assertTrue(archive.held(waits, reason))
            self.assertFalse(archive.held([dict(waits[0], note=''), waits[1]], reason))
            self.assertFalse(archive.held(waits[:1], reason))
            self.assertFalse(archive.held([waits[0]] * 2, reason))
            self.assertFalse(archive.held([waits[0], dict(waits[1], held='passed')], reason))
        for archived in (False, True):
            first = dict(project='one', thread=archive.WATCH, turns=1, state='done', archived=archived)
            second = dict(first, state='stopped', thread='request')
            self.assertTrue(archive.saved([first, second], 'one', 'request', archived))
            for change in [dict(working=True), dict(waiting=True), dict(state='done'), dict(archived=not archived),
                           dict(turns=2), dict(thread='other'), dict(project='two')]:
                self.assertFalse(archive.saved([first, dict(second, **change)], 'one', 'request', archived))
