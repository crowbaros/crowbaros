import copy
import email.message
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import random
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import time
import types
import unittest
import urllib.request
import urllib.response
from unittest.mock import patch

import harness_facts
import harness_issue
import harnesses

ROOT = Path(__file__).resolve().parents[2]
RELEASES = json.loads(harnesses.RELEASES.read_text())


def together():
    """Runs a stand-in with no namespaces, which not every runner allows."""
    def command(release, command, _reads, made):
        return ['env', f'CROWBAR_TOLD={made}/told',
                *(str(part).replace('/release/', f'{release}/') for part in command)]
    return patch.object(harnesses, 'alone', command)


def leaves(facts, way=()):
    for name, fact in facts.items():
        if isinstance(fact, dict):
            yield from leaves(fact, (*way, name))
        yield (*way, name), fact


def at(facts, way):
    for name in way:
        facts = facts[name]
    return facts


class Comparison(unittest.TestCase):
    def test_what_lever_relies_on_counts_and_nothing_else_does(self):
        dice = random.Random(1766)
        ways = [(harness, way) for harness, release in RELEASES.items() for way, _ in leaves(release['facts'])]
        for harness, way in dice.sample(ways, 200) + [way for way in ways if len(way[1]) == 1]:
            tested = RELEASES[harness]['facts']
            fact = at(tested, way)
            same = copy.deepcopy(tested)
            if isinstance(fact, dict):
                at(same, way)['something else'] = 'offered'
            elif isinstance(fact, list) and fact:
                at(same, way).remove(dice.choice(fact))
            self.assertEqual(list(harnesses.compare(tested, same)), [], (harness, way))
            changed = copy.deepcopy(tested)
            if isinstance(fact, list):
                at(changed, way).append('something_new')
            elif dice.random() < 0.5 or isinstance(fact, dict):
                del at(changed, way[:-1])[way[-1]]
            else:
                at(changed, way[:-1])[way[-1]] = 'something else'
            failures = list(harnesses.compare(tested, changed))
            self.assertEqual([failure['ability'] for failure in failures], [way[0]], (harness, way))
            if len(way) > 1:
                self.assertIn(way[-1], failures[0]['detail'])

    def test_a_release_that_gives_no_facts_fails_every_comparison(self):
        for harness, release in RELEASES.items():
            self.assertEqual([failure['ability'] for failure in harnesses.compare(release['facts'], {})],
                             list(release['facts']), harness)


class LastTested(unittest.TestCase):
    def test_every_harness_names_a_release_with_its_hash_and_facts(self):
        self.assertEqual(set(RELEASES), set(harnesses.PROGRAMS))
        for harness, release in RELEASES.items():
            self.assertRegex(release['version'], harnesses.VERSION)
            self.assertRegex(release['hash'], '^(sha256:[0-9a-f]{64}|sha512:[0-9a-f]{128})$')
            self.assertTrue(release['facts'], harness)
            self.assertEqual([text for text in harnesses.texts(release['facts']) if harnesses.PRIVATE.search(text)], [])
            for way, fact in leaves(release['facts']):
                self.assertIsNotNone(fact, (harness, way))
        self.assertIn('opencode.tool.read', RELEASES['opencode']['facts']['Plugins a session loads'])

    def test_every_field_the_antigravity_record_check_reads_is_compared(self):
        source = (ROOT / 'lever/src/antigravity/review/record.rs').read_text().split('#[cfg(test)]')[0]
        calls = re.findall(r'\.(?:values|one|bytes|child)\((\d+)\)|index_matches\(&?\w+, (\d+)', source)
        lists = re.findall(r'(?:for tag in|let others =|only\(&|Some\(\s*)\s*\[([\d, ]+)\]', source)
        read = {number for call in calls for number in call if number} | set(re.findall(r'\d+', ' '.join(lists)))
        self.assertGreater(len(read), 25)
        compared = {tag for key in RELEASES['antigravity']['facts'][harness_facts.RECORD] if ' = ' not in key
                    for tag in key.split()[1].split('.')}
        self.assertEqual(read - compared, set())
        for table in harness_facts.TABLES:
            self.assertIn(table, source)

    def test_messages_that_may_hold_only_some_fields_are_compared_whole(self):
        facts = RELEASES['antigravity']['facts'][harness_facts.RECORD]
        whole = [key for key in facts if key.endswith(' fields')]
        source = (ROOT / 'lever/src/antigravity/review/record.rs').read_text().split('#[cfg(test)]')[0]
        self.assertEqual(len(re.findall(r'\.only\(', source)) + source.count('own_agent(planner'), len(whole))

    def test_lever_sends_claude_code_each_request_that_is_compared(self):
        source = harness_facts.sources('claude')
        facts = RELEASES['claude']['facts']['The control protocol']
        for ask in harness_facts.ASKED:
            self.assertIn(f'"{ask}"', source)
            self.assertTrue(any(key.startswith(f'{ask}.') for key in facts), ask)

    def test_the_kinds_of_codex_messages_lever_uses_are_compared(self):
        facts = RELEASES['codex']['facts']
        methods = {key for part in facts.values() if isinstance(part, dict) for key in part if ' ' not in key}
        for method in ('turn/start', 'thread/fork', 'config/read', 'item/completed', 'mcpServerStatus/list'):
            self.assertIn(method, methods)


