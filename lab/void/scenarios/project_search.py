from desktop_session import AGENT_SUMMON
from scenarios import drafts, project_timing
from scenarios.agent_threads import StubModelSession


HISTORY_TURNS = 16
PASSAGE = 'The blue heron rests by the water.'
MATCH = 'search-message:timing-0000:turn-2-reply'
OTHER = 'search-message:timing-0001:turn-1-reply'


def seed_script(database, folders, rows, *, history=False):
    base = project_timing.seed_script(database, folders, rows, answers={'timing-0001': 'Another blue heron.'})
    return base + f"""
with closing(sqlite3.connect({('file:' + database + '?mode=rw')!r}, uri=True)) as db, db:
    passage = {PASSAGE!r}
    if {history!r}:
        passage = 'Take the path around the lake, past the old wooden footbridge. ' * 2000 + passage + ' Walk on.' * 200
        for thread, stamp in db.execute("SELECT id, created_at FROM threads WHERE id != 'timing-0000'"):
            for number in range(2, {HISTORY_TURNS + 1}):
                answer = ''.join({project_timing.LONG_ANSWER!r}.format(number=i) for i in range(number,number + 6))
                db.execute('''INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
                              VALUES (?,?,?,?,'done',?,?)''',
                           (thread,number,f'Compare the next six routes starting at {{number}}.',answer,stamp,stamp+1))
    for number in range(2, {project_timing.LONG_TURNS + 1}):
        answer = passage if number == 2 else f'Page {{number}}'
        db.execute('''INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
                      VALUES ('timing-0000',?,?,?,'done',?,?)''',
                   (number, f'Read page {{number}}', answer, {rows[0][3]}, {rows[0][3] + 1}))
"""


def verify(threads, rows, projects, *, history=False):
    project_timing.verify_threads(threads[:1], rows[:1], projects, project_timing.LONG_TURNS)
    project_timing.verify_threads(threads[1:], rows[1:], projects, HISTORY_TURNS if history else 1)


def run(session):
    folders, rows = project_timing.fixture('small')
    with StubModelSession(session, tmp=project_timing.ROOT, seed_clipboard=False) as stub:
        stub.write_opencode_cfg(include_spare=False)
        projects, threads = project_timing.seed_store(stub, folders, lambda db: seed_script(db, folders, rows))
        verify(threads, rows, projects)
        session.key(*AGENT_SUMMON)
        session.wait('the drawer has both projects and the completed threads',
                     lambda: (v := session.agent_view()) and v['drawer_up'] and v['state']['connected']
                     and v['state']['threads'] == threads and len(v.get('projects', [])) == 2)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (s := session.agent_view()['state'])
                     and s['models_chosen'] and [m['id'] for m in s['models']] == ['stub/stub-1'])
        exercise(stub, folders[0], projects[folders[0]])


def offline_change(database, remove):
    return f"""
from contextlib import closing
import sqlite3

with closing(sqlite3.connect({('file:' + database + '?mode=rw')!r}, uri=True)) as db, db:
    db.execute('PRAGMA foreign_keys=ON')
    if {remove!r}:
        change = db.execute("DELETE FROM threads WHERE id='timing-0000' AND harness_session_id='ses_search_fixture'")
    else:
        change = db.execute('''UPDATE threads SET needs_history=1, harness_session_id='ses_search_fixture',
                               session_instance='opencode' WHERE id='timing-0000' AND title='Route notes 0000'
                               AND harness_session_id IS NULL''')
    if change.rowcount != 1:
        raise AssertionError('expected the long search fixture')
"""


def restart_with_change(stub, *, remove):
    session = stub.session
    database = stub.home + '/.local/state/crowbaros/lever/lever.sqlite'
    session.run('sv stop /var/service/crowbar-lever')
    try:
        session.wait('the drawer sees the disconnection',
                     lambda: (v := session.agent_view()) and not v['state']['connected'])
        session.python(offline_change(database, remove), stub.person)
    finally:
        session.run('sv start /var/service/crowbar-lever')


def exercise(stub, folder, project):
    session = stub.session
    note = 'Keep the last paragraph'

    def expect(name, check):
        return session.wait(name, lambda: (v := session.agent_view()) and v['drawer_up'] and v['state']['connected']
                            and check(v) and v)

    def results(view, other):
        return stub.control(view, MATCH) and bool(stub.control(view, OTHER)) == other and view['draft'] == note

    def reading(view):
        state = view['state']
        return (stub.control(view, 'search-back') and state['thread'] == 'timing-0000'
                and any(t['turn'] == 2 and t.get('answer') == PASSAGE for t in state['turns']))

    session.key('ctrl', 'n')
    drafts.composer(session, '')
    session.key('ctrl', 'l')
    expect('the thread list is open', lambda v: v['state']['list_view'])
    stub.click_control('new-thread-in:' + project, click=session.click)
    drafts.composer(session, '', folder)
    session.type(note)
    drafts.composer(session, note, folder)
    starts = project_timing.harness_starts(stub)
    session.check('Lever recorded the setup probe', starts > 0)
    calls = stub.stub_requests()
    session.key('ctrl', 'k')
    session.type('heron')
    expect('each project has a matching message', lambda v: results(v, True))
    session.capture('search-01-global')
    session.key('tab')
    expect('only the older passage in this project remains', lambda v: results(v, False))
    session.capture('search-02-project')
    session.key('ret')
    expect('the drawer reads back to the second reply', reading)
    session.capture('search-03-passage')
    restart_with_change(stub, remove=False)
    expect('reconnecting opens the saved passage without loading the imported session', reading)
    session.capture('search-04-reconnected')
    session.key('alt', 'left')
    expect('Back restores the project result', lambda v: results(v, False))
    session.capture('search-05-return')
    session.key('tab')
    expect('the keyboard can still widen the search', lambda v: results(v, True))
    session.key('ret')
    expect('Enter reopens the first result', reading)
    restart_with_change(stub, remove=True)
    expect('Back stays available after removal', lambda v: v['state']['list_view'] and stub.control(v, 'search-back'))
    session.capture('search-06-removed')
    session.key('alt', 'left')
    expect('the other result remains', lambda v: stub.control(v, OTHER) and not stub.control(v, MATCH)
           and v['draft'] == note)
    session.capture('search-07-remaining')
    session.key('esc')
    session.type(' here')
    drafts.composer(session, note + ' here', folder)
    session.capture('search-08-draft')
    session.check('Search, opening an older message and returning start no harness or Model request',
                  project_timing.harness_starts(stub) == starts and stub.stub_requests() == calls)
