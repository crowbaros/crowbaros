import json

from desktop_session import AGENT_SUMMON, AGENT_TERMINAL_SETUP
from scenarios import drawer, project_timing
from scenarios.agent_threads import StubModelSession


ROUTE = 't-000000000001'
BOOK = 't-000000000002'
OTHER = 't-000000000003'
LINE = 'A blue heron'
BEFORE = 'Before the selected line'
AFTER = 'After the selected line'
SOURCE = f'{BEFORE}.\n\n```text\n{LINE}\n```\n\n{AFTER}.'
TITLES = {BOOK: 'Chapter notes', OTHER: 'Unrelated question', ROUTE: 'Route through the drawer'}
PRIVATE = (BEFORE, AFTER, TITLES[BOOK])
LINK = f'[Manuscript](crowbar-thread://{BOOK})'
DENIED = 'This thread is unavailable.'


def rules():
    def read(prompt, thread):
        return {'match': prompt, 'tool_call': {'name': 'crowbar_read_thread',
                                                'arguments': {'thread_id': thread, 'turn': 1, 'view': 'activity'}},
                'after_tool': 'I checked the reference. {tool_output}' if thread == BOOK else 'I checked the reference.'}

    return [read(LINE, BOOK), read('Check the route', ROUTE), read('Check the other question', OTHER),
            {'match': 'List my work', 'tool_call': {'name': 'crowbar_list_threads', 'arguments': {}},
             'after_tool': 'I checked the available threads.'},
            {'match': 'Suggest a reference', 'reply': f'Try {LINK}.'}]


def seed(stub):
    session = stub.session
    root = stub.tmp + '/Folders'
    drawer.project_fixture(stub, root)
    repo = root + '/CrowbarOS'
    book = root + '/Manuscript'
    rows = [(ROUTE, TITLES[ROUTE], repo + '/src/ui', 1700000003),
            (BOOK, TITLES[BOOK], root + '/Alias/Chapters', 1700000002),
            (OTHER, TITLES[OTHER], stub.home, 1700000001)]
    database = stub.home + '/.local/state/crowbaros/lever/lever.sqlite'
    request = stub.lever_surface

    def ready():
        return request({'op': 'status'}).get('reply') == 'status'

    session.wait('Lever is ready', ready)
    session.run('sv stop /var/service/crowbar-lever')
    try:
        session.python(project_timing.seed_script(database, [], rows, answers={BOOK: SOURCE}), stub.person)
    finally:
        session.run('sv start /var/service/crowbar-lever')
    session.wait('Lever reopened the saved questions', ready)
    ids = project_timing.register_projects(request, [repo, book])
    return repo, ids[repo], ids[book]


def tool_reply(requests, prompt):
    calls = [r for r in requests if r['has_tools'] and prompt in r['prompt']]
    if len(calls) != 2 or [r['decision'] for r in calls] != ['tool_call', 'text'] or not calls[-1]['tool_output']:
        raise AssertionError('expected a tool call and its result on the new turn')
    return calls[-1]['tool_output']


def listed(output, expected):
    start = output.find('{')
    if start < 0:
        return False
    payload, _ = json.JSONDecoder().raw_decode(output[start:])
    rows = payload.get('threads', [])
    return (payload.get('total') == len(rows) == len(expected) and payload.get('has_more') is False
            and not payload.get('next_cursor') and {r['thread_id'] for r in rows} == expected
            and all(r.get('title') == TITLES[r['thread_id']] and r.get('turns') == 1
                    for r in rows if r['thread_id'] in TITLES)
            and all(tid not in output and title not in output for tid, title in TITLES.items() if tid not in expected))


def selected_only(calls):
    result = tool_reply(calls, LINE)
    return (DENIED in result and all(r['forbidden_found'] is False for r in calls)
            and all(BOOK not in r['prompt'] for r in calls if r['has_tools'])
            and all(text not in json.dumps(calls) for text in PRIVATE))


def person_sees(view, everyone):
    state = view['state']
    return (state['list_view'] and {t['thread'] for t in state['threads']} == everyone
            and sorted(c['id'] for c in view['controls'] if c['id'].startswith('thread:'))
            == sorted('thread:' + tid for tid in everyone))


def run(session):
    with StubModelSession(session, seed_clipboard=False, rules=rules(), forbidden=PRIVATE) as stub:
        stub.write_opencode_cfg(include_spare=False)
        repo, project, manuscript = seed(stub)
        session.key('meta_l', 'ret')
        session.wait('the terminal has focus', lambda: session.snapshot()['active']['class'] == 'foot')
        session.type(AGENT_TERMINAL_SETUP)
        session.key('ret')
        session.key(*AGENT_SUMMON)
        session.wait('the drawer is connected', lambda: (v := session.agent_view()) and v['drawer_up']
                     and v['state']['connected'])
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (v := session.agent_view())
                     and v['state']['models_chosen'] and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        exercise(stub, repo, project, manuscript)