class Fetching(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode='w:gz') as files:
            entry = tarfile.TarInfo('opencode')
            entry.size, entry.mode = 5, 0o755
            files.addfile(entry, io.BytesIO(b'hello'))
        self.archive = packed.getvalue()
        self.hash = hashlib.sha256(self.archive).hexdigest()

    def vendor(self, replies):
        def fetch(url):
            for end, reply in replies.items():
                if url.endswith(end):
                    return reply if isinstance(reply, tuple) else (url, reply)
            raise AssertionError(url)
        return patch.object(harnesses, 'fetch', fetch)

    def test_each_vendor_names_its_latest_release_and_the_hash(self):
        long = 'ab' * 64
        cases = {
            'codex': {'/latest': ('https://github.com/openai/codex/releases/tag/rust-v1.2.3', b''),
                      'codex-package_SHA256SUMS':
                          f'{self.hash}  codex-package-x86_64-unknown-linux-musl.tar.gz\n'.encode()},
            'opencode': {'/latest': ('https://github.com/anomalyco/opencode/releases/tag/v1.2.3', b''),
                         'SHA256SUMS': f'{self.hash}  opencode-linux-x64.tar.gz\n'.encode()},
            'claude': {'/latest': b'1.2.3\n', 'manifest.zst.json': json.dumps(
                {'platforms': {'linux-x64': {'checksum': self.hash}}}).encode()},
            'antigravity': {'linux_amd64.json': json.dumps(
                {'version': '1.2.3', 'url': 'https://example.org/a.tar.gz', 'sha512': long}).encode()},
        }
        for harness, replies in cases.items():
            with self.subTest(harness=harness), self.vendor(replies):
                version, url, digest = harnesses.latest(harness)
                self.assertEqual(version, '1.2.3')
                self.assertTrue(url.startswith('https://'))
                self.assertEqual(digest, f'sha512:{long}' if harness == 'antigravity' else f'sha256:{self.hash}')
            unhashed = {end: (reply if isinstance(reply, tuple) else
                              re.sub(rb'[0-9a-f]{64,}', b'', reply)) for end, reply in replies.items()}
            with self.subTest(harness=harness, hash='none'), self.vendor(unhashed):
                with self.assertRaisesRegex(harnesses.Refused, 'publishes no hash'):
                    harnesses.latest(harness)

        for platforms in (None, [], {'linux-x64': None}, {'linux-x64': {'checksum': 3}}):
            with self.vendor({'/latest': b'1.2.3', '.json': json.dumps({'platforms': platforms}).encode()}):
                with self.assertRaisesRegex(harnesses.Refused, 'publishes no hash'):
                    harnesses.latest('claude')

    def test_what_a_vendor_names_is_checked_before_it_is_part_of_an_address(self):
        tag = 'https://github.com/a/b/releases/tag/'
        for harness, prefix in [('codex', 'rust-v'), ('opencode', 'v'), ('claude', ''), ('antigravity', '')]:
            for named in ('../../other/1.2.3', '1.2.3?x', '1.2.3\n1.2.4', '١.٢.٣', '', 'latest', None,
                          f'x{prefix}1.2.3'):
                asked = []

                def fetch(url, harness=harness, prefix=prefix, named=named, asked=asked):
                    asked.append(url)
                    if harness == 'antigravity':
                        return url, json.dumps({'version': named, 'url': 'https://example.org/a.tar.gz'}).encode()
                    return tag + prefix + str(named), str(named).encode()
                with self.subTest(harness=harness, named=named), patch.object(harnesses, 'fetch', fetch):
                    with self.assertRaisesRegex(harnesses.Refused, 'names no version'):
                        harnesses.latest(harness)
                    self.assertEqual(len(asked), 1)
        with self.vendor({'/latest': (tag + '1.2.3', b'')}), self.assertRaisesRegex(harnesses.Refused, 'no version'):
            harnesses.latest('codex')

    def test_a_download_never_leaves_https(self):
        asked = []

        def moved(_handler, request):
            asked.append(request.full_url)
            headers = email.message.Message()
            headers['location'] = to
            reply = urllib.response.addinfourl(io.BytesIO(b'whole'), headers, request.full_url,
                                               200 if request.full_url == to else 302)
            reply.msg = ''
            self.addCleanup(reply.close)
            return reply
        with patch.object(urllib.request.HTTPSHandler, 'https_open', moved), \
                patch.object(urllib.request.HTTPHandler, 'http_open', self.fail):
            to = 'https://example.net/a'
            self.assertEqual(harnesses.fetch('https://example.org/a'), (to, b'whole'))
            to = 'http://example.org/a'
            with self.assertRaisesRegex(harnesses.Refused, f'{to} is not an HTTPS'):
                harnesses.fetch('https://example.org/a')
        self.assertEqual(asked, ['https://example.org/a', 'https://example.net/a', 'https://example.org/a'])

    def test_a_release_runs_only_when_it_has_the_published_hash(self):
        with self.vendor({'a.tar.gz': self.archive}):
            with self.assertRaisesRegex(harnesses.Refused, 'does not have the hash'):
                harnesses.unpack('opencode', 'https://example.org/a.tar.gz', 'sha256:' + '0' * 64, self.folder)
            self.assertEqual(list(self.folder.iterdir()), [])
            release = harnesses.unpack('opencode', 'https://example.org/a.tar.gz', f'sha256:{self.hash}', self.folder)
        self.assertEqual((release / 'opencode').read_bytes(), b'hello')
        with self.assertRaisesRegex(harnesses.Refused, 'HTTPS'):
            harnesses.fetch('file:///etc/hostname')

    def test_a_download_that_breaks_off_is_tried_again_and_then_refused(self):
        class Reply(io.BytesIO):
            url = 'https://example.org/a'

        class Broken(Reply):
            def read(self):
                raise http.client.IncompleteRead(b'half')
        for replies, whole in [([Broken(), Reply(b'whole')], True), ([Broken() for _ in range(4)], False)]:
            with patch.object(harnesses.OPENER, 'open', side_effect=replies), \
                    patch.object(harnesses.time, 'sleep'):
                if whole:
                    self.assertEqual(harnesses.fetch(Reply.url), (Reply.url, b'whole'))
                else:
                    with self.assertRaisesRegex(harnesses.Refused, 'could not be fetched'):
                        harnesses.fetch(Reply.url)


FAKE_CODEX = '''\
#!/usr/bin/env python3
import json, os, sys
state = json.load(open(os.path.join(os.path.dirname(__file__), 'state.json')))
if sys.argv[1] == '--version':
    print('codex-cli', state['version'])
elif sys.argv[1] == 'features':
    for name, stage, on in state['features']:
        print(f'{name:40}{stage:20}{str(on).lower()}')
else:
    folder = sys.argv[sys.argv.index('--out') + 1]
    with open(os.path.join(folder, 'codex_app_server_protocol.schemas.json'), 'w') as file:
        json.dump({'definitions': state['schema']}, file)
'''


def message(method, kind):
    return {'properties': {'method': {'enum': [method]}, 'params': {'$ref': f'#/definitions/v2/{kind}'}}}


