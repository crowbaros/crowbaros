import json

from scenarios import drafts, drawer, project_timing
from scenarios.agent_threads import StubModelSession


RETURN = 'Check this route again'
ANSWER = 'The route is still open.'
NOTE = 'Keep this draft for later'
WAIT_NOTE = 'Check the news feed and report any errors.'
IDLE = 'route-1'
WATCH = 'news-1'


def seed_script(database, folders):
    rows = [(IDLE, 'Riverside route', folders[0], 1700000000),
            (WATCH, 'Watch the news', folders[1], 1700000010)]
    clock = json.dumps({'every': 3600, 'note': WAIT_NOTE})
    return project_timing.seed_script(database, folders, rows) + f"""
    db.execute('''INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at)
                  VALUES ('w-clock',?,'time',?,'Hourly',1,4102444800,1),
                         ('w-news',?,'notification_arrived','{{"app":"Archive fixture news"}}',
                          'News',1,NULL,2)''', ({WATCH!r}, {clock!r}, {WATCH!r}))
    (Path({folders[1]!r}) / 'chapter.txt').write_text('Chapter one')
"""


def run(session):
    with StubModelSession(session, tmp=project_timing.ROOT, seed_clipboard=False,
                          rules=[dict(match=RETURN, reply=ANSWER)]) as stub:
        stub.write_opencode_cfg(include_spare=False)
        folders = [stub.tmp + '/Routes', stub.tmp + '/News']
        ids, _ = project_timing.seed_store(stub, folders, lambda db: seed_script(db, folders))
        drafts.open_drawer(session)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (state := session.agent_view()['state'])
                     and state['models_chosen'] and [m['id'] for m in state['models']] == ['stub/stub-1'])
        exercise(stub, ids[folders[0]], ids[folders[1]], folders[1])


def held(waits, reason):
    return (len(waits) == 2 and {w['on'] for w in waits} == {'time', 'notification_arrived'}
            and all(w.get('note') == (WAIT_NOTE if w['on'] == 'time' else None) for w in waits)
            and all(w.get('held') == reason for w in waits))


def drawer_waits(view):
    return [w for w in view['state'].get('waits', []) if w['thread'] == WATCH]


def saved(rows, project, thread, archived):
    members = [r for r in rows if r.get('project') == project]
    return (len(members) == 2 and {r['thread'] for r in members} == {WATCH, thread}
            and all(bool(r.get('archived')) == archived and r['turns'] == 1
                    and not r.get('working') and not r.get('waiting') for r in members)
            and any(r['thread'] == thread and r['state'] == 'stopped' for r in members))