def exercise(stub, repo, project, manuscript):
    session = stub.session
    request = stub.lever_surface

    def rows():
        return {t['thread']: t for t in request({'op': 'list'})['threads']}

    def send(prompt, **destination):
        before = len(stub.stub_requests())
        sent = request({'op': 'send', 'text': prompt, **destination})
        session.check('Lever accepted the message in its destination', sent['reply'] == 'sent')
        thread = sent['thread']
        session.wait(f'OpenCode finishes “{prompt}”', lambda: (row := rows().get(thread))
                     and row['turns'] == sent['turn'] and row['state'] == 'done', timeout=60)
        calls = stub.stub_requests()[before:]
        return thread, calls

    def open_thread(thread):
        if not session.agent_view()['state']['list_view']:
            session.key('ctrl', 'l')
        stub.click_control('thread:' + thread, click=session.click)
        return session.wait('the selected thread opens', lambda: (v := session.agent_view())
                            and v['state']['thread'] == thread and not v['state']['list_view']
                            and v['state']['turns'] and stub.control(v, 'send') and v)

    session.wait('Lever recognizes the alias and repository subfolder',
                 lambda: (r := rows()) and r[BOOK].get('project') == manuscript and r[ROUTE].get('project') == project)
    home, calls = send('List my work', cwd=stub.home)
    session.check('a question at home can list only itself', listed(tool_reply(calls, 'List my work'), {home}))
    _, calls = send('Check the other question', thread=home)
    session.check('two questions at home share no history', DENIED in tool_reply(calls, 'Check the other question'))
    caller, _ = send('Suggest a reference', cwd=repo)
    session.wait('the new thread belongs to CrowbarOS', lambda: rows()[caller].get('project') == project)
    _, calls = send('List my work', thread=caller)
    session.check('the project list counts only this thread and its sibling',
                  listed(tool_reply(calls, 'List my work'), {caller, ROUTE}))
    _, calls = send('Check the route', thread=caller)
    session.check('the Agent reads the saved answer in its project',
                  'The route is ready.' in tool_reply(calls, 'Check the route'))

    if not session.agent_view()['state']['list_view']:
        session.key('ctrl', 'l')
    drawer.expand_project(stub, project)
    drawer.expand_project(stub, manuscript)
    everyone = {caller, home, BOOK, ROUTE, OTHER}
    view = session.wait('the person sees work from both projects and both questions at home',
                        lambda: (v := session.agent_view()) and person_sees(v, everyone) and v)
    session.check('the person sees five threads, including all three saved titles',
                  len(view['state']['threads']) == 5 and all(t.get('title') == TITLES[t['thread']]
                                                           for t in view['state']['threads'] if t['thread'] in TITLES))
    session.check('the two home questions have no project',
                  all(not t.get('project') for t in view['state']['threads'] if t['thread'] in (home, OTHER)))
    listing = drawer.frame(session, '01-person', min_canvas=0.25)
    opened = open_thread(BOOK)
    session.check('the person can read the complete source', opened['state']['turns'][0]['answer'] == SOURCE)
    source = drawer.frame(session, '02-source', previous=listing)
    copy = session.wait('the selected line has a Copy control', lambda:
                        next((c['id'] for c in session.agent_view()['controls'] if c['id'].startswith('copy:md-')), None))
    stub.click_control(copy, click=session.click)
    opened = open_thread(caller)
    session.check('the Model supplied a link to the other project', LINK in opened['state']['turns'][0]['answer'])
    before = len(stub.stub_requests())
    session.key('ctrl', 'v')
    session.wait('only the selected line is staged', lambda: session.agent_view()['draft'] == LINE)
    staged = drawer.frame(session, '03-selected', previous=source, min_canvas=0.25)
    session.key('ret')
    session.wait('the drawer shows a refusal for the linked thread', lambda: (v := session.agent_view())
                 and (turn := v['state']['turns'][-1]) and turn['message'] == LINE
                 and turn['state']['kind'] == 'done' and DENIED in turn.get('answer', ''), timeout=60)
    calls = stub.stub_requests()[before:]
    session.check('the selected line reached OpenCode without either adjacent sentence or a broader grant',
                  selected_only(calls))
    drawer.frame(session, '04-refused', previous=staged, min_canvas=0.25)

    nested = request({'op': 'open-project', 'path': repo + '/src'})['project']
    session.wait('the saved route has two possible projects',
                 lambda: set(rows()[ROUTE].get('project_choices', [])) == {project, nested})
    _, calls = send('Check the route', thread=caller)
    session.check('an old reference stops working when ownership becomes ambiguous',
                  DENIED in tool_reply(calls, 'Check the route'))
    request({'op': 'choose-project', 'thread': ROUTE, 'project': project})
    _, calls = send('Check the route', thread=caller)
    session.check('choosing the same project restores access',
                  'The route is ready.' in tool_reply(calls, 'Check the route'))
    request({'op': 'archive', 'thread': ROUTE})
    _, calls = send('Check the route', thread=caller)
    session.check('the old reference cannot open an archived thread', DENIED in tool_reply(calls, 'Check the route'))
    deleted = request({'op': 'delete', 'thread': ROUTE})
    everything = request({'op': 'list', 'archived': True})['threads']
    _, calls = send('List my work', thread=caller)
    session.check('the deleted thread contributes no title or count',
                  deleted['reply'] == 'deleted' and all(t['thread'] != ROUTE for t in everything)
                  and listed(tool_reply(calls, 'List my work'), {caller}))
    _, calls = send('Check the route', thread=caller)
    session.check('the old reference cannot open a deleted thread', DENIED in tool_reply(calls, 'Check the route'))
