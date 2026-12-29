import json
import shlex
import time

import guest
from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle, frames_differ
from scenarios import apps, documents, drawer
from scenarios.agent_threads import StubModelSession

ROOT = '/tmp/crowbar-project-desktop'
ATLAS = ROOT + '/Atlas'
FILES = (ATLAS + '/A  B.txt', ATLAS + '/chapter.txt')
MAPS = ROOT + '/Field Maps'
BEACON = ROOT + '/Beacon'
NOTES = BEACON + '/field  notes.txt'
HELD = 'Private planning for the lighthouse'
PASSAGE = 'The river flows north'
REVISION = 'A ferry crosses here'
TITLE = 'River crossing review'
OPEN = 'Open Atlas in Files on your workspace'
MOVE = 'Move the notes editor to workspace 2'
READ = 'Read the map terminal'
LABELS = 'Check the labels on the north map'
DROPPED = 'Check the labels on the west map'
KEY = 'Prepare the south map key'
EAST_KEY = 'Describe the east map key'
WAIT_FOR_PROOF = 'Check the east key when proof.txt changes'
PROOF_NOTE = 'Read the proof and stop for review.'
PROOF_ANSWER = 'The key needs review before printing.'
RELEASE = ROOT + '/goal-release'
MAP_DRAFT = 'Keep this map draft'


def script():
    return [
        {'match': '[A wait you set came: proof.txt', 'reply': PROOF_ANSWER},
        {'match': WAIT_FOR_PROOF, 'tool_call': {'name': 'crowbar_set_wait',
            'arguments': {'on': 'file_changed', 'path': 'proof.txt', 'note': PROOF_NOTE}},
         'after_tool': 'Waiting for the map proof.'},
        {'match': EAST_KEY, 'reply': 'East map key ready'},
        {'match': KEY, 'reply': 'South map key ready'},
        {'match': LABELS, 'hold_until': RELEASE,
         'tool_call': {'name': 'crowbar_set_wait', 'arguments': {'on': 'notification_arrived', 'repeat': True}},
         'after_tool': 'Unexpected late wait {tool_output}'},
        {'match': READ, 'tool_call': {'name': 'crowbar_read_terminal', 'arguments_file': ROOT + '/read.json'},
         'after_tool': 'Read result {tool_output}'},
        {'match': MOVE, 'tool_call': {'name': 'crowbar_windows_move', 'arguments_file': ROOT + '/move.json'},
         'after_tool': 'Move result {tool_output}'},
        {'match': OPEN, 'tool_call': {'name': 'crowbar_apps_open_folder', 'arguments': {'path': ATLAS, 'app': 'files'}},
         'after_tool': 'Open result {tool_output}'},
    ]


def fixture(stub):
    session = stub.session
    session.python(f"""
from pathlib import Path
for directory in ({ATLAS!r}, {MAPS!r}, {BEACON!r}):
    Path(directory).mkdir()
for path in {FILES!r}:
    Path(path).write_text({stub.clipboard_secret!r})
Path({NOTES!r}).write_text({PASSAGE!r} + '\\n' + {REVISION!r} + '\\n' + {stub.clipboard_secret!r})
""", stub.person)
    apps.write_viewer_fixtures(session, MAPS)
    projects = {}
    for path in [ATLAS, BEACON]:
        saved = stub.lever_surface({'op': 'open-project', 'path': path})
        session.check('Lever saved the project in ' + path, saved['reply'] == 'project-saved')
        projects[path] = saved['project']
    added = stub.lever_surface({'op': 'add-project-folder', 'project': projects[ATLAS], 'path': MAPS})
    session.check('Only Atlas includes the maps folder',
                  added['reply'] == 'project-saved' and added['project'] == projects[ATLAS]
                  and projects[ATLAS] != projects[BEACON])
    expected = {ATLAS: (projects[ATLAS], [MAPS]), BEACON: (projects[BEACON], [])}
    session.wait('the shell knows both saved projects and their folders',
                 lambda: {p['primary']: (p['id'], p.get('folders', []))
                          for p in session.agent_view().get('projects', [])} == expected)
    return projects


def capture(session, name):
    previous = None

    def painted():
        nonlocal previous
        session.capture('projects-' + name)
        width, height, rows = guest.png_pixels(session.work / f'projects-{name}.png')
        if (width, height) != (1280, 960):
            raise AssertionError(f'Expected 1280 × 960, received {width} × {height}')
        body = rows[30:]
        settled = previous and not frames_differ(previous, body)
        previous = body
        return settled

    session.wait(name + ' settles', painted, timeout=15)


def click(stub, control):
    stub.click_control(control, click=stub.session.click)


def close_drawer(stub):
    session = stub.session
    if session.agent_view()['drawer_up']:
        click(stub, 'close')
        session.wait('the drawer closes', lambda: not session.agent_view()['drawer_up'])


def search_launcher(session, query):
    opens = session.shell_log().count('SHELL launcher open=true')
    session.key('meta_l')
    session.wait('Super opens the launcher', lambda: session.shell_log().count('SHELL launcher open=true') > opens)
    session.type(query)


def launcher(stub, query, project, *, stage=None):
    session = stub.session
    shown = 'agent surface shown output=Virtual-1'
    before = session.count(shown)
    search_launcher(session, query)
    if stage:
        capture(session, stage)
    session.key('tab')
    session.type('details')
    session.key('ret')
    return session.wait('the launcher opens the saved project ' + query,
                        lambda: session.count(shown) > before and not session.snapshot()['active']['address']
                        and (v := session.agent_view()) and v['drawer_up'] and v.get('inspected_project') == project
                        and stub.control(v, f'project-files:{project}:0') and v)


