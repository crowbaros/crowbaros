import json

from scenarios import drafts, drawer, group_stop, side


def app(name):
    return {'name': 'apps_start', 'arguments': {'id': f'com.crowbaros.{name}.desktop'}}


def calls(other):
    return [
        {'name': 'read_tree', 'arguments': {'id': other}},
        {'name': 'run_as_root', 'arguments': {}},
        app('Calc'),
        {'name': 'wait', 'arguments': {'on': 'window_opened', 'timeout_ms': 15000}},
        {'name': 'desktop_context', 'arguments': {}},
        {'name': 'key', 'arguments': {'id': 'opened-window', 'key': 'Control+l'}},
        {'name': 'type', 'arguments': {'id': 'opened-window', 'text': '12+30'}},
        {'name': 'key', 'arguments': {'id': 'opened-window', 'key': 'Return'}},
    ]


def owned(snapshot, thread, name):
    return next((w['address'] for w in snapshot['clients'] if w.get('thread') == thread
                 and w['class'] == f'com.crowbaros.{name}' and w['workspace']['id'] == 0), None)


def in_group(session, thread, binary):
    found = session.python(f"""
from pathlib import Path
group = Path('/sys/fs/cgroup/crowbar-lever/threads') / {thread!r}
for pid in (group / 'cgroup.procs').read_text().split():
    if (Path('/proc') / pid / 'exe').resolve().name == {binary!r}:
        print('found')
        break
""")
    return found.strip() == 'found'


def restricted(result, child, window):
    replies = result['replies']
    if len(replies) != len(calls('other')):
        return False
    context = replies[4]
    active = context.get('active')
    return ('run_as_root' not in result['tools'] and 'read_clipboard' not in result['tools']
            and 'outside the assignment' in replies[0].get('error', '')
            and 'this desktop task' in replies[1].get('error', '').lower()
            and replies[2].get('started') and replies[2].get('for') == 'agent'
            and replies[2].get('id') == app('Calc')['arguments']['id']
            and replies[3].get('window', {}).get('id') == window
            and context.get('locked') and not context.get('displays') and not context.get('pointer_display')
            and (active is None or active.get('thread') == child and active.get('id') == window)
            and len(context.get('windows', [])) == 1
            and context['windows'][0].get('thread') == child and context['windows'][0]['id'] == window
            and context['windows'][0]['yours']
            and all('error' not in reply for reply in replies[5:]))


def open_task(session, stub, task):
    """Opens a task from the parent, whose answer can be taller than the drawer."""
    card = 'task:' + task
    session.wait('the drawer shows the task or a way to it', lambda: (v := session.agent_view())
                 and (stub.control(v, card) or stub.control(v, 'newest')))
    if not stub.control(session.agent_view(), card):
        stub.click_control('newest', click=session.click)
    stub.click_control(card, click=session.click)


def run(session):
    with side.scripted_codex(session) as stub:
        drafts.open_drawer(session)
        side.fixture_file(stub, 'tool-calls', json.dumps([app('Editor')]))
        parent = group_stop.open_parent(stub, 'Use the review tools')
        other = session.wait('the parent owns Editor', lambda: owned(session.snapshot(), parent, 'Editor'))
        side.fixture_file(stub, 'desktop-calls', json.dumps(calls(other)))
        side.fixture_file(stub, 'hold-desktop', '')
        receipt = side.person(stub, op='desktop', thread=parent, turn=1, key='sum', instance='fixture',
                              model='fixture', effort='high', brief='Check 12 + 30 in Calculator.')
        session.check('Lever accepts a desktop task', receipt['reply'] == 'desktop-accepted')
        child = receipt['child']
        open_task(session, stub, receipt['task'])
        request = session.wait('the child asks to open Calculator', lambda: (v := session.agent_view())
                               and side.visible(v, child) and stub.waiting_request(v))
        session.check('the request names Calculator', 'com.crowbaros.Calc.desktop' in json.dumps(request))
        drawer.frame(session, 'desktop-01-launch', min_canvas=0.20)
        stub.click_control(f"answer:{request['request']}:once", click=session.click)
        calc = session.wait('the child owns Calculator', lambda: owned(session.snapshot(), child, 'Calc'))
        session.check('each app runs in the group of the thread that opened it',
                      child != parent and calc != other and in_group(session, parent, 'crowbaros-editor')
                      and in_group(session, child, 'crowbaros-calc') and not in_group(session, parent, 'crowbaros-calc'))
        session.lock()
        try:
            session.wait('the desktop locks', lambda: session.snapshot()['locked'])
            session.wait('the lock screen is visible', session.lock_screen_shown)
            session.capture('drawer-desktop-02-locked')
            side.fixture_file(stub, 'hold-desktop')
            task = session.wait('the desktop task ends while locked', lambda: next((
                t for t in side.person(stub, op='tasks', thread=parent)['tasks']
                if t['id'] == receipt['task'] and t.get('ended')), None))
            session.check('only the child’s own window is available for input while locked',
                          task['state'] == 'done' and task['kind'] == 'desktop'
                          and restricted(json.loads(side.record(stub, child)['turns'][0]['answer']), child, calc))
        finally:
            session.unlock()
            session.wait('the desktop unlocks', lambda: not session.snapshot()['locked'])
        drafts.open_drawer(session)
        if not side.visible(session.agent_view(), child):
            open_task(session, stub, receipt['task'])
        session.wait('the child opens', lambda: side.visible(session.agent_view(), child))
        session.key('ctrl', 'shift', 'w')
        session.wait('the child’s workspace opens', lambda: session.snapshot().get('visiting') == child)
        session.capture('drawer-desktop-03-calculator')
        session.key('ctrl', 'shift', 'w')
        session.wait('the personal workspace returns', lambda: not session.snapshot().get('visiting'))
