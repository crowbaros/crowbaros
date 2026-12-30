import json
import shlex
import time

from scenarios import drawer, linked_projects, side


BRIEF = 'Check assigned folder'
GOAL = 'Check references'


def run(session):
    with side.scripted_codex(session) as stub:
        linked_projects.fresh(stub)
        project, thread = linked_projects.start(stub, conversation=True)
        with linked_projects.owner(stub, tasks=True) as remote:
            exercise(stub, project, thread, remote)


def linked(stub, project, remote):
    pair, = side.person(stub, op='fleet', action='list')['pairs']
    destination = dict(pair=pair, address=remote['address'])
    offer = side.person(stub, op='linked-project', action='inspect', destination=destination)['offer']
    place = offer['place']
    if place['owner'] != pair['peer']['id'] or place['folder'] != remote['folder'] or place['project'] != remote['project']:
        raise AssertionError('The reviewed project is on another machine or in a different folder')
    saved = side.person(stub, op='linked-project', action='link', local=project, destination=destination, place=place)
    if saved.get('result') != 'linked' or saved['link']['place'] != place:
        raise AssertionError('The project was not linked to the reviewed destination')
    return pair


def reported(task, goal, machine, folder):
    paired = task.get('paired', {})
    view = paired.get('view', {})
    bound = view.get('goal', {})
    return (view.get('state') == 'done' and view.get('machine', {}).get('id') == machine
            and view.get('check') == 'finished' and paired.get('excerpt') == 'Read the findings'
            and bound.get('goal') == goal and bound.get('revision') == paired.get('revision') == 1
            and bound.get('place', {}).get('folder') == folder and not bound.get('copy')
            and 'child' not in task and view.get('child', {}).get('turn') == 1)


def reveal(session, visible):
    for key in ('pgdn', 'pgup'):
        for _ in range(8):
            if visible():
                return
            session.key(key)
            time.sleep(0.2)
    session.wait('the linked assignment control is visible', visible)