def open_folder(stub, project, index, app, path, *, keyboard=False):
    session = stub.session
    before = {window['address'] for window in session.snapshot()['clients']}
    target = f'project-{app}:{project}:{index}'
    if keyboard:
        controls = sorted(session.agent_view()['controls'], key=lambda c: c['y'])
        rows = [c['id'] for c in controls if c['id'].startswith(
            ('project-source:', 'project-new-thread:', 'open-lever-settings', 'project-files:',
             'project-terminal:', 'recover-folder:'))]
        for _ in range(rows.index(target)):
            session.key('down')
        session.key('ret')
    else:
        click(stub, target)
    expected = 'foot' if app == 'terminal' else 'com.crowbaros.Files'

    def started():
        return next((c for c in session.snapshot()['clients']
                     if c['class'] == expected and c['address'] not in before and not c.get('thread')
                     and (app == 'terminal' or c['title'] == 'Files — ' + path)), None)

    window = session.wait(f'{app} opens the chosen folder for the person', started)
    session.wait('the completed launch clears the project menu',
                 lambda: not session.agent_view().get('inspected_project'))
    session.wait('the new window has the keyboard', lambda: session.snapshot()['active']['address'] == window['address'])
    close_drawer(stub)
    session.wait('the keyboard stays in the new window', lambda: session.snapshot()['active']['address'] == window['address'])
    if app == 'terminal':
        result = f'{ROOT}/pwd-{index}'
        session.type('pwd > ' + result)
        session.key('ret')
        actual = session.wait('the terminal writes its working directory',
                              lambda: session.guest.ssh('cat ' + result, check=False).stdout.strip())
        session.check('the terminal runs in ' + path, actual == path, actual)
    return window['address']


def in_review(view, folder, project, thread):
    state = view['state']
    controls = [c['id'] for c in view['controls']]
    return (view['drawer_up'] and not state['list_view'] and not state['loading'] and not state['sending']
            and state.get('cwd') == folder and state['thread'] == thread and not view['draft']
            and any(p['id'] == project and p['primary'] == folder for p in view.get('projects', []))
            and ('project:' + project if thread else 'draft-destination') in controls
            and sum(c.startswith('staged-quote:') for c in controls) == 1 and 'send' in controls)


def completed(view, tid, number):
    state = view['state']
    return (state['thread'] == tid and len(state['turns']) == number
            and state['turns'][-1]['state']['kind'] == 'done' and not state['sending']
            and not any(c['id'] == 'stop' for c in view['controls']))


def at_destination(view, folder, project):
    state = view['state']
    return (state.get('cwd') == folder and any(t['thread'] == state['thread']
            and t.get('cwd') == folder and t.get('project') == project for t in state['threads']))


def turns(stub):
    return [r for r in stub.stub_requests() if r['has_tools']]


def quoted_only(message, excerpt):
    return [line for line in message.splitlines() if line.startswith('>')] == ['> ' + line for line in excerpt.splitlines()]


def quote(stub, projects, folder, source, app, excerpt, stage, *, thread=None, pointer=False, conversation=False):
    session = stub.session
    before = len(turns(stub))
    session.check('Ask Agent starts in ' + app, session.snapshot()['active']['address'] == source)
    session.key('ctrl', 'shift', 'a')
    session.wait('the quote window takes the keyboard', lambda: not session.snapshot()['active']['address'])
    session.key('ctrl', 'p')
    name = folder.rsplit('/', 1)[1]
    session.type('project conversation in ' + name if conversation else TITLE if thread else 'new thread in ' + name)
    session.key('ret')
    comment = 'Review the ' + app + ' reference'
    session.type(comment)
    capture(session, stage + 'a-destination')
    session.key('ctrl', 'ret')
    reviewed = session.wait('one quote is staged for the chosen destination',
                            lambda: (v := session.agent_view()) and in_review(v, folder, projects[folder], thread) and v)
    prior = len(reviewed['state']['turns'])
    session.check('review keeps the selected project and sends nothing',
                  before == len(turns(stub)) and (at_destination(reviewed, folder, projects[folder]) if thread else not prior))
    capture(session, stage + 'b-review')
    if app == 'Files':
        row = next(c['id'] for c in reviewed['controls'] if c['id'].startswith('staged-quote:'))
        click(stub, row)
        session.wait('the quote opens for review', lambda: not stub.control(session.agent_view(), row))
        capture(session, stage + 'c-paths')
        session.key('esc')
        session.wait('Escape keeps the quote staged', lambda: stub.control(session.agent_view(), row))
        session.check('inspecting selected paths sends nothing', before == len(turns(stub)))
    if pointer:
        click(stub, 'send')
    else:
        session.key('ret')
    sent = session.wait('the selected thread receives the quote and finishes',
                        lambda: (v := session.agent_view()) and (tid := v['state']['thread'])
                        and (not thread or thread == tid) and completed(v, tid, prior + 1)
                        and at_destination(v, folder, projects[folder]) and stub.control(v, 'quote-window') and v, timeout=60)
    message = sent['state']['turns'][-1]['message']
    requests = turns(stub)[before:]
    session.check('the selected thread received exactly the quoted material from ' + app,
                  len(requests) == 1 and f'app_id: com.crowbaros.{app}' in message
                  and f'window id: {source}' in message
                  and (app != 'Editor' or f'file: {NOTES}:' in message)
                  and quoted_only(message, excerpt) and message.partition('\n\n')[2] == comment
                  and message in requests[0]['prompt'] and not sent['state']['turns'][-1].get('shares'))
    return sent['state']['thread']


def return_to_source(stub, source, *, keyboard=False):
    session = stub.session
    if keyboard:
        session.key('ctrl', 'shift', 'j')
    else:
        click(stub, 'quote-window')
    session.wait('the drawer returns to the exact personal window',
                 lambda: not session.agent_view()['drawer_up'] and (snap := session.snapshot())
                 and not snap.get('visiting') and snap['active']['address'] == source)


def inspect_window(stub, tid, ask):
    session = stub.session
    click(stub, f"show-window:{ask['request']}")
    session.wait('Show window opens the requested terminal for the person',
                 lambda: not session.agent_view()['drawer_up'] and (snap := session.snapshot())
                 and not snap.get('visiting') and snap['active']['address'] == ask['target'])
    capture(session, '12a-window')
    session.key(*AGENT_SUMMON)
    view = session.wait('the drawer returns to the request',
                        lambda: (v := session.agent_view()) and v['drawer_up']
                        and stub.control(v, f"share-answer:{ask['request']}:no") and v)
    state = view['state']
    turn = state['turns'][-1]
    session.check('showing the window left the same request unanswered and shared nothing',
                  state['thread'] == tid and turn.get('share_requests') == [ask] and ask['state'] == 'waiting'
                  and not turn.get('shares') and not state.get('active_allowances') and not state.get('active_uses'))
    capture(session, '12b-returned')


