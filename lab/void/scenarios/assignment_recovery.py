import json

from scenarios import drafts, drawer, side

ACCESS = 'commands'
PARTS = ['part 1', 'part 2', 'part 3']


def recovery_commands(text):
    return sorted(line.strip() for line in text.splitlines() if line.strip().startswith('crowbar-agent recover '))


def report_saved(turns):
    reports = [t for t in turns if t.get('origin') == 'task-result']
    if len(reports) != 1 or reports[0]['state'] != 'done':
        return False
    findings = [line.partition(' (')[0] for line in reports[0]['answer'].splitlines()]
    return findings == ['Finding 1', 'Finding 2', 'Finding 3']


def refresh(stub):
    side.person(stub, op='instances')
    side.person(stub, op='models', instance='fixture', cwd='/tmp')


def interrupt(stub):
    session = stub.session
    session.run('sv once crowbar-lever')
    try:
        session.run('sv kill crowbar-lever')
        session.wait('the drawer notices the interruption', lambda: not session.agent_view()['state']['connected'])
    finally:
        session.run('sv up crowbar-lever')
    session.wait('the drawer reconnects', lambda: session.agent_view()['state']['connected'])
    refresh(stub)


def run(session):
    with side.scripted_codex(session) as stub:
        drafts.open_drawer(session)
        parent = side.send(stub, 'Review the chapter')
        refresh(stub)
        if not session.agent_view()['state']['list_view']:
            session.key('ctrl', 'l')
        stub.click_control('thread:' + parent, click=session.click)
        session.wait('the parent opens', lambda: side.visible(session.agent_view(), parent))
        resume_unsent(stub, parent)
        cancel_repeat(stub, parent)
        session.check('no prompt or result repeated',
                      report_saved(side.record(stub, parent)['turns'])
                      and sorted(side.read(stub, 'reviews').splitlines()) == PARTS + ['wait'])


def visit_from_draft(stub, parent, task, one, rest):
    session = stub.session
    group = task['group']
    revision = task['recovery']['revision']
    target = {'kind': 'recovery', 'group': group, 'revision': revision}
    link = {'thread': parent, 'turn': task['turn'], 'target': target}
    listed = side.person(stub, op='decisions', version=1)
    session.check('three interrupted assignments have one decision on their parent turn',
                  [item['link'] for item in listed['decisions']] == [link])
    text = stub.crowbar_agent('decisions')
    session.check('the terminal names the held group without the briefs or the answers',
                  '1 decision' in text and 'Recovery needed' in text and group in text
                  and 'crowbar-agent tasks ' + parent in text and not any(part in text for part in PARTS))
    folder = stub.tmp + '/Notes'
    project = side.person(stub, op='open-project', path=folder, create=True)['project']
    session.key('ctrl', 'l')
    plus = 'new-thread-in:' + project
    session.wait('the unrelated project has a New thread button', lambda: plus in side.controls(session.agent_view()))
    stub.click_control(plus, click=session.click)
    drafts.composer(session, '', folder)
    session.type('Keep these notes')
    draft = drafts.composer(session, 'Keep these notes', folder)
    session.check('the held group stays on the mark while the draft has focus', draft['state']['mark'] == 'waiting')
    drawer.frame(session, 'recovery-00-draft', min_canvas=0.20)

    def open_group():
        session.key('ctrl', 'shift', 'l')
        session.wait('the shortcut reaches that group with Back and its recovery actions',
                     lambda: (v := session.agent_view()) and side.visible(v, parent)
                     and {one, rest, 'request-back'} <= side.controls(v))

    open_group()
    drawer.frame(session, 'recovery-01-held', min_canvas=0.20)
    session.key('alt', 'left')
    drafts.composer(session, 'Keep these notes', folder)
    session.type(' here')
    drafts.composer(session, 'Keep these notes here', folder)
    drawer.frame(session, 'recovery-01a-back', min_canvas=0.20)
    open_group()


