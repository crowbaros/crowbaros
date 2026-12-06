"""Tests for the exploratory run (`exploratory_run.py`) and for what keeps
the scored runs on the stub Model.

None of these boots a guest, calls a Model, or touches the host's keyring:
the guest, the drawer, and the keyring are fakes. The token they use is made
up here, and never a real one.
"""
import ast
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import desktop_session
import evidence
import exploratory_run as er
import guest
from scenarios import agent_threads

LAB = Path(__file__).resolve().parent
# A made-up token, shaped like none in particular.
TOKEN = 'lab-test-token-' + 'x7Q2' * 8


def keys_of(record):
    """Every key anywhere in a JSON value."""
    if isinstance(record, dict):
        return set(record) | {k for v in record.values() for k in keys_of(v)}
    if isinstance(record, list):
        return {k for v in record for k in keys_of(v)}
    return set()


class TheTokenComesFromTheRunnersEnvironment(unittest.TestCase):
    def test_the_token_is_read_from_the_labs_own_variable(self):
        self.assertEqual(er.read_token({er.TOKEN_ENV: f'  {TOKEN}\n'}), TOKEN)

    def test_a_run_without_the_variable_stops_and_says_how_to_make_one(self):
        with self.assertRaises(er.MissingToken) as raised:
            er.read_token({})
        self.assertIn(er.TOKEN_ENV, str(raised.exception))
        self.assertIn('claude setup-token', str(raised.exception))

    def test_a_token_claude_code_would_read_on_the_host_is_never_taken(self):
        # A person's own Claude Code token on the runner is theirs, not the lab's.
        with self.assertRaises(er.MissingToken):
            er.read_token({er.HARNESS_TOKEN_VAR: TOKEN})

    def test_a_value_with_characters_no_token_has_is_refused(self):
        # A token is letters, digits, and `-_.`: what JSON and a log write as is.
        with self.assertRaises(er.MissingToken):
            er.read_token({er.TOKEN_ENV: 'abc"def'})

    def test_a_value_of_more_than_one_line_is_refused(self):
        with self.assertRaises(er.MissingToken):
            er.read_token({er.TOKEN_ENV: 'one\ntwo'})