def act(stub, tid, message, *, refuse=None):
    session = stub.session
    initial = session.agent_view()
    count = len(initial['state']['turns']) + 1
    session.check('the Agent acts in the chosen thread', initial['state']['thread'] == tid and not initial['draft'])
    session.type(message)
    session.wait('the composer holds the requested act', lambda: session.agent_view()['draft'] == message)
    if message == MOVE:
        time.sleep(5)
        click(stub, 'send')
    else:
        session.key('ret')
    answered = set()

    def finish():
        view = session.agent_view()
        state = view['state']
        if state['thread'] != tid or len(state['turns']) != count:
            return None
        last = state['turns'][-1]
        if last['state']['kind'] not in ('working', 'done'):
            raise AssertionError('The scripted desktop action did not finish.')
        for ask in last.get('requests', []):
            if ask['state'] == 'waiting' and ask['request'] not in answered:
                answered.add(ask['request'])
                click(stub, f"answer:{ask['request']}:once")
        for ask in last.get('share_requests', []):
            if ask['state'] == 'waiting' and ask['request'] not in answered:
                session.check('the share request targets the personal map terminal',
                              bool(refuse) and ask['kind'] == 'use_window' and ask.get('target') == refuse)
                answered.add(ask['request'])
                capture(session, '12-share')
                inspect_window(stub, tid, ask)
                click(stub, f"share-answer:{ask['request']}:no")
        return view if completed(view, tid, count) else None

    return session.wait('the Agent finishes ' + message, finish, timeout=60)


def refused(view, terminal, requests):
    state = view['state']
    turn = state['turns'][-1]
    shares = turn.get('share_requests', [])
    results = [r['tool_output'] for r in requests if r['has_tools'] and READ in r['prompt'] and r['tool_output']]
    return (len(shares) == 1 and shares[0]['state'] == 'answered' and shares[0].get('answer') == 'no'
            and shares[0]['kind'] == 'use_window' and shares[0].get('target') == terminal
            and not turn.get('shares') and not state.get('active_allowances') and not state.get('active_uses')
            and len(results) == 1 and 'chose not to share' in results[0]
            and all(not r['forbidden_found'] for r in requests)
            and all(HELD not in text and '<shared-terminal>' not in text
                    for r in requests for text in [r['prompt'], r['tool_output'] or '', *r['history_tool_outputs']]))


def visit_workspace(stub, tid):
    session = stub.session
    home = session.snapshot()['workspace']
    before = turns(stub)
    note = 'Keep the original path'

    def at_home():
        snap = session.snapshot()
        return snap and not snap.get('visiting') and snap['workspace'] == home

    session.type(note)
    session.wait('the note is an unsent draft', lambda: session.agent_view()['draft'] == note)
    click(stub, 'agent-workspace')
    session.wait('the thread opens its own Agent workspace', lambda: session.snapshot().get('visiting') == tid)
    capture(session, '14-agent-workspace')
    click(stub, 'agent-workspace')
    session.wait('the same control returns to the personal workspace', at_home)
    capture(session, '14a-personal')
    session.key('ctrl', 'shift', 'w')
    session.wait('the shortcut opens the same Agent workspace', lambda: session.snapshot().get('visiting') == tid)
    session.key('ctrl', 'shift', 'w')
    session.wait('the shortcut returns to the personal workspace', at_home)
    session.type(' here')
    view = session.wait('the keyboard still edits the same note',
                        lambda: (v := session.agent_view()) and v['draft'] == note + ' here' and v)
    session.check('the round trips kept the draft in the same thread without sending it',
                  view['drawer_up'] and view['state']['thread'] == tid and turns(stub) == before)
    capture(session, '14b-continued')
    session.key('ctrl', 'a')
    session.key('backspace')
    session.wait('the draft is empty', lambda: not session.agent_view()['draft'])
    click(stub, 'agent-workspace')
    session.wait('the next visit opens the same thread', lambda: session.snapshot().get('visiting') == tid)


def arrange(stub, tid, editor, terminal):
    session = stub.session
    for name, args in [('move', {'window': editor, 'workspace': 2}), ('read', {'id': terminal, 'scope': 'visible'})]:
        session.run(f"printf '%s' {shlex.quote(json.dumps(args))} > {ROOT}/{name}.json")
    act(stub, tid, OPEN)
    session.wait('Files opens in the chosen thread without taking the desktop',
                 lambda: (snap := session.snapshot()) and not snap.get('visiting')
                 and any(c['thread'] == tid and c['workspace']['id'] == 0
                         and c['class'] == 'com.crowbaros.Files' and c['title'] == 'Files — ' + ATLAS
                         for c in snap['clients']))
    act(stub, tid, MOVE)
    session.wait('the editor moves without switching the personal workspace',
                 lambda: (snap := session.snapshot()) and snap['workspace'] == 1
                 and any(c['address'] == editor and c['workspace']['id'] == 2 for c in snap['clients']))
    capture(session, '11-arranged')
    denied = act(stub, tid, READ, refuse=terminal)
    session.check('the Model saw a refusal and no unshared text, file contents or unpublished draft',
                  refused(denied, terminal, stub.stub_requests()))
    capture(session, '13-denied')
    visit_workspace(stub, tid)
    return_to_source(stub, editor)
    session.check('the drawer returns to the moved editor in workspace two', session.snapshot()['workspace'] == 2)
    capture(session, '15-returned')


