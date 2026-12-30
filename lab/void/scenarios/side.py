from contextlib import contextmanager
import json
import shlex
import time

import guest
from desktop_session import APPEARANCE_CONFIG
from scenarios import drafts, drawer, notifications
from scenarios.agent_threads import StubModelSession


SCRIPT = guest.ROOT / 'lever/tests/suite/codex_stub.py'
SETTINGS = 'crowbaros/lever.json'
PERSON = f'/run/user/{guest.void_base.PERSON_UID}/crowbar-lever/person'
NOTES = 'Keep these notes'
TARGET = dict(instance='fixture', model='fixture', effort='high')


def settings(folder):
    instance = {'kind': 'codex', 'id': 'fixture', 'name': 'Fixture', 'enabled': True,
                'program': '/usr/bin/python3', 'args': [folder + '/codex_stub.py'], 'config_dir': folder}
    return {'version': 1, 'instances': [instance], 'new_thread': {}}


@contextmanager
def scripted_codex(session):
    session.run('sv stop crowbar-lever')
    try:
        with session.backup_config([SETTINGS], prefix='crowbar-side-') as folder:
            stub = StubModelSession(session, tmp=folder, seed_clipboard=False)
            script = shlex.quote(folder + '/codex_stub.py')
            session.guest.ssh(f'cat > {script} && chmod 644 {script}', input=SCRIPT.read_text())
            session.python(f"""
from pathlib import Path
root = Path({folder!r})
(root / 'with-forks').touch()
(root / 'record-parent').touch()
(root / 'full').touch()
(root / 'workspace').write_text('example')
cfg = Path({stub.home!r}) / '.config' / {SETTINGS!r}
cfg.parent.mkdir(parents=True, exist_ok=True)
temp = root / 'settings.json'
temp.write_text({json.dumps(settings(folder))!r})
temp.chmod(0o600)
temp.replace(cfg)
""", stub.person)
            try:
                session.run('sv start crowbar-lever')
                session.wait('the drawer sees only the scripted harness',
                             lambda: (v := session.agent_view()) and v['state']['connected']
                             and v['state']['harnesses'] == ['Fixture'])
                yield stub
            finally:
                session.run('sv stop crowbar-lever')
    finally:
        session.run('sv start crowbar-lever')


def person(stub, **request):
    return stub.session.ask_framed(PERSON, request, user=stub.person, timeout=60)


def delegate(stub, parent, key, brief, *, turn=1, **options):
    receipt = person(stub, op='delegate', thread=parent, turn=turn, key=key,
                     assignments=[dict(TARGET, brief=brief, **options)])
    if receipt['reply'] != 'delegated':
        raise AssertionError(f'Lever did not take the task: {receipt}')
    task, = receipt['tasks']
    if 'refusal' in task:
        raise AssertionError(f'The task did not start: {task["refusal"]}')
    return dict(task, group=receipt['group'])


def fixture_file(stub, name, text=None):
    path = f'{stub.tmp}/{name}'
    change = '.unlink(missing_ok=True)' if text is None else f'.write_text({text!r})'
    stub.session.python(f'from pathlib import Path; Path({path!r}){change}', stub.person)


def read(stub, name):
    return stub.session.run('cat ' + shlex.quote(stub.tmp + '/' + name))


def controls(view):
    return {c['id'] for c in view['controls']}


def visible(view, thread):
    state = view['state']
    return not state['list_view'] and not state['loading'] and state['thread'] == thread


def attached(view, parent, turn, context, *endings):
    state = view['state']
    source = {'thread': parent, 'turn': turn, 'context': context, 'independent': False}
    if (state['thread'] and visible(view, state['thread']) and state.get('side') == source
            and state['turns'] and state['turns'][-1]['state']['kind'] in endings):
        return state['thread']
    return None


def quote_count(view):
    return sum(c.startswith('staged-quote:') for c in controls(view))


def open_draft(view, text, quotes=0):
    return (visible(view, None) and 'side-back' in controls(view) and view['draft'] == text
            and quote_count(view) == quotes and not view['state']['turns'] and not view['state']['sending'])


def thread_links(view, target):
    return [c for c in view['controls'] if c['id'] == 'thread-link:' + target]


def select_link(stub, target, action):
    session = stub.session
    links = session.wait('the answer has a selectable thread link',
                         lambda: thread_links(session.agent_view(), target))
    link = max(links, key=lambda c: c['y'])
    y = (link['y'] + link['h'] / 2) / 960
    session.qmp.pointer((link['x'] + 1) / 1280, y)
    session.button(True)
    try:
        session.qmp.pointer((link['x'] + link['w'] - 1) / 1280, y)
        time.sleep(0.2)
    finally:
        session.button(False)
    stub.click_control(action, click=session.click)


