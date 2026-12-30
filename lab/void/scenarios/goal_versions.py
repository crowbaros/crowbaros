import shlex
import time

from scenarios import alternatives_turn as script, drafts, drawer, goal_integration, side


CHECK = dict(id='guide', name='Check the guide',
             command=f"grep -Fqx {shlex.quote(script.REVISED)} chapter.txt && "
                     f"grep -Fqx {shlex.quote(script.TICKETS)} tickets.txt && "
                     "grep -Fqx 'Bring a coat.' chapter.txt")


def pair(review, work):
    goal = review['goal']
    rows = review['versions']
    if (len(rows) != 3 or goal['goal'] != work['goal'] or goal['current_revision'] != work['expected_revision']
            or goal['state'] != 'open' or rows[1]['alternative'].get('chosen')):
        return False
    for row, turn in zip((rows[0], rows[2]), (2, 1), strict=True):
        chosen = row['alternative'].get('chosen') or {}
        if (chosen.get('turn') != turn or chosen.get('goal_revision') != goal['current_revision']
                or chosen.get('outcome') != 'done' or chosen.get('revision') != row['revision']
                or row.get('blocked') or row['copy'].get('copy_removed')):
            return False
    return True


def same_choice(sources, review):
    selected = [row for row in review['versions'] if row['alternative'].get('chosen')]
    return len(sources) == len(selected) == 2 and all(
        source['copy'] == row['copy']['copy_id'] and source['thread'] == row['child']['thread']
        and source.get('version') == dict(group=review['group'], task=row['task'], basis=row['alternative']['basis'],
                                          decision=row['alternative']['decision'], chosen=row['alternative']['chosen'])
        for source, row in zip(sources, selected, strict=True))


def selection(changes, copies):
    result = []
    for copy, path in zip(copies, ('chapter.txt', 'tickets.txt'), strict=True):
        edits = [edit for edit in changes if edit['copy'] == copy and edit['path'] == path]
        if len(edits) != 1 or edits[0].get('blocked') or not edits[0].get('id'):
            raise AssertionError(f'Expected one available change to {path} in the chosen copy')
        result.append(edits[0]['id'])
    return result


def layouts(stub, parent, child, draft):
    session = stub.session

    def resize(width, direction):
        session.key('ctrl', 'alt', direction)
        session.wait(f'The drawer reaches {width} pixels', lambda:
                     (edge := stub.control(session.agent_view(), 'resize')) and edge['x'] - 1 == 1280 - width)

    def visible(name):
        session.wait('The drawer shows ' + name, lambda: name in side.controls(session.agent_view()))

    for width in (379, 360):
        resize(width, 'right')
    session.key('ctrl', 'shift', 'g')
    visible('goal-copies')
    session.key('a')
    visible('compare-chosen')
    session.key('tab')
    drawer.frame(session, 'alternatives-19-narrow', dialog_control='compare-chosen')
    session.key('tab')
    session.key('ret')
    session.wait('The narrow drawer reopens the chosen thread', lambda: side.visible(session.agent_view(), child))
    captures = {744: '20', 792: '21', 984: '22', 1032: '23'}
    for width in range(408, 1033, 48):
        resize(width, 'left')
        if width in captures:
            session.check('Resizing keeps the chosen thread', side.visible(session.agent_view(), child))
            drawer.frame(session, f'alternatives-{captures[width]}-width-{width}', dialog_control='resize')
    session.key('alt', 'left')
    visible('goal-copies')
    session.key('esc')
    session.wait('Back keeps the draft', lambda: side.visible(session.agent_view(), parent)
                 and session.agent_view()['draft'] == draft and 'goal-copies' not in side.controls(session.agent_view()))
    session.key('ctrl', 'o')
    session.wait('The Agent window has the keyboard', lambda: session.agent_view()['popped_out']
                 and session.snapshot()['active']['class'] == 'com.crowbaros.Agent')
    session.key('ctrl', 'shift', 'g')
    visible('goal-copies')
    session.key('a')
    visible('compare-chosen')
    session.key('tab')
    time.sleep(0.5)
    session.capture('drawer-alternatives-24-window')
    session.key('esc')
    visible('goal-copies')
    session.key('esc')
    drafts.show_drawer(session, 'ctrl', 'o')
    session.type('s')
    session.wait('The first key reaches the original draft', lambda: session.agent_view()['draft'] == draft + 's')
    session.key('backspace')
    session.wait('The message stays unsent', lambda: session.agent_view()['draft'] == draft)
    session.check('Reading the saved choice starts no harness', not side.person(stub, op='status')['harness_started'])