class TheTokenIsInNoLogOrFile(unittest.TestCase):
    def test_the_log_writes_the_token_nowhere_it_prints(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = er.RedactingLog(Path(tmp) / 'run.log', er.Redactor(TOKEN))
            from contextlib import redirect_stdout
            import io
            out = io.StringIO()
            with redirect_stdout(out):
                log.log(f'guest$ echo {TOKEN}')
                log.record('a check that quotes it', False, f'saw {TOKEN}')
            log.close()
            written = (Path(tmp) / 'run.log').read_text()
            self.assertNotIn(TOKEN, written)
            self.assertNotIn(TOKEN, out.getvalue())
            self.assertNotIn(TOKEN, json.dumps(log.results))
            self.assertIn(er.Redactor.MARK, written)

    def test_every_file_the_run_keeps_is_scrubbed_and_named(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'lever.log').write_text(f'env CLAUDE_CODE_OAUTH_TOKEN={TOKEN}\n')
            (root / 'deep').mkdir()
            (root / 'deep' / 'model.jsonl').write_bytes(b'\x00binary ' + TOKEN.encode() + b' tail')
            (root / 'clean.txt').write_text('nothing here\n')
            found = er.Redactor(TOKEN).scrub_tree(root)
            self.assertEqual(sorted(found), ['deep/model.jsonl', 'lever.log'])
            for path in root.rglob('*'):
                if path.is_file():
                    self.assertNotIn(TOKEN.encode(), path.read_bytes())
            self.assertEqual((root / 'clean.txt').read_text(), 'nothing here\n')

    def test_the_token_goes_to_the_keyring_on_standard_input_alone(self):
        store = er.keyring_command('crowbar', 'store')
        clear = er.keyring_command('crowbar', 'clear')
        self.assertIn('secret-tool store', store)
        self.assertIn('secret-tool clear', clear)
        for attribute in er.KEYRING_ATTRIBUTES:
            self.assertIn(attribute, store)
            self.assertIn(attribute, clear)
        self.assertNotIn(TOKEN, store + clear)

    def test_the_keyring_item_has_the_attributes_lever_looks_a_sensitive_value_up_by(self):
        source = (LAB.parents[1] / 'lever/src/keyring.rs').read_text()
        said = dict(re.findall(r'pub const (ATTR_\w+): &str = "([^"]+)";', source))
        self.assertEqual(er.KEYRING_ATTRIBUTES, (
            said['ATTR_OWNER_KEY'], said['ATTR_OWNER_VAL'],
            said['ATTR_INSTANCE_KEY'], er.INSTANCE_ID,
            said['ATTR_VARIABLE_KEY'], er.HARNESS_TOKEN_VAR))

    def test_lever_is_told_the_name_of_the_token_and_never_its_value(self):
        settings = er.lever_settings('/home/crowbar')
        text = json.dumps(settings)
        self.assertNotIn(TOKEN, text)
        claude = next(i for i in settings['instances'] if i['id'] == er.INSTANCE_ID)
        self.assertEqual(claude['kind'], 'claude-code')
        self.assertTrue(claude['enabled'])
        self.assertEqual(claude['sensitive_env'], [er.HARNESS_TOKEN_VAR])
        self.assertNotIn(er.HARNESS_TOKEN_VAR, claude.get('env', {}))
        # Nothing that would outrank the token, or turn it off, in Claude Code.
        for name in ('ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_BASE_URL'):
            self.assertNotIn(name, claude.get('env', {}))
        self.assertNotIn('--bare', claude.get('args', []))
        self.assertEqual(settings['new_thread']['instance'], er.INSTANCE_ID)
        self.assertEqual(settings['new_thread']['model'], er.MODEL)


class TheTasks(unittest.TestCase):
    def setUp(self):
        self.tasks = er.load_tasks(er.TASKS_PATH)

    def test_the_tasks_kept_in_the_lab_load(self):
        ids = [t['id'] for t in self.tasks]
        self.assertEqual(len(ids), len(set(ids)))
        self.assertGreaterEqual(len(ids), 4)

    def test_each_task_says_what_it_should_leave_behind(self):
        kinds = {leave['kind'] for t in self.tasks for leave in t['leaves']}
        for t in self.tasks:
            self.assertTrue(t['leaves'], t['id'])
        # The issue's examples: a snapshot, a file, a window in the Agent's
        # workspace, and the answer a shared window gives.
        self.assertLessEqual({'snapshot', 'file', 'window', 'answer'}, kinds)
        self.assertTrue(any(leave['kind'] == 'window' and leave.get('in_agent_workspace')
                            for t in self.tasks for leave in t['leaves']))

    def test_the_issues_kinds_of_task_are_there(self):
        asks = ' '.join(t['ask'].lower() for t in self.tasks)
        for words in ('window', 'install', 'workspace', 'snapshot'):
            self.assertIn(words, asks)
        self.assertTrue(any(t.get('person', {}).get('shares') for t in self.tasks))

    def test_every_ask_can_be_typed_through_qemu(self):
        for t in self.tasks:
            desktop_session.qmp_keys_for_text(t['ask'])

    def write(self, tasks):
        tmp = tempfile.NamedTemporaryFile('w', suffix='.json', delete=False)
        json.dump({'tasks': tasks}, tmp)
        tmp.close()
        self.addCleanup(os.unlink, tmp.name)
        return tmp.name

    def test_a_task_with_nothing_to_leave_is_refused(self):
        with self.assertRaises(er.TaskError):
            er.load_tasks(self.write([{'id': 'a', 'ask': 'hello', 'leaves': []}]))

    def test_an_unknown_kind_of_leave_is_refused(self):
        with self.assertRaises(er.TaskError):
            er.load_tasks(self.write([{'id': 'a', 'ask': 'hello', 'leaves': [{'kind': 'score'}]}]))

    def test_an_ask_qemu_cannot_type_is_refused(self):
        with self.assertRaises(er.TaskError):
            er.load_tasks(self.write([{'id': 'a', 'ask': 'tab\there',
                                       'leaves': [{'kind': 'answer', 'contains': 'x'}]}]))

    def test_no_step_kills_the_shell_that_runs_it(self):
        # `pkill -f PATTERN` matches the `sh -c` its step runs in unless the
        # pattern does not match the step's own text.
        for t in self.tasks:
            for step in t.get('setup', []) + t.get('teardown', []):
                for pattern in re.findall(r"pkill -f '([^']+)'", step['run']):
                    self.assertIsNone(re.search(pattern, step['run']), (t['id'], step['run']))

    def test_no_step_looks_for_a_process_by_a_name_the_kernel_cuts_short(self):
        # `pkill -x NAME` matches the process's name, which Linux keeps to
        # 15 characters: a longer one matches nothing.
        for t in self.tasks:
            for step in t.get('setup', []) + t.get('teardown', []):
                for name in re.findall(r'pkill (?:-\w+ )*-x (\S+)', step['run']):
                    self.assertLessEqual(len(name.strip('\'"')), 15, (t['id'], step['run']))

    def test_every_app_a_task_starts_names_the_window_to_wait_for(self):
        for t in self.tasks:
            for step in t.get('setup', []):
                if step['as'] == 'app':
                    self.assertTrue(step.get('window'), (t['id'], step))

    def test_minutes_that_are_not_a_number_are_refused(self):
        with self.assertRaises(er.TaskError):
            er.load_tasks(self.write([{'id': 'a', 'ask': 'hello', 'minutes': True,
                                       'leaves': [{'kind': 'answer', 'contains': 'x'}]}]))

    def test_a_window_to_wait_for_belongs_to_an_app_step(self):
        with self.assertRaises(er.TaskError):
            er.load_tasks(self.write([{'id': 'a', 'ask': 'hello',
                                       'setup': [{'as': 'root', 'run': 'true', 'window': 'x'}],
                                       'leaves': [{'kind': 'answer', 'contains': 'x'}]}]))

    def test_two_tasks_of_one_id_are_refused(self):
        task = {'id': 'a', 'ask': 'hello', 'leaves': [{'kind': 'answer', 'contains': 'x'}]}
        with self.assertRaises(er.TaskError):
            er.load_tasks(self.write([task, dict(task)]))


class FakeLooker:
    def __init__(self, answer='', files=None, windows=(), snapshots=(), commands=None):
        self._answer, self.files, self._windows = answer, files or {}, list(windows)
        self._snapshots, self.commands = list(snapshots), commands or {}

    def answer(self):
        return self._answer

    def file(self, path):
        return self.files.get(path)

    def windows(self):
        return self._windows

    def snapshots(self):
        return self._snapshots

    def command(self, run):
        return self.commands.get(run, 1)


class WhatATaskLeftBehind(unittest.TestCase):
    def test_each_kind_is_looked_for_and_said_found_or_not(self):
        leaves = [
            {'kind': 'answer', 'contains': 'heron'},
            {'kind': 'file', 'path': '~/.config/x.json', 'contains': 'light'},
            {'kind': 'window', 'app_id': 'com.crowbaros.Files', 'in_agent_workspace': True},
            {'kind': 'snapshot', 'label': 'lab-before'},
            {'kind': 'command', 'run': 'xbps-query tree'},
        ]
        looker = FakeLooker(
            answer='The word is Heron.',
            files={'~/.config/x.json': '{"theme":"dark"}'},
            windows=[{'class': 'com.crowbaros.Files', 'thread': 't1', 'title': 'Files', 'workspace': {'id': 0}}],
            snapshots=[{'label': 'lab-before'}],
            commands={'xbps-query tree': 0},
        )
        found = er.check_leaves(leaves, looker, thread='t1')
        self.assertEqual([f['seen'] for f in found], [True, False, True, True, True])
        self.assertEqual([f['expected'] for f in found], leaves)
        self.assertIn('dark', found[1]['found'])

    def test_a_window_on_the_persons_workspace_is_not_the_agents(self):
        looker = FakeLooker(windows=[{'class': 'com.crowbaros.Files', 'thread': None, 'title': 'Files'}])
        found = er.check_leaves([{'kind': 'window', 'app_id': 'com.crowbaros.Files', 'in_agent_workspace': True}],
                                looker, thread='t1')
        self.assertFalse(found[0]['seen'])
        self.assertIn("person's", found[0]['found'])

    def test_a_threads_window_moved_to_the_persons_workspace_is_not_in_the_agents(self):
        looker = FakeLooker(windows=[{'class': 'com.crowbaros.Files', 'thread': 't1', 'title': 'Files',
                                      'workspace': {'id': 3}}])
        found = er.check_leaves([{'kind': 'window', 'app_id': 'com.crowbaros.Files', 'in_agent_workspace': True}],
                                looker, thread='t1')
        self.assertFalse(found[0]['seen'])

    def test_a_look_that_fails_is_a_finding_and_not_a_crash(self):
        class Broken(FakeLooker):
            def snapshots(self):
                raise RuntimeError('crowbar snapshots exited 1')
        found = er.check_leaves([{'kind': 'snapshot', 'label': 'x'}], Broken(), thread='t1')
        self.assertFalse(found[0]['seen'])
        self.assertIn('exited 1', found[0]['found'])


class FakeVm:
    def __init__(self, work, stops=True, interrupted=False):
        self.work = Path(work)
        self.disk = self.work / 'disk.raw'
        self.disk.write_bytes(b'disk')
        self.stops = stops
        self.interrupted = interrupted
        self.up = True
        self.killed = False
        self.sigint_while_stopping = None

    def running(self):
        return self.up

    def stop(self):
        self.sigint_while_stopping = signal.getsignal(signal.SIGINT)
        if self.interrupted:
            raise KeyboardInterrupt
        if self.stops:
            self.up = False

    def kill(self):
        self.killed = True
        self.up = False

    def discard_disk(self):
        if self.up:
            return False
        self.disk.unlink(missing_ok=True)
        return True


class FakeDrawer:
    """A guest whose drawer, Fulcrum, and person behave as the shell's do.

    `turn` is the states the last turn goes through. A state with something
    waiting stays until the person answers it; any other moves on at the
    next look. As in the shell, only the first waiting request or share has
    controls ("Ask 1/N"), and a question has none: Alt and a digit picks that
    option of the question showing, a question with one answer then goes on
    by itself, and one that allows several, or takes typed words, goes on at
    Enter."""

    def __init__(self, work, turn, token_on_screen=False, clients=(), connected_after=0):
        self.work = Path(work)
        self.turn = list(turn)
        self.step = 0
        self.polls = 0
        self.looks = 0
        self.keys = []
        self.typed = []
        self.clicked = []
        self.captured = []
        self.ran = []
        self.token_on_screen = token_on_screen
        self.clients = list(clients)
        self.connected_after = connected_after
        self.drawer_up = False
        self.asks = 0
        self.results = []
        self.logged = []
        self.apps = {}
        self.question_at = 0
        self.question_answered = False
        self.stops = True
        self.stopped = False
        # A thread's ask, as Fulcrum holds it: `asks` have waited, and
        # `asks_taken` of them had the person's yes. A long ask takes a yes
        # only once End has scrolled it to its end.
        self.asks_taken = 0
        self.ask_is_long = False
        self.ask_at_its_end = False
        self.chords_ignored = 0

    # What the runner asks of a DesktopSession.
    def log(self, message):
        self.logged.append(message)

    def record(self, name, condition, detail=''):
        self.results.append({'name': name, 'passed': bool(condition), 'detail': detail})
        return bool(condition)

    def wait(self, name, probe, timeout=40):
        for _ in range(60):
            value = probe()
            if value:
                return value
        raise TimeoutError(name)

    def key(self, *keys):
        self.keys.append(keys)
        if keys == ('meta_l', 'spc'):
            self.drawer_up = not self.drawer_up
        if keys == ('end',):
            self.ask_at_its_end = True
        if keys == ('ctrl', 'alt', 'ret') and self.asks > self.asks_taken:
            if self.chords_ignored:
                self.chords_ignored -= 1
            elif self.ask_at_its_end or not self.ask_is_long:
                self.asks_taken = self.asks
                self.ask_at_its_end = False
        question = self.question()
        if question is None:
            return
        asked = question['questions'][self.question_at]
        if keys == ('alt', '1') and asked['options']:
            self.question_answered = True
            if not asked.get('multi_select'):
                self.next_question(question)
        elif keys == ('ret',) and self.question_answered:
            self.next_question(question)

    def question(self):
        """The question the drawer shows, if it is up and one waits first."""
        state = self.current() if self.drawer_up else None
        first = next((r for r in (state or {}).get('requests', []) if r['state'] == 'waiting'), None)
        return first if first and first.get('kind') == 'question' else None

    def next_question(self, question):
        self.question_at += 1
        self.question_answered = False
        if self.question_at == len(question['questions']):
            self.question_at = 0
            self.step = min(self.step + 1, len(self.turn) - 1)

    def type(self, text):
        if self.question() is not None:
            self.question_answered = True
        self.typed.append(text)

    def click(self, x, y):
        raise AssertionError('a control the shell places on the desktop is clicked with click_at')

    def click_at(self, x, y):
        self.clicked.append((x, y))
        hit = next((c for c in self.controls() if c['x'] <= x <= c['x'] + c['w'] and c['y'] <= y <= c['y'] + c['h']),
                   None)
        if hit is not None:
            self.step = min(self.step + 1, len(self.turn) - 1)

    def click_v1(self, x, y):
        raise AssertionError('click_v1 is for a desktop with a second display plugged in')

    def capture(self, name, head=0):
        self.captured.append(name)
        (self.work / f'{name}.png').write_bytes(b'\x89PNG fake')

    def run(self, command, timeout=20):
        self.ran.append(command)
        if '"op": "stop"' in command and self.stops:
            self.stopped = True
        for app_id, needle in self.apps.items():
            if needle in command:
                self.clients.append({'class': app_id, 'thread': None, 'title': app_id})
        return ''

    def person(self):
        return 'crowbar', '/home/crowbar'

    def count(self, text, log='/var/log/crowbar-compositor.log'):
        return self.asks

    def snapshot(self):
        return {'clients': list(self.clients), 'active': {}}

    def current(self):
        if self.stopped:
            return {'state': {'kind': 'stopped'}, 'answer': ''}
        return self.turn[self.step] if self.typed and self.turn else None

    def controls(self):
        state = self.current()
        if not state:
            return []
        for r in state.get('requests', []):
            if r['state'] != 'waiting':
                continue
            if r.get('kind') == 'question':
                return []
            return [{'id': f"answer:{r['request']}:{a['answer']}", 'x': 10, 'y': 10 + 20 * n, 'w': 10, 'h': 10}
                    for n, a in enumerate(r['answers'])]
        for r in state.get('share_requests', []):
            if r['state'] == 'waiting':
                return [{'id': f"share-answer:{r['request']}:{a}", 'x': 50, 'y': 10 + 20 * n, 'w': 10, 'h': 10}
                        for n, a in enumerate(('once', 'allowance', 'no'))]
        return []

    def agent_view(self):
        self.looks += 1
        if self.typed:
            self.polls += 1
        state = self.current()
        waiting = state and (any(r['state'] == 'waiting' for r in state.get('requests', []))
                             or any(r['state'] == 'waiting' for r in state.get('share_requests', [])))
        turns = [state] if state else []
        controls = list(self.controls()) if self.drawer_up else []
        connected = self.looks > self.connected_after
        if connected and self.drawer_up and not self.typed:
            controls.append({'id': 'send', 'x': 0, 'y': 0, 'w': 1, 'h': 1})
        if self.token_on_screen and turns:
            turns = [dict(turns[-1], answer=turns[-1].get('answer', '') + f' {TOKEN}')]
        view = {'drawer_up': self.drawer_up, 'controls': controls,
                'state': {'list_view': False, 'connected': connected,
                          'thread': 't1' if self.typed else None, 'model': er.MODEL, 'turns': turns}}
        if self.asks > self.asks_taken:
            view['state']['ask_threads'] = ['t1']
        if state and not waiting:
            self.step = min(self.step + 1, len(self.turn) - 1)
        return view


def done(answer='The word is heron.'):
    return {'state': {'kind': 'done'}, 'answer': answer}


def working():
    return {'state': {'kind': 'working'}, 'answer': ''}


def request(rid, answers=('once', 'always', 'no'), kind='command', detail='ls', questions=()):
    return dict({'request': rid, 'state': 'waiting', 'kind': kind, 'detail': detail,
                 'answers': [{'answer': a} for a in answers]},
                **({'questions': list(questions)} if questions else {}))


def question(qid, options=('One', 'Two'), several=False):
    return {'id': qid, 'prompt': f'{qid}?', 'multi_select': several,
            'options': [{'id': o.lower(), 'label': o} for o in options]}


def asking(*requests, shares=()):
    return {'state': {'kind': 'working'}, 'answer': '', 'requests': list(requests),
            'share_requests': list(shares)}


class DrivingATask(unittest.TestCase):
    def task(self, **extra):
        return dict({'id': 'read-word', 'ask': 'what word does the window show',
                     'leaves': [{'kind': 'answer', 'contains': 'heron'}], 'minutes': 1}, **extra)

    def drive(self, drawer, task=None, **kw):
        task = task or self.task()
        return er.drive_task(drawer, task, er.Redactor(TOKEN), poll=0, sleep=lambda seconds: None, **kw)

    def test_the_ask_is_typed_into_a_new_thread_and_the_turn_is_followed_to_its_end(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working(), working(), done()])
            record = self.drive(drawer)
            self.assertEqual(drawer.typed, ['what word does the window show'])
            self.assertIn(('ctrl', 'n'), drawer.keys)
            self.assertEqual(record['asked'], 'what word does the window show')
            self.assertEqual(record['turn_end'], 'done')
            self.assertEqual(record['thread'], 't1')
            self.assertEqual(record['model'], er.MODEL)
            self.assertEqual(record['found'][0]['seen'], True)
            self.assertTrue(record['shots'])
            for shot in record['shots']:
                self.assertTrue((Path(tmp) / shot).exists(), shot)

    def test_a_record_holds_exactly_the_keys_the_findings_document(self):
        with tempfile.TemporaryDirectory() as tmp:
            record = self.drive(FakeDrawer(tmp, [done()]))
            self.assertEqual(set(record), set(er.TASK_RECORD_KEYS))

    def test_the_ask_waits_for_the_drawer_to_be_connected_and_ready(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [done()], connected_after=5)
            self.drive(drawer)
            self.assertEqual(drawer.typed, ['what word does the window show'])
            self.assertGreater(drawer.looks, 5)

    def test_the_drawer_is_summoned_afresh_so_it_has_the_keyboard_and_put_away_after(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [done()])
            drawer.drawer_up = True
            self.drive(drawer)
            first_new = drawer.keys.index(('ctrl', 'n'))
            self.assertEqual(drawer.keys[:2], [('meta_l', 'spc'), ('meta_l', 'spc')])
            self.assertLess(1, first_new)
            self.assertFalse(drawer.drawer_up)

    def test_an_app_a_task_starts_is_started_by_the_launcher_and_waited_for(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [done()])
            drawer.apps = {'lab-word': 'foot --app-id lab-word'}
            task = self.task(setup=[{'as': 'app', 'run': 'foot --app-id lab-word', 'window': 'lab-word'}])
            self.drive(drawer, task=task)
            started = next(c for c in drawer.ran if 'foot --app-id lab-word' in c)
            self.assertIn('/usr/local/bin/crowbar-launcher as-app', started)
            self.assertIn('setsid -f', started)

    def test_a_window_that_never_opens_breaks_the_task_before_its_ask(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [done()])
            task = self.task(setup=[{'as': 'app', 'run': 'foot', 'window': 'never'}])
            record = self.drive(drawer, task=task)
            self.assertEqual(drawer.typed, [])
            self.assertIn('never', record['error'])

    def test_the_person_says_yes_to_a_request_and_a_share(self):
        with tempfile.TemporaryDirectory() as tmp:
            share = {'request': 's1', 'state': 'waiting', 'kind': 'see_window', 'label': 'Word of the day',
                     'target': 'window:abc'}
            drawer = FakeDrawer(tmp, [asking(request('r1')), asking(shares=[share]), done()])
            record = self.drive(drawer)
            self.assertEqual(drawer.clicked, [(15, 15), (55, 15)])
            self.assertEqual([(r['kind'], r['answered']) for r in record['requests']],
                             [('command', 'once'), ('see_window', 'once')])
            self.assertEqual(record['requests'][1]['detail'], 'Word of the day')

    def test_a_request_is_answered_before_a_share_that_waits_with_it(self):
        # The shell queues a turn's requests before its shares and draws only
        # the first: the share's controls come once the request is answered.
        with tempfile.TemporaryDirectory() as tmp:
            share = {'request': 's1', 'state': 'waiting', 'kind': 'see_window', 'label': 'Word of the day',
                     'target': 'window:abc'}
            answered = dict(request('r1'), state='answered')
            drawer = FakeDrawer(tmp, [asking(request('r1'), shares=[share]), asking(answered, shares=[share]),
                                      done()])
            record = self.drive(drawer)
            self.assertIsNone(record['error'])
            self.assertEqual([(r['kind'], r['answered']) for r in record['requests']],
                             [('command', 'once'), ('see_window', 'once')])
            self.assertEqual(record['turn_end'], 'done')

    def test_two_requests_at_once_are_answered_one_after_the_other(self):
        # The drawer draws one waiting request at a time ("Ask 1/N").
        with tempfile.TemporaryDirectory() as tmp:
            r2 = request('r2')
            answered_r1 = dict(request('r1'), state='answered')
            drawer = FakeDrawer(tmp, [asking(request('r1'), r2), asking(answered_r1, r2), done()])
            record = self.drive(drawer)
            self.assertIsNone(record['error'])
            self.assertEqual(len(record['requests']), 2)
            self.assertEqual(record['turn_end'], 'done')

    def ask_questions(self, tmp, *questions):
        asked = request('q1', answers=('reply', 'no'), kind='question', detail='Which one?', questions=questions)
        drawer = FakeDrawer(tmp, [asking(asked), done()])
        return drawer, self.drive(drawer)

    def test_each_question_is_answered_with_its_first_option_from_the_keyboard(self):
        # The shell records no control for a question's options, so no click
        # can find one: Alt+1 picks the first option of the question showing.
        with tempfile.TemporaryDirectory() as tmp:
            drawer, record = self.ask_questions(tmp, question('first'), question('second'))
            self.assertIsNone(record['error'])
            self.assertEqual(drawer.clicked, [])
            self.assertEqual(drawer.keys.count(('alt', '1')), 2)
            self.assertEqual(record['requests'], [{'kind': 'question', 'detail': 'Which one?',
                                                   'answered': 'the first option of each question'}])
            self.assertEqual(record['turn_end'], 'done')

    def test_a_question_that_allows_several_answers_goes_on_at_enter(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer, record = self.ask_questions(tmp, question('which', several=True))
            self.assertIsNone(record['error'])
            at = drawer.keys.index(('alt', '1'))
            self.assertEqual(drawer.keys[at + 1], ('ret',))
            self.assertEqual(record['turn_end'], 'done')

    def test_a_question_with_no_options_is_answered_in_words(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer, record = self.ask_questions(tmp, question('why', options=()))
            self.assertIsNone(record['error'])
            self.assertEqual(drawer.typed[1:], [er.WORDS_FOR_A_QUESTION])
            self.assertEqual(record['turn_end'], 'done')

    def test_a_turn_that_runs_out_of_time_is_stopped_before_its_teardown(self):
        # A turn left running would go on changing the guest under the next task.
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working()])
            task = self.task(teardown=[{'as': 'root', 'run': 'xbps-remove -y tree'}])
            record = self.drive(drawer, task, clock=iter(range(0, 10 ** 6, 30)).__next__)
            self.assertEqual(record['turn_end'], 'timed out')
            self.assertIsNone(record['error'])
            stop = next(n for n, c in enumerate(drawer.ran) if '"op": "stop"' in c)
            self.assertIn('"thread": "t1"', drawer.ran[stop])
            self.assertLess(stop, drawer.ran.index('xbps-remove -y tree'))

    def test_a_task_that_breaks_while_its_turn_runs_stops_the_turn_before_its_teardown(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working()])
            original = drawer.capture

            def capture(name, head=0):
                if drawer.typed:
                    raise RuntimeError('no capture')
                original(name, head)
            drawer.capture = capture
            task = self.task(teardown=[{'as': 'root', 'run': 'xbps-remove -y tree'}])
            record = self.drive(drawer, task)
            self.assertIn('no capture', record['error'])
            stop = next(n for n, c in enumerate(drawer.ran) if '"op": "stop"' in c)
            self.assertLess(stop, drawer.ran.index('xbps-remove -y tree'))

    def test_a_task_whose_turn_ended_asks_lever_to_stop_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working(), done()])
            self.drive(drawer)
            self.assertFalse([c for c in drawer.ran if '"op": "stop' in c])

    def test_a_turn_that_will_not_stop_ends_the_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working()])
            drawer.stops = False
            with self.assertRaises(er.TurnWouldNotStop) as raised:
                er.drive_task(drawer, self.task(), er.Redactor(TOKEN), poll=0, sleep=lambda seconds: None,
                              clock=iter(range(0, 10 ** 6, 30)).__next__)
            self.assertEqual(raised.exception.record['turn_end'], 'timed out')
            self.assertIn('did not stop', raised.exception.record['error'])


    def test_a_request_with_no_answers_is_a_finding_and_not_a_crash(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [asking(request('r1', answers=()))])
            record = self.drive(drawer, clock=iter(range(0, 10 ** 6, 30)).__next__)
            self.assertIsNone(record['error'])
            self.assertEqual(record['turn_end'], 'timed out')
            self.assertEqual(record['requests'][0]['answered'], None)

    def test_the_person_says_yes_to_a_thread_ask_with_the_confirm_chord(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working(), working(), done()])
            original = drawer.agent_view

            def view():
                if drawer.polls == 1:
                    drawer.asks = 1
                return original()
            drawer.agent_view = view
            record = self.drive(drawer)
            self.assertIn(('ctrl', 'alt', 'ret'), drawer.keys)
            self.assertEqual(record['asks'], 1)

    def with_an_ask(self, tmp, **how):
        drawer = FakeDrawer(tmp, [working(), working(), working(), working(), done()])
        for name, value in how.items():
            setattr(drawer, name, value)
        original = drawer.agent_view

        def view():
            if drawer.polls == 1:
                drawer.asks = 1
            return original()
        drawer.agent_view = view
        return drawer

    def test_a_long_ask_is_scrolled_to_its_end_before_the_yes(self):
        # Fulcrum takes a yes only once the whole act has shown.
        with tempfile.TemporaryDirectory() as tmp:
            drawer = self.with_an_ask(tmp, ask_is_long=True)
            record = self.drive(drawer)
            self.assertLess(drawer.keys.index(('end',)), drawer.keys.index(('ctrl', 'alt', 'ret')))
            self.assertEqual(record['asks'], 1)
            self.assertEqual(drawer.asks_taken, 1)

    def test_a_yes_fulcrum_did_not_take_is_not_counted_and_is_given_again(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = self.with_an_ask(tmp, chords_ignored=1)
            record = self.drive(drawer)
            self.assertEqual(drawer.keys.count(('ctrl', 'alt', 'ret')), 2)
            self.assertEqual(record['asks'], 1)

    def test_the_drawer_is_up_when_the_person_says_yes_to_an_ask(self):
        # A thread's ask never brings the drawer up; the yes is given over it.
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working(), working(), done()])
            original = drawer.agent_view
            up_at_yes = []

            def view():
                if drawer.polls == 1:
                    drawer.asks = 1
                    drawer.drawer_up = False
                return original()
            drawer.agent_view = view
            original_key = drawer.key

            def key(*keys):
                if keys == ('ctrl', 'alt', 'ret'):
                    up_at_yes.append(drawer.drawer_up)
                original_key(*keys)
            drawer.key = key
            self.drive(drawer)
            self.assertEqual(up_at_yes, [True])

    def test_a_turn_that_never_ends_is_a_finding(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [working()])
            record = self.drive(drawer, clock=iter(range(0, 10 ** 6, 30)).__next__)
            self.assertEqual(record['turn_end'], 'timed out')

    def test_a_task_that_breaks_is_recorded_and_its_teardown_still_runs(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [done()])

            def broken(name):
                raise RuntimeError('screendump failed')
            drawer.capture = broken
            task = self.task(teardown=[{'as': 'root', 'run': 'xbps-remove -y tree'}])
            record = self.drive(drawer, task=task)
            self.assertIn('screendump failed', record['error'])
            self.assertIn('xbps-remove -y tree', drawer.ran)

    def test_no_shot_is_kept_while_the_drawer_shows_the_token(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [done()], token_on_screen=True)
            record = self.drive(drawer)
            self.assertEqual(drawer.captured, [])
            self.assertEqual(record['shots'], [])
            self.assertTrue(record['shots_withheld'])
            self.assertNotIn(TOKEN, json.dumps(record))

    def test_what_a_look_found_never_holds_the_token(self):
        with tempfile.TemporaryDirectory() as tmp:
            drawer = FakeDrawer(tmp, [done()])

            class Guest:
                def ssh(self, command, check=True, timeout=120, user='root', input=None):
                    return subprocess.CompletedProcess([], 0, f'{{"token": "{TOKEN}"}}', '')
            drawer.guest = Guest()
            task = self.task(leaves=[{'kind': 'file', 'path': '~/x.json', 'contains': 'light'}])
            record = self.drive(drawer, task=task)
            self.assertNotIn(TOKEN, json.dumps(record))
            self.assertIn(er.Redactor.MARK, record['found'][0]['found'])