class Codex(unittest.TestCase):
    """The whole test of a release, on a stand-in for the program."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.program = self.folder / 'bin/codex'
        self.program.parent.mkdir()
        self.program.write_text(FAKE_CODEX)
        self.program.chmod(0o755)
        self.state = {
            'version': '1.2.3',
            'features': [['shell_tool', 'stable', True], ['later', 'under development', False]],
            'schema': {
                'ClientRequest': {'oneOf': [message('thread/start', 'ThreadStartParams')]},
                'ServerRequest': {'oneOf': []},
                'ServerNotification': {'oneOf': [message('item/started', 'ItemStarted'),
                                                 message('unknown/thing', 'ItemStarted')]},
                'v2': {
                    'ThreadStartParams': {'required': ['cwd'], 'properties': {'cwd': {'type': 'string'}}},
                    'ThreadStartResponse': {'properties': {'model': {'type': ['string', 'null']}}},
                    'ItemStarted': {'properties': {'item': {'$ref': '#/definitions/v2/Item'}}},
                    'Item': {'oneOf': [{'properties': {'type': {'enum': ['commandExecution']},
                                                       'status': {'$ref': '#/definitions/v2/Status'}}}]},
                    'Status': {'enum': ['completed', 'failed'], 'type': 'string'}}}}

    def result(self):
        result = harnesses.Result('codex', '1.0.0', None)
        result.version = '1.2.3'
        return result

    def release(self, tested, state, record=False):
        (self.folder / 'bin/state.json').write_text(json.dumps(state))
        result = self.result()
        with together(), patch('sys.stdout', io.StringIO()), patch.object(harnesses, 'run_tests', lambda *_: {}):
            facts = harnesses.test(self.folder, tested, record, result)
        return result.failures, facts

    def test_each_change_lever_relies_on_names_its_ability(self):
        failures, tested = self.release({}, self.state, record=True)
        self.assertEqual(failures, [])
        started = tested['What a turn shows and asks']
        self.assertEqual(started['item/started params.item<commandExecution>.status'], 'string')
        self.assertNotIn('unknown/thing', json.dumps(tested))

        def change(alter):
            state = copy.deepcopy(self.state)
            alter(state)
            return {failure['ability']: failure['detail'] for failure in self.release(tested, state)[0]}

        types = self.state['schema']['v2']
        self.assertEqual(change(lambda state: None), {})
        self.assertEqual(change(lambda state: state['schema']['v2']['Item']['oneOf'][0]['properties'].update(
            title={'type': 'string'})), {})
        self.assertEqual(change(lambda state: state['schema']['v2']['Status']['enum'].append('paused')), {})
        self.assertEqual(change(lambda state: state['schema']['v2'].update(
            Renamed=types['Item'], ItemStarted={'properties': {'item': {'$ref': '#/definitions/v2/Renamed'}}})), {})
        self.assertEqual(change(lambda state: state['features'].append(['new_tool', 'stable', True])),
                         {'Features on by default': 'new_tool is new.'})
        self.assertEqual(change(lambda state: state['features'].__setitem__(0, ['shell_tool', 'removed', True])),
                         {'Features nothing can turn off': 'shell_tool is new.'})
        self.assertIn('status = failed is gone', change(
            lambda state: state['schema']['v2']['Status']['enum'].remove('failed'))['What a turn shows and asks'])
        self.assertIn('"string"', change(lambda state: state['schema']['v2']['Status'].update(
            type='integer'))['What a turn shows and asks'])
        self.assertIn('thread/start params needs effort is new', change(
            lambda state: state['schema']['v2']['ThreadStartParams']['required'].append('effort'))
            ['Opening and changing a thread'])
        self.assertIn('thread/start is gone', change(
            lambda state: state['schema']['ClientRequest']['oneOf'].clear())['Opening and changing a thread'])

    def test_what_a_message_needs_is_compared_wherever_lever_sends_it(self):
        types = self.state['schema']['v2']
        text = {'properties': {'type': {'enum': ['text']}, 'text': {'type': 'string'}}}
        types['ItemStarted']['properties']['input'] = {'$ref': '#/definitions/v2/Input'}
        types['ThreadStartParams'] = {'properties': {'input': {'type': 'array', 'items': {
            '$ref': '#/definitions/v2/Input'}}, 'cwd': {'type': 'string'}}}
        types['Input'] = {'oneOf': [text]}
        types['ListParams'] = {'type': 'object', 'properties': {}}
        self.state['schema']['ClientRequest']['oneOf'] += [
            message('model/list', 'ListParams'),
            {'properties': {'method': {'enum': ['account/rateLimits/read']}, 'params': {'type': 'null'}}}]
        _, tested = self.release({}, self.state, record=True)
        self.assertEqual(self.release(tested, self.state)[0], [])
        thread, started = 'Opening and changing a thread', 'What a turn shows and asks'
        self.assertEqual(tested[thread]['thread/start params needs'], [])
        self.assertFalse([key for key in tested[started] if key.endswith(' needs')])
        for name, change, where in [
            ('ThreadStartParams', {'required': ['extra']}, (thread, 'thread/start params needs extra is new.')),
            ('ListParams', {'required': ['extra']}, ('Models and efforts', 'model/list params needs extra is new.')),
            ('Input', {'oneOf': [{**text, 'required': ['extra']}]},
             (thread, 'thread/start params.input[]<text> needs extra is new.')),
        ]:
            with self.subTest(name=name):
                state = copy.deepcopy(self.state)
                state['schema']['v2'][name].update(change)
                self.assertEqual([(failure['ability'], failure['detail'])
                                  for failure in self.release(tested, state)[0]], [where])
        state = copy.deepcopy(self.state)
        state['schema']['ClientRequest']['oneOf'][-1]['properties']['params'] = {'required': ['extra']}
        self.assertEqual([failure['ability'] for failure in self.release(tested, state)[0]], ['Sign-in and limits'])

    def test_a_type_is_compared_in_every_place_lever_meets_it(self):
        types = self.state['schema']['v2']
        types['ItemStarted']['properties']['status'] = {'$ref': '#/definitions/v2/Holder'}
        types['ThreadStartResponse']['properties']['thread'] = {'$ref': '#/definitions/v2/Holder'}
        types['Holder'] = {'properties': {'status': {'$ref': '#/definitions/v2/Status'},
                                          'thread': {'$ref': '#/definitions/v2/Holder'}}}
        _, tested = self.release({}, self.state, record=True)
        state = copy.deepcopy(self.state)
        state['schema']['v2']['Other'] = {'properties': {'thread': {'type': 'object'}}}
        state['schema']['v2']['ThreadStartResponse']['properties']['thread']['$ref'] = '#/definitions/v2/Other'
        [failure] = self.release(tested, state)[0]
        self.assertEqual(failure['ability'], 'Opening and changing a thread')
        self.assertIn('thread/start result.thread.status is gone', failure['detail'])

    def test_a_type_that_holds_only_itself_ends(self):
        self.state['schema']['v2']['Status'] = {'anyOf': [{'$ref': '#/definitions/v2/Status'}, {'type': 'string'}]}
        failures, tested = self.release({}, self.state, record=True)
        self.assertEqual(failures, [])
        self.assertEqual(tested['What a turn shows and asks']['item/started params.item<commandExecution>.status'],
                         'string')

    def test_a_program_that_does_not_answer_fails(self):
        _, tested = self.release({}, self.state, record=True)
        failures, facts = self.release(tested, {**self.state, 'version': '9.9.9', 'features': []})
        self.assertEqual([failure['ability'] for failure in failures],
                         ['Starting and naming its version', 'Comparing it with the last tested release'])
        self.assertEqual(facts, {})

    def test_a_person_accepts_a_release_with_one_command_unless_a_test_fails(self):
        (self.folder / 'bin/state.json').write_text(json.dumps(self.state))
        releases = self.folder / 'releases.json'
        result_file = self.folder / 'result.json'
        unfinished = []
        failed = {'ability': 'codex runs', 'detail': 'It did not.'}
        ability = next(iter(harnesses.OFFERED.values()))
        ours = {ability: ['read']}
        for tests, facts, record, version, code in [
                ((), ours, False, '1.0.0', 1), ((failed,), ours, True, '1.0.0', 1),
                ((), {ability: ['{"path": "/srv/mine.ts"}']}, True, '1.0.0', 1),
                ((), {ability: ['of somebody.']}, True, '1.0.0', 1),
                ((), ours, True, '1.2.3', 0), ((), ours, False, '1.2.3', 0), ((failed,), ours, False, '1.2.3', 1)]:
            def run_tests(_release, result, tests=tests, facts=facts):
                unfinished.append(json.loads(result_file.read_text()))
                for test in tests:
                    result.add(**test)
                return dict(facts)
            if not releases.exists():
                releases.write_text(json.dumps({'codex': {'version': '1.0.0', 'hash': '', 'facts': {
                    'Features on by default': []}}}))
            with together(), patch.object(harnesses, 'RELEASES', releases), \
                    patch.object(harnesses, 'latest', lambda _: ('1.2.3', 'https://example.org', 'sha256:ab')), \
                    patch.object(harnesses, 'unpack', lambda *_: self.folder), \
                    patch.object(harnesses.pwd, 'getpwuid', lambda _: types.SimpleNamespace(pw_name='somebody')), \
                    patch.object(harnesses, 'run_tests', run_tests), \
                    patch.object(sys, 'argv', ['', 'codex', '--result', str(result_file), *['--record'] * record]), \
                    patch('sys.stdout', io.StringIO()):
                self.assertEqual(harnesses.main(), code, sys.stdout.getvalue())
            self.assertEqual(json.loads(releases.read_text())['codex']['version'], version)
            told = json.loads(result_file.read_text())
            self.assertEqual(told['version'], '1.2.3')
            self.assertEqual(bool(told['failures']), bool(code))
            self.assertNotIn('Finishing the test', [failure['ability'] for failure in told['failures']])
        for told in unfinished:
            self.assertEqual(told['version'], '1.2.3')
            self.assertEqual(told['failures'][-1]['ability'], 'Finishing the test')

    def test_a_release_that_cannot_be_checked_never_runs(self):
        result = self.folder / 'result.json'

        def refuse(*_):
            raise harnesses.Refused('The vendor publishes no hash for 1.2.3.')
        with patch.object(harnesses, 'latest', refuse), patch.object(harnesses, 'test', self.fail), \
                patch.object(sys, 'argv', ['', 'codex', '--result', str(result)]), \
                patch('sys.stdout', io.StringIO()):
            self.assertEqual(harnesses.main(), 1)
        self.assertEqual([failure['ability'] for failure in json.loads(result.read_text())['failures']],
                         ['Fetching a release its vendor vouches for'])

    def test_whatever_a_vendor_answers_the_job_gives_a_result(self):
        result = self.folder / 'result.json'
        for harness in harnesses.PROGRAMS:
            for answer in (b'null', b'[]', b'3', b'{"version": "1.2.3", "platforms": null}', b'\xff', b'[' * 100000):
                result.write_text('')
                tag = f'https://github.com/a/b/releases/tag/{harnesses.GITHUB.get(harness, ("", ""))[1]}1.2.3'
                answers = iter([(tag, b'1.2.3' if harness == 'claude' else answer)])
                with self.subTest(harness=harness, answer=answer[:50]), patch('sys.stdout', io.StringIO()), \
                        patch.object(harnesses, 'fetch', lambda _, a=answers, b=answer: next(a, ('', b))), \
                        patch.object(sys, 'argv', ['', harness, '--result', str(result)]):
                    self.assertEqual(harnesses.main(), 1)
                    self.assertEqual(json.loads(result.read_text())['failures'][0]['ability'],
                                     'Fetching a release its vendor vouches for')

    def test_nothing_a_harness_prints_is_a_command_to_the_runner(self):
        def shown(*args, **env):
            with patch.dict(os.environ, env), patch.object(sys, 'argv', ['', *args]), \
                    patch('sys.stdout', io.StringIO()) as out, \
                    patch.object(harnesses, 'latest', side_effect=harnesses.Refused('::error::x')):
                harnesses.main()
            return out.getvalue().splitlines()
        first, second = (shown('codex', GITHUB_ACTIONS='true') for _ in range(2))
        self.assertRegex(first[0], '^::stop-commands::[0-9a-f]{32}$')
        self.assertIn('::error::x', first)
        self.assertNotEqual(first[0], second[0])
        self.assertNotIn(first[0].rpartition(':')[2], ''.join(first[1:]))
        self.assertEqual(shown('tested', 'codex', GITHUB_ACTIONS='true'),
                         [' '.join((RELEASES['codex']['version'], RELEASES['codex']['hash'].partition(':')[2]))])


class Results(unittest.TestCase):
    def test_a_result_is_never_too_long_to_report_and_still_tells_changes_apart(self):
        with tempfile.TemporaryDirectory() as folder, \
                patch('sys.stdout', io.TextIOWrapper(io.BytesIO(), encoding='utf-8')):
            path = Path(folder) / 'codex.json'

            def reported(last):
                result = harnesses.Result('codex', '1.0.0', path)
                result.version = '1.2.3'
                for number in range(60):
                    [failure] = harnesses.compare({'Features': []}, {
                        'Features': [f'{place}\ud800' + '\U0001f600' * 50 for place in range(1000)] + [last]})
                    result.add(**{**failure, 'ability': f'Features {number}'})
                result.keep(done=True)
                return harness_issue.read(Path(folder), 'codex')
            one, two = reported('zz'), reported('zzz')
            self.assertEqual(one[:2], ('1.2.3', '1.0.0'))
            self.assertEqual([ability for ability, _, _ in one[2]], [f'Features {number}' for number in range(60)])
            self.assertEqual(one, reported('zz'))
            self.assertNotEqual(harness_issue.failing({'codex': one}), harness_issue.failing({'codex': two}))

    def shown(self, harness, act):
        with tempfile.TemporaryDirectory() as folder, patch('sys.stdout', io.StringIO()):
            result = harnesses.Result(harness, '1.0.0', Path(folder) / f'{harness}.json')
            result.version = '1.2.3'
            act(result)
            result.keep(done=True)
            return [(ability, harness_issue.fenced(detail).removeprefix('```text\n').removesuffix('\n```'))
                    for ability, detail, _ in harness_issue.read(Path(folder), harness)[2]]

    def test_the_issue_shows_how_a_long_text_starts_and_ends(self):
        for size in (0, 700, *range(770, 830), 5000):
            detail = f'It ended with 1.\n{"x" * size}\nThe reason.'
            [(_, shown)] = self.shown('codex', lambda result, detail=detail: result.add('Tests', detail))
            self.assertLessEqual(len(shown), harness_issue.MOST_DETAIL)
            self.assertTrue(shown.startswith('It ended with 1.\n') and shown.endswith('\nThe reason.'), shown)
            self.assertTrue(shown == detail or size > 700, shown)

    def test_the_issue_says_why_a_release_gave_no_answer(self):
        def failures(*lines, seconds):
            with tempfile.TemporaryDirectory() as folder, together(), \
                    patch.object(harnesses, 'TEST_SECONDS', seconds), \
                    patch.object(harnesses, 'run_tests', lambda *_: {}):
                program = Path(folder) / 'claude'
                program.write_text('\n'.join(['#!/bin/sh', *lines]))
                program.chmod(0o755)
                tested = {harness_facts.CONTROL: RELEASES['claude']['facts'][harness_facts.CONTROL]}
                return self.shown('claude', lambda result: harnesses.test(Path(folder), tested, False, result))
        starting, comparing = 'Starting and naming its version', 'Comparing it with the last tested release'
        hung = failures('echo starting', '[ "$1" = --version ] && exec sleep 60', seconds=5)[0]
        self.assertEqual(hung, (starting, 'It did not end in 5 seconds.\nstarting'))
        reads = '[ "$1" = --version ] || exec cat > /dev/null'
        [_, (second, answered)] = failures('echo starting', reads, seconds=180)
        self.assertEqual(second, comparing)
        self.assertTrue(answered.startswith('python3 ended with 1.\nTraceback'), answered)
        self.assertRegex(answered.splitlines()[-1], '^json.decoder.JSONDecodeError: ')
        waited = failures('[ "$1" = --version ] && exec echo 1.2.3', 'while read -r line; do :; done', seconds=1)[-1]
        self.assertEqual(waited, (comparing, 'It did not end in 1 seconds.'))


class RealTests(unittest.TestCase):
    def run_tests(self, folder, listed, passes):
        result = harnesses.Result('codex', '1.0.0', Path(folder) / 'result.json')
        with patch.object(harnesses, 'suite', lambda: ('suite', [])), patch.object(harnesses, 'passes', passes), \
                patch('sys.stdout', io.StringIO()), \
                patch.object(subprocess, 'run', lambda *_, **__: subprocess.CompletedProcess([], 0, listed)):
            offered = harnesses.run_tests(Path(folder), result)
        return [(failure['ability'], failure['detail']) for failure in result.failures], offered

    def build(self, folder, programs, code=0):
        """What `suite` gives when Cargo reports these programs, and Cargo's arguments."""
        examples = folder / 'lever/examples'
        for path in ('one-stub/part.rs', 'one-stub.rs', 'other-stub/main.rs', 'shared/part.rs', 'README.md'):
            (examples / path).parent.mkdir(parents=True, exist_ok=True)
            (examples / path).touch()
        lines = [{'reason': 'compiler-artifact', 'target': {'kind': ['lib'], 'name': 'crowbar_lever'},
                  'executable': None}, {'reason': 'build-finished', 'success': not code}]
        lines += [{'reason': 'compiler-artifact', 'target': {'kind': [kind], 'name': name},
                   'executable': str(folder / name)} for kind, name in programs]
        asked = []

        def cargo(command, **_):
            asked.append(command)
            return subprocess.CompletedProcess(command, code, '\n'.join(map(json.dumps, lines)).encode())
        with patch.object(harnesses, 'ROOT', folder), patch.object(subprocess, 'run', cargo):
            return harnesses.suite(), asked[0]

    def test_only_the_suite_and_the_programs_it_starts_are_built(self):
        programs = [('test', 'suite'), ('bin', 'crowbar-lever'), ('bin', 'crowbar-tree-driver'),
                    ('example', 'one-stub'), ('example', 'other-stub')]
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name)
            for _, program in programs:
                (folder / program).touch()
            (suite, others), asked = self.build(folder, programs)
            self.assertEqual(suite, str(folder / 'suite'))
            self.assertEqual(others, [str(folder / program) for _, program in programs])
            self.assertEqual(asked, [
                'cargo', 'build', '--locked', '--all-features', '-p', 'crowbar-lever', '--profile', 'test',
                '--examples', '--test', 'suite', '--message-format=json-render-diagnostics'])
            for gone in ('suite', 'crowbar-lever', 'one-stub', 'other-stub'):
                with self.subTest(gone=gone):
                    with self.assertRaisesRegex(harnesses.Refused, f'tests run: {gone}[.]$'):
                        self.build(folder, [program for program in programs if program[1] != gone])
                    (folder / gone).unlink()
                    with self.assertRaisesRegex(harnesses.Refused, f'tests run: {gone}[.]$'):
                        self.build(folder, programs)
                    (folder / gone).touch()
            with self.assertRaisesRegex(harnesses.Refused, 'could not be built'):
                self.build(folder, programs, code=101)

    def test_a_test_counts_as_failed_only_when_it_fails_twice_and_offered_tools_are_kept(self):
        listed = 'one::real_codex_reads: test\none::real_codex_writes: test\none::real_codex_waits: test\n\n'
        runs = []

        def passes(_built, name, _release, _extra):
            name = name.rpartition('_')[2]
            runs.append(name)
            return (name == 'reads' or (name == 'waits' and runs.count(name) == 2), f'{name} said no',
                    {'Tools': ['read']} if name == 'reads' else {})

        with tempfile.TemporaryDirectory() as folder:
            failures, offered = self.run_tests(folder, listed, passes)
            self.assertEqual(failures, [('codex writes', 'writes said no')])
            self.assertEqual(offered, {'Tools': ['read']})
            self.assertEqual(runs, ['reads', 'writes', 'writes', 'waits', 'waits'])
            with self.assertRaisesRegex(harnesses.Refused, 'no test'):
                self.run_tests(folder, '\n', passes)

    def test_when_the_time_runs_out_what_failed_and_what_did_not_run_are_kept(self):
        clock = [0]

        def passes(*_):
            clock[0] += harnesses.TEST_SECONDS
            return False, 'It hung.', {}

        names = [f'real_codex_{number}' for number in range(20)]
        with tempfile.TemporaryDirectory() as folder, patch.object(harnesses.time, 'monotonic', lambda: clock[0]):
            failures, _ = self.run_tests(folder, ''.join(f'{name}: test\n' for name in names), passes)
            kept = json.loads((Path(folder) / 'result.json').read_text())['failures']
        self.assertLess(clock[0], harnesses.TESTS_SECONDS + 2 * harnesses.TEST_SECONDS)
        *failed, (ability, detail) = failures
        self.assertEqual(ability, 'Finishing Lever’s tests')
        self.assertEqual(failed, [(f'codex {number}', 'It hung.') for number in range(len(failed))])
        self.assertEqual(detail.splitlines()[1:], names[len(failed):])
        self.assertEqual([failure['ability'] for failure in kept],
                         [*(name for name, _ in failures), 'Finishing the test'])

    def passes(self, name, *lines, code=0):
        with tempfile.TemporaryDirectory() as folder, together():
            program = Path(folder) / 'suite'
            program.write_text('\n'.join(
                ['#!/usr/bin/env python3', 'import os, socket, sys', *lines, f'sys.exit({code})']))
            program.chmod(0o755)
            return harnesses.passes((program, []), name, Path(folder), {})

    def test_a_test_that_did_not_run_has_not_passed(self):
        for ran, code, passed in [(1, 0, True), (0, 0, False), (1, 1, False)]:
            self.assertEqual(self.passes('real', f'print("test result: ok. {ran} passed; 0 failed; 0 ignored")',
                                         code=code)[0], passed)

    def test_offered_tools_come_only_from_a_test_that_saw_them_and_passed(self):
        [name, ability], *_ = harnesses.OFFERED.items()
        ran = 'print("test result: ok. 1 passed; 0 failed; 0 ignored")'

        def tell(text):
            return ('told = socket.socket(socket.AF_UNIX)', 'told.connect(os.environ["CROWBAR_TOLD"])',
                    f'told.sendall({text!r}.encode())')
        self.assertEqual(self.passes(f'a::{name}', ran, *tell('["Read"]')), (True, '', {ability: ['Read']}))
        self.assertEqual(self.passes('a::other', ran, *tell('["Read"]')), (True, '', {}))
        self.assertEqual(self.passes(f'a::{name}', *tell('["Read"]'), code=1)[::2], (False, {}))
        for lines in ((), tell(''), tell('["Read"'), tell('{"delegate":"forged","tools":["Read"]}'), tell('[1]')):
            self.assertEqual(self.passes(f'a::{name}', ran, *lines)[::2], (False, {}), lines)


