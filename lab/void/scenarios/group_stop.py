import json

from scenarios import drafts, drawer, side


def outcomes(tasks):
    return {t['id']: (t['group'], t['state'], t.get('group_stopped', False), t.get('excerpt'))
            for t in tasks}


def in_drawer(view, parent, expected):
    tasks = [t for turn in view['state']['turns'] for t in turn.get('tasks', [])]
    return (side.visible(view, parent) and len(tasks) == len(expected) and outcomes(tasks) == expected)


def in_terminal(text, expected):
    lines = text.splitlines()
    groups = {group for group, *_ in expected.values()}
    if sum('Group stopped' in line for line in lines) != 1:
        return False
    current = None
    seen = set()
    for line in lines:
        if not line.startswith(' '):
            current = next((g for g in groups if g in line.split(' · ')), None)
            if current is not None and ('Group stopped' in line) != any(
                    g == current and stopped for g, _, stopped, _ in expected.values()):
                return False
        for task, (group, state, _, _) in expected.items():
            if task in line.split():
                if task in seen or current != group or state not in line.split(' · '):
                    return False
                seen.add(task)
    return seen == expected.keys()


def group_actions(text, parent, actions):
    offered = [line.strip() for line in text.splitlines()
               if line.strip().startswith(('crowbar-agent pause-group ', 'crowbar-agent resume-group '))]
    expected = [f'crowbar-agent {action}-group {parent} {group}' for group, action in actions.items()]
    return sorted(offered) == sorted(expected)


def run(session):
    with side.scripted_codex(session) as stub:
        drafts.open_drawer(session)
        exercise(stub, open_parent(stub, 'Review the chapter'))
        cancel_report(stub)


def open_parent(stub, message):
    session = stub.session
    parent = side.send(stub, message)
    side.person(stub, op='instances')
    side.person(stub, op='models', instance='fixture', cwd='/tmp')
    if not session.agent_view()['state']['list_view']:
        session.key('ctrl', 'l')
    stub.click_control('thread:' + parent, click=session.click)
    session.wait('the parent opens', lambda: side.visible(session.agent_view(), parent))
    return parent


def exercise(stub, parent):
    session = stub.session

    def tasks():
        return side.person(stub, op='tasks', thread=parent)['tasks']

    def check_clients(expected):
        session.wait('the drawer shows the saved outcomes for both groups',
                     lambda: in_drawer(session.agent_view(), parent, expected))
        session.check('the terminal agrees on the groups and each task',
                      in_terminal(stub.crowbar_agent('tasks ' + parent), expected))

    assignments = [dict(side.TARGET, brief='Private review', purpose='Check the ending'),
                   dict(side.TARGET, brief='wait', purpose='Check the title')]
    side.fixture_file(stub, 'council', json.dumps(dict(key='check', purpose='Review the draft', report='group',
                                                       assignments=assignments)))
    side.send(stub, 'Run the council', parent)
    pair = session.wait('one task has its answer and the other is working',
                        lambda: (items := tasks()) and sorted(t['state'] for t in items) == ['done', 'working'] and items)
    done = next(t for t in pair if t['state'] == 'done')
    live = next(t for t in pair if t['state'] == 'working')
    group = done['group']
    session.check('the saved answer and live assignment belong together',
                  live['group'] == group and done['excerpt'] == 'Independent answer')
    other = side.delegate(stub, parent, 'other', 'part 3')
    session.check('the same parent starts a separate group', other['group'] != group)
    sibling = other['task']
    session.wait('the sibling task starts', lambda: any(t['id'] == sibling and t['state'] == 'working' for t in tasks()))
    button = 'stop-group:' + group
    session.wait('the selected group offers Stop', lambda: button in side.controls(session.agent_view()))
    drawer.frame(session, 'group-01-active', min_canvas=0.20)
    active = outcomes(tasks())
    for action, next_action, stage in [('pause', 'resume', '01a-paused'), ('resume', 'pause', '01b-resumed')]:
        stub.click_control(f'{action}-group:{group}', click=session.click)
        expected = {button, f'{next_action}-group:{group}', 'pause-group:' + other['group']}
        session.wait(f'the selected group offers {next_action} while the sibling still offers Pause',
                     lambda: expected <= side.controls(session.agent_view()))
        listed = stub.crowbar_agent('tasks ' + parent)
        session.check(f'{action} keeps both groups and the saved result',
                      outcomes(tasks()) == active and in_drawer(session.agent_view(), parent, active))
        session.check(f'the terminal offers {next_action} for the selected group',
                      group_actions(listed, parent, {group: next_action, other['group']: 'pause'})
                      and ('New starts paused' in listed) == (action == 'pause')
                      and ('This turn can’t pause' in listed) == (action == 'pause'))
        drawer.frame(session, 'group-' + stage, min_canvas=0.20)
    stub.click_control(button, click=session.click)
    stopped = {done['id']: (group, 'done', True, 'Independent answer'), live['id']: (group, 'stopped', True, None),
               sibling: (other['group'], 'working', False, None)}
    session.wait('only the selected group stops', lambda: outcomes(tasks()) == stopped)
    check_clients(stopped)
    session.check('the stopped group no longer offers Stop', button not in side.controls(session.agent_view()))
    drawer.frame(session, 'group-02-stopped', min_canvas=0.20)
    side.fixture_file(stub, 'release-3', '')
    final = {**stopped, sibling: (other['group'], 'done', False, 'Finding 3')}

    def returned_once():
        turns = side.record(stub, parent)['turns']
        results = [t for t in turns if t.get('origin') == 'task-result']
        return len(results) == 1 and results[0]['state'] == 'done' and 'Finding 3' in results[0]['answer']

    session.wait('the sibling alone returns its answer', returned_once)
    check_clients(final)
    drawer.frame(session, 'group-03-return', min_canvas=0.20)
    session.run('sv restart crowbar-lever')
    session.wait('the drawer reconnects to Lever', lambda: session.agent_view()['state']['connected'])
    session.check('a repeated group Stop is harmless',
                  side.person(stub, op='stop-group', thread=parent, group=group)['reply'] == 'ok')
    check_clients(final)
    session.check('restart and retry preserve one return and every result', returned_once() and outcomes(tasks()) == final)
    drawer.frame(session, 'group-04-restart', min_canvas=0.20)