class TheFindings(unittest.TestCase):
    def record(self):
        return {'id': 'read-word', 'asked': 'what word', 'should_leave': [{'kind': 'answer', 'contains': 'heron'}],
                'found': [{'expected': {'kind': 'answer', 'contains': 'heron'}, 'seen': False, 'found': 'no'}],
                'thread': 't1', 'model': er.MODEL, 'answer': 'I could not read it', 'turn_end': 'done',
                'requests': [], 'asks': 0, 'shots': ['shots/read-word-1-asked.png'], 'shots_withheld': [],
                'error': None, 'seconds': 12}

    def test_findings_are_written_as_json_and_markdown_with_no_score(self):
        with tempfile.TemporaryDirectory() as tmp:
            findings = er.Findings(Path(tmp), {'revision': 'abc', 'harness_version': '2.1.400'})
            findings.add(self.record())
            path = findings.write()
            data = json.loads(path.read_text())
            self.assertEqual(data['format'], er.FINDINGS_FORMAT)
            self.assertFalse(data['run']['scored'])
            self.assertEqual(data['run']['model'], er.MODEL)
            self.assertEqual(data['tasks'][0]['id'], 'read-word')
            for key in ('score', 'passed', 'failed', 'result', 'results'):
                self.assertNotIn(key, keys_of(data))
            markdown = (Path(tmp) / 'findings.md').read_text()
            self.assertIn('read-word', markdown)
            self.assertIn('shots/read-word-1-asked.png', markdown)
            self.assertNotRegex(markdown.lower(), r'\bscore\b|\bpassed\b')

    def test_nothing_written_holds_the_token_whatever_a_record_holds(self):
        with tempfile.TemporaryDirectory() as tmp:
            findings = er.Findings(Path(tmp), {'stopped': f'Lever said {TOKEN}'}, er.Redactor(TOKEN))
            record = self.record()
            record['found'][0]['found'] = f'a file holding {TOKEN}'
            findings.add(record)
            findings.write()
            for name in ('findings.json', 'findings.md'):
                text = (Path(tmp) / name).read_text()
                self.assertNotIn(TOKEN, text)
                self.assertIn(er.Redactor.MARK, text)