def widen(stub, control):
    session = stub.session
    for _ in range(18):
        before = session.agent_view()
        if control in controls(before):
            return
        x = stub.control(before, 'resize')['x']
        session.key('ctrl', 'alt', 'left')
        session.wait('the drawer grows to the left',
                     lambda: (edge := stub.control(session.agent_view(), 'resize')) and edge['x'] < x)
    raise AssertionError(f'Drawer never reached {control}')


def picture(session, stage):
    drawer.frame(session, 'side-' + stage, min_canvas=0.20)


def send(stub, text, thread=None):
    sent = person(stub, op='send', text=text, cwd='/tmp', instance='fixture', thread=thread)
    session = stub.session
    session.check('Lever accepts the scripted parent message', sent['reply'] == 'sent')
    tid = sent['thread']
    expected = 'working' if text == 'wait' else 'done'
    session.wait('the scripted turn reaches the expected state',
                 lambda: any(t['thread'] == tid and t['state'] == expected
                             for t in session.agent_view()['state']['threads']))
    return tid


def record(stub, thread):
    return stub.lever_surface({'op': 'resume', 'thread': thread})


def like_parent(saved, parent):
    return (saved['side']['thread'] == parent['thread']
            and all(saved[key] == parent[key] for key in ('mode', 'instance', 'model', 'effort', 'cwd'))
            and all(saved.get(key) == parent.get(key) for key in ('copy_id', 'copy_path', 'copy_source', 'copy_branch')))


def listed_in_copy(rows, parent, child, project, copy):
    return {row['thread'] for row in rows if row.get('project') == project and row.get('copy_id') == copy
            and not row.get('copy_removed')} == {parent, child}


def prompts(stub):
    return [json.loads(line) for line in read(stub, 'parent-prompts').splitlines()]


def run(session):
    with scripted_codex(session) as stub:
        drafts.open_drawer(session)
        reference = send(stub, 'Published dates')
        fixture_file(stub, 'side-answer', f'Check [the dates](crowbar-thread://{reference}).')
        parent = send(stub, 'Check the days')
        person(stub, op='instances')
        person(stub, op='models', instance='fixture', cwd='/tmp')
        if not session.agent_view()['state']['list_view']:
            session.key('ctrl', 'l')
        stub.click_control('thread:' + parent, click=session.click)
        session.wait('the parent opens without a project',
                     lambda: (v := session.agent_view()) and visible(v, parent) and 'side' in controls(v)
                     and any(t['thread'] == parent and not t.get('project') for t in v['state']['threads']))
        exercise(stub, parent, reference)
        managed_copy(stub)