def pending_only(view, parent, receipt, stopped):
    if not side.visible(view, parent):
        return False
    tasks = [t for turn in view['state']['turns'] for t in turn.get('tasks', [])]
    if len(tasks) != 1:
        return False
    task = tasks[0]
    button = 'stop-group:' + receipt['group']
    return (task['id'] == receipt['task'] and task['group'] == receipt['group']
            and task['state'] == 'working' and task.get('independent', False)
            and task.get('group_stopped', False) == stopped and task.get('return_pending', False) != stopped
            and (button in side.controls(view)) != stopped)


def cancel_report(stub):
    session = stub.session
    parent = open_parent(stub, 'Review the notes')
    receipt = side.delegate(stub, parent, 'notes', 'part 1')
    session.wait('the delegate is working', lambda: 'part 1' in side.read(stub, 'briefs').splitlines())
    promoted = side.person(stub, op='promote', thread=receipt['child'], task=receipt['task'])
    session.check('the person makes the delegate independent', promoted['reply'] == 'ok')
    session.wait('only the report can be stopped', lambda: pending_only(session.agent_view(), parent, receipt, False))
    before = stub.crowbar_agent('tasks ' + parent)
    session.check('the terminal shows a pending return', 'Return pending' in before and ' · independent' in before)
    drawer.frame(session, 'group-05-pending', min_canvas=0.20)
    stub.click_control('stop-group:' + receipt['group'], click=session.click)
    session.wait('the report stops and the independent thread works on',
                 lambda: pending_only(session.agent_view(), parent, receipt, True))
    after = stub.crowbar_agent('tasks ' + parent)
    session.check('the terminal shows the independent thread still working',
                  in_terminal(after, {receipt['task']: (receipt['group'], 'working', True, None)})
                  and ' · independent' in after and 'Return pending' not in after)
    drawer.frame(session, 'group-06-independent', min_canvas=0.20)
    side.fixture_file(stub, 'release-1', '')
    expected = {receipt['task']: (receipt['group'], 'done', True, 'Finding 1')}
    session.wait('the independent answer arrives', lambda: in_drawer(session.agent_view(), parent, expected))
    saved = side.record(stub, parent)
    listed = stub.crowbar_agent('tasks ' + parent)
    session.check('the independent thread finishes without a return',
                  len(saved['turns']) == 1 and in_terminal(listed, expected) and receipt['child'] in listed.split()
                  and side.record(stub, receipt['child'])['turns'][0]['answer'] == 'Finding 1')
    answer = stub.crowbar_agent('--resume ' + receipt['child'] + ' </dev/null')
    session.check('the terminal opens the independent answer from the listed child', answer.count('Finding 1') == 1)
    drawer.frame(session, 'group-07-finished', min_canvas=0.20)