class TheRunEnds(unittest.TestCase):
    def test_a_signed_in_runs_disk_is_never_kept_even_when_a_task_failed(self):
        with tempfile.TemporaryDirectory() as tmp:
            vm = FakeVm(tmp)
            log = er.RedactingLog(Path(tmp) / 'run.log', er.Redactor(TOKEN))
            er.finish(vm, log, er.Redactor(TOKEN))
            log.close()
            self.assertFalse(vm.disk.exists())

    def test_a_guest_that_will_not_stop_is_killed_and_its_disk_deleted(self):
        with tempfile.TemporaryDirectory() as tmp:
            vm = FakeVm(tmp, stops=False)
            log = er.RedactingLog(Path(tmp) / 'run.log', er.Redactor(TOKEN))
            er.finish(vm, log, er.Redactor(TOKEN))
            log.close()
            self.assertTrue(vm.killed)
            self.assertFalse(vm.disk.exists())

    def test_an_interrupt_while_the_guest_stops_still_kills_it_and_deletes_its_disk(self):
        with tempfile.TemporaryDirectory() as tmp:
            vm = FakeVm(tmp, interrupted=True)
            log = er.RedactingLog(Path(tmp) / 'run.log', er.Redactor(TOKEN))
            er.finish(vm, log, er.Redactor(TOKEN))
            log.close()
            self.assertTrue(vm.killed)
            self.assertFalse(vm.disk.exists())

    def test_ctrl_c_is_held_off_while_the_guest_stops_and_its_disk_goes(self):
        with tempfile.TemporaryDirectory() as tmp:
            vm = FakeVm(tmp)
            before = signal.getsignal(signal.SIGINT)
            log = er.RedactingLog(Path(tmp) / 'run.log', er.Redactor(TOKEN))
            er.finish(vm, log, er.Redactor(TOKEN))
            log.close()
            self.assertIs(vm.sigint_while_stopping, signal.SIG_IGN)
            self.assertIs(signal.getsignal(signal.SIGINT), before)

    def test_the_run_directory_is_scrubbed_and_where_the_token_was_is_said(self):
        with tempfile.TemporaryDirectory() as tmp:
            vm = FakeVm(tmp)
            (Path(tmp) / 'lever.log').write_text(f'oops {TOKEN}\n')
            log = er.RedactingLog(Path(tmp) / 'run.log', er.Redactor(TOKEN))
            leaked = er.finish(vm, log, er.Redactor(TOKEN))
            log.close()
            self.assertEqual(leaked, ['lever.log'])
            self.assertNotIn(TOKEN, (Path(tmp) / 'lever.log').read_text())

    def test_the_last_capture_is_not_kept_while_the_drawer_shows_the_token(self):
        for view, kept in ((lambda: {'state': {'turns': [{'answer': TOKEN}]}}, False),
                           (lambda: (_ for _ in ()).throw(RuntimeError('shell gone')), False),
                           (lambda: {'state': {'turns': [{'answer': 'fine'}]}}, True)):
            with tempfile.TemporaryDirectory() as tmp:
                captured = []

                class Guest:
                    def ssh(self, command, check=True, timeout=120, user='root', input=None):
                        return subprocess.CompletedProcess([], 0, 'log text', '')

                class Session:
                    work = Path(tmp)
                    guest = Guest()
                    devices = object()
                    agent_view = staticmethod(view)

                    def capture(self, name, head=0):
                        captured.append(name)

                    def log(self, message):
                        pass
                er.diagnose(Session(), er.Redactor(TOKEN))
                self.assertEqual(bool(captured), kept)
                self.assertTrue((Path(tmp) / 'lever.log').exists())

    def test_the_token_goes_in_only_once_the_keyring_is_unlocked(self):
        for log, unlocked in (('KEYRING unlocked\n', True), ('KEYRING stayed locked: no\n', False)):
            class Guest:
                def ssh(self, command, check=True, timeout=120, user='root', input=None):
                    return subprocess.CompletedProcess([], 0, log, '')

            class Session:
                guest = Guest()

                def wait(self, name, probe, timeout=40):
                    value = probe()
                    if not value:
                        raise TimeoutError(name)
                    return value
            if unlocked:
                er.wait_keyring_unlocked(Session())
            else:
                with self.assertRaises(er.NotSignedIn):
                    er.wait_keyring_unlocked(Session())

    def test_the_run_stops_before_building_when_there_is_no_token(self):
        calls = []
        code = er.main([], environ={}, preflight=lambda: calls.append('preflight'))
        self.assertEqual(code, 2)
        self.assertEqual(calls, [])