def exercise(stub, projects):
    session = stub.session
    atlas, beacon = projects[ATLAS], projects[BEACON]
    session.key('ctrl', 'l')
    click(stub, 'new-thread-in:' + beacon)
    session.wait('a new Beacon draft opens', lambda: session.agent_view()['state'].get('cwd') == BEACON)
    session.type(HELD)
    session.wait('the draft is unpublished', lambda: session.agent_view()['draft'] == HELD)
    close_drawer(stub)
    opened = launcher(stub, 'atlas', atlas, stage='01-launcher')
    session.check('inspecting Atlas leaves the Beacon draft alone',
                  opened['state'].get('cwd') == BEACON and opened['draft'] == HELD and not turns(stub))
    capture(session, '02-project')
    files = open_folder(stub, atlas, 0, 'files', ATLAS, keyboard=True)
    session.key('home')
    session.key('shift', 'down')
    capture(session, '03-files')
    tid = quote(stub, projects, ATLAS, files, 'Files', '\n'.join(FILES), '04', pointer=True, conversation=True)
    reply = stub.lever_surface({'op': 'rename', 'thread': tid, 'title': TITLE})
    session.check('the Files thread has a distinct name', reply['reply'] == 'ok')
    session.wait('the drawer lists the named Files thread',
                 lambda: any(t['thread'] == tid and t['title'] == TITLE for t in session.agent_view()['state']['threads']))
    return_to_source(stub, files, keyboard=True)

    launcher(stub, 'field maps', atlas, stage='05-second-folder')
    open_folder(stub, atlas, 1, 'files', MAPS)
    capture(session, '06-maps')
    launcher(stub, 'atlas', atlas)
    open_folder(stub, atlas, 0, 'terminal', ATLAS)
    launcher(stub, 'atlas', atlas)
    terminal = open_folder(stub, atlas, 1, 'terminal', MAPS, keyboard=True)
    session.type(f'echo {stub.window_secret} ; touch {ROOT}/shown')
    session.key('ret')
    session.wait('the map terminal contains an unshared marker',
                 lambda: session.guest.ssh(f'test -f {ROOT}/shown', check=False).returncode == 0)
    capture(session, '07-terminal')

    viewer_log = ROOT + '/viewer.log'
    viewer = documents.open_document(session, 'Viewer', MAPS + '/sample.pdf', viewer_log)
    session.wait('the first page is displayed', lambda: 'VIEWER page=1' in session.run('cat ' + viewer_log))
    quote(stub, projects, ATLAS, viewer, 'Viewer', MAPS + '/sample.pdf', '08', thread=tid, conversation=True)
    return_to_source(stub, viewer)
    pdf_tid = quote(stub, projects, ATLAS, viewer, 'Viewer', MAPS + '/sample.pdf', '08d')
    session.check('the Viewer thread starts afresh and names page one',
                  pdf_tid != tid and 'page: 1' in session.agent_view()['state']['turns'][0]['message'])
    return_to_source(stub, viewer)

    editor = documents.open_document(session, 'Editor', NOTES, ROOT + '/editor.log')
    session.key('ctrl', 'home')
    session.key('shift', 'end')
    notes = quote(stub, projects, BEACON, editor, 'Editor', PASSAGE, '09', pointer=True, conversation=True)
    session.check('the Editor thread belongs to the second project', notes not in {tid, pdf_tid})
    return_to_source(stub, editor, keyboard=True)
    session.key('ctrl', 'home')
    session.key('down')
    session.key('home')
    session.key('shift', 'end')
    quote(stub, projects, ATLAS, editor, 'Editor', REVISION, '10', thread=tid)
    session.check('the Beacon selection reached only the chosen Atlas thread',
                  len(turns(stub)) == 5 and sum(REVISION in r['prompt'] for r in turns(stub)) == 1
                  and len(session.agent_view()['state']['threads']) == 3)
    arrange(stub, tid, editor, terminal)
    restore_draft(stub, beacon)
    open_matching_folder(stub)
    conversation(stub, projects, tid, notes)


def bound_conversations(rows, bindings):
    pairs = [(r.get('project'), r['thread']) for r in rows if r.get('conversation')]
    return len(rows) == 3 and len(pairs) == len(bindings) and dict(pairs) == bindings


def conversation(stub, projects, atlas, beacon):
    session = stub.session
    before = len(turns(stub))
    bindings = {projects[ATLAS]: atlas, projects[BEACON]: beacon}

    def records():
        return stub.lever_surface({'op': 'list'})['threads']

    def opened(folder, thread, draft=''):
        return session.wait('the project name opens its own conversation in ' + folder,
                            lambda: (v := session.agent_view()) and v['drawer_up'] and not v['state']['list_view']
                            and not v['state']['loading'] and v['state']['thread'] == thread
                            and at_destination(v, folder, projects[folder]) and v['draft'] == draft and v)

    prior = records()
    session.check('only the two project conversations are bound', bound_conversations(prior, bindings))
    count = next(row['turns'] for row in prior if row['thread'] == atlas)
    search_launcher(session, '@atlas')
    session.key('ret')
    opened(ATLAS, atlas)
    capture(session, '19-conversation')
    session.key('ctrl', 'l')
    click(stub, 'project-heading:' + projects[BEACON])
    opened(BEACON, beacon)
    note = 'Leave these notes for later'
    session.type(note)
    opened(BEACON, beacon, note)
    close_drawer(stub)
    session.key(*AGENT_SUMMON)
    opened(BEACON, beacon, note)
    capture(session, '20-summoned')
    close_drawer(stub)
    session.check('opening by name and summoning sent nothing', len(turns(stub)) == before)

    prompt = 'Continue the map review'
    for step in ('send', 'retry'):
        out = ROOT + '/terminal-' + step
        session.as_app(shlex.join(['crowbar-agent', 'project', 'Atlas', '--key', 'check-map', prompt]), out)
        session.wait('the terminal reports the same project conversation on ' + step,
                     lambda: (text := session.guest.ssh('cat ' + out, check=False).stdout)
                     and atlas in text and ATLAS in text and 'Access' in text
                     and ('already accepted' in text if step == 'retry' else 'Stub (' in text and prompt in text),
                     timeout=60)
    search_launcher(session, '@atlas')
    session.click(485, 130)
    opened(ATLAS, atlas)
    view = session.wait('the drawer shows the completed terminal answer',
                        lambda: (v := session.agent_view()) and completed(v, atlas, count + 1) and v)
    session.check('the terminal message reached only the bound Atlas thread, once',
                  view['state']['turns'][-1]['message'] == prompt and len(turns(stub)) == before + 1
                  and bound_conversations(records(), bindings))
    capture(session, '21-terminal-return')
    project_goals(stub, projects, atlas, count + 1, prompt)
    session.key('ctrl', 'l')
    click(stub, 'project-heading:' + projects[BEACON])
    opened(BEACON, beacon, note)
    session.check('the other project kept its draft and both conversations stayed in place',
                  len(turns(stub)) == before + 7 and bound_conversations(records(), bindings))


def goals_match(page, project, thread, turn, source, expected, *, idle=True, latest=None):
    number, message = latest or (turn, source)
    rows = page.get('goals', [])
    if (page.get('reply') != 'project-goals' or page.get('version') != 1 or page.get('next') is not None
            or page.get('project') != project or page.get('thread') != thread or page.get('idle') != idle
            or page.get('latest') != dict(turn=number, message=message, shortened=False)
            or len(rows) != len(expected)):
        return False
    return all(row.get('turn') == turn and row.get('source') == source and row.get('goal')
               and all(row.get(field) == value for field, value in want.items())
               for row, want in zip(rows, expected))


