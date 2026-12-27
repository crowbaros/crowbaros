from contextlib import closing, redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import Mock, call, patch

import project_timing as cli
from scenarios import project_timing as drawer


class Fixtures(unittest.TestCase):
    def test_each_guest_folder_gets_its_share_of_distinct_completed_threads(self):
        for size, counts in [('small', (2, 20)), ('large', (30, 600)), ('long', (1, 1))]:
            with self.subTest(size=size), tempfile.TemporaryDirectory() as tmp:
                folders, rows = drawer.fixture(size)
                self.assertEqual((len(folders), len(rows)), counts)
                self.assertEqual((folders, rows), drawer.fixture(size))
                self.assertTrue(all(folder.startswith('/tmp/crowbar-project-timing/') for folder in folders))
                database = tmp + '/store.sqlite'
                with closing(sqlite3.connect(database)) as db:
                    db.executescript('''
                        CREATE TABLE threads (id PRIMARY KEY,title,cwd,created_at,updated_at,
                                              title_by,harness_instance,harness_name,mode,model);
                        CREATE TABLE turns (thread_id,turn_number,message,answer,state,created_at,ended_at);
                        CREATE TABLE acts (id PRIMARY KEY,thread_id,turn_number,harness_call_id,kind,title,state,detail,seq,at);
                    ''')
                    script = drawer.seed_script(database, folders, rows, long=size == 'long').replace(drawer.ROOT, tmp)
                    exec(script, {})
                    done = db.execute("SELECT count(*) FROM turns WHERE state='done'").fetchone()[0]
                    self.assertEqual(done, 160 if size == 'long' else counts[1])
                    if size == 'long':
                        turns = db.execute("SELECT turn_number, count(*) FROM acts WHERE state='done' "
                                           "GROUP BY turn_number ORDER BY turn_number").fetchall()
                        self.assertEqual(turns, [(n, 8) for n in range(1, 161)])
                        self.assertIn('## Route 160', db.execute('SELECT answer FROM turns WHERE turn_number=160').fetchone()[0])
                    actual = db.execute('SELECT cwd,count(*) FROM threads GROUP BY cwd').fetchall()
                    self.assertEqual(actual, [(p.replace(drawer.ROOT, tmp), counts[1] // counts[0]) for p in folders])
                    self.assertTrue(all(Path(folder).is_dir() for folder, _ in actual))
                    with self.assertRaisesRegex(ValueError, 'empty lab'):
                        exec(drawer.seed_script(database, [], rows), {})

    def test_the_same_threads_have_only_their_own_project_or_none_on_the_baseline(self):
        folders, rows = drawer.fixture('small')
        projects = [dict(primary=path, name=Path(path).name, id=str(i)) for i, path in enumerate(folders)]
        threads = [dict(thread=tid, title=title, cwd=path, turns=1, state='done') for tid, title, path, _ in rows]
        stub = Mock(home='/home/person', person='person')

        def lever_store():
            self.assertNotEqual(stub.session.run.call_args, call('sv stop /var/service/crowbar-lever'))
            return '/home/person/store.sqlite'

        stub.lever_store.side_effect = lever_store

        def wait(name, probe):
            value = probe()
            if value is None:
                threads[0]['project'] = '0'
                value = probe()
            self.assertTrue(value, name)
            return value

        stub.session.wait.side_effect = wait

        def reply(request):
            return {'status': {'reply': 'status'}, 'list': {'threads': threads},
                    'open-project': {'reply': 'project-saved'}, 'projects': {'projects': projects}}[request['op']]

        stub.lever_surface.side_effect = reply
        self.assertEqual(drawer.seed(stub, 'small', True), (0, threads))
        self.assertEqual([c.args[0]['op'] for c in stub.lever_surface.call_args_list], ['status', 'status', 'list'])
        for i, thread in enumerate(threads):
            thread['project'] = str(i % len(folders))
        del threads[0]['project']
        self.assertEqual(drawer.seed(stub, 'small', False), (2, threads))
        self.assertEqual([c.args[0] for c in stub.lever_surface.call_args_list if c.args[0]['op'] == 'open-project'],
                         [{'op': 'open-project', 'path': path} for path in folders])
        threads[0]['project'] = '1'
        with self.assertRaisesRegex(AssertionError, 'membership'):
            drawer.seed(stub, 'small', False)
        projects[1]['id'] = '0'
        with self.assertRaisesRegex(AssertionError, 'distinct project'):
            drawer.seed(stub, 'small', False)


class Observations(unittest.TestCase):
    def test_warmup_and_stale_frames_do_not_count_as_results(self):
        for row in ['thread:timing-0000', 'project-heading:book']:
            for scroll in [False, True]:
                with self.subTest(row=row, scroll=scroll):
                    self.check_navigation(row, scroll)

    def check_navigation(self, row_id, scroll):
        session = Mock()
        current, stale, now = 'draft', None, 0

        def send(key):
            nonlocal current, stale
            stale = current
            current = {'l': 'list', 'wheel-down': 'scroll', 'n': 'draft', 'm': 'type', 'backspace': 'draft'}[key]

        def read():
            nonlocal stale, now
            now += .005
            frame, stale = stale or current, None
            return bytes([drawer.actions(True).index(frame)]) * 200

        def view():
            listed = current in ('list', 'scroll')
            row = {'id': row_id, 'y': 240 if current == 'list' else 200}
            return dict(drawer_up=True, draft='m' if current == 'type' else '',
                        state=dict(list_view=listed, connected=True, thread=None, turns=[]),
                        projects=[{'id': 'book'}] if row_id.startswith('project-heading:') else [],
                        controls=[row if listed else {'id': 'send'}])

        def wait(name, probe, **kwargs):
            result = probe() or probe()
            self.assertTrue(result, name)
            return result

        session.wait.side_effect = wait
        session.agent_view.side_effect = view
        session.tap.side_effect = send
        session.qmp.command.side_effect = lambda name, events: send(
            events[0]['data']['button'] if events[0]['type'] == 'btn' else events[1]['data']['key']['data'])
        with patch.object(drawer.interactions.time, 'monotonic', lambda: now):
            trace = drawer.exercise(session, read, 2, scroll)
        for samples in trace.values():
            self.assertEqual([s['polls_ms'] for s in samples], [[5, 10], [5, 10]])
        if scroll:
            self.assertEqual(trace['scroll'][0]['distance_px'], 40)
            captures = ['project-01-list', 'project-02-scroll', 'project-03-draft', 'project-04-type']
        else:
            self.assertNotIn('scroll', trace)
            session.qmp.pointer.assert_not_called()
            captures = ['project-01-list', 'project-02-draft', 'project-03-type']
        self.assertEqual([c.args[0] for c in session.capture.call_args_list], captures)

    def test_the_long_thread_opens_both_earlier_pages_then_returns_to_the_end(self):
        for project in ['book', None]:
            with self.subTest(project=project):
                self.check_long_thread(project)

    def check_long_thread(self, project):
        stub = Mock()
        stub.control = drawer.StubModelSession.control
        session = stub.session
        loaded = 0
        at_top = False

        def view():
            controls = [{'id': 'send'}]
            if loaded and at_top:
                controls.append({'id': 'earlier-turns' if loaded < 160 else 'newest'})
            elif loaded:
                controls.append({'id': 'burst:route-160-0', 'y': 610})
            return dict(draft='', controls=controls,
                        state=dict(list_view=False, thread='timing-0000' if loaded else None,
                                   turns=list(range(161 - loaded, 161))))

        def click(cid, **kwargs):
            nonlocal loaded, at_top
            if cid == 'project-disclosure:book':
                self.assertEqual(project, 'book')
            elif cid == 'thread:timing-0000':
                loaded = 64
            elif cid == 'earlier-turns':
                self.assertTrue(at_top)
                loaded = min(160, loaded + 64)
                at_top = loaded == 160
            else:
                self.assertEqual(cid, 'newest')
                self.assertEqual(loaded, 160)
                at_top = False

        def wheel(qmp, name):
            nonlocal at_top
            self.assertEqual(name, 'wheel-up')
            at_top = True

        def wait(name, probe, **kwargs):
            result = probe() or probe()
            self.assertTrue(result, name)
            return result

        session.agent_view.side_effect = view
        session.wait.side_effect = wait
        stub.click_control.side_effect = click
        with patch.object(drawer.interactions, 'button', wheel), patch.object(drawer.time, 'sleep'):
            drawer.open_long_thread(stub, project)
        heading = ['project-disclosure:book'] if project else []
        self.assertEqual([c.args[0] for c in stub.click_control.call_args_list],
                         heading + ['thread:timing-0000', 'earlier-turns', 'earlier-turns', 'newest'])

    def test_the_long_thread_must_be_fully_loaded_and_scroll_up_from_the_bottom(self):
        view = dict(state=dict(list_view=False, thread='timing-0000', turns=list(range(64))),
                    controls=[dict(id='send'), dict(id='burst:route-160-0', y=610)])
        self.assertEqual(drawer.long_rows(view), {})
        view['state']['turns'] = list(range(160))
        rows = drawer.long_rows(view)
        self.assertEqual(rows, {'burst:route-160-0': 610})
        view['controls'][1]['y'] += 46
        self.assertEqual(drawer.displacement(drawer.long_rows(view), rows), 46)
        view['state']['thread'] = 'other'
        self.assertEqual(drawer.long_rows(view), {})

    def test_chords_arrive_in_one_qmp_command(self):
        qmp = Mock()
        drawer.shortcut(qmp, 'l')
        qmp.command.assert_called_once()
        events = qmp.command.call_args.kwargs['events']
        self.assertEqual([(e['data']['key']['data'], e['data']['down']) for e in events],
                         [('ctrl', True), ('l', True), ('l', False), ('ctrl', False)])

    def test_only_ink_in_the_drawer_rows_and_message_box_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'display.ppm'
            path.write_bytes(b'P6\n1280 960\n255\n')
            with self.assertRaisesRegex(AssertionError, 'incomplete'):
                drawer.read_drawer(Mock(), path)
            pixels = bytearray(1280 * 960 * 3)
            for x, y in [(900, 225), (885, 850), (645, 850), (1250, 920), (900, 10)]:
                pixels[(y * 1280 + x) * 3 + 1] = 255
            with path.open('ab') as stream:
                stream.write(pixels)
            self.assertEqual(drawer.read_drawer(Mock(), path).count(1), 2)

    def test_folded_headings_can_fill_the_first_screen_before_any_thread(self):
        view = dict(state=dict(list_view=True), controls=[dict(id='project-heading:book', y=220),
                                                         dict(id='new-thread-in:book', y=220)])
        self.assertEqual(drawer.visible_rows(view), {'project-heading:book': 220})
        view['state']['list_view'] = False
        self.assertEqual(drawer.visible_rows(view), {})

    def test_an_unrelated_or_expanded_row_cannot_confirm_the_folded_fixture(self):
        view = dict(state=dict(list_view=True), projects=[dict(id='book')], controls=[])
        for key in ['project-heading:none', 'project-heading:other', 'thread:timing-0000']:
            with self.subTest(key=key):
                view['controls'] = [dict(id=key, y=220)]
                self.assertEqual(drawer.visible_rows(view), {})
        view['controls'] = [dict(id='project-heading:book', y=190), dict(id='thread:timing-0000', y=220)]
        self.assertEqual(drawer.visible_rows(view), {})
        view['controls'].pop()
        self.assertEqual(drawer.visible_rows(view), {'project-heading:book': 190})

    def test_a_replaced_or_stationary_row_does_not_confirm_a_scroll(self):
        before = {'one': 200, 'two': 280}
        self.assertEqual(drawer.displacement(before, {'two': 240}), 40)
        self.assertEqual(drawer.displacement(before, {'other': 100}), 0)
        self.assertEqual(drawer.displacement(before, {'one': 200, 'two': 240}), 0)

    def test_the_first_key_must_land_in_the_empty_composer(self):
        view = dict(state=dict(list_view=False, thread=None, turns=[]), controls=[dict(id='send')], draft='m')
        self.assertTrue(drawer.composer(view, 'm'))
        self.assertFalse(drawer.composer(view, 'mm'))
        view['state']['cwd'] = '/work/Book'
        self.assertFalse(drawer.composer(view, 'm'))
        view['state']['cwd'] = None
        view['state']['thread'] = 'timing-0001'
        self.assertFalse(drawer.composer(view, 'm'))


def report(offset=0, projects=0):
    trace = {key: [{'polls_ms': [5, 10 + offset]}, {'polls_ms': [5, 20 + offset]}] for key in drawer.actions(True)}
    for sample in trace['scroll']:
        sample['distance_px'] = 40
    return {'revision': 'abc', 'dirty': False, 'build': 'fresh', 'target': 'vm',
            'workload': cli.workload('small', 2), 'projects': projects, 'trace': trace,
            'idle': {'harness_starts': 0, 'model_requests': 0}}


class Reports(unittest.TestCase):
    def test_comparison_recomputes_statistics_and_baseline_variation_offline(self):
        after = report(4, 2) | {'revision': 'def', 'metrics': {'list_ms': {'median': 1000}}}
        with tempfile.TemporaryDirectory() as tmp, patch.object(cli.desktop_check, 'run_guest') as boot:
            paths = [Path(tmp) / name for name in ('before.json', 'after.json', 'repeat.json')]
            for path, data in zip(paths, [report(), after, report(2)]):
                path.write_text(json.dumps(data))
            args = ['compare', str(paths[0]), str(paths[1]), '--repeat', str(paths[2])]
            with redirect_stdout(io.StringIO()) as output:
                self.assertEqual(cli.main(args + ['--json']), 0)
            row = json.loads(output.getvalue())['metrics']['list_ms']
            self.assertEqual(row['after'], {'n': 2, 'median': 19, 'p95': 24, 'max': 24})
            self.assertEqual((row['median_delta'], row['p95_delta']), (4, 4))
            self.assertEqual((row['median_spread'], row['p95_spread']), (2, 2))
            with redirect_stdout(io.StringIO()) as output:
                cli.main(args)
            self.assertIn('baseline spread median=2.00 p95=2.00', output.getvalue())
            for invalid in [['--runs', '0'], ['--size', 'other'], ['compare', *args[1:3], '--repeat', args[1]]]:
                with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                    cli.main(invalid)
            boot.assert_not_called()

    def test_incompatible_or_incomplete_evidence_is_rejected(self):
        for bad in [{'build': 'reused'}, {'target': 'host'}, {'workload': cli.workload('large', 2)},
                    {'projects': 1}, {'idle': {'harness_starts': 1, 'model_requests': 0}},
                    {'idle': {'harness_starts': 0, 'model_requests': 1}}]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                cli.compare(report(), report(4, 2) | bad)
        for polls in [[], [0], [float('nan')], [10, 9]]:
            data = report()
            data['trace']['type'][0]['polls_ms'] = polls
            with self.subTest(polls=polls), self.assertRaises(ValueError):
                cli.summarize(data)
        data = report()
        data['trace']['scroll'][0]['distance_px'] = 46
        with self.assertRaisesRegex(ValueError, 'wheel distances'):
            cli.compare(report(), data)
        data['trace']['draft'].pop()
        with self.assertRaisesRegex(ValueError, 'incomplete draft'):
            cli.summarize(data)
        with self.assertRaisesRegex(ValueError, 'project setup'):
            cli.compare(report(), report(4, 2), report(2, 2))

    def test_long_thread_trials_only_time_typing_and_scrolling_and_require_the_same_turns(self):
        data = report(projects=1)
        data['workload'] = cli.workload('long', 2)
        data['trace'] = {name: data['trace'][name] for name in ('type', 'scroll')}
        metrics = cli.compare(data, data)['metrics']
        self.assertEqual(set(metrics), {'type_ms', 'scroll_ms', 'sample_interval_ms'})
        with patch.object(drawer, 'LONG_TURNS', 159), self.assertRaisesRegex(ValueError, 'invalid drawer workload'):
            cli.summarize(data)

    def test_keyboard_only_runs_are_comparable_only_with_each_other(self):
        data = report()
        data['workload']['scroll'] = False
        with self.assertRaisesRegex(ValueError, 'unexpected drawer actions'):
            cli.summarize(data)
        del data['trace']['scroll']
        self.assertNotIn('scroll_ms', cli.compare(data, data)['metrics'])
        with self.assertRaisesRegex(ValueError, 'same fixture'):
            cli.compare(report(), data)
