"""Read from a harness's own program what Lever depends on, with no account.

Usage: CROWBAR_TOLD=SOCKET harness_facts.py HARNESS PROGRAM [--record] < FACTS

Sends JSON to SOCKET, which it opens before PROGRAM starts: for each ability,
a list of everything there is of a kind, or an object with what Lever reads
and the type it has. FACTS is the same from the last tested release. Without
`--record`, only what it names in an object is read again. Run it with
`python3 -I` and no network.
"""
import base64
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

LEVER = Path(__file__).resolve().parents[2] / 'lever/src'
ABILITIES = (
    ('item/', 'What a turn shows and asks'),
    ('turn/', 'Turns'),
    ('thread/fork', 'Side and native forks'),
    ('thread/sample', 'Suggestions'),
    ('thread/compact', 'Compaction'),
    ('thread/goal', 'Goals'),
    ('thread/turns', 'Reading a thread’s history'),
    ('thread/list', 'Finding threads started elsewhere'),
    ('thread/', 'Opening and changing a thread'),
    ('serverRequest/', 'Requests to the person'),
    ('account/', 'Sign-in and limits'),
    ('model/', 'Models and efforts'),
    ('collaborationMode/', 'Planning'),
    ('skills/', 'Skills'),
    ('mcpServer', 'Tool servers'),
    ('config', 'Access'),
    ('experimentalFeature/', 'Turning features off'),
    ('', 'The connection'),
)


def sources(folder):
    """What Lever's adapter says, without its tests."""
    return '\n'.join(path.read_text().split('#[cfg(test)]\nmod tests')[0]
                     for path in sorted((LEVER / folder).glob('*.rs')) if path.name != 'tests.rs')


def snake(name):
    return re.sub(r'(?<!^)(?=[A-Z])', '_', name).lower()


class Read:
    """The names Lever's adapter reads or sends: its quoted words and the
    fields of its structures."""

    def __init__(self, source):
        self.quoted = {name for text in re.findall(r'"([\w./-]+)"', source) for name in re.split('[./]', text)}
        self.fields = set(re.findall(r'^ +(?:pub(?:\(\w+\))? )?(\w+): ', source, re.M))

    def __contains__(self, name):
        return name in self.quoted or snake(name) in self.fields


class Protocol:
    """What Lever reads of Codex's schema, by the way it gets there. A type is
    described wherever Lever meets it."""

    def __init__(self, definitions, source, recorded):
        self.types = {**definitions, **definitions.get('v2', {})}
        self.read = Read(source)
        self.methods = set(re.findall(r'"(\w+(?:/\w+)*)"', source))
        self.known = {key for facts in recorded.values() if isinstance(facts, dict) for key in facts}
        self.ways = {key[:end] for key in self.known for end in range(1, len(key) + 1)}
        self.within = set()
        self.facts = {}

    def note(self, key, facts, wanted):
        if key in self.known if self.known else wanted:
            self.facts.setdefault(key, set()).update(facts)

    def reads(self, name, sent):
        return name in self.read.quoted if sent else name in self.read

    def shape(self, schema, within=()):
        """The kinds of value, with each object, list and named value the same
        whatever its type is called."""
        if not isinstance(schema, dict):
            return {'any'}
        if '$ref' in schema:
            name = schema['$ref'].rsplit('/', 1)[1]
            return set() if name in within else self.shape(self.types.get(name, {}), (*within, name))
        for group in ('allOf', 'anyOf', 'oneOf'):
            if group in schema:
                return set().union(*(self.shape(part, within) for part in schema[group]))
        kinds = schema.get('type', 'object' if 'properties' in schema else 'any')
        return set(kinds if isinstance(kinds, list) else [kinds])

    def walk(self, way, schema, sent):
        if not isinstance(schema, dict) or (self.known and way not in self.ways):
            return
        if '$ref' in schema:
            name = schema['$ref'].rsplit('/', 1)[1]
            if name in self.types and name not in self.within:
                self.within.add(name)
                self.walk(way, self.types[name], sent)
                self.within.remove(name)
            return
        for group in ('allOf', 'anyOf', 'oneOf'):
            for part in schema.get(group, []):
                self.walk(way, part, sent)
        for value in schema.get('enum', []):
            self.note(f'{way} = {value}', ['offered'], value in self.read.quoted)
        properties = {name: value for name, value in schema.get('properties', {}).items() if isinstance(value, dict)}
        variant = next((properties[name]['enum'][0] for name in ('type', 'kind')
                        if len(properties.get(name, {}).get('enum', [])) == 1), None)
        if variant is not None:
            way = f'{way}<{variant}>'
            if not self.known and variant not in self.read.quoted:
                return
            self.note(way, ['offered'], True)
        for name, value in properties.items():
            field = f'{way}.{name}'
            if value.get('enum') != [variant] and (self.known or self.reads(name, sent)):
                self.note(field, self.shape(value), True)
                self.walk(field, value, sent)
        if sent and (properties or schema.get('type') == 'object' or way.endswith(' params')):
            needs = schema.get('required', [])
            self.note(f'{way} needs', needs, self.read.quoted.issuperset(needs))
        for part in ('items', 'additionalProperties'):
            self.walk(f'{way}[]', schema.get(part), sent)

    def abilities(self):
        messages = [(message['properties']['method']['enum'][0], group, message['properties'].get('params', {}))
                    for group in ('ServerNotification', 'ServerRequest', 'ClientRequest')
                    for message in self.types[group]['oneOf']]
        found = {}
        for prefix, ability in ABILITIES:
            for method, group, params in [message for message in messages if message[0].startswith(prefix)]:
                messages.remove((method, group, params))
                if method not in self.methods and not self.known:
                    continue
                asks = group == 'ClientRequest'
                self.note(method, ['offered'], True)
                self.walk(f'{method} params', params, asks)
                named = re.search(r'/(\w+)Params"', json.dumps(params))
                name = named[1] if named else re.sub(r'(?:^|/)(\w)', lambda first: first[1].upper(), method)
                self.walk(f'{method} result', self.types.get(f'{name}Response'), not asks)
                if self.facts:
                    found.setdefault(ability, {}).update({
                        key: sorted(facts) if key.endswith(' needs') else ' or '.join(sorted(facts))
                        for key, facts in self.facts.items()})
                    self.facts = {}
        return found