def start_goal_check(stub, draft):
    session = stub.session
    send = session.wait('the conversation message box is ready', lambda: stub.control(session.agent_view(), 'send'))
    session.click(send['x'] - 224, send['y'] - 52)
    session.type(draft)


def project_goals(stub, projects, thread, turn, source):
    session = stub.session
    project = projects[ATLAS]
    before = len(turns(stub))
    draft = MAP_DRAFT
    query = dict(op='project-goals', version=1, project=project, thread=thread)

    def shown(control):
        session.wait('goals show ' + control, lambda: stub.control(session.agent_view(), control))

    def selected(goal):
        shown(f'goal-source:{goal["goal"]}:{goal["revision"]}')

    def read(expected, *, idle=True, latest=None, **fields):
        def matches():
            page = stub.lever_surface({**query, **fields})
            return goals_match(page, project, thread, turn, source, expected, idle=idle, latest=latest) and page
        return session.wait('Lever keeps the exact goals in order and the original message', matches)['goals']

    def terminal(step, *args):
        out = ROOT + '/goals-' + step
        command = shlex.join(['crowbar-agent', 'project', 'Atlas', *args])
        session.as_app(shlex.join(['sh', '-c', command + ' && echo GOALS-OK']), out)

        def complete():
            text = session.guest.ssh('cat ' + out, check=False).stdout
            return text.endswith('GOALS-OK\n') and text
        return session.wait('the terminal confirms ' + step, complete)

    start_goal_check(stub, draft)
    session.wait('the project conversation has an unsent draft', lambda: session.agent_view()['draft'] == draft)
    shown('project-goals')
    session.key('ctrl', 'shift', 'g')
    shown('goal-add')
    read([])
    capture(session, '22-goals')
    first = dict(text='Check map labels', done_when='All maps checked', stop_when='Before printing',
                 state='open', revision=1, actor='drawer', change='add')
    second = dict(text='Prepare the map key', done_when=None, stop_when=None,
                  state='open', revision=1, actor='drawer', change='add')
    for goal in [first, second]:
        session.key('n')
        shown('goal-text')
        session.key('ctrl', 'a')
        session.type(goal['text'])
        if goal is first:
            for field in ['done_when', 'stop_when']:
                session.key('tab')
                session.type(goal[field])
            capture(session, '23-new-goal')
            click(stub, 'project-close')
            shown('project-goals')
            session.key('ctrl', 'shift', 'g')
            shown('goal-text')
            session.key('esc')
            shown('goal-resume')
            read([])
            capture(session, '23a-held-draft')
            session.key('d')
            shown('goal-text')
            capture(session, '23b-restored-goal')
            session.key('ctrl', 'a')
            session.key('shift', 'f10')
            capture(session, '23c-edit-menu')
            session.key('esc')
            shown('goal-text')
        session.key('ctrl', 'ret')
        saved = read([first] if goal is first else [first, second])
        goal['goal'] = saved[-1]['goal']
        selected(goal)
    session.check('one message has two distinct goals', first['goal'] != second['goal'])
    capture(session, '24-two-goals')
    session.key('ret')
    shown('goal-text')
    session.key('ctrl', 'a')
    session.type('Keep the old key')
    edit = dict(second, text='Use the south key', actor='terminal', change='edit', revision=2)
    terminal('correction', '--edit-goal', second['goal'], '--expect', '1', edit['text'])
    shown('goal-conflict')
    session.key('ctrl', 'ret')
    shown('goal-conflict')
    capture(session, '25-other-edit')
    read([first, edit])
    session.key('esc')
    selected(edit)
    shown('goal-resume')
    session.key('d')
    shown('goal-conflict')
    session.key('alt', 'c')
    selected(edit)
    session.check('cancel removes only the unsaved correction', not stub.control(session.agent_view(), 'goal-resume'))
    session.key('h')
    selected(second)
    read([second, edit], goal=second['goal'])
    capture(session, '26-history')
    session.key('esc')
    selected(edit)
    session.key('up')
    selected(first)
    session.key('f')
    finished = dict(first, state='finished', revision=2, change='finish')
    selected(finished)
    shown('goal-reopen')
    read([finished, edit])
    capture(session, '27-finished')
    session.key('r')
    reopened = dict(first, revision=3, change='reopen')
    selected(reopened)
    read([reopened, edit])
    status = terminal('status', '--status')
    session.check('the terminal shows both current goals and neither unsent draft',
                  all(value in status for value in [project, thread, first['goal'], first['text'], first['done_when'],
                                                   first['stop_when'], edit['goal'], edit['text'], source,
                                                   'Revision 3', 'Revision 2', 'You in the drawer', 'You in the terminal'])
                  and not any(value in status for value in [second['text'], draft, 'Keep the old key'])
                  and status.index(first['goal']) < status.index(edit['goal']))
    capture(session, '28-reopened')
    session.key('esc')
    shown('project-goals')
    session.type(' here')
    session.wait('Escape returns typing to the original conversation draft',
                 lambda: (v := session.agent_view()) and v['draft'] == draft + ' here'
                 and v['state']['thread'] == thread and completed(v, thread, turn))
    capture(session, '29-draft')
    session.check('reading, correcting and reopening goals started no work', len(turns(stub)) == before)

    def send(goal, key, message):
        command = ['crowbar-agent', 'project', 'Atlas', '--for-goal', goal['goal'],
                   '--expect', str(goal['revision']), '--key', key, message]
        session.as_app(shlex.join(command), ROOT + '/goals-' + key)

    running = (turn + 1, LABELS)
    kept = (turn + 2, KEY)
    waiting = dict(queued=1, groups=0, working=0, starting=0, waits=0, reports=0, background=0)
    active = dict(reopened, scope=dict(waiting, turn=running[0]))
    stopped = dict(reopened, state='stopped', revision=4, change='stop', scope=None)
    pending = dict(edit, scope=waiting)
    waits = dict(op='waits', thread=thread)
    session.check('Atlas starts without a wait', stub.lever_surface(waits)['waits'] == [])
    try:
        send(reopened, 'map-start', LABELS)
        session.wait('the scripted reply is in flight for the labels turn',
                     lambda: (requests := turns(stub)[before:]) and len(requests) == 1
                     and LABELS in requests[0]['prompt'] and requests[0]['decision'] == 'tool_call', timeout=60)
        send(reopened, 'map-dropped', DROPPED)
        read([active, dict(edit, scope=None)], idle=False, latest=running)
        send(edit, 'map-key', KEY)
        read([active, pending], idle=False, latest=running)
        status = terminal('busy', '--status')
        session.check('the terminal shows a whole turn and two separate queues before Stop',
                      f"Turn {running[0]} · 1 queued message" in status and status.count('1 queued message') == 2
                      and f"--stop-goal {first['goal']} --expect 3" in status
                      and 'Actions may already have taken effect' in status and draft not in status)
        session.key('ctrl', 'shift', 'g')
        selected(reopened)
        shown('goal-stop')
        capture(session, '30-stop-scope')
        session.key('s')
        selected(stopped)
        shown('goal-resume-work')
        capture(session, '31-stopped')
    finally:
        session.run('touch ' + RELEASE)
    read([stopped, dict(edit, scope=None)], latest=kept)
    session.wait('only the other goal got a new turn',
                 lambda: (v := session.agent_view()) and completed(v, thread, kept[0])
                 and v['state']['turns'][-2]['message'] == LABELS
                 and v['state']['turns'][-2]['state']['kind'] == 'stopped'
                 and v['state']['turns'][-1]['message'] == KEY
                 and 'South map key ready' in v['state']['turns'][-1]['answer'], timeout=60)
    status = terminal('stopped', '--status')
    session.check('the terminal offers to resume only the stopped goal',
                  f"--resume-goal {first['goal']} --expect 4" in status
                  and f"--stop-goal {edit['goal']} --expect 2" in status and 'Resume starts nothing' in status)
    session.key('r')
    resumed = dict(reopened, revision=5, change='resume', scope=None)
    selected(resumed)
    read([resumed, dict(edit, scope=None)], latest=kept)
    capture(session, '32-resumed')
    session.key('esc')
    shown('project-goals')
    session.type(' again')
    session.wait('the original draft still has focus and no goal restarted',
                 lambda: (v := session.agent_view()) and v['draft'] == draft + ' here again'
                 and completed(v, thread, kept[0]))
    capture(session, '33-other-goal')
    status = terminal('attention', '--status')
    session.check('terminal and saved goals agree on the result, its source and what to review first',
                  goal_review_matches(stub.lever_surface(query), status, thread, kept[0], turn, edit, resumed))
    session.key('ctrl', 'shift', 'g')
    selected(edit)
    result = f'goal-result:{thread}:{kept[0]}'
    shown(result)
    capture(session, '34-goal-review')

    def visit(key, number, message):
        session.key(key)
        session.wait('the goal link opens the saved conversation with Back and the same draft',
                     lambda: (v := session.agent_view()) and stub.control(v, 'request-back')
                     and v['draft'] == draft + ' here again' and v['state']['thread'] == thread
                     and any(t['turn'] == number and t['message'] == message for t in v['state']['turns']))

    visit('o', kept[0], KEY)
    capture(session, '35-goal-result')
    session.key('alt', 'left')
    shown(result)
    visit('ret', kept[0], KEY)
    session.key('alt', 'left')
    selected(edit)
    visit('i', turn, source)
    capture(session, '36-goal-message')
    session.key('alt', 'left')
    selected(edit)
    capture(session, '37-goal-return')
    session.key('esc')
    shown('project-goals')
    session.type(' intact')
    session.wait('returning from goal links keeps typing in the original draft',
                 lambda: (v := session.agent_view()) and v['draft'] == draft + ' here again intact'
                 and completed(v, thread, kept[0]))
    session.check('the late reply set no wait and the stopped queue never reached the Model',
                  stub.lever_surface(waits)['waits'] == [] and only_goal_prompts(turns(stub)[before:]))
    place = next(row for row in stub.lever_surface({'op': 'list'})['threads'] if row['thread'] == thread)
    key_id = edit['goal']
    session.key('ctrl', 'shift', 'g')
    selected(edit)
    shown('goal-correct')
    shown(f'goal-route:{key_id}:2:0')
    session.key('c')
    shown('goal-text')
    session.key('ctrl', 'a')
    corrected = dict(edit, text='Use the east key', revision=3, actor='drawer', change='correct')
    session.type(corrected['text'])
    capture(session, '38-correction')
    session.key('ctrl', 'ret')
    shown(f'goal-route:{key_id}:3:0')
    siblings = read([resumed, corrected], latest=kept)
    session.check('the correction marks the sent turn for review without resending',
                  goal_routes_match(siblings[1], place, [(2, kept[0], True)]) and len(turns(stub)) == before + 2)
    status = terminal('corrected', '--status')
    session.check('the terminal links the goal and the original destination and offers the new revision',
                  all(value in status for value in [f'crowbar-thread://{thread}#goal-{key_id}',
                      f'crowbar-thread://{thread}#turn-{kept[0]}', f'--for-goal {key_id} --expect 3',
                      f'--correct-goal {key_id} --expect 3', 'Review before relying on this work', place['instance']]))
    session.key('m')
    shown('staged-goal')
    session.type(' later')
    session.wait('Message returns the keyboard to the same unsent draft',
                 lambda: session.agent_view()['draft'] == draft + ' here again intact later')
    capture(session, '39-target')
    click(stub, 'staged-goal')
    shown(f'goal-route:{key_id}:3:0')
    session.key('m')
    shown('remove-staged-goal')
    session.key('ctrl', 'a')
    session.type(EAST_KEY)
    session.wait('only the new brief is in the message box', lambda: session.agent_view()['draft'] == EAST_KEY)
    session.key('ret')
    last = (kept[0] + 1, EAST_KEY)
    session.wait('the chosen goal receives one drawer message and releases its target',
                 lambda: (v := session.agent_view()) and completed(v, thread, last[0])
                 and v['state']['turns'][-1]['message'] == EAST_KEY
                 and 'East map key ready' in v['state']['turns'][-1]['answer']
                 and not v['draft'] and not stub.control(v, 'staged-goal'), timeout=60)
    sent = read([resumed, corrected], latest=last)
    session.check('the new turn belongs to the corrected goal alone',
                  sent[0] == siblings[0] and goal_routes_match(sent[1], place, [(3, last[0], False), (2, kept[0], True)]))
    session.type(draft)
    session.wait('the next draft is ready', lambda: session.agent_view()['draft'] == draft)
    final = dict(corrected, text='Use the east key without a border', revision=4, actor='terminal')
    args = ['--correct-goal', key_id, '--expect', '3', final['text'], '--key', 'a' * 32]
    changed = terminal('revise', *args)
    retried = terminal('revise-again', *args)
    link = f'crowbar-thread://{thread}#turn-{last[0]}'
    session.check('retrying the terminal correction only reads its receipt',
                  'Nothing restarted' in changed and 'Already saved' in retried
                  and all(link in result and 'Revision 4' in result for result in (changed, retried)))
    after = read([resumed, final], latest=last)
    session.check('both earlier destinations need review and the other goal is untouched',
                  after[0] == siblings[0] and goal_routes_match(after[1], place, [(3, last[0], True), (2, kept[0], True)]))
    session.key('ctrl', 'shift', 'g')
    selected(resumed)
    session.key('down')
    selected(final)
    route = f'goal-route:{key_id}:4:0'
    shown(route)
    capture(session, '40-review')
    click(stub, route)
    session.wait('the destination opens on the same thread with the next draft intact',
                 lambda: (v := session.agent_view()) and stub.control(v, 'request-back')
                 and completed(v, thread, last[0]) and v['draft'] == draft)
    capture(session, '41-destination')
    session.key('alt', 'left')
    shown(route)
    session.key('esc')
    shown('project-goals')
    session.type(' back')
    session.wait('Back from the assignment restores the selected goal and draft focus',
                 lambda: session.agent_view()['draft'] == draft + ' back')
    requests = turns(stub)[before:]
    session.check('the drawer sent only the new brief after the two terminal messages',
                  len(requests) == 3 and only_goal_prompts(requests[:2]) and EAST_KEY in requests[-1]['prompt']
                  and requests[-1]['decision'] == 'text' and not requests[-1]['forbidden_found']
                  and not requests[-1]['tool_output'] and draft not in requests[-1]['prompt']
                  and DROPPED not in requests[-1]['prompt'] and not stub.lever_surface(waits)['waits'])
    draft += ' back'
    requested = last[0] + 1
    returned = requested + 1
    send(final, 'map-proof', WAIT_FOR_PROOF)
    allow = session.wait('Ask first names the wait on the proof',
                         lambda: proof_permission(session.agent_view(), thread, requested), timeout=60)
    shown(allow)
    capture(session, '41a-proof-request')
    click(stub, allow)
    session.wait('the linked turn ends and leaves its draft alone',
                 lambda: (v := session.agent_view()) and completed(v, thread, requested)
                 and v['draft'] == draft and 'Waiting for the map proof.' in v['state']['turns'][-1]['answer'], timeout=60)
    proof = (requested, WAIT_FOR_PROOF)
    waiting_rows = read([resumed, final], latest=proof)
    work = waiting_rows[1]['continuations']
    session.check('only the corrected goal waits for the named file',
                  len(work) == 1 and work[0].get('wait') and work[0]['state'] == 'waiting'
                  and work[0]['source_turn'] == requested and work[0]['plan'] == PROOF_NOTE
                  and work[0]['revision'] == 4 and work[0]['folder'] == ATLAS and waiting_rows[0] == siblings[0])
    wait = work[0]['wait']
    waiting_status = terminal('waiting', '--status')
    session.check('reading the terminal starts no additional work',
                  wait in waiting_status and PROOF_NOTE in waiting_status and 'Waiting · proof.txt' in waiting_status
                  and len(turns(stub)) == before + 5)
    session.key('ctrl', 'shift', 'g')
    selected(resumed)
    session.key('end')
    selected(final)
    source_link = f'goal-return:{key_id}:4:{wait}:{requested}'
    if not stub.control(session.agent_view(), source_link):
        session.key('pgdn')
    shown(source_link)
    capture(session, '42-waiting')
    session.python(f"""
from pathlib import Path
path = Path({ROOT!r}) / 'proof.txt'
path.write_text('east key\\n')
path.replace(Path({ATLAS!r}) / path.name)
""", stub.person)
    link = f'goal-return:{key_id}:4:{wait}:{returned}'
    session.wait('the selected goal shows one return and the draft survives',
                 lambda: (v := session.agent_view()) and v['draft'] == draft
                 and completed(v, thread, returned) and PROOF_ANSWER in v['state']['turns'][-1]['answer'], timeout=60)
    if not stub.control(session.agent_view(), link):
        session.key('pgdn')
    shown(link)
    rows = read([resumed, final], latest=proof)
    status = terminal('returned', '--status')
    session.check('the clients agree on the observed file, revision and exact return',
                  rows[0] == siblings[0] and proof_return(rows[1], thread, wait, requested, status)
                  and 'Lever observed proof.txt · Unchanged' in status
                  and stub.lever_surface(waits)['waits'] == [])
    capture(session, '43-returned')
    click(stub, link)
    session.wait('the linked turn opens and keeps the draft',
                 lambda: (v := session.agent_view()) and stub.control(v, 'request-back')
                 and completed(v, thread, returned) and v['draft'] == draft)
    capture(session, '44-review-proof')
    session.key('alt', 'left')
    shown(link)
    session.key('esc')
    shown('project-goals')
    session.type(' again')
    session.wait('the return keeps the original draft and keyboard focus',
                 lambda: session.agent_view()['draft'] == draft + ' again')
    evidence = f'goal-evidence:{thread}:{returned}:0'
    for frame, state, action in [('45-stale', 'stale', "path.write_text('Check the new east key')"),
                                 ('46-unavailable', 'unavailable', 'path.unlink()')]:
        session.python(f"""
from pathlib import Path
path = Path({ATLAS!r}) / 'proof.txt'
{action}
""", stub.person)
        session.key('ctrl', 'shift', 'g')
        selected(final)
        if not stub.control(session.agent_view(), evidence):
            session.key('pgdn')
        shown(evidence)
        page = stub.lever_surface(query)
        facts = page['status'][key_id]['evidence']
        status = terminal(state, '--status')
        session.check('the drawer and terminal retain the original return with ' + state + ' evidence',
                      facts == [dict(kind='file', state=state, thread=thread, turn=returned,
                                     revision=4, path='proof.txt')]
                      and f'Lever observed proof.txt · {state.title()}' in status
                      and proof_return(page['goals'][1], thread, wait, requested, status)
                      and session.agent_view()['draft'] == draft + ' again')
        capture(session, frame)
        session.key('esc')
        shown('project-goals')
    requests = turns(stub)[before + 3:]
    session.check('one tool call, one explanation and one return left the goal open',
                  [r['decision'] for r in requests] == ['tool_call', 'text', 'text']
                  and 'proof.txt' in requests[-1]['prompt'] and 'file_changed' in requests[-1]['prompt']
                  and all(not r['forbidden_found'] for r in requests))