class MainVm(FakeVm):
    revision = 'abc'
    dirty = False
    deletes = True

    def devices(self, layout=None):
        return None

    def discard_disk(self):
        return super().discard_disk() if self.deletes else False


class TheWholeRun(unittest.TestCase):
    """main(), with the guest and every step in it faked."""

    def run_main(self, deletes=True, **steps):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        work = Path(tmp.name)
        calls = []
        vm = MainVm(work)
        vm.deletes = deletes

        class Guest:
            @staticmethod
            def create(runs_dir, name):
                return vm

        def step(name, result=None):
            def run(*args, **kwargs):
                calls.append(name)
                behaviour = steps.get(name)
                if isinstance(behaviour, BaseException):
                    raise behaviour
                if callable(behaviour):
                    return behaviour(*args, **kwargs)
                return result
            return run
        defaults = {'bring_up': None, 'install_claude_code': '2.1.400', 'set_up_lever': None,
                    'give_token': None, 'restart_lever': None,
                    'instance_ready': {'state': 'signed-in', 'version': '2.1.400'},
                    'take_token': True, 'diagnose': None}
        patches = [patch.object(er, 'SignedInGuest', Guest)]
        patches += [patch.object(er, name, step(name, result)) for name, result in defaults.items()]
        patches.append(patch.object(er, 'drive_task', step('drive_task', None)))
        steps.setdefault('drive_task', lambda session, task, redactor: dict(
            {k: None for k in er.TASK_RECORD_KEYS}, id=task['id'], asked=task['ask'],
            should_leave=task['leaves'], found=[], requests=[], asks=0, shots=[], shots_withheld=[], seconds=0))
        for p in patches:
            p.start()
            self.addCleanup(p.stop)
        error = None
        try:
            code = er.main(['--only', 'take-a-snapshot'], environ={er.TOKEN_ENV: TOKEN}, preflight=lambda: None)
        except BaseException as raised:  # noqa: B902 - a test of what main lets through
            code, error = None, raised
        findings = json.loads((work / 'findings.json').read_text()) if (work / 'findings.json').exists() else None
        return code, error, calls, vm, findings, work

    def assert_nothing_holds_the_token(self, work):
        for path in work.rglob('*'):
            if path.is_file():
                self.assertNotIn(TOKEN.encode(), path.read_bytes(), path.name)

    def test_a_run_that_goes_well_gives_the_token_back_and_keeps_no_disk(self):
        code, error, calls, vm, findings, work = self.run_main()
        self.assertEqual((code, error), (0, None))
        self.assertEqual(calls.count('drive_task'), 1)
        self.assertLess(calls.index('give_token'), calls.index('take_token'))
        self.assertFalse(vm.disk.exists())
        self.assertIs(findings['run']['scored'], False)
        self.assertEqual(findings['run']['harness_version'], '2.1.400')
        self.assert_nothing_holds_the_token(work)

    def test_a_run_whose_turn_would_not_stop_keeps_the_tasks_record_and_ends_there(self):
        record = dict({k: None for k in er.TASK_RECORD_KEYS}, id='take-a-snapshot', asked='x', should_leave=[],
                      found=[], requests=[], asks=0, shots=[], shots_withheld=[], seconds=0,
                      turn_end='timed out', error='the turn did not stop when asked')
        code, error, calls, vm, findings, work = self.run_main(drive_task=er.TurnWouldNotStop(record))
        self.assertEqual(code, 1)
        self.assertIsNone(error)
        self.assertEqual([t['id'] for t in findings['tasks']], ['take-a-snapshot'])
        self.assertIn('take-a-snapshot', findings['run']['stopped'])
        self.assertIn('did not stop', findings['run']['stopped'])
        self.assertFalse(vm.disk.exists())

    def test_a_run_lever_will_not_sign_in_stops_before_its_tasks_and_says_why(self):
        code, error, calls, vm, findings, work = self.run_main(
            instance_ready=er.NotSignedIn(f'Lever holds the Claude Code instance locked; Lever said {TOKEN}'))
        self.assertEqual(code, 1)
        self.assertNotIn('drive_task', calls)
        self.assertIn('take_token', calls)
        self.assertIn('locked', findings['run']['stopped'])
        self.assertFalse(vm.disk.exists())
        self.assert_nothing_holds_the_token(work)

    def test_a_token_store_that_breaks_partway_is_still_cleared(self):
        code, error, calls, vm, findings, work = self.run_main(give_token=RuntimeError('ssh timed out'))
        self.assertEqual(code, 1)
        self.assertIn('take_token', calls)
        self.assertFalse(vm.disk.exists())

    def test_a_second_interrupt_while_collecting_diagnostics_still_deletes_the_disk(self):
        code, error, calls, vm, findings, work = self.run_main(diagnose=KeyboardInterrupt())
        self.assertIsInstance(error, KeyboardInterrupt)
        self.assertFalse(vm.disk.exists())
        self.assert_nothing_holds_the_token(work)

    def test_a_disk_that_cannot_be_deleted_fails_the_run(self):
        code, error, calls, vm, findings, work = self.run_main(deletes=False)
        self.assertEqual(code, 1)
        self.assertIn('disk', findings['run']['stopped'])


