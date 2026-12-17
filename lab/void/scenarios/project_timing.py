"""Time ordinary drawer navigation over synthetic, completed threads in a disposable guest."""
from pathlib import Path
import tempfile

from scenarios import interactions
from scenarios.agent_threads import StubModelSession


ROOT = '/tmp/crowbar-project-timing'
SIZES = {'small': (2, 20), 'large': (30, 600)}


def actions(scroll):
    return ('list', 'scroll', 'draft', 'type') if scroll else ('list', 'draft', 'type')


def fixture(size):
    count, total = SIZES[size]
    folders = [f'{ROOT}/Workshop-{i + 1:02}' for i in range(count)]
    rows = [(f'timing-{i:04}', f'Route notes {i:04}', folders[i % count], 1700000000 - i * 60)
            for i in range(total)]
    return folders, rows


def seed_script(database, folders, rows, *, answers=None):
    return f"""
from contextlib import closing
from pathlib import Path
import sqlite3

with closing(sqlite3.connect({('file:' + database + '?mode=rw')!r}, uri=True)) as db, db:
    if db.execute('SELECT 1 FROM threads LIMIT 1').fetchone():
        raise ValueError('expected an empty lab thread store')
    for folder in {folders!r}:
        Path(folder).mkdir()
    answers = {answers or {}!r}
    for thread, title, cwd, stamp in {rows!r}:
        db.execute('''INSERT INTO threads (id,title,cwd,created_at,updated_at,title_by,harness_instance,model)
                      VALUES (?,?,?,?,?,'person','opencode','stub/stub-1')''', (thread,title,cwd,stamp,stamp+1))
        db.execute('''INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
                      VALUES (?,1,?,?,'done',?,?)''', (thread,title,answers.get(thread, 'The route is ready.'),stamp,stamp+1))
"""


def register_projects(request, folders):
    for path in folders:
        if request({'op': 'open-project', 'path': path})['reply'] != 'project-saved':
            raise AssertionError('Lever did not open the fixture folder')
    projects = request({'op': 'projects'})['projects']
    ids = {p['primary']: p['id'] for p in projects}
    if (len(projects) != len(folders) or set(ids) != set(folders) or len(set(ids.values())) != len(folders)
            or not all(ids.values())):
        raise AssertionError('expected one distinct project per fixture folder')
    return ids


def verify_threads(threads, rows, projects):
    expected = [(tid, title, cwd, projects.get(cwd), 1, 'done') for tid, title, cwd, _ in rows]
    actual = [(t['thread'], t['title'], t['cwd'], t.get('project'), t['turns'], t['state']) for t in threads]
    if actual != expected:
        raise AssertionError('Lever did not list the expected threads, order, folders and project membership')


def seed(stub, size, baseline):
    session = stub.session
    folders, rows = fixture(size)

    def ready():
        return stub.lever_surface({'op': 'status'}).get('reply') == 'status'

    session.wait('Lever is ready', ready)
    session.run('sv stop /var/service/crowbar-lever')
    try:
        database = stub.home + '/.local/state/crowbaros/lever/lever.sqlite'
        session.python(seed_script(database, folders, rows), stub.person)
    finally:
        session.run('sv start /var/service/crowbar-lever')
    session.wait('Lever reopened the fixture', ready)
    request = stub.lever_surface
    projects = {} if baseline else register_projects(request, folders)

    def placed():
        threads = request({'op': 'list'})['threads']
        return threads if all(t.get('project') or t['cwd'] not in projects for t in threads) else None

    threads = session.wait('Lever recognized the project of each thread', placed)
    verify_threads(threads, rows, projects)
    session.log(f'Verified {len(threads)} threads, {len(folders)} folders and {len(projects)} projects')
    return len(projects), threads


def shortcut(qmp, key):
    qmp.command('input-send-event', events=[
        {'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': code}}}
        for code, down in [('ctrl', True), (key, True), (key, False), ('ctrl', False)]])


def read_drawer(qmp, path):
    qmp.command('screendump', filename=str(path), device='gpu0', head=0, format='ppm')
    header = b'P6\n1280 960\n255\n'
    with path.open('rb') as stream:
        if stream.read(len(header)) != header:
            raise AssertionError('expected a 1280 × 960 RGB display')
        stream.seek(interactions.TOP * interactions.ROW_BYTES, 1)
        pixels = stream.read()
    if len(pixels) != (960 - interactions.TOP) * interactions.ROW_BYTES:
        raise AssertionError('incomplete display capture')
    return interactions.ink(pixels, 870, 185, 260, 250) + interactions.ink(pixels, 870, 770, 260, 125)