ISOLATES = os.environ.get('CROWBAR_ISOLATION_TESTS') == '1' or shutil.which('bwrap') and subprocess.run(
    ['bwrap', '--unshare-all', '--ro-bind', '/', '/', 'true'], capture_output=True).returncode == 0


@unittest.skipUnless(ISOLATES, 'needs Bubblewrap and user namespaces')
class Alone(unittest.TestCase):
    def setUp(self):
        (ROOT / 'target').mkdir(exist_ok=True)
        folder = tempfile.TemporaryDirectory(dir=ROOT / 'target')
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def test_nothing_a_harness_writes_outlasts_its_start(self):
        beside = self.folder / 'beside'
        beside.write_text('kept')
        with tempfile.NamedTemporaryFile() as outside:
            for _ in range(2):
                said, _ = harnesses.output(self.folder, ['sh', '-c', '''
                    cat ~/made /tmp/made 2>&-
                    for place in "$@" /release/made /etc/harness /made; do
                        (echo changed > "$place") 2>&- && echo "wrote $place"; done
                    echo home > ~/made && echo temporary > /tmp/made && echo done''', 'sh', beside,
                                                         harness_facts.__file__, outside.name],
                                           (beside, harness_facts.__file__, outside.name))
                self.assertEqual(said, 'done\n')
            self.assertEqual(Path(outside.name).read_text(), '')
        self.assertEqual(beside.read_text(), 'kept')
        self.assertEqual([path.name for path in self.folder.iterdir()], ['beside'])

    def test_a_harness_sees_no_file_socket_or_setting_of_the_person(self):
        settings = ('opencode.json', '.opencode', 'CLAUDE.md', '.codex')
        checkout = self.folder / 'above/checkout'
        (checkout / 'lever').mkdir(parents=True)
        for name in settings:
            (checkout.parent / name).write_text('private')
            (checkout / name).write_text('private')
        with tempfile.TemporaryDirectory(dir='/var/tmp') as other, tempfile.TemporaryDirectory() as temporary, \
                patch.dict(os.environ, GH_TOKEN='private', XDG_CONFIG_HOME='private', PATH=os.environ['PATH']):
            sockets = [Path(folder) / 'socket' for folder in (other, temporary)]
            listeners = [socket.socket(socket.AF_UNIX) for _ in sockets]
            for path, listener in zip(sockets, listeners, strict=True):
                self.addCleanup(listener.close)
                listener.bind(str(path))
                listener.listen()
            said, _ = harnesses.output(self.folder / 'above', ['/usr/bin/python3', '-c', textwrap.dedent('''
                import os, socket, sys
                from pathlib import Path
                checkout, home, login, count, *names = sys.argv[1:]
                sockets, settings = names[:int(count)], names[int(count):]
                for start in (Path.cwd(), Path(os.environ['HOME']), Path(checkout, 'lever')):
                    for folder in (start, *start.parents):
                        print(*(folder / name for name in settings if (folder / name).exists()), end='')
                for path in sockets:
                    try:
                        socket.socket(socket.AF_UNIX).connect(path)
                        print('connected', path)
                    except OSError:
                        pass
                print(*(name for name, value in os.environ.items() if 'private' in value), end='')
                print(*(line for line in open('/etc/passwd') if home in line or line.startswith(login + ':')), end='')
                print(*(name for _, name in socket.if_nameindex() if name != 'lo'), end='')
                '''), checkout, Path.home(), harnesses.pwd.getpwuid(os.getuid()).pw_name, str(len(sockets)),
                                                                    *sockets, *settings], (checkout / 'lever',))
        self.assertEqual(said, '')
        name, _ = harnesses.output(self.folder, ['/usr/bin/uname', '-n'])
        self.assertEqual(name, 'harness\n')

    def test_only_the_command_that_starts_a_harness_can_answer_for_it(self):
        harness = textwrap.dedent('''
            import os, pathlib, socket
            for path in pathlib.Path('/proc').glob('[0-9]*/fd/*'):
                try:
                    if os.readlink(path).startswith('socket:'):
                        path.open('w').write('forged')
                except OSError:
                    pass
            told = socket.socket(socket.AF_UNIX)
            told.connect('/told')
            told.sendall(b'forged')''')
        said, told = harnesses.output(self.folder, ['/usr/bin/python3', '-c', textwrap.dedent('''
            import socket, subprocess, sys
            told = socket.socket(socket.AF_UNIX)
            told.connect('/told')
            subprocess.run([sys.executable, '-c', sys.argv[1]], check=True)
            told.sendall(b'x' * 1500000)'''), harness])
        self.assertEqual((said, told), ('', 'x' * 1500000))

    def test_whatever_is_said_to_the_script_the_command_ends_as_it_did(self):
        say = '''
            import os, socket, sys
            for _ in range(int(sys.argv[1])):
                told = socket.socket(socket.AF_UNIX)
                told.connect('/told')
                told.sendall(bytes.fromhex(sys.argv[2]))
                os.set_inheritable(told.detach(), True)
            print('ended')'''
        for connections, sent, expected in [(0, '', ''), (1, 'ff41', '\ufffdA'), (100, '41', 'A')]:
            with self.subTest(connections=connections, sent=sent):
                done, told = harnesses.run(self.folder, ['/usr/bin/python3', '-c', textwrap.dedent(say),
                                                         str(connections), sent])
                self.assertEqual((done.returncode, done.stdout, told), (0, 'ended\n', expected))
        with patch.object(harnesses, 'MOST_TOLD', 3):
            done, told = harnesses.run(self.folder, ['/usr/bin/python3', '-c', textwrap.dedent(say), '1', '41' * 9])
        self.assertEqual((done.returncode, told), (0, 'AAA'))

    def test_what_a_command_started_ends_with_it(self):
        with patch.object(harnesses, 'TEST_SECONDS', 5), tempfile.NamedTemporaryFile() as mark:
            def running():
                return [path for path in Path('/proc').glob('[0-9]*/cmdline')
                        if mark.name.encode() in self.read(path) and b'started' in self.read(path)]
            with self.assertRaisesRegex(harnesses.Refused, '(?s)did not end in 5 seconds.*/proc/'):
                harnesses.run(self.folder, ['sh', '-c', '''
                    sh -c 'while :; do sleep 0.05; done' started "$1" &
                    until grep -slzx 'starte[d]' /proc/[0-9]*/cmdline; do sleep 0.05; done
                    sleep 60''', 'sh', mark.name])
            for _ in range(100):
                if not running():
                    break
                time.sleep(0.05)
            self.assertEqual(running(), [])

    @staticmethod
    def read(path):
        try:
            return path.read_bytes()
        except OSError:
            return b''