def proof_permission(view, thread, requested):
    state = view['state']
    if state['thread'] != thread or not state['turns']:
        return None
    last = state['turns'][-1]
    pending = [ask for ask in last.get('requests', []) if ask['state'] == 'waiting']
    if last['turn'] != requested or last['message'] != WAIT_FOR_PROOF or len(pending) != 1:
        return None
    ask = pending[0]
    if (ask['title'] == 'crowbar_set_wait'
            and json.loads(ask['detail']) == dict(on='file_changed', path='proof.txt', note=PROOF_NOTE)
            and any(answer['answer'] == 'once' for answer in ask['answers'])):
        return f"answer:{ask['request']}:once"
    return None


def proof_return(goal, thread, wait, requested, status):
    work = goal.get('continuations', [])
    target = requested + 1
    expected = dict(revision=4, thread=thread, wait=wait, state='returned',
                    source_turn=requested, return_turn=target, folder=ATLAS)
    return (goal.get('state') == 'open' and len(work) == 1
            and all(work[0].get(key) == value for key, value in expected.items())
            and not work[0].get('copy') and '9 bytes' in work[0].get('observed', '')
            and all(part in status for part in [wait, 'Returned ·', 'Observed · proof.txt', '9 bytes',
                                               f'crowbar-thread://{thread}#turn-{target}']))