def codex(program, recorded, record):
    listed = subprocess.run([program, 'features', 'list'], check=True, capture_output=True, text=True).stdout
    rows = [line.split() for line in listed.splitlines()]
    on = {row[0]: ' '.join(row[1:-1]) for row in rows if len(row) > 2 and row[-1] == 'true'}
    if not on:
        raise SystemExit('Codex listed no feature that is on.')
    with tempfile.TemporaryDirectory() as folder:
        subprocess.run([program, 'app-server', 'generate-json-schema', '--experimental', '--out', folder], check=True)
        schema = json.loads((Path(folder) / 'codex_app_server_protocol.schemas.json').read_text())
    source = sources('codex')
    if record:
        recorded = Protocol(schema['definitions'], source, {}).abilities()
    return {'Features on by default': sorted(on),
            'Features nothing can turn off': sorted(name for name, stage in on.items() if stage == 'removed'),
            **Protocol(schema['definitions'], source, recorded).abilities()}


SERVICES = ('opencode.provider.', 'opencode.prompt.', 'opencode.websearch.')


def loaded_session(lines):
    """What OpenCode's server says of a session, once that stays the same."""
    address = password = None
    for line in lines:
        if found := re.search(r'listening on (http://127\.0\.0\.1:\d+)', line):
            address = found[1]
        elif found := re.match(r'server password (\S+)', line):
            password = found[1]
        if address and password:
            break
    sign_in = base64.b64encode(f'opencode:{password}'.encode()).decode()

    def ask(path, body=None):
        request = urllib.request.Request(f'{address}/api/{path}', body, {
            'authorization': f'Basic {sign_in}', 'content-type': 'application/json'})
        with urllib.request.urlopen(request, timeout=20) as reply:
            return json.load(reply)['data']

    def loaded():
        plugins = [row.get('id') or json.dumps(row.get('source')) for row in ask('plugin')]
        return {'Plugins a session loads': sorted(name for name in plugins if not name.startswith(SERVICES)),
                'Tool servers a session starts': sorted(row['name'] for row in ask('mcp')),
                'Experimental features on by default':
                    sorted(name for name, state in ask('experimental/flag').items() if state)}

    ask('session', b'{}')
    found, since, deadline = loaded(), time.monotonic(), time.monotonic() + 60
    while not found['Plugins a session loads'] or time.monotonic() < since + 3:
        if time.monotonic() > deadline:
            if found['Plugins a session loads']:
                raise SystemExit('OpenCode still changed a new session after 60 seconds.')
            raise SystemExit('OpenCode listed no plugin in 60 seconds. It still loads them or it has none.')
        time.sleep(0.5)
        if (now := loaded()) != found:
            found, since = now, time.monotonic()
    return found


def opencode(program, _recorded, _record):
    with subprocess.Popen([program, 'serve', '--port', '0'], stdout=subprocess.PIPE, text=True) as server:
        try:
            return loaded_session(server.stdout)
        finally:
            server.kill()


def fields(value, read, way, found):
    if isinstance(value, list):
        for item in value:
            fields(item, read, f'{way}[]', found)
    elif isinstance(value, dict):
        for name, item in value.items():
            if name in read:
                kind = {dict: 'object', list: 'list', str: 'text', bool: 'yes or no', type(None): None}.get(
                    type(item), 'number')
                if kind or f'{way}.{name}' not in found:
                    found[f'{way}.{name}'] = kind
                fields(item, read, f'{way}.{name}', found)


CONTROL = 'The control protocol'
ASKED = ('initialize', 'list_permission_rules', 'get_hooks_listing', 'mcp_status', 'get_settings', 'get_context_usage')


def answer(lines, ask):
    """What Claude Code replies to one control request."""
    for line in lines:
        message = json.loads(line)
        if message.get('type') == 'control_response' and message['response'].get('request_id') == ask:
            return message['response'].get('response')
    raise SystemExit(f'Claude Code ended before it answered {ask}.')