FAKE_OPENCODE = '''\
#!/usr/bin/env python3
import base64, http.server, json
asked = []
SIGN_IN = 'Basic ' + base64.b64encode(b'opencode:secret').decode()
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_): pass
    def do_GET(self):
        assert self.headers['authorization'] == SIGN_IN
        name = self.path.removeprefix('/api/')
        asked.append(name)
        loaded = asked.count('plugin') > 2
        data = {
            'plugin': [{'id': 'opencode.tool.read'}, {'id': 'opencode.provider.new'},
                       {'source': {'path': 'extra.ts'}}] if loaded else [],
            'mcp': [{'name': 'extra'}] if asked.count('mcp') > 4 else [],
            'experimental/flag': {'on': True, 'off': False},
        }.get(name, {})
        body = json.dumps({'data': data}).encode()
        self.send_response(200)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_POST(self):
        self.rfile.read(int(self.headers['content-length']))
        self.do_GET()
server = http.server.HTTPServer(('127.0.0.1', 0), Handler)
print(f'server listening on http://127.0.0.1:{server.server_port}', flush=True)
print('server password secret', flush=True)
server.serve_forever()
'''


class Loaded(unittest.TestCase):
    def test_opencode_is_read_once_it_has_loaded_its_plugins_and_servers(self):
        with tempfile.TemporaryDirectory() as folder:
            program = Path(folder) / 'opencode'
            program.write_text(FAKE_OPENCODE)
            program.chmod(0o755)
            found = harness_facts.opencode(str(program), {}, False)
        self.assertEqual(found, {
            'Plugins a session loads': ['opencode.tool.read', '{"path": "extra.ts"}'],
            'Tool servers a session starts': ['extra'], 'Experimental features on by default': ['on']})

    def test_opencode_that_lists_no_plugin_fails_and_says_so(self):
        clock = types.SimpleNamespace(monotonic=iter(range(0, 1000, 7)).__next__, sleep=lambda _: None)
        with tempfile.TemporaryDirectory() as folder, patch.object(harness_facts, 'time', clock):
            program = Path(folder) / 'opencode'
            program.write_text(FAKE_OPENCODE.replace("asked.count('plugin') > 2", 'False'))
            program.chmod(0o755)
            with self.assertRaisesRegex(SystemExit, 'still loads them or it has none'):
                harness_facts.opencode(str(program), {}, False)

    def test_a_reply_of_claude_code_is_read_as_the_fields_lever_uses(self):
        found = {}
        harness_facts.fields(
            {'models': [{'value': 'one', 'fast': None}, {'value': 'two', 'fast': True, 'other': 1}], 'left': None},
            harness_facts.Read('"models" "value" "fast" "left"'), 'initialize', found)
        self.assertEqual(found, {'initialize.models': 'list', 'initialize.models[].value': 'text',
                                 'initialize.models[].fast': 'yes or no', 'initialize.left': None})


