import json

from scenarios import drafts, drawer, side

TARGET = dict(instance='fixture', model='fixture', effort='high')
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


def resume_unsent(stub, parent):
    session = stub.session

    def tasks():
        return side.person(stub, op='tasks', thread=parent)['tasks']

    def held_group():
        group = tasks()
        if len(group) == 3 and all((t.get('recovery') or {}).get('state') == 'unsent' for t in group):
            return group

    reviews = [dict(TARGET, brief=part, purpose='Read ' + part) for part in PARTS]
    request = dict(key='draft', purpose='Review the draft', assignments=reviews)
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
    drawer.frame(session, 'recovery-01-held', min_canvas=0.20)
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
    drawer.frame(session, 'recovery-03-resumed', min_canvas=0.20)
    for part in [3, 1]:
        side.fixture_file(stub, 'release-' + str(part), '')
    session.wait('the three answers return once', lambda: report_saved(side.record(stub, parent)['turns']))
    drawer.frame(session, 'recovery-04-return', min_canvas=0.20)


def cancel_repeat(stub, parent):
    session = stub.session
    receipt = side.person(stub, op='review', thread=parent, turn=1, key='uncertain', brief='wait', **TARGET)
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
    session.check('Stop is accepted', side.person(stub, op='stop', thread=parent)['reply'] == 'ok')
    session.wait('stopped work stays closed',
                 lambda: ask not in side.controls(session.agent_view())
                 and 'No report will be sent' in (listed := stub.crowbar_agent('tasks ' + parent))
                 and not recovery_commands(listed))
    drawer.frame(session, 'recovery-07-stopped', min_canvas=0.20)