def claude(program, recorded, record):
    read = Read(sources('claude')) if record else set(re.findall(r'\w+', ' '.join(recorded[CONTROL])))
    command = [program, '--output-format', 'stream-json', '--input-format', 'stream-json', '--verbose',
               '--no-session-persistence', '--settings', '{"disableAllHooks":true}', '--strict-mcp-config']
    found = {}
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1) as process:
        try:
            for ask in ASKED:
                process.stdin.write(json.dumps({'type': 'control_request', 'request_id': ask,
                                                'request': {'subtype': ask}}) + '\n')
                fields(answer(process.stdout, ask), read, ask, found)
        finally:
            process.kill()
    return {CONTROL: {key: kind for key, kind in found.items() if kind}}


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 127) << shift
        shift += 7
        if byte < 128:
            return value, at


def message(data, at=0, end=None):
    """The fields of a Protocol Buffers message, up to what is none."""
    end = len(data) if end is None else end
    while at < end:
        tag, at = varint(data, at)
        if tag & 7 == 2:
            size, at = varint(data, at)
            if at + size > end:
                return
            yield tag >> 3, data[at:at + size]
            at += size
        elif tag & 7 == 0:
            value, at = varint(data, at)
            yield tag >> 3, value
        elif tag & 7 in (1, 5):
            at += 8 if tag & 7 == 1 else 4
        else:
            return


KINDS = {1: 'double', 2: 'float', 3: 'int64', 4: 'uint64', 5: 'int32', 8: 'bool', 9: 'string', 11: 'message',
         12: 'bytes', 13: 'uint32', 14: 'enum'}


class Definitions:
    """The message definitions a program carries of itself."""

    def __init__(self, data):
        self.messages = {}
        self.enums = {}
        files = {}
        for start in re.finditer(rb'(?s)(?=\x0a(.)([\w./-]{1,121}\.proto)\x12)', data):
            if start[1][0] != len(start[2]):
                continue
            found = []
            try:
                for tag, value in message(data, start.start()):
                    if not 1 <= tag <= 14 or (tag == 1 and found):
                        break
                    found.append((tag, value))
            except IndexError:
                pass
            if found and len(found) > len(files.get(found[0][1], [])):
                files[found[0][1]] = found
        for found in files.values():
            package = next((value.decode() for tag, value in found if tag == 2), '')
            for tag, value in found:
                if tag in (4, 5) and isinstance(value, bytes):
                    try:
                        self.add(value, f'.{package}', tag == 5)
                    except (LookupError, UnicodeDecodeError, AttributeError, TypeError):
                        continue

    def add(self, data, scope, enum):
        parts = list(message(data))
        name = f'{scope}.{dict(parts)[1].decode()}'
        rows = [dict(message(value)) for tag, value in parts if tag == 2]
        if enum:
            self.enums[name] = {row.get(2, 0): row[1].decode() for row in rows}
            return
        self.messages[name] = {row[3]: row for row in rows}
        for tag, value in parts:
            if tag in (3, 4):
                self.add(value, name, tag == 4)

    def field(self, root, tags):
        """The name and type a path of field numbers has, its enum and the
        fields inside it."""
        names, kind, owner = [], None, root
        for tag in tags:
            row = self.messages.get(owner, {}).get(int(tag))
            if row is None:
                return None, {}, []
            names.append(row[1].decode())
            kind = ('repeated ' if row.get(4) == 3 else '') + KINDS.get(row.get(5), 'other')
            owner = row.get(6, b'').decode()
        return (f'{".".join(names)}: {kind}', self.enums.get(owner, {}),
                sorted(row[1].decode() for row in self.messages.get(owner, {}).values()))


RECORD = 'Checking a delegate limited to reading before its brief'
TABLES = {'trajectory_metadata_blob': '.exa.cortex_pb.CortexTrajectoryMetadata',
          'executor_metadata': '.exa.cortex_pb.ExecutorMetadata', 'steps': '.gemini_coder.Step'}


def antigravity(program, recorded, record):
    definitions = Definitions(Path(program).read_bytes())
    source = (LEVER / 'antigravity/review/record.rs').read_text()
    compared = {int(number) for group in re.findall(r'Int\(([\d |]+)\)', source) for number in group.split('|')}
    found = {}
    for key in recorded[RECORD]:
        table, tags, *what = key.split()
        fact, values, inside = definitions.field(TABLES[table], tags.split('.'))
        if what == ['fields']:
            found[key] = inside
        elif not what:
            found[key] = fact
            found.update({f'{key} = {number}': value for number, value in sorted(values.items())
                          if (number in compared if record else f'{key} = {number}' in recorded[RECORD])})
    return {RECORD: found}


if __name__ == '__main__':
    harness, path, *options = sys.argv[1:]
    read = {'codex': codex, 'opencode': opencode, 'claude': claude, 'antigravity': antigravity}[harness]
    with socket.socket(socket.AF_UNIX) as told:
        told.connect(os.environ['CROWBAR_TOLD'])
        told.sendall(json.dumps(read(path, json.load(sys.stdin), options == ['--record'])).encode())