def exercise(stub, idle, project, folder):
    session = stub.session

    def expect(name, check):
        return session.wait(name, lambda: (v := session.agent_view()) and v['drawer_up'] and v['state']['connected']
                            and check(v) and v)

    def click(control):
        stub.click_control(control, click=session.click)

    def control(name):
        return expect('the drawer offers ' + name, lambda v: stub.control(v, name))

    def capture(step):
        session.qmp.pointer(0.25, 0.5)
        session.capture('archive-' + step)

    def row(view):
        return next((t for t in view['state']['threads'] if t['thread'] == IDLE), {})

    def review(owner):
        click('project-options:' + owner)
        click('thread-menu:archive-project')
        control('confirm-project-archive:' + owner)

    def confirm():
        session.key('down')
        session.key('ret')
        control('undo-organization')

    def waits():
        return stub.lever_surface({'op': 'waits', 'thread': WATCH})['waits']

    session.key('ctrl', 'n')
    drafts.composer(session, '')
    session.key('ctrl', 'l')
    starts = project_timing.harness_starts(stub)
    calls = stub.stub_requests()
    review(idle)
    capture('01-idle')
    confirm()
    expect('the archived project leaves the list', lambda v: row(v).get('archived')
           and not stub.control(v, 'project-heading:' + idle))
    capture('02-undo')
    session.key('ctrl', 'z')
    expect('Undo puts the schedule-free project back', lambda v: stub.control(v, 'project-heading:' + idle)
           and row(v).get('turns') == 1 and not row(v).get('archived') and not row(v).get('finished'))
    click('project-options:' + idle)
    click('thread-menu:focus-project')
    control('thread:' + IDLE)
    session.key('ctrl', 'l')
    for key in ('home', 'right', 'down', 'down', 'down'):
        session.key(key)
    session.key('shift', 'f10')
    click('thread-menu:finish')
    expect('the saved route is finished by choice', lambda v: row(v).get('finished'))
    click('filter')
    session.type('Riverside')
    control('thread:' + IDLE)
    capture('03-finished')
    session.check('archive, restore, finish and filter start nothing',
                  project_timing.harness_starts(stub) == starts and stub.stub_requests() == calls)
    session.key('ctrl', 'a')
    session.key('backspace')
    click('thread:' + IDLE)
    expect('the first answer is readable', lambda v: v['state']['thread'] == IDLE and v['state']['turns']
           and v['state']['turns'][0]['answer'] == 'The route is ready.' and stub.control(v, 'send'))
    session.type(RETURN)
    session.key('ret')
    session.wait('a message reopens the route and a completed turn leaves it active',
                 lambda: (v := session.agent_view()) and row(v).get('turns') == 2 and not row(v).get('finished')
                 and row(v).get('state') == 'done' and v['state']['turns'][-1]['answer'] == ANSWER, timeout=60)
    capture('04-reactivated')
    session.key('ctrl', 'l')
    click('all-projects')
    click('new-thread-in:' + project)
    drafts.composer(session, '', folder)
    session.type(NOTE)
    draft = drafts.on_disk(session, NOTE)
    drafts.listing(stub, project, [draft['id']])
    sent = stub.lever_surface({'op': 'send', 'cwd': folder, 'project': project, 'text': 'project-request archive',
                               'model': 'stub/stub-1', 'mode': 'ask-first'})
    session.check('the scripted request starts in News', sent.get('reply') == 'sent')
    thread = sent['thread']
    session.wait('the new thread is waiting for a decision', lambda:
                 [link['thread'] for link in drawer.waiting_links(session.agent_view())] == [thread], timeout=60)
    session.check('the timer and the other wait are active', held(waits(), None))
    expect('the drawer has the reminder note', lambda v: held(drawer_waits(v), None))
    review(project)
    capture('05-consequences')
    session.key('esc')
    expect('Cancel leaves the request waiting', lambda v: stub.control(v, 'project-heading:' + project)
           and not stub.control(v, 'confirm-project-archive:' + project)
           and [link['thread'] for link in drawer.waiting_links(v)] == [thread])
    session.check('Cancel holds neither wait', held(waits(), None))
    capture('06-cancel')
    review(project)
    confirm()
    expect('archive stops the work and withdraws the request', lambda v:
           saved(v['state']['threads'], project, thread, True) and not drawer.waiting_links(v))
    session.check('archive puts both waits on hold', held(waits(), 'stop'))
    starts = project_timing.harness_starts(stub)
    calls = stub.stub_requests()
    capture('07-archived')
    session.key('ctrl', 'p')
    control('archived')
    session.key('up')
    session.key('ret')
    click('archived-project:' + project)
    control('archived-thread:' + WATCH)
    capture('08-records')
    click('archived-thread:' + WATCH)
    control('restore-project:' + project)
    control('archived-transcript')
    session.check('the original answer is readable', 'The route is ready.' in stub.lever_surface(
        {'op': 'transcript', 'thread': WATCH}).get('markdown', ''))
    capture('09-transcript')
    session.key('esc')
    control('archived-thread:' + WATCH)
    session.key('ret')
    expect('restore brings back both records without resuming', lambda v:
           stub.control(v, 'project-heading:' + project) and saved(v['state']['threads'], project, thread, False))
    expect('the drawer keeps the held reminder note', lambda v: held(drawer_waits(v), 'stop'))
    drafts.listing(stub, project, [draft['id']])
    session.check('no answer, command or automatic restart',
                  held(waits(), 'stop') and stub.stub_requests() == calls and not any(r.get('tool_output') for r in calls)
                  and project_timing.harness_starts(stub) == starts)
    session.check('restoring the project keeps its file and original draft',
                  session.run('cat ' + folder + '/chapter.txt').strip() == 'Chapter one'
                  and drafts.row(drafts.archive(session), NOTE)['id'] == draft['id'])
    capture('10-restored')
