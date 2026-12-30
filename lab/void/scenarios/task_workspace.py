import json
from pathlib import Path
import time

from scenarios import drafts, drawer, group_stop, side, task_workspace_turn as script, visual_work

EDITOR = 'com.crowbaros.Editor'
FILES = 'com.crowbaros.Files'
NOTE = 'Keep the notes'


def windows(snapshot, children):
    pairs = [(w['address'], w.get('thread'), w['class'], w['workspace']['id'])
             for w in snapshot['clients'] if w.get('thread') in children]
    return sorted(pairs)


def at(snapshot, home, visiting, expected):
    children = {entry[1] for entry in expected}
    return (snapshot.get('connected') and not snapshot.get('locked') and snapshot['workspace'] == home
            and snapshot.get('visiting') == visiting and windows(snapshot, children) == sorted(expected))


def controls(view, parent, pair, draft):
    if not (view['drawer_up'] and side.visible(view, parent) and view['draft'] == draft and drafts.no_access(view)):
        return None
    tasks = [t for turn in view['state']['turns'] for t in turn.get('tasks', [])]
    if (len(tasks) != 2 or any(t['state'] != 'done' or t['access'] != 'parent' or t.get('independent')
                               for t in tasks)):
        return None
    links = [(t['id'], t['child']['thread']) for t in tasks]
    if links != [(a['task'], a['child']) for a in pair]:
        return None
    actions = ('task:', 'task-workspace:', 'task-bring:', 'task-preview-visit:')
    return {c['id']: c['y'] for c in view['controls'] if c['id'].startswith(actions)}


def ownership(context, expected, caller):
    ids = {w[0] for w in expected}
    actual = [(w['id'], w['thread'], w['app_id'], w['workspace'], w['yours'])
              for w in context['windows'] if w['id'] in ids]
    return sorted(actual) == sorted([(*w, w[1] == caller) for w in expected])


def tools(stub, thread, calls):
    side.fixture_file(stub, 'tool-calls', json.dumps(calls))
    sent = side.person(stub, op='send', thread=thread, text='Use the review tools')
    if sent['reply'] != 'sent':
        raise AssertionError('The scripted tool call did not start')
    return sent['turn']


def replies(stub, thread, *calls):
    turn = visual_work.completed(stub, thread, tools(stub, thread, calls))
    return json.loads(turn['answer'])['replies']


def check_agent(stub, parent, home, pair, moved):
    session = stub.session
    left, right = pair
    editor, files = moved
    desktop = dict(name='desktop_context', arguments={})

    def action(task, name, window):
        return dict(name='task_workspace', arguments=dict(task=task['task'], action=name, window=window, workspace=home))

    context, wrong, stale = replies(stub, parent, desktop, action(right, 'visit', editor[0]),
                                    action(right, 'bring_here', files[0]))
    session.check('The parent owns neither window and cannot substitute another child or a moved window',
                  ownership(context, moved, parent) and 'error' in wrong and 'error' in stale
                  and at(session.snapshot(), home, None, moved))
    owner, = replies(stub, right['child'], desktop)
    session.check('The child still owns its window on the personal workspace',
                  ownership(owner, moved, right['child']))
    turn = tools(stub, parent, [dict(name='key', arguments=dict(id=files[0], key='Escape'))])
    card = session.wait('The parent needs a share to send a key to Files', lambda: next((
        ask for t in side.record(stub, parent)['turns'] if t['turn'] == turn
        for ask in t.get('share_requests', []) if ask['state'] == 'waiting'), None))
    stub.lever_surface(dict(op='answer-share', thread=parent, request=card['request'], answer='no'))
    session.check('Declining leaves the parent without input access',
                  visual_work.kept_out(card, visual_work.completed(stub, parent, turn), files[0])
                  and drafts.no_access(session.agent_view()))
    time.sleep(5.1)
    visited, = replies(stub, parent, action(left, 'visit', editor[0]))
    session.check('The Agent visits the assigned Editor window', visited == dict(focused=True, window=editor[0]))
    session.wait('Only the Editor thread is visited', lambda: at(session.snapshot(), home, left['child'], moved))
    returned, = replies(stub, parent, action(left, 'return', editor[0]))
    session.check('The Agent returns to the numbered workspace', returned == dict(shown=True, workspace=home))
    session.wait('Both windows keep their places and owners', lambda: at(session.snapshot(), home, None, moved))
    brought, = replies(stub, parent, action(left, 'bring_here', editor[0]))
    together = [(*editor[:3], home), files]
    session.check('The Agent brings only Editor here', brought == dict(moved=True, window=editor[0], workspace=home))
    session.wait('Editor keeps the other child as owner', lambda: at(session.snapshot(), home, None, together))
    replies(stub, left['child'], dict(name='windows_close', arguments=dict(window=editor[0])))
    session.wait('The child closes Editor', lambda: all(c['address'] != editor[0] for c in session.snapshot()['clients']))
    before = session.snapshot()['active']['address']
    closed, = replies(stub, parent, action(left, 'visit', editor[0]))
    after = session.snapshot()
    session.check('A closed window cannot redirect the keyboard to Files',
                  'error' in closed and after['active']['address'] == before and at(after, home, None, [files]))