def goal_routes_match(goal, place, expected):
    routes = goal.get('routes', [])
    return (not goal.get('earlier_routes') and len(routes) == len(expected) and all(
        route.get('destination') == dict(thread=place['thread'], turn=turn)
        and route.get('source_turn') == turn and route.get('revision') == revision
        and route.get('instance') == place['instance'] and route.get('mode') == place['mode']
        and route.get('state') == 'done' and route.get('sent') and not route.get('uncertain')
        and not route.get('task') and not route.get('copy') and not route.get('independent')
        and route.get('review', False) == review
        for route, (revision, turn, review) in zip(routes, expected)))


def goal_review_matches(page, status, thread, turn, original, edit, resumed):
    review, waiting = edit['goal'], resumed['goal']
    rows = page.get('status', {})
    result = dict(thread=thread, turn=turn, revision=edit['revision'], state='done', excerpt='South map key ready', answered=True)
    return (page.get('thread') == thread and set(rows) == {review, waiting}
            and rows[review].get('kind') == 'review' and rows[review].get('result') == result
            and rows[waiting].get('kind') == 'waiting' and all(row.get('requests') == [] for row in rows.values())
            and all(text in status for text in [review, waiting, 'Ready to review', result['excerpt'],
                                                f'crowbar-thread://{thread}#turn-{turn}-reply',
                                                f'crowbar-thread://{thread}#turn-{original}\n'])
            and status.index(review) < status.index(waiting) and MAP_DRAFT not in status)