def exercise(stub, project, thread, remote):
    session = stub.session
    pair = linked(stub, project, remote)
    added = side.person(stub, op='change-goal', version=1, project=project, thread=thread, key='1' * 32,
                        change=dict(kind='add', turn=1, text=GOAL))
    goal = added['goal']['goal']
    query = dict(op='project-goals', project=project, thread=thread, version=1)
    path = stub.tmp + '/Writer/runtime/crowbar-lever/person'

    def there(**request):
        return session.ask_framed(path, request, user=stub.person, timeout=30)

    def tasks():
        return there(op='tasks', thread=remote['thread'])['tasks']

    def page():
        return stub.lever_surface(query)

    def rows():
        return page()['status'][goal].get('tasks', [])

    def current(control):
        view = session.agent_view()
        return (side.visible(view, thread) and view['draft'] == linked_projects.DRAFT
                and not stub.control(view, 'goal-contact') and stub.control(view, control))

    def shown(control):
        return session.wait('the goal control is ready and the conversation draft is intact', lambda: current(control))

    def choose(control):
        button = shown(control)
        session.click(button['x'] + button['w'] / 2, button['y'] + button['h'] / 2)

    def frame(name, control):
        drawer.frame(session, 'linked-goal-' + name, dialog_control=control)

    def terminal():
        return stub.crowbar_agent(shlex.join(['project', project, '--status']) + ' 2>&1')

    def send(brief, count):
        shown('goal-machine')
        session.key('l')
        choose('goal-machine:' + pair['pairing'])
        shown('goal-address')
        session.type(remote['task_address'])
        session.key('ret')
        session.wait('the destination has returned its offer',
                     lambda: current('goal-back') and not current('goal-address'))
        reveal(session, lambda: current('goal-harness:0'))
        if count == 1:
            frame('01-offer', 'goal-harness:0')
            session.check('neither linking nor inspection starts a task', not tasks() and not rows())
        choose('goal-harness:0')
        shown('goal-brief')
        session.type(brief)
        if count == 1:
            frame('02-brief', 'goal-brief')
        else:
            signal('disconnect', 'offline')
        session.key('ctrl', 'ret')
        shown('goal-stop')
        saved = session.wait('the goal records an assignment to the selected machine',
                             lambda: (result := rows()) and len(result) == count and result[0])
        return saved['id']

    def reconnect(task, address, capture=None, *, retry=False, review=False):
        control = 'goal-reconnect:' + task
        reveal(session, lambda: current(control))
        if capture:
            frame(capture, control)
        choose(control)
        shown('goal-address')
        session.type(address)
        if review:
            shown('goal-retry-contact')
            frame('05-receipt', 'goal-check-machine')
        if retry:
            choose('goal-retry-contact')
        else:
            session.key('ret')
        session.wait('the drawer returns to the same goal', lambda: current('goal-stop') or current('goal-resume-work'))

    def signal(key, reply):
        side.fixture_file(stub, 'Writer/' + key, '')
        path = shlex.quote(stub.tmp + '/Writer/' + reply)
        session.wait('the assignment route changes state', lambda: session.guest.ssh('test -f ' + path, check=False).returncode == 0)

    session.key('ctrl', 'shift', 'g')
    first = send(BRIEF, 1)
    session.wait('the assigned machine finishes its check',
                 lambda: len(assigned := tasks()) == 1 and assigned[0]['state'] == 'done')
    if rows()[0]['paired']['view']['state'] != 'done':
        reconnect(first, remote['task_address'])
    session.wait('the check belongs to the offered folder and original goal revision',
                 lambda: reported(rows()[0], goal, remote['machine'], remote['folder']))
    child = rows()[0]['paired']['view']['child']['thread']
    result = there(op='resume', thread=child)
    session.check('only the brief reaches a read-only child', result['mode'] == 'read-only+never'
                  and linked_projects.owned(result, remote['folder'], [BRIEF])
                  and linked_projects.DRAFT not in json.dumps(result) and GOAL not in json.dumps(result))
    status = terminal()
    session.check('the terminal attributes the result and check to the assigned machine',
                  all(text in status for text in [first, 'Writer', 'Goal revision 1', remote['folder'],
                                                   'Test command finished', 'Nothing was verified in the local project',
                                                   'Read the findings']) and linked_projects.DRAFT not in status)
    reveal(session, lambda: current('goal-receipt:' + first))
    frame('03-result', 'goal-receipt:' + first)
    second = send('wait', 2)
    session.wait('the second task is awaiting confirmation', lambda: rows()[0]['paired']['view']['unconfirmed'])
    pending = terminal()
    session.check('the saved task offers a receipt check and an explicit retry',
                  len(tasks()) == 1 and f'fleet receipt {thread} {second}' in pending
                  and f'fleet sync {thread} {second}' in pending and 'may start' in pending)
    session.key('esc')
    control = 'stop-group:' + rows()[0]['group']
    shown(control)
    frame('04-task', control)
    listed = stub.crowbar_agent('tasks ' + thread)
    session.check('the conversation lists a receipt check before any retry that might start work',
                  len(tasks()) == 1 and 0 <= listed.find(f'fleet receipt {thread} {second}')
                  < listed.find('may start') < listed.find(f'fleet sync {thread} {second}'))
    session.key('ctrl', 'shift', 'g')
    shown('goal-stop')
    signal('reconnect', 'returned')
    address = json.loads(side.read(stub, 'Writer/returned'))['task_address']
    reconnect(second, address, review=True)
    session.check('Enter only checks the receipt of the saved task',
                  len(tasks()) == 1 and rows()[0]['id'] == second and rows()[0]['paired']['view']['unconfirmed'])
    reconnect(second, address, retry=True)
    session.wait('retry starts the saved assignment once',
                 lambda: len(tasks()) == 2 and rows()[0]['id'] == second
                 and rows()[0]['paired']['view']['state'] == 'working')
    signal('disconnect-stop', 'stop-offline')
    session.key('s')
    shown('goal-resume-work')
    session.wait('the goal has stopped here and is waiting for its assigned machine',
                 lambda: page()['goals'][0].get('pending_stops') == [thread])
    reconnect(second, address, '06-pending-stop')
    pending = terminal()
    session.check('no remote cancellation is implied by the local Stop',
                  'Stop unconfirmed' in pending and second in pending
                  and sorted(t['state'] for t in tasks()) == ['done', 'working'])
    signal('follow-up', 'stop-ready')
    address = json.loads(side.read(stub, 'Writer/stop-ready'))['task_address']
    reconnect(second, address)
    session.wait('the assigned machine stops only the outstanding task',
                 lambda: sorted(t['state'] for t in tasks()) == ['done', 'stopped'])
    if page()['goals'][0].get('pending_stops'):
        reconnect(second, address)
    session.wait('the stopped goal has no outstanding Stop',
                 lambda: (row := page()['goals'][0])['state'] == 'stopped' and not row.get('pending_stops'))
    status = terminal()
    session.check('both results remain on the stopped goal',
                  'Stop unconfirmed' not in status and 'Stopped' in status and first in status and second in status
                  and 'Test command finished' in status)
    reveal(session, lambda: current('goal-receipt:' + second))
    frame('07-confirmed', 'goal-receipt:' + second)
    session.key('esc')
    session.wait('the local draft is still in the original conversation',
                 lambda: (v := session.agent_view()) and side.visible(v, thread)
                 and v['draft'] == linked_projects.DRAFT and not stub.control(v, 'goal-resume-work'))