class GivingTheTokenToLever(unittest.TestCase):
    """Lever reads the token from the keyring as it starts Claude Code. While
    it holds the instance locked it cannot, and the run says so and stops."""

    def session(self, state, in_keyring=(er.HARNESS_TOKEN_VAR,)):
        sent = []

        class Guest:
            def ssh(self, command, check=True, timeout=120, user='root', input=None):
                sent.append((command, input))
                if 'check-instances' in command:
                    reply = {'reply': 'instances', 'instances': [
                        {'id': er.INSTANCE_ID, 'kind': 'claude-code', 'state': state,
                         'state_detail': 'Keyring is locked.' if state == 'locked' else None,
                         'sensitive_env_set': list(in_keyring),
                         'version': '2.1.400', 'signed_in_as': 'lab@example.org' if state == 'signed-in' else None}]}
                    return subprocess.CompletedProcess([], 0, json.dumps(reply), '')
                return subprocess.CompletedProcess([], 0, '', '')

        class Session:
            guest = Guest()

            def person(self):
                return 'crowbar', '/home/crowbar'

            def log(self, message):
                pass

        return Session(), sent

    def test_the_token_reaches_the_guest_on_standard_input_alone(self):
        session, sent = self.session('signed-in')
        er.give_token(session, TOKEN)
        stdin = [i for c, i in sent if i]
        self.assertEqual(stdin, [TOKEN])
        self.assertFalse(any(TOKEN in c for c, _ in sent))

    def test_a_locked_instance_stops_the_run_and_says_what_lever_said(self):
        session, _ = self.session('locked')
        with self.assertRaises(er.NotSignedIn) as raised:
            er.instance_ready(session)
        self.assertIn('locked', str(raised.exception))
        self.assertIn('Keyring is locked.', str(raised.exception))

    def test_an_instance_lever_calls_not_signed_in_though_the_keyring_holds_its_token_stops_the_run(self):
        # Lever's probe does not see a token held in the keyring (#663). The
        # drawer then offers its first-run card and no composer, so no task
        # could be typed.
        session, _ = self.session('not-signed-in')
        with self.assertRaises(er.NotSignedIn) as raised:
            er.instance_ready(session)
        self.assertIn('#663', str(raised.exception))
        self.assertIn('finds', str(raised.exception))

    def test_an_instance_whose_token_lever_does_not_find_in_the_keyring_stops_the_run(self):
        session, _ = self.session('not-signed-in', in_keyring=())
        with self.assertRaises(er.NotSignedIn) as raised:
            er.instance_ready(session)
        self.assertIn('does not find', str(raised.exception))
        self.assertNotIn('#663', str(raised.exception))

    def test_an_instance_that_is_not_installed_or_too_old_stops_the_run(self):
        for state in ('not-installed', 'unsupported-version', 'off'):
            session, _ = self.session(state)
            with self.assertRaises(er.NotSignedIn):
                er.instance_ready(session)

    def test_a_signed_in_instance_says_who_and_which_version(self):
        session, _ = self.session('signed-in')
        status = er.instance_ready(session)
        self.assertEqual(status['version'], '2.1.400')
        self.assertEqual(status['signed_in_as'], 'lab@example.org')

    def test_the_findings_say_what_the_sign_in_took_and_never_whose_it_is(self):
        # Findings are filed as public issues: an account's address stays out.
        note = er.sign_in_note({'state': 'signed-in', 'signed_in_as': 'lab@example.org'})
        self.assertIn(er.TOKEN_ENV, note)
        self.assertIn(er.HARNESS_TOKEN_VAR, note)
        self.assertIn('keyring', note)
        self.assertNotIn('lab@example.org', note)
        self.assertNotIn('example.org', note)