def resume_unsent(stub, parent):
    session = stub.session

    def tasks():
        return side.person(stub, op='tasks', thread=parent)['tasks']

    def held_group():
        group = tasks()
        if len(group) == 3 and all((t.get('recovery') or {}).get('state') == 'unsent' for t in group):
            return group

    assignments = [dict(side.TARGET, brief=part, purpose='Read ' + part, access=ACCESS) for part in PARTS]
    request = dict(key='draft', purpose='Review the draft', report='group', assignments=assignments)
    side.fixture_file(stub, 'council', json.dumps(request))
    side.fixture_file(stub, 'hold-review', '')
    side.send(stub, 'Run the council', parent)
    session.wait('the harness is checking an assignment', lambda: side.read(stub, 'checking-review') == '')
    interrupt(stub)
    side.fixture_file(stub, 'hold-review')
    held = session.wait('three unsent assignments', held_group)
    group = held[0]['group']
    one = 'resume-task:' + held[1]['id']
    rest = 'resume-remaining:' + group
    session.wait('the drawer offers safe continuation', lambda: {one, rest} <= side.controls(session.agent_view()))
    listed = stub.crowbar_agent('tasks ' + parent)
    commands = [f"crowbar-agent recover {parent} --task {t['id']}" for t in held]
    commands.extend([f'crowbar-agent recover {parent} --remaining {group}',
                     f'crowbar-agent recover {parent} --return {group}'])
    session.check('the terminal agrees on three unsent assignments',
                  listed.count('Prompt not sent') == 3 and recovery_commands(listed) == sorted(commands))
    visit_from_draft(stub, parent, held[0], one, rest)
    stub.click_control(one, click=session.click)
    session.wait('only part two starts', lambda: side.read(stub, 'reviews').splitlines() == ['part 2'])
    side.fixture_file(stub, 'release-2', '')
    session.wait('the second answer is held',
                 lambda: tasks()[1].get('excerpt') == 'Finding 2'
                 and rest in (controls := side.controls(session.agent_view())) and one not in controls)
    session.check('the held answer appears in the terminal', 'Finding 2' in stub.crowbar_agent('tasks ' + parent))
    drawer.frame(session, 'recovery-02-saved', min_canvas=0.20)
    stub.click_control(rest, click=session.click)
    session.wait('each part starts exactly once', lambda: sorted(side.read(stub, 'reviews').splitlines()) == PARTS)
    session.check('resuming the last two assignments clears the group decision',
                  'No decisions waiting.' in stub.crowbar_agent('decisions'))
    drawer.frame(session, 'recovery-03-resumed', min_canvas=0.20)
    for part in [3, 1]:
        side.fixture_file(stub, 'release-' + str(part), '')
    session.wait('the three answers return once', lambda: report_saved(side.record(stub, parent)['turns']))
    drawer.frame(session, 'recovery-04-return', min_canvas=0.20)


def cancel_repeat(stub, parent):
    session = stub.session
    receipt = side.delegate(stub, parent, 'uncertain', 'wait', access=ACCESS)
    ask = 'ask-repeat:' + receipt['task']
    session.wait('the child starts its reply',
                 lambda: side.record(stub, receipt['child'])['turns'][0]['answer'] == 'waiting')
    interrupt(stub)
    session.wait('the drawer offers an explicit decision', lambda: ask in side.controls(session.agent_view()))
    listed = stub.crowbar_agent('tasks ' + parent)
    choices = [f"crowbar-agent recover {parent} --send-again {receipt['task']}",
               f"crowbar-agent recover {parent} --return {receipt['group']}"]
    session.check('the terminal marks the prompt as uncertain',
                  'Prompt may have been sent' in listed and recovery_commands(listed) == sorted(choices))
    drawer.frame(session, 'recovery-05-uncertain', min_canvas=0.20)
    stub.click_control(ask, click=session.click)
    session.wait('the drawer asks for confirmation', lambda: 'cancel-repeat' in side.controls(session.agent_view()))
    drawer.frame(session, 'recovery-06-warning', min_canvas=0.20)
    stub.click_control('cancel-repeat', click=session.click)
    session.wait('the decision closes without sending', lambda: ask in side.controls(session.agent_view()))
    stub.click_control(ask, click=session.click)
    repeat = 'repeat-task:' + receipt['task']
    session.wait('the same decision can be opened again', lambda: repeat in side.controls(session.agent_view()))
    group = receipt['group']
    stop = 'stop-group:' + group
    report = 'report-group:' + group
    reply = stub.crowbar_agent(f'stop-group {parent} {group} 2>&1')
    session.check('the terminal accepts Stop on just this group', f'stop group {group}' in reply)

    def stopped():
        view = session.agent_view()
        if not view['state']['connected'] or not side.visible(view, parent):
            return False
        if {ask, repeat, stop, report, 'cancel-repeat'} & side.controls(view):
            return False
        return any(task.get('group_stopped') and task['group'] == group and task['id'] == receipt['task']
                   for turn in view['state']['turns'] for task in turn.get('tasks', []))

    session.wait('group Stop closes the confirmation and all recovery controls', stopped)
    outcome = stub.crowbar_agent('tasks ' + parent)
    session.check('the terminal keeps the warning and results and offers no recovery',
                  'Group stopped' in outcome and not recovery_commands(outcome)
                  and outcome.count('The prompt may have been sent') == 1
                  and all('Finding ' + str(i) in outcome for i in range(1, 4)))
    drawer.frame(session, 'recovery-07-stopped', min_canvas=0.20)
    try:
        session.run('sv down crowbar-lever')
        session.wait('the drawer sees Lever go away', lambda: not session.agent_view()['state']['connected'])
    finally:
        session.run('sv up crowbar-lever')
    session.wait('the stopped decision stays closed after reconnecting', stopped)
    final = stub.crowbar_agent('tasks ' + parent)
    session.check('the warning stays visible without offering a repeat after restart',
                  'Group stopped' in final and not recovery_commands(final)
                  and final.count('The prompt may have been sent') == 1
                  and all('Finding ' + str(i) in final for i in range(1, 4)))
    session.check('the interrupted answer stays readable after restart',
                  side.record(stub, receipt['child'])['turns'][0]['answer'] == 'waiting')
    drawer.frame(session, 'recovery-08-restart', min_canvas=0.20)