def visible_rows(view):
    if not view['state']['list_view']:
        return {}
    rows = {c['id']: c['y'] for c in view['controls'] if c['id'].startswith(('thread:timing-', 'project-heading:'))}
    if view.get('projects'):
        headings = {'project-heading:' + p['id'] for p in view['projects']}
        return rows if rows.keys() <= headings else {}
    rows.pop('project-heading:none', None)
    return rows


def displacement(before, after):
    common = before.keys() & after.keys()
    return min((before[key] - after[key] for key in common), default=0)


def composer(view, text=''):
    state = view['state']
    return (not state['list_view'] and state['thread'] is None and not state['turns'] and state.get('cwd') is None
            and view['draft'] == text and StubModelSession.control(view, 'send'))


def exercise(session, read, runs, scroll=True):
    qmp = session.qmp
    reference = {}
    sequence = actions(scroll)
    trace = {key: [] for key in sequence}

    def expect(label, matches):
        return session.wait(label, lambda: (v := session.agent_view()) and v['drawer_up']
                            and v['state']['connected'] and matches(v) and v, timeout=10)

    def step(key, send, matches):
        before = read()
        if key in reference:
            if not interactions.rows_moved(before, reference[key]):
                raise AssertionError(f'no distinct starting frame for {key}')
            trace[key].append(interactions.response(send, read, lambda frame: frame == reference[key], key))
        else:
            send()
        view = expect(f'drawer confirms {key}', matches)
        if key not in reference:
            reference[key] = session.wait(f'distinct {key} frame', lambda: (p := read())
                                          and interactions.rows_moved(before, p) and p, timeout=5)
        if read() != reference[key]:
            raise AssertionError(f'{key} changed after sampling')
        if len(trace[key]) == 1:
            session.capture(f'project-{sequence.index(key) + 1:02}-{key}')
        return view

    if scroll:
        qmp.pointer(1268 / 1280, 480 / 960)
    session.key('ctrl', 'n')
    expect('an empty draft before opening the list', composer)
    for trial in range(runs + 1):
        rows = visible_rows(step('list', lambda: shortcut(qmp, 'l'), visible_rows))
        if scroll:
            moved = step('scroll', lambda: interactions.button(qmp, 'wheel-down'),
                         lambda view: displacement(rows, visible_rows(view)) > 0)
            if trial:
                trace['scroll'][-1]['distance_px'] = round(displacement(rows, visible_rows(moved)), 1)
        step('draft', lambda: shortcut(qmp, 'n'), composer)
        step('type', lambda: session.tap('m'), lambda view: composer(view, 'm'))
        session.tap('backspace')
        expect('Backspace clears the draft', composer)
        session.wait('the empty draft is visible again', lambda: read() == reference['draft'], timeout=5)
    return trace


def harness_starts(stub):
    log = stub.home + '/.local/state/crowbaros/lever/lever.log'
    return int(stub.session.run(f"awk '/ harness: started / {{n++}} END {{print n+0}}' {log}"))


def run(session, size, baseline, runs, scroll):
    with StubModelSession(session, tmp=ROOT, seed_clipboard=False) as stub:
        stub.write_opencode_cfg(include_spare=False)
        projects, threads = seed(stub, size, baseline)
        expected = {t['project'] for t in threads if t.get('project')}
        session.key('meta_l', 'spc')
        session.wait('the drawer has the verified Lever list', lambda: (v := session.agent_view()) and v['drawer_up']
                     and v['state']['connected'] and v['state']['threads'] == threads
                     and {p['id'] for p in v.get('projects', [])} == expected)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available',
                     lambda: (state := session.agent_view()['state']) and state['models_chosen']
                     and [m['id'] for m in state['models']] == ['stub/stub-1'])
        starts = harness_starts(stub)
        session.check('Lever recorded the setup probe', starts > 0)
        session.run(f'touch {stub.tmp}/stub.jsonl')
        with tempfile.TemporaryDirectory(dir='/dev/shm') as tmp:
            raw = Path(tmp) / 'drawer.ppm'
            trace = exercise(session, lambda: read_drawer(session.qmp, raw), runs, scroll)
        idle = {'harness_starts': harness_starts(stub) - starts,
                'model_requests': int(session.run(f'wc -l < {stub.tmp}/stub.jsonl'))}
        session.check('Drawer navigation starts no harness and sends no Model request',
                      not any(idle.values()), str(idle))
        return {'projects': projects, 'idle': idle, 'trace': trace}