def exercise(stub, parent, reference):
    session = stub.session

    def click(control):
        stub.click_control(control, click=session.click)

    def home(text=NOTES, quotes=1):
        session.wait('Back restores the original draft and selection',
                     lambda: (v := session.agent_view()) and visible(v, parent) and v['draft'] == text
                     and quote_count(v) == quotes and 'side' in controls(v))

    def question(text, turn, context, *endings):
        session.type(text)
        session.wait('typing goes to the Side message box', lambda: session.agent_view()['draft'] == text)
        session.key('ret')
        child = session.wait('the new Side reports its context and turn state',
                             lambda: attached(session.agent_view(), parent, turn, context, *endings), timeout=60)
        return child

    def ask(text, turn, context, *endings):
        child = question(text, turn, context, *endings)
        session.check('the Side keeps the parent folder, harness, Model, effort and access',
                      like_parent(record(stub, child), record(stub, parent)))
        return child

    for command, staged in [('/side', ''), ('/btw Why', 'Why')]:
        session.type(command)
        session.key('ret')
        session.wait('the shortcut opens an unsent Side', lambda: open_draft(session.agent_view(), staged))
        stub.empty_the_box()
        click('side-back')
        home('', 0)
    session.check('closing empty Side drafts creates no thread',
                  len(stub.lever_surface({'op': 'list'})['threads']) == 2)
    session.type(NOTES)
    home(NOTES, 0)
    select_link(stub, reference, 'ask-in-side')
    session.wait('Ask in Side stages the selection without sending', lambda: open_draft(session.agent_view(), '', 1))
    picture(session, '01-quote')
    fixture_file(stub, 'side-answer', f'Friday. See [the dates](crowbar-thread://{reference}).')
    native = ask('Which day', 1, 'native', 'done')
    source = json.loads(read(stub, f'native-{parent}.json'))
    copy = json.loads(read(stub, f'native-{native}.json'))
    session.check('a separate session with the same access copied only the completed parent turn',
                  len(source) == 1 and len(copy) == 2 and copy[:-1] == source
                  and read(stub, 'access') == 'dangerFullAccess/never' and NOTES not in str(prompts(stub)))
    picture(session, '02-native')
    session.check('the quote and the answer both show the thread link',
                  len(thread_links(session.agent_view(), reference)) == 2)
    select_link(stub, reference, 'add-to-conversation')
    home()
    fixture_file(stub, 'side-answer')
    session.check('Add to conversation stages text without another parent turn', len(record(stub, parent)['turns']) == 1)
    picture(session, '03-parent')
    send(stub, 'wait', parent)
    session.wait('the parent is answering', lambda: record(stub, parent)['turns'][-1]['answer'] == 'waiting')
    live = []
    for index in range(2):
        click('side')
        session.wait('Side opens while the parent works', lambda: open_draft(session.agent_view(), ''))
        child = ask('wait', 2, 'handoff', 'working')
        session.wait('the Side is answering independently',
                     lambda: record(stub, child)['turns'][-1]['answer'] == 'waiting')
        live.append(child)
        if index == 0:
            picture(session, '04-back')
            click('side-back')
            home()
    first, second = live
    asked = prompts(stub)
    handed = [parts for parts in asked if 'Turn 2 (working)' in parts[0]]
    session.check('both fresh sessions received bounded parent text and no draft',
                  first != second and len(handed) == 2 and NOTES not in str(asked)
                  and all('This is Side' in parts[0] and 'Agent: waiting' in parts[0] and parts[-1] == 'wait'
                          for parts in handed))
    click('side-threads:0')
    click('side-open:' + first)
    session.wait('switching restores the first live Side', lambda: visible(session.agent_view(), first))
    widen(stub, 'resize-review')
    session.check('the parent and Side have their own Stop controls',
                  {'stop', 'stop-parent'} <= controls(session.agent_view())
                  and 'resize-threads' not in controls(session.agent_view()))
    picture(session, '05-beside')
    widen(stub, 'resize-threads')
    session.wait('the list shows the parent and keeps attached Sides in its details',
                 lambda: 'thread:' + parent in (ids := controls(session.agent_view()))
                 and all('thread:' + tid not in ids for tid in (native, first, second)))
    picture(session, '06-three-columns')
    click('side-threads:0')
    click('side-open:' + second)
    session.wait('the second Side is in front', lambda: visible(session.agent_view(), second))
    click('ask-promotion')
    session.wait('independence requires confirmation', lambda: 'confirm-promotion' in controls(session.agent_view()))
    picture(session, '07-confirm')
    click('confirm-promotion')
    session.wait('the independent Side joins the list',
                 lambda: (v := session.agent_view()) and v['state'].get('side', {}).get('independent')
                 and 'thread:' + second in controls(v))
    click('side-back')
    home()
    click('stop')
    session.wait('parent Stop reaches the attached Side',
                 lambda: all(record(stub, tid)['turns'][-1]['state'] == 'stopped' for tid in (parent, first)))
    separate = record(stub, second)
    session.check('independence preserves access and work with no automatic delivery',
                  like_parent(separate, record(stub, parent)) and separate['turns'][-1]['state'] == 'working'
                  and len(record(stub, parent)['turns']) == 2)
    click('thread:' + second)
    session.wait('the independent thread can stop separately', lambda: visible(session.agent_view(), second))
    click('stop')
    session.wait('its turn stops', lambda: record(stub, second)['turns'][-1]['state'] == 'stopped')
    click('thread:' + parent)
    home()
    drafts.restart_shell(session)
    front = session.wait('the restored drawer has its thread list',
                         lambda: (v := session.agent_view()) and not v['state']['loading']
                         and any(t['thread'] == parent for t in v['state']['threads']) and v)
    if not visible(front, parent):
        if 'thread:' + parent not in controls(front) and not front['state']['list_view']:
            session.key('ctrl', 'l')
        click('thread:' + parent)
    home()
    click('side-threads:0')
    session.wait('the parent keeps both attached records after a shell restart',
                 lambda: {'side-open:' + first, 'side-open:' + native} <= (ids := controls(session.agent_view()))
                 and 'side-open:' + second not in ids)
    picture(session, '08-restored')
    click('filter')
    session.type('wait')
    session.wait('the person can find the attached and independent threads',
                 lambda: {'thread:' + first, 'thread:' + second} <= controls(session.agent_view()))
    picture(session, '09-search')
    click('thread:' + first)
    session.wait('search opens the saved Side',
                 lambda: attached(session.agent_view(), parent, 2, 'handoff', 'stopped') == first)
    click('side-back')
    home()
    fixture_file(stub, 'writable', '')
    click('side')
    session.wait('another question starts in Side', lambda: open_draft(session.agent_view(), ''))
    question('Withhold this', 2, 'checking', 'failed', 'interrupted')
    session.check('a session with access it was not given never receives the question or its handoff',
                  prompts(stub) == asked)
    picture(session, '10-refused')