class ScoredRunsNeverCallARealModel(unittest.TestCase):
    """A scored run reaches a real Model only through a sign-in or OpenCode's
    free hosted Models. These show it is given neither a sign-in nor any
    provider but the stub, and that only the exploratory run touches a token."""

    def scored_sources(self):
        """Every lab module but the exploratory run and the tests, and every
        scenario: a module added later is searched without being listed."""
        paths = sorted(p for p in LAB.glob('*.py')
                       if not p.name.startswith('test_') and p.name != 'exploratory_run.py')
        paths += sorted((LAB / 'scenarios').glob('*.py'))
        return paths

    def test_no_scored_module_names_a_sign_in_or_imports_the_exploratory_run(self):
        for path in self.scored_sources():
            text = path.read_text()
            for name in (er.TOKEN_ENV, er.HARNESS_TOKEN_VAR, 'ANTHROPIC_AUTH_TOKEN'):
                self.assertNotIn(name, text, path.name)
            tree = ast.parse(text)
            imported = {a.name for n in ast.walk(tree) if isinstance(n, ast.Import) for a in n.names}
            imported |= {n.module for n in ast.walk(tree) if isinstance(n, ast.ImportFrom) and n.module}
            self.assertFalse({m for m in imported if 'exploratory' in m}, path.name)

    def test_the_guest_is_never_handed_the_runners_environment(self):
        args = guest.base_vm.ssh_args('/key', 2222, '/known', 'root')
        self.assertFalse([a for a in args if re.search(r'SendEnv|SetEnv', a)])

    def test_every_provider_a_scored_thread_is_given_is_the_stub_in_the_guest(self):
        written = []

        class Session:
            def person(self):
                return 'crowbar', '/home/crowbar'

            def run(self, command, timeout=20):
                written.append(command)
                return ''

        stub = agent_threads.StubModelSession(Session())
        stub.port = 4321
        stub.write_opencode_cfg(include_spare=True)
        config = json.loads(next(c for c in written if 'opencode.json' in c and '<<' in c)
                            .split("<<'EOF'\n", 1)[1].rsplit('\nEOF', 1)[0])
        urls = [p['options']['baseURL'] for p in config['provider'].values()]
        self.assertTrue(urls)
        for url in urls:
            self.assertTrue(url.startswith('http://127.0.0.1:4321/'), url)
        self.assertEqual(set(config['enabled_providers']), set(config['provider']))

    def test_the_claude_code_check_points_claude_code_at_the_stub(self):
        text = (LAB / 'claude_check.py').read_text()
        self.assertIn('"ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}"', text)

    def test_every_lab_module_but_the_exploratory_run_is_searched(self):
        searched = {p.name for p in self.scored_sources()}
        modules = {p.name for p in LAB.glob('*.py') if not p.name.startswith('test_')}
        self.assertEqual(modules - searched, {'exploratory_run.py'})
        for name in ('desktop_check.py', 'desktop_suite.py', 'desktop_session.py', 'claude_check.py',
                     'compositor_check.py', 'guest.py', 'agent_threads.py'):
            self.assertIn(name, searched)

    def test_the_exploratory_run_is_never_scored(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = er.Findings(Path(tmp), {}).write()
            self.assertIs(json.loads(path.read_text())['run']['scored'], False)


if __name__ == '__main__':
    unittest.main()
