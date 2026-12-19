from desktop_session import AGENT_SUMMON
from scenarios import drafts, drawer, project_timing
from scenarios.agent_threads import StubModelSession


def visible(view, prefix):
    return [c['id'][len(prefix):] for c in sorted(view['controls'], key=lambda c: c['y'])
            if c['id'].startswith(prefix)]


def listing(view, projects, threads, *, focused=False, more=False):
    return (view['state']['list_view'] and visible(view, 'project-heading:') == projects
            and visible(view, 'thread:') == threads
            and bool(StubModelSession.control(view, 'all-projects')) == focused
            and visible(view, 'show-more:') == (projects[:1] if more else []))


def saved(record, project, other, selected, focus):
    history = record['history']
    place = history['list']
    return (record['listed'] and not record['active'] and history['focused'] == project
            and history['manual'] == [other, project] and history['selected'] == {'Thread': selected}
            and project in place['expanded'] and place['pages'].get(project) == 1
            and place['focus'] == 'thread:' + focus and not place['filter'])


def run(session):
    with StubModelSession(session, tmp=project_timing.ROOT, seed_clipboard=False) as stub:
        stub.write_opencode_cfg(include_spare=False)
        _, threads = project_timing.seed(stub, 'small', False)
        session.key(*AGENT_SUMMON)
        view = session.wait('the drawer has both projects and the completed threads',
                            lambda: (v := session.agent_view()) and v['drawer_up'] and v['state']['connected']
                            and v['state']['threads'] == threads and len(v.get('projects', [])) == 2 and v)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (s := session.agent_view()['state'])
                     and s['models_chosen'] and [m['id'] for m in s['models']] == ['stub/stub-1'])
        exercise(stub, *view['projects'], threads)


def exercise(stub, first, second, threads):
    session = stub.session
    project, other = first['id'], second['id']
    ids = [t['thread'] for t in threads if t['project'] == project]
    session.check('ten saved threads and the default folder icon', len(ids) == 10
                  and all(p.get('icon', 'folder') == 'folder' and not p.get('pinned') for p in (first, second)))

    def expect(name, check):
        return session.wait(name, lambda: (v := session.agent_view()) and v['drawer_up'] and v['state']['connected']
                            and check(v) and v)

    def click(control):
        stub.click_control(control, click=session.click)

    def choose(item):
        click('project-options:' + project)
        click('thread-menu:' + item)

    def edited(view, pinned):
        return any(p['id'] == project and p['name'] == second['name'] and p['primary'] == first['primary']
                   and p.get('icon') == 'pencil' and bool(p.get('pinned')) == pinned for p in view['projects'])

    def scoped(view):
        return listing(view, [project], ids, focused=True)

    def reading(thread):
        return expect('the intended thread opens with its saved answer', lambda v: not v['state']['list_view']
                      and v['state']['thread'] == thread and v['state']['turns']
                      and v['state']['turns'][0]['answer'] == 'The route is ready.' and stub.control(v, 'send'))

    session.key('ctrl', 'n')
    drafts.composer(session, '')
    starts = project_timing.harness_starts(stub)
    calls = stub.stub_requests()
    session.key('ctrl', 'l')
    expect('the project headings start folded', lambda v: listing(v, [project, other], []))
    session.key('f2')
    expect('F2 edits the selected heading', lambda v: stub.control(v, 'project-rename'))
    session.type(second['name'])
    session.capture('organize-01-rename')
    session.key('ret')
    expect('equal names still identify two folders', lambda v: len(v['projects']) == 2
           and all(p['name'] == second['name'] for p in v['projects']) and not stub.control(v, 'project-rename'))
    session.key('shift', 'f10')
    expect('the keyboard returns to the heading and opens its menu', lambda v: stub.control(v, 'thread-menu:project-icon'))
    session.capture('organize-02-menu')
    click('thread-menu:project-icon')
    expect('both the folder and pencil are available', lambda v: stub.control(v, 'thread-menu:folder')
           and stub.control(v, 'thread-menu:pencil'))
    session.capture('organize-03-icons')
    click('thread-menu:pencil')
    expect('the icon changes without changing folders', lambda v: edited(v, False))
    choose('move-project-down')
    expect('manual order puts the first project second', lambda v: listing(v, [other, project], []))
    session.capture('organize-04-manual')
    choose('pin-project')
    expect('pinned projects come first', lambda v: edited(v, True) and listing(v, [project, other], []))
    session.key('ctrl', 'l')
    session.key('shift', 'f10')
    expect('the menu offers focus', lambda v: stub.control(v, 'thread-menu:focus-project'))
    session.key('ret')
    expect('focus shows the five most recent threads', lambda v: listing(v, [project], ids[:5], focused=True, more=True))
    session.capture('organize-05-focused')
    click('filter')
    session.type('001')
    matches = [t['thread'] for t in threads if t['project'] == project and '001' in t['title']]
    expect('the filter reaches older work only in this project',
           lambda v: listing(v, [project], matches, focused=True))
    session.capture('organize-06-filtered')
    session.key('ctrl', 'a')
    session.key('backspace')
    expect('clearing the filter restores paging', lambda v: listing(v, [project], ids[:5], focused=True, more=True))
    click('show-more:' + project)
    expect('Show more reveals each of the ten threads once', scoped)
    session.capture('organize-07-older')
    session.check('organization, search and paging start no harness or Model request',
                  project_timing.harness_starts(stub) == starts and stub.stub_requests() == calls)
    session.key('ret')
    reading(ids[5])
    session.key('ctrl', 'l')
    expect('the expanded list returns', scoped)
    session.key('end')
    session.key('up')
    session.wait('manual order, selection and keyboard focus are saved separately',
                 lambda: saved(drafts.archive(session), project, other, ids[5], ids[-1]))
    drafts.restart_shell(session)
    expect('the focused project, name, icon, pin and older rows survive restart',
           lambda v: edited(v, True) and scoped(v))
    session.capture('organize-08-restored')
    session.key('ret')
    reading(ids[-1])
    session.key('ctrl', 'shift', 'n')
    drafts.composer(session, '', first['primary'])
    session.key('ctrl', 'l')
    expect('the focused heading is available', scoped)
    click('all-projects')
    expect('one click returns to all projects', lambda v: listing(v, [project, other], ids))
    choose('pin-project')
    expect('unpin restores manual order', lambda v: edited(v, False) and listing(v, [other, project], ids))
    choose('recent-use')
    expect('recent use puts the visited project first', lambda v: listing(v, [project, other], ids))
    session.capture('organize-09-recent')
    session.key('ctrl', 'l')
    session.key('ctrl', 'shift', 'n')
    drafts.composer(session, '', first['primary'])
    session.key('ctrl', 'n')
    drafts.composer(session, '')
    session.key('ctrl', 'l')
    expect('the expanded project stays in place', lambda v: listing(v, [project, other], ids))
    choose('focus-project')
    expect('the pointer can focus the same project', scoped)
    session.key('ctrl', 'n')
    drafts.composer(session, '', first['primary'])
    session.type('Keep writing')
    drafts.composer(session, 'Keep writing', first['primary'])
    draft = drafts.on_disk(session, 'Keep writing')
    session.check('the scoped draft carries the right icon and project and sends nothing',
                  draft['project']['id'] == project and draft['project']['icon'] == 'pencil'
                  and stub.stub_requests() == calls)
    session.capture('organize-10-draft')
    visit_request(stub, first, second, draft)