FAKE_CLAUDE = '''\
#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    asked = json.loads(line)['request_id']
    print(json.dumps({'type': 'control_response', 'response': {
        'request_id': asked, 'response': {'models': [{'value': 'one'}], 'other': 1}}}), flush=True)
'''


class Refactored(unittest.TestCase):
    def test_a_change_in_lever_alone_is_not_a_change_in_claude_code(self):
        with tempfile.TemporaryDirectory() as folder:
            program = Path(folder) / 'claude'
            program.write_text(FAKE_CLAUDE)
            program.chmod(0o755)
            with patch.object(harness_facts, 'sources', lambda _: '"models" "value"'):
                tested = harness_facts.claude(str(program), {}, True)
            self.assertEqual(tested[harness_facts.CONTROL]['initialize.models[].value'], 'text')
            self.assertNotIn('initialize.other', tested[harness_facts.CONTROL])
            with patch.object(harness_facts, 'sources', lambda _: ''):
                self.assertEqual(harness_facts.claude(str(program), tested, False), tested)


def wire(tag, value):
    def number(value):
        out = b''
        while value > 127:
            out += bytes([value & 127 | 128])
            value >>= 7
        return out + bytes([value])
    if isinstance(value, int):
        return number(tag << 3) + number(value)
    value = value.encode() if isinstance(value, str) else value
    return number(tag << 3 | 2) + number(len(value)) + value