def combine(stub, project, work, receipt, earlier, guide, draft, files):
    session = stub.session
    parent, group = receipt['thread'], receipt['group']
    first, _, third = receipt['tasks']
    copies = [task['copy']['copy_id'] for task in (first, third)]
    folders = [task['copy']['copy_path'] for task in (first, third)]
    original = files(stub, guide)
    kept = [files(stub, folder) for folder in folders]

    def wait(name):
        session.wait('The drawer shows ' + name, lambda: name in side.controls(session.agent_view()))

    def versions():
        return side.person(stub, op='versions', thread=parent, group=group)

    def history():
        return side.person(stub, op='integrate-copies', project=project, action=dict(type='history'))['receipts']

    def terminal(*args):
        return stub.crowbar_agent(shlex.join(args))

    def act(kind, **args):
        return side.person(stub, op='integrate-copies', project=project, goal=work, action=dict(type=kind, **args))

    def tab(count):
        for _ in range(count):
            session.key('tab')
            time.sleep(0.15)

    def primary(control, frame):
        wait(control)
        session.key('shift', 'tab')
        drawer.frame(session, 'alternatives-' + frame, dialog_control=control)
        session.key('ret')

    def unchanged():
        return files(stub, guide) == original and not history() and [files(stub, folder) for folder in folders] == kept

    saved = side.person(stub, op='update-project', project=project, scripts=[CHECK])
    session.check('The agreed guide check is separate from both copies', saved['reply'] == 'project-updated')
    terminal('project', project, '--correct-goal', work['goal'], '--expect', '1',
             'Keep the tide ending and a separate ticket note')
    work = dict(work, expected_revision=2)
    stale = act('compare', copies=copies[:1])
    listed = terminal('versions', parent, group)
    session.check('A corrected goal keeps the earlier choice on record and requires review',
                  stale.get('reply') == 'error' and 'Earlier choice' in listed and 'crowbar-agent integrate' not in listed
                  and versions()['versions'] == earlier['versions'] and unchanged())
    session.key('ctrl', 'shift', 'g')
    wait('goal-copies')
    session.key('a')
    wait('choose-version:' + first['task'])
    drawer.frame(session, 'alternatives-10-corrected', dialog_control='work-folder-close')
    tab(2)
    session.key('ret')
    session.wait('The goal opens the older draft in its own thread',
                 lambda: side.visible(session.agent_view(), first['child']))
    session.key('alt', 'left')
    wait('goal-copies')
    session.check('Alt+Left restores the same goal and message',
                  side.visible(session.agent_view(), parent) and session.agent_view()['draft'] == draft)
    drawer.frame(session, 'alternatives-11-return', dialog_control='goal-copies')
    session.key('a')
    wait('choose-version:' + first['task'])
    tab(1)
    session.key('spc')
    tab(2)
    session.key('spc')
    session.check('Choosing again has not changed the saved choice or any files',
                  versions()['versions'] == earlier['versions'] and unchanged())
    stub.click_control('save-versions', click=session.click)
    wait('compare-chosen')
    reviewed = versions()
    session.check('Only the two chosen turns are saved for the corrected goal',
                  pair(reviewed, work) and unchanged())
    listed = terminal('versions', parent, group)
    command = shlex.join(['crowbar-agent', 'integrate', project, *copies, '--for-goal', work['goal'], '--expect', '2'])
    session.check('The terminal points to the same selected copies and goal', command in listed)
    shown = act('compare', copies=copies)
    session.check('The comparison carries the saved decision and exact starting point',
                  shown.get('type') == 'compared' and same_choice(shown['sources'], reviewed))
    selected = selection(shown['changes'], copies)
    drawer.frame(session, 'alternatives-12-saved', dialog_control='compare-chosen')
    stub.click_control('compare-chosen', click=session.click)
    wait('keep-change:' + shown['changes'][0]['id'])
    for edit in shown['changes']:
        tab(1)
        if edit['id'] in selected:
            session.key('ret')
            wait('preview-selection')
    drawer.frame(session, 'alternatives-13-selected', dialog_control='preview-selection')
    stub.click_control('preview-selection', click=session.click)
    wait('apply-selection')
    session.check('The preview leaves the destination and both versions alone', unchanged())
    primary('apply-selection', '14-preview')
    result = session.wait('The project has one applied result', lambda:
                          (rows := history()) and len(rows) == 1 and rows[0]['state'] == 'applied' and rows[0])
    point = result['point']
    actual = session.python(f"""
from pathlib import Path
root = Path({guide!r})
print((root / 'chapter.txt').read_text() == {script.ORIGINAL + script.REVISED + chr(10)!r}
      and (root / 'tickets.txt').read_text() == {script.TICKETS + chr(10)!r})
""", stub.person)
    applied = terminal('project', project, '--status')
    session.check('Only the chosen ending and ticket note reached the project, still unverified',
                  actual.strip() == 'True' and same_choice(result['sources'], reviewed)
                  and set(result['written']) == {'chapter.txt', 'tickets.txt'} and not result.get('check')
                  and {edit['id'] for edit in result['selected']} == set(selected)
                  and 'Applied · no project check' in applied and 'Verified in project' not in applied)
    primary('integration:' + point, '15-applied')
    wait('recover-selection')
    tab(1)
    drawer.frame(session, 'alternatives-16-check', dialog_control='check-integration:guide')
    session.key('ret')
    session.wait('The agreed check succeeds in the destination',
                 lambda: (history()[0].get('check') or {}).get('status') == 'succeeded')
    wait('recover-selection')
    checked = act('review', point=point)
    status = terminal('project', project, '--status')
    session.check('Goal evidence covers the corrected instructions, both versions and this destination',
                  goal_integration.verified(checked, work, point, guide, CHECK['id'])
                  and same_choice(checked['receipt']['sources'], reviewed) and 'Verified in project' in status
                  and all(task['task'] in status for task in (first, third))
                  and all('Version ' + source['version']['chosen']['revision'][:12] in status
                          for source in result['sources'])
                  and [files(stub, folder) for folder in folders] == kept)
    drawer.frame(session, 'alternatives-17-verified', dialog_control='recover-selection')
    session.key('esc')
    wait('goal-review-result')
    drawer.frame(session, 'alternatives-18-goal', dialog_control='goal-review-result')
    session.key('esc')
    session.wait('The same conversation and draft are still ready', lambda:
                 (view := session.agent_view()) and side.visible(view, parent) and view['draft'] == draft
                 and drafts.no_access(view) and 'goal-copies' not in side.controls(view))
    layouts(stub, parent, first['child'], draft)
    session.check('Resizing and opening the Agent window leave the choice alone', versions() == reviewed)