def only_goal_prompts(requests):
    return (len(requests) == 2 and LABELS in requests[0]['prompt'] and KEY in requests[1]['prompt']
            and [r['decision'] for r in requests] == ['tool_call', 'text']
            and all(not r['forbidden_found'] and not r['tool_output'] and DROPPED not in r['prompt']
                    and MAP_DRAFT not in r['prompt'] for r in requests))


def open_matching_folder(stub):
    session = stub.session
    close_drawer(stub)
    sent = len(turns(stub))
    before = {window['address'] for window in session.snapshot()['clients']}
    search_launcher(session, '@field maps')
    session.key('tab')
    session.key('down')
    session.key('down')
    capture(session, '17-folder-action')
    session.key('ret')

    def focused():
        snapshot = session.snapshot()
        address = snapshot['active']['address']
        return address not in before and any(
            c['address'] == address and c['class'] == 'com.crowbaros.Files'
            and c['title'] == 'Files — ' + MAPS and not c.get('thread') for c in snapshot['clients'])

    session.wait('Files opens the matched folder for the person and takes the keyboard', focused)
    capture(session, '18-matched-folder')
    session.check('Files opens without sending a message', len(turns(stub)) == sent)


def restore_draft(stub, project):
    session = stub.session
    session.key(*AGENT_SUMMON)
    session.wait('the drawer reopens in the chosen thread', lambda: session.agent_view()['drawer_up'])
    session.key('ctrl', 'l')
    drawer.expand_project(stub, project)
    draft = session.wait('the unsent Beacon draft remains available',
                         lambda: next((c['id'] for c in session.agent_view()['controls'] if c['id'].startswith('draft:')), None))
    click(stub, draft)
    session.wait('the original Beacon text and destination are intact',
                 lambda: (v := session.agent_view()) and v['draft'] == HELD and v['state'].get('cwd') == BEACON
                 and not v['state']['thread'] and not v['state']['turns']
                 and not any(c['id'].startswith('staged-quote:') for c in v['controls']))
    capture(session, '16-original-draft')
    session.check('all three threads remain and the original draft was never sent',
                  len(session.agent_view()['state']['threads']) == 3
                  and all(HELD not in r['prompt'] and not r['forbidden_found'] for r in stub.stub_requests()))


def run(session):
    with StubModelSession(session, ROOT, seed_clipboard=False, rules=script(), forbidden=(HELD, MAP_DRAFT, DROPPED)) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        projects = fixture(stub)
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('only the scripted local Model is available',
                     lambda: (v := session.agent_view()) and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        session.type('/default-mode ask-first')
        session.key('ret')
        session.wait('new threads ask before setting the proof wait',
                     lambda: session.agent_view()['state'].get('default_mode') == 'ask-first')
        exercise(stub, projects)