def run(session):
    with side.scripted_codex(session) as stub:
        side.fixture_file(stub, 'visual_turn.py', Path(script.__file__).read_text())
        drafts.open_drawer(session)
        outline = '\n\n'.join(f'Chapter {i} needs a draft and a list of sources.' for i in range(1, 15))
        parent = group_stop.open_parent(stub, 'Read this outline.\n\n' + outline)
        home = session.snapshot()['workspace']
        side.send(stub, script.START, parent)
        session.wait('Two app assignments finish and report together',
                     lambda: side.record(stub, parent)['turns'][-1].get('answer') == script.READY)
        pair = json.loads(side.read(stub, 'chapter-tasks'))
        left, right = pair
        session.check('Each task has its own child and the parent’s access',
                      left['child'] != right['child'] and all(task['access'] == 'parent' for task in pair))

        def own(task, app):
            return session.wait(f'{app} opens on the assigned workspace', lambda: next((
                c['address'] for c in session.snapshot()['clients'] if c.get('thread') == task['child']
                and c['class'] == app and c['workspace']['id'] == 0), None))

        editor, files = own(left, EDITOR), own(right, FILES)
        initial = [(editor, left['child'], EDITOR, 0), (files, right['child'], FILES, 0)]
        visit = 'task-workspace:' + right['task']
        bring = f"task-bring:{right['task']}:{files}"
        row = 'task:' + right['task']
        names = {row, visit, bring, 'task:' + left['task'], 'task-workspace:' + left['task'],
                 f"task-bring:{left['task']}:{editor}"}

        previews = set()

        def ready(latest=False):
            view = session.agent_view()
            if latest and 'newest' in side.controls(view):
                return None
            found = controls(view, parent, pair, NOTE)
            return found if found and found.keys() == names | previews else None

        session.type(NOTE)
        session.wait('The drawer has the finished assignments and the unsent draft',
                     lambda: controls(session.agent_view(), parent, pair, NOTE) is not None)
        if 'newest' in side.controls(session.agent_view()):
            stub.click_control('newest', click=session.click)
        session.wait('Both assignments have separate conversation and workspace controls', ready)
        drawer.frame(session, 'workspace-01-rows', min_canvas=0.20)
        for task, app in [(left, 'Editor'), (right, 'Files')]:
            stub.click_control('task-preview:' + task['task'], click=session.click)
            previews.add('task-preview-visit:' + task['task'])
            session.wait(f'{app} has a live preview and the draft has no shares', ready)
        session.scroll(1080, 420, direction='up', count=12)
        session.wait('Scrolling away hides both assignments and pictures',
                     lambda: controls(session.agent_view(), parent, pair, NOTE) == {})
        session.scroll(1080, 420, direction='down', count=24)
        before = session.wait('Both pictures return above the draft without another press', lambda: ready(latest=True))
        session.check('Both live owners match their receipts', at(session.snapshot(), home, None, initial))
        drawer.frame(session, 'workspace-02-previews', min_canvas=0.20)
        stub.click_control('task-preview-visit:' + right['task'], click=session.click)
        session.wait('Sources shows Files while the parent keeps the same place and draft',
                     lambda: at(session.snapshot(), home, right['child'], initial) and ready() == before)
        drawer.frame(session, 'workspace-03-visit', min_canvas=0.20)
        stub.click_control(visit, click=session.click)
        session.wait('Back restores the numbered workspace and the same row positions',
                     lambda: at(session.snapshot(), home, None, initial) and ready() == before)
        drawer.frame(session, 'workspace-04-back', min_canvas=0.20)
        for task in pair:
            stub.click_control('task-preview:' + task['task'], click=session.click)
        previews.clear()
        start = session.wait('Hiding both previews leaves the original controls and draft', ready)
        session.scroll(1080, 420, direction='up')
        before = session.wait('The drawer is partway up the record',
                              lambda: (place := ready()) and place[visit] > start[visit] and place)
        stub.click_control(visit, click=session.click)
        session.wait('Visit works without previews and keeps the reading position',
                     lambda: at(session.snapshot(), home, right['child'], initial) and ready() == before)
        stub.click_control(visit, click=session.click)
        session.wait('Back keeps the same position without previews',
                     lambda: at(session.snapshot(), home, None, initial) and ready() == before)
        session.type(' here')
        session.wait('The keyboard continues the unsent parent draft',
                     lambda: controls(session.agent_view(), parent, pair, NOTE + ' here'))
        stub.click_control(visit, click=session.click)
        session.wait('The same child is visited again', lambda: at(session.snapshot(), home, right['child'], initial))
        stub.click_control(bring, click=session.click)
        moved = [initial[0], (files, right['child'], FILES, home)]
        session.wait('Only Files moves and both conversations stay available',
                     lambda: at(session.snapshot(), home, None, moved) and
                     (place := controls(session.agent_view(), parent, pair, NOTE + ' here'))
                     and place.keys() == names - {visit, bring})
        drawer.frame(session, 'workspace-05-brought', min_canvas=0.20)
        stub.click_control(row, click=session.click)
        session.wait('The child opens without a workspace preview', lambda: side.visible(session.agent_view(), right['child']))
        drawer.frame(session, 'workspace-06-child', min_canvas=0.20)
        session.key('esc')
        session.wait('Back keeps the parent and its unsent text',
                     lambda: controls(session.agent_view(), parent, pair, NOTE + ' here'))
        session.key('ctrl', 'a')
        session.key('backspace')
        session.wait('The draft is clear', lambda: not session.agent_view()['draft'])
        check_agent(stub, parent, home, pair, moved)