def visit_request(stub, first, second, draft):
    session = stub.session
    sent = stub.lever_surface({'op': 'send', 'cwd': second['primary'], 'project': second['id'],
                               'text': 'project-request elsewhere', 'model': 'stub/stub-1', 'mode': 'ask-first'})
    session.check('the other project starts a scripted request', sent.get('reply') == 'sent')
    thread = sent['thread']
    session.wait('the request leaves the focused draft in place', lambda: (v := session.agent_view())
                 and v['draft'] == draft['text'] and v['state'].get('cwd') == first['primary']
                 and [link['thread'] for link in drawer.waiting_links(v)] == [thread], timeout=45)
    session.key('ctrl', 'shift', 'l')
    session.wait('the other project opens at the exact request with a way back',
                 lambda: (v := session.agent_view()) and v['state']['thread'] == thread
                 and stub.control(v, 'request-back') and (request := stub.waiting_request(v))
                 and request['detail'] == 'echo PROJECT_REQUEST_OK')
    session.capture('organize-11-request')
    session.key('alt', 'left')
    drafts.composer(session, draft['text'], first['primary'])
    session.type(' here')
    text = draft['text'] + ' here'
    drafts.composer(session, text, first['primary'])
    session.check('Back returns the keyboard to the same saved draft', drafts.on_disk(session, text)['id'] == draft['id'])
    session.key('ctrl', 'l')
    session.wait('only the focused project is listed with the waiting count and Stop still in reach',
                 lambda: (v := session.agent_view()) and visible(v, 'project-heading:') == [first['id']]
                 and stub.control(v, 'all-projects') and stub.control(v, draft['id'])
                 and stub.control(v, 'waiting') and stub.control(v, 'stop-all'))
    session.capture('organize-12-return')
    stub.click_control('stop-all', click=session.click)
    session.wait('Stop clears the request without approving it', lambda: (v := session.agent_view())
                 and not drawer.waiting_links(v)
                 and any(t['thread'] == thread and not t.get('working') for t in v['state']['threads']))
    session.check('the command never ran', not any(r.get('tool_output') for r in stub.stub_requests()))