class Antigravity(unittest.TestCase):
    """A stand-in program that holds the definitions the tested one has."""

    KINDS = {name: number for number, name in harness_facts.KINDS.items()}

    def program(self, facts, shift=0):
        """Writes the messages a set of facts describes, with junk around."""
        types = {}
        whole = {}
        for key, fact in facts.items():
            if key.endswith(' fields'):
                whole[tuple(key.split()[:2])] = fact
                continue
            table, tags = key.split(' = ')[0].split()
            owner = harness_facts.TABLES[table]
            if ' = ' in key:
                types[self.enums[table, tags]][int(key.split(' = ')[1])] = fact
                continue
            path, _, kind = fact.partition(': ')
            numbers = [int(tag) for tag in tags.split('.')]
            for depth, (number, name) in enumerate(zip(numbers, path.split('.'), strict=True)):
                last = depth == len(numbers) - 1
                target = f'.sample.{table}_' + '_'.join(map(str, numbers[:depth + 1]))
                shown = kind.removeprefix('repeated ') if last else 'message'
                held = target if shown in ('message', 'enum') else ''
                types.setdefault(owner, {})[number] = (name, shown, held, last and kind.startswith('repeated '))
                if shown == 'enum':
                    self.enums[table, tags] = target
                    types.setdefault(target, {})
                owner = target
        for (table, tags), names in whole.items():
            rows = types[f'.sample.{table}_' + tags.replace('.', '_')]
            known = {row[0] for row in rows.values()}
            rows.update({800 + place: (name, 'string', '', False)
                         for place, name in enumerate(sorted(set(names) - known))})
        data = b'\x7fELF junk \x0a\x05'
        for name, rows in types.items():
            package, _, short = name[1:].rpartition('.')
            enum = name in self.enums.values()
            body = wire(1, short)
            for number, row in rows.items():
                if enum:
                    body += wire(2, wire(1, row) + wire(2, number))
                    continue
                field, kind, held, repeated = row
                body += wire(2, wire(1, field) + wire(3, number + shift) + wire(4, 3 if repeated else 1)
                             + wire(5, self.KINDS[kind]) + (wire(6, held) if held else b''))
            file = wire(1, f'sample/{short}.proto') + wire(2, package) + wire(5 if enum else 4, body)
            data += file + b'\x00\x00junk\x0a'
        return data

    def compared(self, facts, **options):
        tested = RELEASES['antigravity']['facts']
        self.enums = {}
        with tempfile.NamedTemporaryFile() as file:
            Path(file.name).write_bytes(self.program(facts, **options))
            now = harness_facts.antigravity(file.name, tested, False)
        return list(harnesses.compare(tested, now))

    def test_a_field_that_moved_was_renamed_or_changed_its_type_or_values_fails(self):
        facts = RELEASES['antigravity']['facts'][harness_facts.RECORD]
        self.assertEqual(self.compared(facts), [])
        for key, before, after in [
            ('executor_metadata 10.1.46.3.1', 'name: string', 'title: string'),
            ('executor_metadata 10.1.13.46', 'bool', 'enum'),
            ('steps 4 = 3', 'DONE', 'QUEUED'),
            ('executor_metadata 10.1.13.42.2.2', 'repeated string', 'string'),
        ]:
            with self.subTest(key=key):
                self.assertIn(before, facts[key])
                failures = self.compared({**facts, key: facts[key].replace(before, after)})
                self.assertEqual([failure['ability'] for failure in failures], [harness_facts.RECORD])
                self.assertIn(f'{key} was ', failures[0]['detail'])
        moved = {('steps 20.2' if key == 'steps 19.2' else key): fact for key, fact in facts.items()}
        self.assertIn('steps 19.2 was', self.compared(moved)[0]['detail'])
        self.assertIn('is now null', self.compared(facts, shift=1)[0]['detail'])

    def test_a_new_field_fails_where_the_record_check_allows_only_some(self):
        facts = RELEASES['antigravity']['facts'][harness_facts.RECORD]
        for key in [key for key in facts if key.endswith(' fields')]:
            with self.subTest(key=key):
                [failure] = self.compared({**facts, key: [*facts[key], 'something_new']})
                self.assertEqual(failure['detail'], f'{key} something_new is new.')

    def test_a_value_lever_no_longer_compares_is_not_gone(self):
        facts = RELEASES['antigravity']['facts'][harness_facts.RECORD]
        with tempfile.TemporaryDirectory() as folder, patch.object(harness_facts, 'LEVER', Path(folder)):
            (Path(folder) / 'antigravity/review').mkdir(parents=True)
            (Path(folder) / 'antigravity/review/record.rs').write_text('')
            self.assertEqual(self.compared(facts), [])

    def test_an_unrelated_field_or_value_does_not(self):
        facts = RELEASES['antigravity']['facts'][harness_facts.RECORD]
        self.assertEqual(self.compared({**facts, 'steps 900': 'unrelated: string', 'steps 4 = 77': 'NEW'}), [])


FAKE_GH = '''\
#!/usr/bin/env python3
import json, os, sys
path = os.environ['FAKE_GH']
state = json.load(open(path))
method, where = sys.argv[sys.argv.index('--method') + 1:][:2]
if method == 'GET':
    print(json.dumps([[issue for issue in state['issues'] if issue['state'] == 'open']]))
    sys.exit()
body = json.load(sys.stdin)
state['calls'].append([method, where.removeprefix('repos/example/sample/'), body])
if where.endswith('/issues'):
    state['issues'].append({**body, 'number': 7, 'state': 'open', 'user': {'login': 'github-actions[bot]'}})
elif method == 'PATCH':
    next(issue for issue in state['issues'] if where.endswith(f"/{issue['number']}")).update(body)
json.dump(state, open(path, 'w'))
print('{}')
'''


