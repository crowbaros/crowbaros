import json
from pathlib import Path
import shlex
import time

from desktop_session import APPEARANCE_CONFIG
from scenarios import alternatives_turn as script, delegate_copies as copies, drafts, drawer, notifications, side
from scenarios import goal_integration, goal_versions, task_workspace


NOTE = 'Keep the map'


def matches(view, receipt, draft):
    rows = copies.in_own_copies(view, receipt['thread'], ['done'] * 3)
    if (not rows or len(receipt['tasks']) != 3 or view['draft'] != draft or not view['drawer_up']
            or not drafts.no_access(view) or 'work-folder-close' in side.controls(view)):
        return False
    for row, task in zip(rows, receipt['tasks'], strict=True):
        if (row['id'] != task['task'] or row['group'] != receipt['group']
                or row['child']['thread'] != task['child'] or row['access'] != 'parent' or row.get('independent')
                or row['copy']['copy_id'] != task['copy']['copy_id']
                or row['copy']['copy_path'] != task['copy']['copy_path']
                or row['copy'].get('alternative', {}).get('basis') != task['copy']['alternative']['basis']):
            return False
    return True


def agreement(review, receipt):
    rows = review.get('versions', [])
    return (review.get('thread') == receipt['thread'] and review.get('group') == receipt['group']
            and len(rows) == len(receipt['tasks']) == 3
            and all(row.get('alternative') and row.get('child') and row.get('copy') for row in rows)
            and len({row['alternative']['working_identity'] for row in rows}) == 3
            and len({row['alternative']['basis'] for row in rows}) == 1
            and all(row['task'] == task['task'] and row['child']['thread'] == task['child']
                    and row['alternative']['basis'] == task['copy']['alternative']['basis']
                    and row['copy']['copy_id'] == task['copy']['copy_id']
                    and row['copy']['copy_path'] == task['copy']['copy_path']
                    and row['alternative']['working_identity'] == task['copy']['alternative']['working_identity']
                    and row['alternative']['source_identity'] == task['copy']['alternative']['source_identity']
                    and row['alternative']['start_revision'] == task['copy']['alternative']['start_revision']
                    for row, task in zip(rows, receipt['tasks'], strict=True)))


def chosen(review, revision):
    rows = review['versions']
    saved = [row for row in rows if row['alternative'].get('chosen')]
    if len(saved) != 1 or saved[0]['task'] != rows[0]['task']:
        return False
    choice = saved[0]['alternative']['chosen']
    return (choice['turn'] == 2 and choice['outcome'] == 'done'
            and choice['revision'] == saved[0]['revision'] == revision)


def saved_in(view, receipt, revision):
    if not (view['state']['connected'] and matches(view, receipt, NOTE)):
        return False
    rows = copies.tasks_of(view)
    first, *others = [row['copy']['alternative'].get('chosen') for row in rows]
    return (first and first.get('turn') == 2 and first.get('outcome') == 'done'
            and first.get('revision') == revision and not any(others))


def reveal(stub, control, *, taller_than=0):
    session = stub.session
    for direction in ('up', 'down'):
        for _ in range(16):
            button = stub.control(session.agent_view(), control)
            if button is None:
                session.scroll(1080, 440, direction=direction)
            elif button['h'] > taller_than:
                return button
            time.sleep(0.2)
    raise AssertionError(f'Could not reach {control} in the parent')