def managed_copy(stub):
    session = stub.session
    fixture_file(stub, 'writable')
    fixture_file(stub, 'record-folders', '')
    source = stub.tmp + '/Guide'
    session.python(f"""
from pathlib import Path
root = Path({source!r})
root.mkdir()
(root / 'chapter.txt').write_text('The ferry leaves at noon.')
""", stub.person)
    project = person(stub, op='open-project', path=source)['project']
    started = person(stub, op='launch-thread', project=project, workspace={'type': 'copy'},
                     instance='fixture', title='Ferry guide', message='Check the sailing time')
    session.check('the parent starts in a separate copy of the guide',
                  started['reply'] == 'thread-launched' and started['copy_source'] == source
                  and started['cwd'] == started['copy_path'] and started['cwd'] != source)
    parent = started['thread_id']
    path = started['copy_path']
    session.wait('the parent finishes in the copy', lambda: record(stub, parent)['turns'][0]['state'] == 'done')
    person(stub, op='models', instance='fixture', cwd=path)
    for _ in range(24):
        before = stub.control(session.agent_view(), 'resize')['x']
        if before >= 921:
            break
        session.key('ctrl', 'alt', 'right')
        session.wait('the drawer narrows', lambda: (edge := stub.control(session.agent_view(), 'resize'))
                     and edge['x'] > before)
    session.check('the drawer is 360 pixels wide', stub.control(session.agent_view(), 'resize')['x'] == 921)
    if not session.agent_view()['state']['list_view']:
        session.key('ctrl', 'l')
    stub.click_control('filter', click=session.click)
    session.key('ctrl', 'a')
    session.key('backspace')
    drawer.expand_project(stub, project)
    stub.click_control('thread:' + parent, click=session.click)
    session.wait('Side is offered in the copy', lambda: (v := session.agent_view()) and visible(v, parent)
                 and 'side' in controls(v) and v['state']['cwd'] == path)
    session.type('Keep the ferry draft')
    session.wait('typing stays in the parent', lambda: session.agent_view()['draft'] == 'Keep the ferry draft')
    stub.click_control('side', click=session.click)
    session.wait('the Side draft shares the parent folder',
                 lambda: (v := session.agent_view()) and open_draft(v, '') and v['state']['cwd'] == path)
    session.type('Which ferry')
    session.wait('the composer keeps focus in Side', lambda: open_draft(session.agent_view(), 'Which ferry'))
    picture(session, '11-copy-draft')
    session.key('ret')
    child = session.wait('the first turn finishes in the parent copy',
                         lambda: attached(session.agent_view(), parent, 1, 'native', 'done'), timeout=60)
    session.check('Side and the parent name one project and copy and keep their access',
                  listed_in_copy(person(stub, op='list')['threads'], parent, child, project, started['copy_id'])
                  and like_parent(record(stub, child), record(stub, parent)))
    reply = person(stub, op='send', thread=child, text='Which pier')
    session.check('the person can follow up from the terminal socket', reply.get('turn') == 2)
    session.wait('both Side turns finish', lambda: [turn['state'] for turn in record(stub, child)['turns']] == ['done'] * 2)
    sent = [json.loads(line) for line in read(stub, 'observed-folders').splitlines()]
    session.check('the scripted harness got both Side prompts in the parent copy',
                  [cwd for method, owner, cwd in sent if method == 'turn/start' and owner == child] == [path, path])
    session.check('the terminal identifies the shared copy',
                  f'Side of {parent} · turn 1 · shared copy' in stub.crowbar_agent('--list'))
    with session.backup_config(APPEARANCE_CONFIG, prefix='side-appearance-'):
        notifications.use_theme(session, 'light')
        height = stub.control(session.agent_view(), 'ask-promotion')['h']
        session.run(session.appearance_command('set', '--text-size', '20'))
        session.wait('the larger text size is saved', lambda: (session.preferences() or {}).get('text_size') == 20)
        session.wait('the Side controls reflect the larger text',
                     lambda: (button := stub.control(session.agent_view(), 'ask-promotion')) and button['h'] > height)
        previous = drawer.frame(session, 'side-12-copy-light-large', dialog_control='ask-promotion')
        stub.click_control('ask-promotion', click=session.click)
        drawer.frame(session, 'side-13-copy-confirm', previous=previous, dialog_control='confirm-promotion')
        stub.click_control('cancel-promotion', click=session.click)
        stub.click_control('side-back', click=session.click)
        session.wait('Back keeps the original copy draft', lambda: (v := session.agent_view()) and visible(v, parent)
                     and v['draft'] == 'Keep the ferry draft' and len(v['state']['turns']) == 1)