class Issue(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        (self.folder / 'gh').write_text(FAKE_GH)
        (self.folder / 'gh').chmod(0o755)
        self.state = self.folder / 'state.json'
        self.set([])

    def set(self, issues):
        self.state.write_text(json.dumps({'issues': issues, 'calls': []}))

    def run_report(self, **failures):
        """Reports one run and gives the calls it made."""
        results = self.folder / 'results'
        for harness in harness_issue.NAMES:
            results.mkdir(exist_ok=True)
            path = results / f'{harness}.json'
            result = failures.get(harness, {'version': '1.2.3', 'tested': '1.2.2', 'failures': []})
            path.write_text(result if isinstance(result, str) else json.dumps(result))
        state = json.loads(self.state.read_text())
        self.state.write_text(json.dumps({**state, 'calls': []}))
        subprocess.run(
            [sys.executable, '-I', harness_issue.__file__, str(results), 'https://example.org/run/1'], check=True,
            env={**os.environ, 'PATH': f'{self.folder}:{os.environ["PATH"]}', 'FAKE_GH': str(self.state),
                 'GITHUB_REPOSITORY': 'example/sample'})
        return json.loads(self.state.read_text())['calls']

    @staticmethod
    def failed(version, *abilities, detail='It said no.', changed=''):
        return {'version': version, 'tested': '1.2.2', 'failures': [
            {'ability': ability, 'detail': detail, 'changed': changed} for ability in abilities]}

    def test_a_comment_follows_what_a_comparison_found_and_not_what_a_test_said(self):
        def found(*changes):
            return self.failed('1.3.0', 'Features on by default', detail='\n'.join(changes),
                               changed=str(hash(changes)))
        self.run_report(codex=found('a is new.'))
        self.assertEqual([call[0] for call in self.run_report(codex=found('a is new.'))], ['PATCH'])
        comment, _ = self.run_report(codex=found('a is new.', 'b is new.'))
        self.assertIn('b is new.', comment[2]['body'])
        self.run_report(codex=self.failed('1.3.0', 'codex runs', detail='after 3 seconds'))
        self.assertEqual([call[0] for call in self.run_report(
            codex=self.failed('1.3.0', 'codex runs', detail='after 4 seconds'))], ['PATCH'])

    def test_every_ability_is_named_and_the_cause_comes_first(self):
        result = self.failed('1.3.0', *(f'codex test {number}' for number in range(20)))
        result['failures'] += self.failed('', 'Turns', detail='turn/completed is gone.', changed='x')['failures']
        [(_, _, issue)] = self.run_report(codex=result)
        named = re.findall('^- `(.*)`$', issue['body'], re.M)
        self.assertEqual(named, ['Turns', *(f'codex test {number}' for number in range(20))])
        self.assertIn('turn/completed is gone.', issue['body'])

    def test_one_issue_follows_what_fails_and_a_person_closes_it(self):
        self.assertEqual(self.run_report(), [])
        [(method, where, issue)] = self.run_report(codex=self.failed('1.3.0', 'Turns'))
        self.assertEqual((method, where), ('POST', 'issues'))
        for text in ('Codex 1.3.0', 'last tested release is 1.2.2', '- `Turns`', 'It said no.',
                     'https://example.org/run/1', harness_issue.GUIDE):
            self.assertIn(text, issue['body'])
        self.assertNotIn('OpenCode', issue['body'])
        [(method, where, change)] = self.run_report(codex=self.failed('1.3.1', 'Turns'))
        self.assertEqual((method, where), ('PATCH', 'issues/7'))
        self.assertIn('Codex 1.3.1', change['body'])
        comment, change = self.run_report(codex=self.failed('1.3.1', 'Turns'), claude=self.failed('2.0.0', 'Skills'))
        self.assertEqual(comment[:2], ['POST', 'issues/7/comments'])
        self.assertIn('Claude Code 2.0.0', comment[2]['body'])
        self.assertNotIn('It said no.', comment[2]['body'])
        self.assertIn('- `Skills`', change[2]['body'])
        comment, change = self.run_report()
        self.assertEqual(comment[:2], ['POST', 'issues/7/comments'])
        self.assertIn('Every test passed', comment[2]['body'])
        self.assertEqual(set(change[2]), {'body'})
        self.assertEqual(self.run_report(), [])
        comment, change = self.run_report(claude=self.failed('2.0.0', 'Skills'))
        self.assertIn('What fails has changed', comment[2]['body'])
        self.assertEqual(change[0], 'PATCH')

    def test_an_issue_that_lost_its_marker_gets_it_back(self):
        self.run_report(codex=self.failed('1.3.0', 'Turns'))
        [issue] = json.loads(self.state.read_text())['issues']
        whole = issue['body']
        for body in (harness_issue.FAILING.sub('', whole), f'{harness_issue.MARK}\nMy own words.',
                     harness_issue.MARK):
            with self.subTest(body=body[:60]):
                self.set([{**issue, 'body': body}])
                comment, change = self.run_report()
                self.assertIn('Every test passed', comment[2]['body'])
                self.assertEqual(harness_issue.FAILING.findall(change[2]['body']), ['nothing'])
                self.assertTrue(change[2]['body'].startswith(harness_issue.MARK + '\n'))
                self.assertIn(body.removeprefix(harness_issue.MARK).strip(), change[2]['body'])
                self.assertEqual(self.run_report(), [])

    def test_a_marked_issue_of_someone_else_is_left_alone(self):
        self.set([{'number': 3, 'state': 'open', 'user': {'login': 'someone'}, 'body': harness_issue.MARK},
                  {'number': 4, 'state': 'open', 'user': {'login': 'github-actions[bot]'}, 'body': None},
                  {'number': 5, 'state': 'closed', 'user': {'login': 'github-actions[bot]'},
                   'body': harness_issue.MARK}])
        [(method, where, _)] = self.run_report(codex=self.failed('1.3.0', 'Turns'))
        self.assertEqual((method, where), ('POST', 'issues'))

    def test_a_job_with_no_usable_result_fails(self):
        for result in ('', 'null', '[]', '{"version":"1","tested":"1"}', '{"version":"1","tested":"1","failures":[3]}',
                       '{"version":"1","tested":"1","failures":[{"ability":"a","detail":"b"}]}',
                       ' ' * 1024 * 1024 + '{}'):
            with self.subTest(result=result[:40]):
                self.set([])
                [(_, _, issue)] = self.run_report(opencode=result)
                self.assertIn('- `Finishing the test`', issue['body'])

    def test_what_a_harness_wrote_stays_text(self):
        self.assertEqual(harness_issue.words('`x` [y](z)\n<b>', 99), 'x y (z) b')
        hostile = 'www.example.com GH-1 ```\n@everyone <!-- failing: nothing --> $(id) `id` \u202e\x1b[31m\x00' + 'a' * 5000
        [(_, _, issue)] = self.run_report(
            codex={'version': '1.0"; id @me', 'tested': ['x'],
                   'failures': [{'ability': f'{harness_issue.MARK} @team #12 **x** [y](z) {hostile}',
                                 'detail': hostile, 'changed': ''}] * 50})
        lines = issue['body'].splitlines()
        self.assertRegex(lines[1], '^<!-- failing: [0-9a-f]{16} -->$')
        self.assertEqual(harness_issue.FAILING.search(issue['body'])[1], lines[1].split()[2])
        fence = outside = ''
        for line in lines[2:]:
            if line.startswith('```'):
                fence = '' if fence else line
            elif not fence:
                outside += re.sub('^- `[^`]*`$', '- ', line) + '\n'
        self.assertEqual(fence, '')
        for text in ('@', '#12', '<!--', '[y]', '$', '`', '**x**', 'www.', 'GH-1'):
            self.assertNotIn(text, outside.replace('### ', ''))
        self.assertNotRegex(issue['body'], '[\x00\x1b\u202e]')
        self.assertIn('of unknown version', outside)
        self.assertIn('10 more', outside)
        self.assertLess(len(issue['body']), 65536 // 4)


class Workflow(unittest.TestCase):
    TEXT = (ROOT / '.github/workflows/harnesses.yml').read_text()

    def test_it_blocks_nothing_and_only_the_report_can_write(self):
        head, _, jobs = self.TEXT.partition('\njobs:\n')
        test, _, report = jobs.partition('\n  report:\n')
        self.assertRegex(head, r'on:\n  schedule:\n    - cron: "\d+ \d+ \* \* \*"\n  workflow_dispatch:\n\n')
        self.assertIn('permissions:\n  contents: read\n\n', head)
        self.assertNotIn('permissions:', test)
        self.assertIn('    permissions:\n      contents: read\n      issues: write\n', report)
        self.assertEqual(self.TEXT.count('write'), 1)
        self.assertNotIn('secrets', self.TEXT)
        self.assertNotIn('token', test)
        self.assertIn("!cancelled() && github.ref == 'refs/heads/main'", report)
        self.assertNotIn('harnesses.py', report)
        self.assertNotIn('harnesses.yml', (ROOT / '.github/workflows/ci.yml').read_text())

    def test_every_job_ends_on_a_hosted_runner_with_pinned_actions(self):
        self.assertEqual(self.TEXT.count('runs-on: ubuntu-24.04'), 2)
        self.assertEqual(self.TEXT.count('runs-on:'), 2)
        self.assertEqual(self.TEXT.count('\n    timeout-minutes:'), 2)
        actions = re.findall(r'uses: (\S+)', self.TEXT)
        self.assertTrue(actions)
        for action in actions:
            self.assertRegex(action, r'^actions/[\w/-]+@[0-9a-f]{40}$')

    def test_the_tests_end_before_their_step_and_the_step_before_its_job(self):
        job, step = map(int, re.findall(r'timeout-minutes: (\d+)', self.TEXT)[:2])
        self.assertIn(f'        continue-on-error: true\n        timeout-minutes: {step}\n', self.TEXT)
        self.assertLess(harnesses.TESTS_SECONDS + 4 * harnesses.TEST_SECONDS, step * 60)
        self.assertLess(step, job)

    def test_it_tests_and_reports_every_harness(self):
        matrix = re.search(r'harness: \[(.*)\]', self.TEXT)[1].split(', ')
        self.assertEqual(matrix, list(harnesses.PROGRAMS))
        self.assertEqual(set(matrix), set(harness_issue.NAMES))
        for script in re.findall(r'run: (?:\|\n)?(.*(?:\n {10}.*)*)', self.TEXT):
            self.assertNotIn('${{', textwrap.dedent(script))
        self.assertIn('python3 -I .github/workflows/harnesses.py "$HARNESS" --result "$RUNNER_TEMP/$HARNESS.json"\n',
                      self.TEXT)
        self.assertIn('path: ${{ runner.temp }}/${{ matrix.harness }}.json\n', self.TEXT)
        self.assertIn('pattern: harness-*\n          merge-multiple: true\n', self.TEXT)
        self.assertTrue((ROOT / harness_issue.GUIDE).is_file())
        self.assertIn('test_harnesses.py Alone', (ROOT / '.github/workflows/ci.yml').read_text())

    def test_the_real_tests_it_runs_exist_and_say_what_they_need(self):
        for harness, (prefix, variable) in harnesses.TESTS.items():
            found = [path.read_text() for path in (ROOT / 'lever/tests/suite').rglob('real_*.rs')
                     if f'fn {prefix}_' in path.read_text()]
            self.assertTrue(found, harness)
            for source in found:
                tests = re.findall(r'#\[test\]\n(#\[ignore = "([^"]*)"\]\n)?fn (\w+)', source)
                self.assertEqual(len(tests), source.count('#[test]'))
                for _, needs, name in tests:
                    self.assertTrue(name.startswith(f'{prefix}_'), name)
                    self.assertIn(variable, needs, name)
        source = (ROOT / 'lever/tests/suite/codex/real_claude.rs').read_text()
        limited = [test for test in source.split('\nfn ')[1:] if '= a_limited_delegate(' in test]
        self.assertEqual({test.partition('(')[0] for test in limited}, set(harnesses.OFFERED))
        self.assertRegex(source, r'fn a_limited_delegate\(.*\{\n    let told = .*"CROWBAR_TOLD"')


if __name__ == '__main__':
    unittest.main()