def exercise(stub, project, parent, guide):
    session = stub.session
    home = session.snapshot()['workspace']
    original = copies.files(stub, guide)
    work = goal_integration.add(stub, project, parent, 'Compare three endings for the guide')
    sent = side.person(stub, op='send', thread=parent, text=script.START, conversation=project,
                       draft_key='endings', goal=work, expected_mode=side.record(stub, parent)['mode'],
                       workspace=dict(type='root', folder=guide))
    session.check('The parent starts the comparison', sent['reply'] == 'sent')
    session.wait('All three endings return together',
                 lambda: side.record(stub, parent)['turns'][-1].get('answer') == script.READY, timeout=90)
    receipt = json.loads(side.read(stub, 'endings'))
    tasks = receipt['tasks']
    group = receipt['group']
    session.check('The receipt belongs to the open parent', receipt['thread'] == parent)

    def inspect():
        review = side.person(stub, op='versions', thread=parent, group=group)
        session.check('The three records keep their own folders and the same observed start', agreement(review, receipt))
        return review

    def page(task):
        return session.run('cat ' + shlex.quote(task['copy']['copy_path'] + '/chapter.txt')).rstrip('\n')

    def visit(task):
        return 'task-workspace:' + task['task']

    def press(control):
        stub.click_control(control, click=session.click)

    def see(control):
        session.wait(f'{control} is available', lambda: control in side.controls(session.agent_view()))

    def tab(count):
        for _ in range(count):
            session.key('tab')
            time.sleep(0.15)

    def compare(*, taller_than=0):
        control = 'compare-versions:' + group
        reveal(stub, control, taller_than=taller_than)
        press(control)
        see('work-folder-close')
        see('choose-version:' + tasks[0]['task'])

    def parent_here():
        return matches(session.agent_view(), receipt, NOTE)

    def close():
        session.key('esc')
        session.wait('The parent still has the unsent message', parent_here)

    def owned(task):
        return session.wait('Editor opens on the assigned workspace', lambda: next((
            (w['address'], task['child'], script.EDITOR, 0) for w in session.snapshot()['clients']
            if w.get('thread') == task['child'] and w['class'] == script.EDITOR and w['workspace']['id'] == 0), None))

    windows = [owned(task) for task in tasks]
    first = inspect()
    pages = [script.ORIGINAL + ending for ending in script.ENDINGS.values()]
    session.check('All three edits are separate and each has its own evidence',
                  [page(task) for task in tasks] == pages and copies.files(stub, guide) == original
                  and all(row['latest']['outcome'] == 'done' and 'chapter.txt' in row['latest']['unattributed']
                          for row in first['versions']))
    session.type(NOTE)
    session.wait('The parent holds the draft and all three assignments', parent_here)
    for index, task in enumerate(tasks, 1):
        reveal(stub, visit(task))
        press(visit(task))
        session.wait(f'Visit {index} keeps the parent, draft and all three owners',
                     lambda: parent_here() and task_workspace.at(session.snapshot(), home, task['child'], windows))
        drawer.frame(session, f'alternatives-0{index}-visit', min_canvas=0.18)
        press(visit(task))
        session.wait(f'Back from {index} restores the personal workspace',
                     lambda: parent_here() and task_workspace.at(session.snapshot(), home, None, windows))
    session.type('s')
    session.wait('The same message box still has the keyboard', lambda: matches(session.agent_view(), receipt, NOTE + 's'))
    session.key('backspace')
    session.wait('Editing the draft did not send it', parent_here)
    compare()
    drawer.frame(session, 'alternatives-04-compare', dialog_control='choose-version:' + tasks[0]['task'])
    tab(2)
    session.key('ret')
    child = tasks[0]['child']
    session.wait('The keyboard opens only the first child', lambda: side.visible(session.agent_view(), child))
    session.type(script.REVISE)
    session.key('ret')
    session.wait('The first thread revises its own ending',
                 lambda: side.record(stub, child)['turns'][-1].get('answer') == script.REVISED)
    drawer.frame(session, 'alternatives-05-revision', min_canvas=0.18)
    close()
    revised = inspect()
    pages[0] = script.ORIGINAL + script.REVISED
    revision = revised['versions'][0]['revision']
    session.check('Only the first ending changed and the assignment is still there',
                  revision != first['versions'][0]['revision'] and revised['versions'][0]['child']['turn'] == 1
                  and revised['versions'][0]['latest']['turn'] == 2 and revised['versions'][1:] == first['versions'][1:]
                  and [page(task) for task in tasks] == pages and copies.files(stub, guide) == original)
    compare()
    tab(1)
    session.key('spc')
    see('save-versions')
    session.check('Selection waits for Save choice', inspect() == revised)
    drawer.frame(session, 'alternatives-06-selected', dialog_control='save-versions')
    press('save-versions')
    see('choose-version:' + tasks[0]['task'])
    saved = inspect()
    session.check('Saving refers to the reviewed revision and keeps all copies',
                  chosen(saved, revision) and [page(task) for task in tasks] == pages and copies.files(stub, guide) == original)
    drawer.frame(session, 'alternatives-07-saved', dialog_control='compare-chosen')
    close()

    def kept():
        return saved_in(session.agent_view(), receipt, revision)

    session.wait('The parent has the same choice', kept)
    reveal(stub, visit(tasks[0]))
    press(visit(tasks[0]))
    session.wait('Revisiting the chosen ending keeps its owner and decision',
                 lambda: kept() and task_workspace.at(session.snapshot(), home, child, windows))
    press(visit(tasks[0]))
    session.wait('Back keeps the decision and the unsent message',
                 lambda: kept() and task_workspace.at(session.snapshot(), home, None, windows))
    session.check('The observed start and the reviewed work survive the visit', inspect() == saved)
    time.sleep(5.1)
    closed, = task_workspace.replies(stub, tasks[1]['child'],
                                     dict(name='windows_close', arguments=dict(window=windows[1][0])))
    session.check('The second thread closed its own Editor',
                  closed.get('window') == windows[1][0] and closed.get('closed') is True)
    session.wait('The second Editor closes', lambda: all(w['address'] != windows[1][0]
                                                         for w in session.snapshot()['clients']))
    after_close = inspect()
    session.check('Closing a window keeps all three endings and the same choice',
                  chosen(after_close, revision) and [page(task) for task in tasks] == pages
                  and after_close['versions'][0] == saved['versions'][0] and copies.files(stub, guide) == original)
    saved = after_close
    session.run('sv stop crowbar-lever')
    try:
        session.wait('The drawer sees Lever disconnect', lambda: not session.agent_view()['state']['connected'])
    finally:
        session.run('sv start crowbar-lever')
    session.wait('Lever reconnects with the choice and draft intact', kept)
    listed = stub.crowbar_agent(shlex.join(['versions', parent, group]))
    session.check('The terminal and drawer retain the same choice after restart',
                  inspect() == saved and 'Chosen · turn 2' in listed and revision in listed
                  and all(task['task'] in listed for task in tasks) and kept())
    compare()
    tab(6)
    session.key('ret')
    see('remove-copies')
    press('remove-copies')
    see('discard-copy-work')
    drawer.frame(session, 'alternatives-08-unique', dialog_control='discard-copy-work')
    close()
    session.check('Declining discard keeps all three endings', [page(task) for task in tasks] == pages)
    compare()
    tab(6)
    session.key('ret')
    press('remove-copies')
    press('discard-copy-work')
    see('manage-copies')
    press('work-folder-close')
    session.wait('The parent shows the removed copy and keeps its draft',
                 lambda: parent_here() and copies.tasks_of(session.agent_view())[1]['copy'].get('copy_removed'))
    after = inspect()
    session.check('Only the second copy is gone and the chosen revision is still there',
                  chosen(after, revision) and after['versions'][1]['copy']['copy_removed']
                  and not copies.names_in(stub, tasks[1]['copy']['copy_path'])
                  and page(tasks[0]) == pages[0] and page(tasks[2]) == pages[2] and copies.files(stub, guide) == original)
    with session.backup_config(APPEARANCE_CONFIG, prefix='versions-appearance-'):
        notifications.use_theme(session, 'light')
        height = reveal(stub, 'compare-versions:' + group)['h']
        session.run(session.appearance_command('set', '--text-size', '20'))
        session.wait('The larger text size is saved', lambda: (session.preferences() or {}).get('text_size') == 20)
        compare(taller_than=height)
        tab(1)
        time.sleep(0.5)
        session.capture('drawer-alternatives-09-light-large')
        close()
    goal_versions.combine(stub, project, work, receipt, after, guide, NOTE, copies.files)


def run(session):
    with side.scripted_codex(session) as stub:
        side.fixture_file(stub, 'visual_turn.py', Path(script.__file__).read_text())
        guide = stub.tmp + '/Guide'
        session.python(copies.GUIDE.format(root=guide, chapter=script.ORIGINAL), stub.person)
        opened = side.person(stub, op='open-project', path=guide)
        session.check('Lever has the example guide', opened['reply'] == 'project-saved')
        drafts.open_drawer(session)
        parent = copies.open_parent(stub, guide, opened['project'])
        exercise(stub, opened['project'], parent, guide)
