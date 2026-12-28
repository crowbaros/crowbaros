import shlex

from scenarios import drafts, drawer, side

DRAFT = 'Check my notes later'
REASON = 'Waiting for a place in this project. Limit of 1 delegate at once.'


def matches(queue, running, waiting):
    if (queue.get('limit') != 1 or queue.get('source') != 'project'
            or queue.get('running') != len(running) or queue.get('waiting') != len(waiting)):
        return False
    rows = queue.get('tasks', [])
    expected = [(task, None, None) for task in running]
    expected.extend((task, index, REASON) for index, task in enumerate(waiting, 1))
    return (len(rows) == len(expected) and all(
        (row.get('task'), row.get('parent'), row.get('goal'), row.get('revision')) == task
        and row.get('position') == position and row.get('waiting_for') == why and 'brief' not in row
        for row, (task, position, why) in zip(rows, expected)))


def in_terminal(status, running, waiting):
    lines = status.splitlines()
    counts = f'Project delegates · {len(running)} running · {len(waiting)} waiting'
    if (lines.count(counts) != 1 or 'Limit 1 · Project setting · Estimated cost unknown' not in lines
            or status.count('Queue position') != len(waiting) or DRAFT in status):
        return False
    for i, (task, parent, _, revision) in enumerate(running + waiting):
        owner = f'Revision {revision}' if revision else 'Parent ' + parent
        state = 'Running' if i < len(running) else f'{REASON} · Queue position {i + 1 - len(running)}'
        if sum(line.startswith(task + '  ') and line.endswith(f' · {owner} · {state}') for line in lines) != 1:
            return False
    return True


def run(session):
    with side.scripted_codex(session) as stub:
        drafts.open_drawer(session)
        try:
            exercise(stub)
        finally:
            for index in range(1, 4):
                side.fixture_file(stub, f'release-{index}', '')


def exercise(stub):
    session = stub.session
    folder = stub.tmp + '/Atlas'
    project = side.person(stub, op='open-project', path=folder, create=True)['project']
    settings = dict(per_project=2, project_limits={project: 1})
    saved = side.person(stub, op='set-delegation', expected={}, delegation=settings)
    session.check('Atlas uses one place and the default is two', saved['reply'] == 'ok')
    side.person(stub, op='instances')
    side.person(stub, op='models', instance='fixture', cwd=folder)

    def start(text, **options):
        sent = side.person(stub, op='send', text=text, cwd=folder, project=project, instance='fixture', **options)
        session.check('Lever accepted the first message in Atlas', sent['reply'] == 'sent')
        thread = sent['thread']
        session.wait('the first message has its answer',
                     lambda: (turns := side.record(stub, thread).get('turns')) and turns[0]['state'] == 'done')
        return thread

    def terminal(*args):
        return stub.crowbar_agent(shlex.join(['project', 'Atlas', *args]) + ' 2>&1')

    parent = start('Read the index')
    thread = start('Check references and prepare an ending', conversation=project, draft_key='atlas-goals')
    target = dict(version=1, project=project, thread=thread)

    def add(key, text):
        reply = side.person(stub, op='change-goal', **target, key=f'{key:032x}',
                            change=dict(kind='add', text=text, turn=1, stop_when='Before printing'))
        return reply['goal']['goal']

    def assign(goal, revision, turn, key, brief, purpose):
        terminal('--for-goal', goal, '--expect', str(revision), '--key', key, purpose)
        session.wait('the interactive message finishes while Atlas is full',
                     lambda: any(t['turn'] == turn and t['message'] == purpose and t['state'] == 'done'
                                 for t in side.record(stub, thread)['turns']))
        given = side.delegate(stub, thread, key, brief, turn=turn, purpose=purpose)
        session.check('an admitted assignment waits without a child',
                      given.get('project_limit') == 1 and 'child' not in given)
        return given['task'], thread, goal, revision

    def check(running, waiting):
        session.wait('Lever accounts for each task once in the right project and goal',
                     lambda: matches(side.person(stub, op='project-goals', **target).get('capacity', {}),
                                     running, waiting))
        session.check('terminal status agrees on counts, setting, owners and queue order',
                      in_terminal(terminal('--status'), running, waiting))

    def shown(control):
        session.wait('the drawer shows ' + control + ' and retains the draft',
                     lambda: (v := session.agent_view()) and side.visible(v, thread) and v['draft'] == DRAFT
                     and control in side.controls(v))

    def frame(stage, previous=None):
        shown('goal-capacity')
        return drawer.frame(session, 'capacity-' + stage, previous=previous, dialog_control='goal-capacity')

    first = add(1, 'Check references')
    second = add(2, 'Prepare an ending')
    index = side.delegate(stub, parent, 'index', 'part 1', purpose='Read the index')
    session.wait('the independent parent has the only project place',
                 lambda: side.read(stub, 'briefs').splitlines() == ['part 1'])
    busy = [(index['task'], parent, None, None)]
    references = assign(first, 1, 2, 'references', 'part 2', 'Check citations')
    ending = assign(second, 1, 3, 'ending', 'wait', 'Draft the ending')
    check(busy, [references, ending])
    if not session.agent_view()['state']['list_view']:
        session.key('ctrl', 'l')
    stub.click_control('project-heading:' + project, click=session.click)
    session.wait('Atlas opens its project conversation', lambda: side.visible(session.agent_view(), thread))
    send = session.wait('the conversation is ready for a draft', lambda: stub.control(session.agent_view(), 'send'))
    session.click(send['x'] - 224, send['y'] - 52)
    session.type(DRAFT)
    shown('project-goals')
    session.key('ctrl', 'shift', 'g')
    shown('goal-capacity-task:' + references[0])
    frame('01-references')
    session.key('down')
    shown('goal-capacity-task:' + ending[0])
    frame('02-ending')
    session.key('up')
    shown('goal-capacity-task:' + references[0])
    session.key('s')
    shown('goal-resume-work')
    check(busy, [ending])
    session.key('home')
    shown('goal-capacity-task:' + ending[0])
    frame('03-next')
    correction = ['--correct-goal', second, '--expect', '1', 'Use a shorter ending', '--key', 'a' * 32]
    terminal(*correction)
    session.check('retrying the correction reads the saved receipt', 'Already saved' in terminal(*correction))
    check(busy, [])
    replacement = assign(second, 2, 4, 'short', 'part 3', 'Shorten the ending')
    check(busy, [replacement])
    shown('goal-capacity-task:' + replacement[0])
    revised = frame('04-revised')
    side.fixture_file(stub, 'release-1', '')
    check([replacement], [])
    session.wait('only the original index and the newly requested revision reach a delegate',
                 lambda: side.read(stub, 'briefs').splitlines() == ['part 1', 'part 3'])
    running = frame('05-running', revised)
    side.fixture_file(stub, 'release-3', '')
    check([], [])
    session.check('each of the two authorized delegate prompts arrived exactly once',
                  side.read(stub, 'briefs').splitlines() == ['part 1', 'part 3'])
    session.wait('the completed assignment leaves the queue',
                 lambda: 'goal-capacity-task:' + replacement[0] not in side.controls(session.agent_view()))
    saved = side.person(stub, op='set-delegation', expected=settings, delegation={'per_project': 2})
    session.check('removing the override reveals the default',
                  saved['reply'] == 'ok' and 'Limit 2 · Default in Lever Settings' in terminal('--status'))
    frame('06-default', running)
    session.key('esc')
    shown('project-goals')
    session.type(' here')
    session.wait('the original draft takes the next keystroke', lambda: session.agent_view()['draft'] == DRAFT + ' here')
