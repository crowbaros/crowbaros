import json
import shlex

from desktop_session import AGENT_SUMMON, AGENT_TERMINAL_SETUP, CANVAS, canvas_fraction, drawer_reached_lever_idle, frames_differ, like
import guest
from scenarios import launcher_entries
from scenarios.agent_threads import StubModelSession


DRAFT = 'please\nshow-markdown'
PRIVATE_INPUTS = ('sampleuser', 'previewonly', 'typingtail')
PRIVATE_REQUESTS = [
    {'match': 'Connect the sample account', 'tool_call': {'name': 'crowbar_request_secret', 'arguments': {
        'label': 'Example sign-in', 'reason': 'Sign in to sync the reading list.',
        'url': 'http://localhost:18634/',
        'fields': [{'name': 'login', 'label': 'Login', 'secret': False},
                   {'name': 'passphrase', 'label': 'Passphrase'},
                   {'name': 'code', 'label': 'Code', 'optional': True}]}},
     'after_tool': 'The example is complete.'},
    {'match': 'Pair the sample device', 'tool_call': {'name': 'crowbar_request_secret', 'arguments': {
        'label': 'Pairing code', 'reason': 'Pair the reading tablet.', 'placeholder': 'Code on the tablet'}},
     'after_tool': 'The tablet is still unpaired.'},
    {'match': 'Check the sample deadline', 'tool_call': {'name': 'crowbar_request_secret', 'arguments': {
        'label': 'Reading list code', 'reason': 'Verify the reading list.', 'timeoutMs': 1000}},
     'after_tool': 'The code request is still open.'},
    {'match': 'Private input provided for turn 1.', 'reply': 'The reading list is ready.'},
]


def preview_activity(session, terminal):
    def below_mark(name):
        return session.region('drawer-' + name, 853, 28, 427, 60)

    def undisturbed():
        return not session.agent_view()['drawer_up'] and session.snapshot()['active'].get('address') == terminal

    def elsewhere(name):
        return session.region('drawer-' + name, 0, 28, 853, 60)

    away, rest = below_mark('19-waiting-away'), elsewhere('19-waiting-away')
    session.qmp.pointer(1072 / 1280, 12 / 960)
    session.wait('hovering the mark shows a summary', lambda: below_mark('19a-mark-hover') != away)
    session.check('the summary leaves the drawer down and the terminal focused', undisturbed())
    session.check('the summary stays beside the mark', elsewhere('19a-mark-hover') == rest)
    session.qmp.pointer(0.5, 0.7)
    session.wait('moving away dismisses the summary', lambda: below_mark('19b-mark-left') == away)
    launcher_entries._open_launcher(session)
    session.type('>agent activity')
    session.capture('drawer-19c-mark-keyboard')
    session.check('reading the summary by keyboard leaves the drawer down', not session.agent_view()['drawer_up'])
    session.key('esc')
    session.wait('Escape returns to the terminal', undisturbed)


def finish_under_pointer(stub, start):
    session = stub.session

    def below_bar(name):
        return session.region('drawer-' + name, 853, 28, 427, 60)

    clear = below_bar('28-closed')
    work = start()
    session.qmp.pointer(1050 / 1280, 12 / 960)
    session.wait('the last request shows its summary', lambda: below_bar('28a-last-work') != clear)
    stub.lever_surface({'op': 'stop', 'thread': work['thread'], 'turn': 1})
    session.wait('the last request ends', lambda: session.agent_view()['state']['mark'] != 'waiting')
    session.qmp.pointer(0.5, 0.7)
    session.wait('the summary leaves after its work has ended', lambda: below_bar('28b-work-ended') == clear)
    session.check('ending the last work leaves the drawer down', not session.agent_view()['drawer_up'])


def frame(session, stage, *, previous=None, terminal=None, min_canvas=0.50, dialog_control=None):
    name = 'drawer-' + stage
    candidate = None

    def painted():
        nonlocal candidate
        session.capture(name)
        width, height, rows = guest.png_pixels(session.work / f'{name}.png')
        if (width, height) != (1280, 960):
            raise AssertionError(f'{name}.png expected 1280 × 960, got {width} × {height}')
        right = [row[853 * 3:] for row in rows[24:]]
        canvas = canvas_fraction(right, 'dark')
        visible = min_canvas < canvas < 0.99 if terminal is None else canvas < 0.01
        if dialog_control:
            visible = StubModelSession.control(session.agent_view(), dialog_control) is not None
        channels = 300 if dialog_control else 1500
        if not visible or (previous is not None and not frames_differ(previous, right, channels=channels)):
            candidate = None
            return None
        settled = candidate is not None and not frames_differ(candidate, right)
        candidate = right
        return right if settled else None

    pixels = session.wait(f'{name}.png shows the expected change on the right', painted, timeout=15)
    active = session.snapshot()['active']['address']
    view = session.agent_view()
    detail = f"drawer_up={view['drawer_up']}, output={view.get('drawer_output')}, active={active}"
    if terminal is not None:
        session.check(f'{name}.png shows the drawer put away with focus back in the same terminal',
                      not view['drawer_up'] and active == terminal, f'{detail}, terminal={terminal}')
    else:
        session.check(f'{name}.png shows the drawer with the keyboard',
                      view['drawer_up'] and view['drawer_output'] == 'Virtual-1' and not active, detail)
    return pixels


def completed(view):
    state = view['state']
    turns = state['turns']
    return (view['drawer_up'] and not state['list_view'] and state.get('thread')
            and len(turns) == 1 and turns[0]['state']['kind'] == 'done'
            and not any(c['id'] == 'stop' for c in view['controls'])
            and any(c['id'].startswith('copy:md-') for c in view['controls']))


def project_fixture(stub, root):
    stub.session.python(f"""
from pathlib import Path
import os
import subprocess
root = Path({root!r})
repo = root / 'CrowbarOS'
(repo / 'src/ui').mkdir(parents=True)
git = ['git', '-c', 'user.name=Books', '-c', 'user.email=books@example.org', '-c', 'core.hooksPath=/dev/null']
env = dict(PATH='/usr/bin:/bin', GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null')
subprocess.run([*git, 'init', '--template=', '-q', str(repo)], env=env, check=True)
(repo / 'src/ui/drawer.txt').write_text('CrowbarOS drawer')
(repo / 'setup').write_text('#!/bin/sh\\ntouch ran-setup\\n')
(repo / 'setup').chmod(0o755)
subprocess.run([*git, 'add', '.'], cwd=repo, env=env, check=True)
subprocess.run([*git, 'commit', '-qm', 'First page'], cwd=repo, env=env, check=True)
blocked = root / 'Wait.git'
subprocess.run([*git, 'init', '--bare', '--template=', '-q', str(blocked)], env=env, check=True)
(blocked / 'config').unlink()
os.mkfifo(blocked / 'config')
(root / 'Occupied').mkdir()
(root / 'Occupied/keep.txt').write_text('Leave this file alone')
for folder in ('Manuscript', 'other/Manuscript'):
    (root / folder / 'Chapters').mkdir(parents=True)
    (root / folder / 'Chapters/one.txt').write_text(folder)
(root / 'Drawings/Sketches').mkdir(parents=True)
(root / 'Drawings/Sketches/map.txt').write_text('Chapter map')
(root / 'Alias').symlink_to(root / 'Manuscript')
""", stub.person)


def project_files(stub, root):
    return stub.session.python(f"""
from pathlib import Path
import hashlib
root = Path({root!r})
for path in sorted(root.rglob('*')):
    stat = path.lstat()
    digest = path.readlink() if path.is_symlink() else hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else ''
    print(path.relative_to(root), stat.st_mode, stat.st_mtime_ns, digest)
""", stub.person)


def clone_files(stub, target):
    return stub.session.python(f"""
from pathlib import Path
import os
import stat

def private(folder):
    info = folder.lstat()
    return stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700

target = Path({target!r})
staging = list(target.parent.glob('.crowbar-clone-*'))
if staging and (len(staging) != 1 or not private(staging[0]) or target.exists()):
    print('unexpected staging')
elif staging:
    source = bytes(Path({stub.tmp!r}) / 'Folders/Wait.git')
    for command in Path('/proc').glob('[0-9]*/cmdline'):
        try:
            args = command.read_bytes().split(b'\\0')
        except OSError:
            continue
        if args[0].endswith(b'git-upload-pack') and args[1:2] == [source]:
            print('cloning')
            break
    else:
        print('staging')
elif target.is_symlink():
    print('link')
elif not target.exists():
    print('absent')
elif not private(target):
    print('not private')
elif ((target / '.git/HEAD').is_file() and (target / 'setup').is_file()
      and not (target / 'ran-setup').exists()
      and (target / 'src/ui/drawer.txt').read_text() == 'CrowbarOS drawer'):
    print('cloned')
else:
    print('unexpected')
""", stub.person).strip()


def saved_projects(projects):
    return {p['primary']: (p['id'], p['name'], p.get('folders', [])) for p in projects}


def expand_project(stub, project):
    session = stub.session
    heading = 'project-disclosure:' + project
    details = 'project-details:' + project
    view = session.wait('the list shows the saved project heading',
                        lambda: (v := session.agent_view()) and v['state']['list_view']
                        and stub.control(v, heading) and stub.control(v, 'new-thread-in:' + project) and v)
    if not stub.control(view, details):
        stub.click_control(heading, click=session.click)
        session.wait('the project reveals its folder and rows', lambda: stub.control(session.agent_view(), details))


def exercise_projects(stub, first):
    session = stub.session
    root = stub.tmp + '/Folders'
    project_fixture(stub, root)
    before = project_files(stub, root)
    repo = root + '/CrowbarOS'
    book = root + '/Manuscript'
    drawings = root + '/Drawings'
    other = root + '/other/Manuscript'
    new = stub.home + '/Projects/drawer-proj'

    def wait_control(*names):
        return session.wait(f'the drawer offers {names}',
                            lambda: (v := session.agent_view()) and v['drawer_up']
                            and any(stub.control(v, name) for name in names) and v)

    def click(name):
        stub.click_control(name, click=session.click)

    def go(path, *listed):
        wait_control('project-use-folder')
        session.type(path)
        wait_control('project-dir:' + path)
        session.key('ret')
        wait_control(*('project-dir:' + folder for folder in listed))

    def details(primary, folders=()):
        view = session.wait('the project shows its saved folders',
                            lambda: (v := session.agent_view()) and stub.control(v, 'project-source:add-folder')
                            and any(p['id'] == v.get('inspected_project') and p['primary'] == primary
                                    and p.get('folders', []) == list(folders) for p in v.get('projects', [])) and v)
        project = view['inspected_project']
        session.check('the folder actions cover each saved location',
                      all(stub.control(view, f'project-{app}:{project}:{index}')
                          for index in range(len(folders) + 1) for app in ('files', 'terminal')))
        session.check('project changes leave the harness idle and create no thread',
                      drawer_reached_lever_idle(view) and not view['state'].get('thread')
                      and not view['state'].get('threads') and not stub.stub_requests())
        return view['projects']

    session.key('ctrl', 'p')
    wait_control('project-source:folder')
    choices = frame(session, '01a-add', previous=first)
    session.key('ret')
    go(repo + '/src/ui', repo)
    suggestion = frame(session, '01b-repository', previous=choices)
    session.key('ret')
    wait_control('project-dir:' + root)
    session.key('ctrl', 'ret')
    details(repo)
    session.key('esc')
    click('project-source:folder')
    go(book, book + '/Chapters')
    folder = frame(session, '01c-folder', previous=suggestion)
    click('project-use-folder')
    details(book)
    click('project-source:add-folder')
    go(drawings, drawings + '/Sketches')
    click('project-use-folder')
    extended = details(book, [drawings])
    folders = frame(session, '01d-folders', previous=folder, min_canvas=0.24)
    click('project-close')
    click('add-project')
    click('project-source:folder')
    go(root + '/Alias', root + '/Alias/Chapters', book + '/Chapters')
    session.key('ctrl', 'ret')
    reopened = details(book, [drawings])
    session.check('opening an alias returns to the same project and keeps its additional folder',
                  len(reopened) == len(extended) == 2 and saved_projects(reopened) == saved_projects(extended))
    session.key('esc')
    click('project-source:folder')
    go(other, other + '/Chapters')
    session.key('ctrl', 'ret')
    details(other)
    session.key('esc')
    wait_control('project-source:new')
    session.key('down')
    session.key('ret')
    wait_control('project-name')
    session.type('drawer-proj')
    destination = frame(session, '01e-create', previous=folders)
    session.check('the new folder does not exist before confirmation',
                  session.guest.ssh(f'test ! -e {new}', check=False).returncode == 0)
    session.key('ret')
    saved = details(new)
    catalog = saved_projects(saved)
    session.check('only explicit confirmation creates the new empty folder',
                  session.guest.ssh(f'test -d {new} && test -z "$(ls -A {new})"', check=False).returncode == 0)
    session.check('the two Manuscript projects have separate identities and paths',
                  len(saved) == len(catalog) == 4 and catalog[book][0] != catalog[other][0]
                  and catalog[book][1] == catalog[other][1] == 'Manuscript')
    session.check('opening the folders and repository preserves the files, directories and alias',
                  bool(before) and project_files(stub, root) == before)
    session.key('esc')
    wait_control('project:' + catalog[book][0])
    wait_control('project:' + catalog[other][0])
    listing = frame(session, '01f-projects', previous=destination, min_canvas=0.32)
    target = stub.home + '/Projects/Reading'

    def review(remote, destination=None, outcome='project-clone-confirm'):
        click('project-clone-remote')
        session.key('ctrl', 'a')
        session.type(remote)
        if destination:
            parent, name = destination.rsplit('/', 1)
            session.key('tab')
            session.key('ctrl', 'a')
            session.type(parent)
            session.key('tab')
            session.key('tab')
            session.key('ctrl', 'a')
            session.type(name)
        session.key('ret')
        wait_control(outcome)

    def unchanged(reason, control='project-clone-error'):
        view = wait_control(control)
        projects = view.get('projects', [])
        session.check(reason, len(projects) == len(catalog) and saved_projects(projects) == catalog
                      and clone_files(stub, target) == 'absent' and not stub.stub_requests())

    click('project-source:clone')
    review(root + '/Wait.git', target)
    session.key('esc')
    wait_control('project-clone-review')
    session.check('backing out of review leaves the destination untouched', clone_files(stub, target) == 'absent')
    session.key('ret')
    wait_control('project-clone-confirm')
    session.key('ctrl', 'ret')
    session.wait('Git is reading the test repository in the person’s private staging folder',
                 lambda: clone_files(stub, target) == 'cloning')
    click('project-clone-cancel')
    unchanged('cancelling the running clone leaves no folder or project', 'project-clone-status')
    cancelled = frame(session, '01f1-cancelled', previous=listing, min_canvas=0.32)
    review(repo, root + '/Occupied', outcome='project-clone-error')
    unchanged('an occupied destination creates no project')
    occupied = frame(session, '01f2-occupied', previous=cancelled, min_canvas=0.32)
    review(root + '/Missing', target)
    session.key('ctrl', 'ret')
    unchanged('a failed clone leaves no destination, staging folder or project')
    failed = frame(session, '01f3-failed', previous=occupied, min_canvas=0.32)
    review(repo)
    preview = frame(session, '01f4-review', previous=failed)
    session.check('review shows the retry before Git creates anything', clone_files(stub, target) == 'absent')
    click('project-clone-confirm')
    saved = details(target)
    cloned = saved_projects(saved)
    session.check('retry opens exactly one project with the cloned folder as its primary folder',
                  len(saved) == len(cloned) == len(catalog) + 1 and target in cloned
                  and cloned[target][1:] == ('Reading', []) and cloned[target][0] not in {p[0] for p in catalog.values()}
                  and all(cloned.get(path) == entry for path, entry in catalog.items()))
    session.check('the person owns the 0700 checkout, can read the committed files and ran no supplied action',
                  clone_files(stub, target) == 'cloned')
    session.check('cloning preserves the source and all existing files, including the occupied folder',
                  project_files(stub, root) == before)
    opened = frame(session, '01f5-cloned', previous=preview, min_canvas=0.32)
    click('project-close')
    wait_control('add-project')
    session.check('Lever has started no harness for the project list or folder changes',
                  stub.lever_surface({'op': 'status'})['harness_started'] is False and not stub.stub_requests())
    session.run('sv restart /var/service/crowbar-lever')
    session.wait('the drawer reaches idle Lever again after restart',
                 lambda: drawer_reached_lever_idle(session.agent_view()))
    restored = session.wait('Lever answers the project list after restart',
                            lambda: stub.lever_surface({'op': 'projects'}).get('projects'))
    session.check('Lever restores all five projects with the same folders and identities',
                  len(restored) == len(saved) and saved_projects(restored) == cloned and not stub.stub_requests())
    session.key('ctrl', 'p')
    click('project:' + catalog[book][0])
    details(book, [drawings])
    restored = frame(session, '01g-restored', previous=opened, min_canvas=0.24)
    click('project-close')
    wait_control('open-lever-settings')
    return restored


def run(session):
    with StubModelSession(session, seed_clipboard=False, rules=PRIVATE_REQUESTS, forbidden=PRIVATE_INPUTS) as stub:
        exercise(stub)


def exercise(stub):
    session = stub.session
    session.key('meta_l', 'ret')
    terminal = session.wait('Super+Enter focuses foot',
                            lambda: (a := session.snapshot()['active']) and a['class'] == 'foot' and a['address'])
    session.type(AGENT_TERMINAL_SETUP)
    session.key('ret')
    session.key(*AGENT_SUMMON)
    first = session.wait('the first summon reaches idle Lever',
                         lambda: (v := session.agent_view()) and drawer_reached_lever_idle(v)
                         and stub.control(v, 'open-lever-settings') and v)
    session.check('the first summon offers Lever Settings without a composer',
                  first['state'].get('models_chosen') is False and not stub.control(first, 'send'))
    card = exercise_projects(stub, frame(session, '01-first'))

    stub.write_opencode_cfg(include_spare=False, allow_spare=True)
    stub.refresh_lever_models()
    session.wait('only the local stub Model is available to send to',
                 lambda: (v := session.agent_view()) and v['drawer_up'] and stub.control(v, 'send')
                 and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
    composer = frame(session, '02-ready', previous=card)
    first_line, second_line = DRAFT.split('\n')
    session.type(first_line)
    session.key('shift', 'ret')
    session.type(second_line)
    session.wait('Shift+Enter makes a two-line draft', lambda: session.agent_view()['draft'] == DRAFT)
    frame(session, '03-draft', previous=composer)

    def put_away(stage):
        session.wait('foot regains the keyboard', lambda: not session.agent_view()['drawer_up']
                     and session.snapshot()['active']['address'] == terminal)
        frame(session, stage, terminal=terminal)

    session.key(*AGENT_SUMMON)
    put_away('04-away')
    session.key(*AGENT_SUMMON)
    restored = session.wait('the same draft returns',
                            lambda: (v := session.agent_view()) and v['drawer_up'] and v['draft'] == DRAFT and v)
    session.check('putting the drawer away preserves both lines without sending',
                  not restored['state']['turns'] and not stub.stub_requests())
    draft = frame(session, '05-resumed', previous=composer)

    send_and_reopen(stub, draft)
    stub.click_control('close', click=session.click)
    put_away('09-closed')
    session.check('reopening and closing the thread sends no further message',
                  sum(r['has_tools'] for r in stub.stub_requests()) == 1)
    exercise_project_starts(stub, terminal)
    exercise_project_requests(stub, terminal)
    exercise_private_requests(stub, terminal)


def send_and_reopen(stub, draft):
    session = stub.session
    session.key('ret')
    answered = session.wait('OpenCode returns a Markdown answer from the local Model',
                            lambda: (v := session.agent_view()) and completed(v) and v, timeout=45)
    thread = answered['state']['thread']
    turn = answered['state']['turns'][0]
    requests = [r for r in stub.stub_requests() if r['has_tools']]
    session.check('Enter sends one message to the local Model and clears the composer',
                  len(requests) == 1 and requests[0]['model'] == 'stub-1' and DRAFT in requests[0]['prompt']
                  and not answered['draft'] and turn['message'] == DRAFT)
    session.check('the completed turn includes the scripted Markdown code block and final line',
                  '```sh\nlab/void/desktop_check.py\n```' in turn['answer'] and 'MARKDOWN_OK' in turn['answer'])
    answer = frame(session, '06-answer', previous=draft)

    session.key('ctrl', 'n')
    session.wait('Ctrl+N leaves the answered thread for an empty composer',
                 lambda: (v := session.agent_view()) and v['drawer_up'] and not v['state']['list_view']
                 and v['state']['thread'] is None and not v['state']['turns'] and not v['draft']
                 and stub.control(v, 'send'))
    session.key('ctrl', 'l')
    row = 'thread:' + thread
    listed = session.wait('Ctrl+L lists the completed thread', lambda: (v := session.agent_view())
                          and v['state']['list_view'] and stub.control(v, row) and v)
    session.check('an ordinary question still starts at home without a project',
                  any(t['thread'] == thread and t.get('cwd') == stub.home and not t.get('project')
                      and not t.get('project_choices') for t in listed['state']['threads']))
    listing = frame(session, '07-list', previous=answer)
    stub.click_control(row, click=session.click)
    opened = session.wait('clicking the row opens the answer',
                          lambda: (v := session.agent_view()) and completed(v) and v)
    session.check('the same thread reopens with its original message and answer',
                  opened['state']['thread'] == thread and opened['state']['turns'][0]['message'] == DRAFT
                  and opened['state']['turns'][0]['answer'] == turn['answer'])
    frame(session, '08-reopened', previous=listing)


def first_messages(requests):
    return [request for request in requests if request.get('has_tools') and request.get('tool_output') is None]


def separate_starts(requests, messages):
    starts = [r for r in first_messages(requests) if any(m in r['prompt'] for m in messages)]
    return (len(starts) == len(messages)
            and all(sum(m in r['prompt'] for m in messages) == 1 for r in starts)
            and all(sum(m in r['prompt'] for r in starts) == 1 for m in messages))


def project_turn(view, message, folder, project):
    state = view['state']
    turns = state['turns']
    return (len(turns) == 1 and turns[0]['message'] == message and not view['draft']
            and turns[0]['state']['kind'] == 'done' and f'PROJECT_PWD={folder}' in turns[0]['answer'].splitlines()
            and any(t['thread'] == state['thread'] and t.get('cwd') == folder and t.get('project') == project
                    for t in state['threads']))


def exercise_project_starts(stub, terminal):
    session = stub.session
    root = stub.tmp + '/Folders'
    repo = root + '/CrowbarOS'
    book = root + '/Manuscript'
    other = root + '/other/Manuscript'
    catalog = saved_projects(stub.lever_surface({'op': 'projects'})['projects'])
    project = catalog[repo][0]
    plus = 'new-thread-in:' + project
    stub.write_opencode_cfg(include_spare=True, folder=repo)
    session.key(*AGENT_SUMMON)
    home_thread = session.wait('the drawer returns to the home thread',
                               lambda: (v := session.agent_view()) and completed(v) and v['state']['thread'])

    def click(control):
        stub.click_control(control, click=session.click)

    def listing():
        session.key('ctrl', 'l')
        return session.wait('the folded repository has its own New thread button',
                            lambda: (v := session.agent_view()) and v['state']['list_view']
                            and stub.control(v, plus) and not stub.control(v, 'project-details:' + project) and v)

    def draft(folder, text='', models=()):
        return session.wait('the draft keeps its message and shows the destination and its Models',
                            lambda: (v := session.agent_view()) and stub.control(v, 'draft-destination')
                            and v['state'].get('cwd') == folder and v['draft'] == text and not v['state']['turns']
                            and not v['state'].get('thread') and not v['state']['list_view']
                            and (not models or {m['id'] for m in v['state']['models']} == set(models)) and v,
                            timeout=45)

    def select(path, query, models=()):
        session.key('ctrl', 'shift', 'p')
        item = 'destination:' + catalog[path][0]
        session.wait('the destination picker opens', lambda: stub.control(session.agent_view(), item))
        session.type(query)
        session.wait('the search singles out the destination',
                     lambda: [c['id'] for c in session.agent_view()['controls']
                              if c['id'].startswith('destination:')] == [item])
        session.key('ret')
        draft(path, anchor, models)

    def review_missing_folder():
        click('recover-draft-folder')
        session.wait('the draft offers the three folder recovery actions',
                     lambda: (v := session.agent_view()) and v['draft'] == anchor and v['state']['cwd'] == other
                     and all(stub.control(v, c) for c in ('confirm-recovery', 'locate-folder', 'change-folder')))

    def send(message):
        session.key('ret')
        return session.wait('the first turn contains just its own message',
                            lambda: (v := session.agent_view()) and not v['draft'] and len(v['state']['turns']) == 1
                            and v['state']['turns'][0]['message'] == message and v['state']['thread'], timeout=45)

    def finish(tid, message):
        view = stub.finish_pwd_turn(tid, repo, message, first=True, click=session.click)
        session.check('the first harness turn ran in the repository and kept its own history',
                      project_turn(view, message, repo, project))
        return view

    offers = ('stub/stub-1', 'spare/spare-1')
    listing()
    folded = frame(session, '10-folded')
    checkout = stub.home + '/Projects/Reading'
    click('new-thread-in:' + catalog[checkout][0])
    fresh = draft(checkout)
    session.check('the cloned project opens an empty draft without sending or creating a thread',
                  [t['thread'] for t in fresh['state']['threads']] == [home_thread]
                  and len(first_messages(stub.stub_requests())) == 1)
    frame(session, '10a-checkout', previous=folded)
    listing()
    click(plus)
    draft(repo)
    session.type('/model spare')
    session.wait('only the repository offers Spare One',
                 lambda: stub.listed(session.agent_view()).get('items') == ['choice:spare/spare-1'])
    session.key('ret')
    session.wait('the repository offers effort levels for the chosen Model',
                 lambda: (v := session.agent_view()) and v['draft'] == '/effort '
                 and v['state']['pending_model'] == 'spare/spare-1'
                 and 'choice:high' in stub.listed(v).get('items', []))
    session.type('high')
    session.wait('only High matches', lambda: stub.listed(session.agent_view()).get('items') == ['choice:high'])
    session.key('ret')
    session.wait('the draft uses the explicit Model and effort',
                 lambda: (v := session.agent_view()) and not v['draft'] and v['state']['pending_effort'] == 'high'
                 and v['state']['pending_model'] == 'spare/spare-1')
    anchor = 'project-hold original'
    session.type(anchor)
    draft(repo, anchor, offers)
    ready = frame(session, '11-project', previous=folded)
    select(book, 'folders/manuscript', ('stub/stub-1',))
    session.key('ret')
    session.wait('the incompatible Model is named before sending',
                 lambda: 'spare/spare-1' in (session.agent_view()['state'].get('error') or ''))
    draft(book, anchor)
    incompatible = frame(session, '12-model', previous=ready)
    select(other, 'other/manuscript', ('stub/stub-1',))
    session.run(f'mv {other} {other}.away')
    try:
        session.wait('the missing project leaves the list but the draft keeps its folder',
                     lambda: (v := session.agent_view()) and v['state']['cwd'] == other and v['draft'] == anchor
                     and all(p['id'] != catalog[other][0] for p in v['projects']) and stub.control(v, 'recover-draft-folder'))
        session.key('ret')
        session.wait('the missing project folder prevents sending',
                     lambda: 'folder' in (session.agent_view()['state'].get('error') or '').lower())
        draft(other, anchor)
        unavailable = frame(session, '13-unavailable', previous=incompatible)
        review_missing_folder()
        review = frame(session, '13a-recover', previous=unavailable, min_canvas=0.2)
        session.key('esc')
        session.check('Escape returns to the missing folder and the same draft',
                      bool(stub.control(draft(other, anchor), 'recover-draft-folder')))
        review_missing_folder()
    finally:
        session.run(f'mv {other}.away {other}')
    click('confirm-recovery')
    session.wait('the same project returns at its original path',
                 lambda: any(p['id'] == catalog[other][0] and p['primary'] == other for p in session.agent_view()['projects']))
    restored = draft(other, anchor, ('stub/stub-1',))
    session.check('recovering the folder clears the folder warning and keeps the unsent message and Model',
                  restored['state'].get('pending_model') == 'spare/spare-1'
                  and not restored['state'].get('error') and not restored['state'].get('modes_error')
                  and not stub.control(restored, 'recover-draft-folder'))
    frame(session, '13b-returned', previous=review)
    session.key('ret')
    session.wait('Enter checks the restored folder and names the unavailable Model',
                 lambda: 'spare/spare-1' in (session.agent_view()['state'].get('error') or ''))
    draft(other, anchor, ('stub/stub-1',))
    frame(session, '13c-rechecked', previous=unavailable)
    session.check('no refusal starts a thread or sends the draft elsewhere',
                  len(first_messages(stub.stub_requests())) == 1 and len(session.agent_view()['state']['threads']) == 1)
    select(repo, 'folders/crowbaros', offers)
    original = send(anchor)
    session.wait('the repository Model holds the original turn open',
                 lambda: any(anchor in r['prompt'] and r['model'] == 'spare-1' and r.get('effort') == 'high'
                             and r['decision'] == 'tool_call' for r in first_messages(stub.stub_requests())), timeout=45)
    frame(session, '14-working')
    messages = {original: anchor}

    def activate_folded(view, offset):
        session.check('the folded repository offers its running thread beside New thread',
                      bool(stub.control(view, 'project-working:' + project)))
        position = next(i for i, p in enumerate(view['projects']) if p['id'] == project)
        for _ in range(2 * position + offset):
            session.key('down')
        session.key('ret')

    try:
        activate_folded(listing(), 1)
        session.wait('the folded working count opens the original thread with Stop',
                     lambda: (v := session.agent_view()) and not v['state']['list_view']
                     and v['state']['thread'] == original and stub.control(v, 'stop'))
        for index in range(3):
            view = listing()
            if index == 0:
                activate_folded(view, 2)
            else:
                click(plus)
            draft(repo)
            message = f'project-pwd-check child-{index}'
            session.type(message)
            draft(repo, message)
            tid = send(message)
            done = finish(tid, message)
            session.check('the original is still working as a separate thread finishes',
                          tid not in messages and any(t['thread'] == original and t.get('working')
                                                      for t in done['state']['threads']))
            messages[tid] = message
        folded = listing()
        session.check('the folded heading hides its threads without hiding Stop all',
                      not stub.control(folded, 'thread:' + original) and stub.control(folded, 'stop-all'))
        frame(session, '15-concurrent', min_canvas=0.30)
        click('project-disclosure:' + project)
        expanded = session.wait('the heading reveals all four independent threads and the original Stop',
                                lambda: (v := session.agent_view()) and stub.control(v, 'stop-thread:' + original)
                                and all(stub.control(v, 'thread:' + tid) for tid in messages) and v)
        row = stub.control(expanded, 'thread:' + original)
        stop = stub.control(expanded, 'stop-thread:' + original)
        details = stub.control(expanded, 'thread-details:' + original)
        session.check('the compact row leaves room for Stop and details',
                      row['h'] <= 32 and row['x'] + row['w'] <= stop['x']
                      and details and stop['x'] + stop['w'] <= details['x'])
        click('thread-details:' + original)
        frame(session, '15a-expanded', min_canvas=0.24)
        click('thread-details:' + original)
        click('thread:' + original)
        session.wait('the original turn is still active',
                     lambda: (v := session.agent_view()) and v['state']['thread'] == original and stub.control(v, 'stop'))
    finally:
        session.run(f'touch {stub.tmp}/project-release')
    finish(original, anchor)
    session.check('all four starts reached the Model once each with separate messages',
                  separate_starts(stub.stub_requests(), messages.values()))
    frame(session, '16-complete')
    session.key('ctrl', 'l')
    session.wait('the project remains expanded on returning to the list',
                 lambda: stub.control(session.agent_view(), 'project-details:' + project))
    click('project-disclosure:' + project)
    listing()
    click('new-thread')
    draft(None, models=('stub/stub-1',))
    frame(session, '17-no-project')
    click('close')
    session.wait('the terminal has the keyboard', lambda: not session.agent_view()['drawer_up']
                 and session.snapshot()['active']['address'] == terminal)
    for label, folder, membership in [('home', stub.home, None), ('subfolder', repo + '/src/ui', project)]:
        prompt = 'terminal-' + label
        out = stub.tmp + '/' + prompt
        before = {t['thread'] for t in session.agent_view()['state']['threads']}
        session.as_app('sh -c ' + shlex.quote(f'cd {folder} && crowbar-agent {prompt}'), out)
        session.wait('the terminal gets its own scripted reply',
                     lambda: (text := session.guest.ssh(f'cat {out}', check=False).stdout)
                     and 'Stub (' in text and prompt in text, timeout=45)
        session.wait('the terminal start keeps its exact directory and matching project',
                     lambda: any(t['thread'] not in before and t.get('cwd') == folder and t.get('project') == membership
                                 and not t.get('project_choices') for t in session.agent_view()['state']['threads']))
    frame(session, '18-closed', terminal=terminal)


def waiting_links(view):
    return [request['link'] for row in view['state']['threads'] if row.get('waiting') and not row.get('archived')
            for request in row.get('pending', []) if request['link']['thread'] == row['thread']]


def waiting_control(link):
    kind = 'share' if link.get('share') else 'request'
    return f"waiting:{link['thread']}:{link['turn']}:{kind}:{link['request']}"


def exercise_project_requests(stub, terminal):
    session = stub.session
    root = stub.tmp + '/Folders'
    repo = root + '/CrowbarOS'
    book = root + '/Manuscript'
    catalog = saved_projects(stub.lever_surface({'op': 'projects'})['projects'])

    def click(control):
        stub.click_control(control, click=session.click)

    def send(folder, chapter):
        message = 'project-request ' + chapter
        project = catalog[folder][0]
        sent = stub.lever_surface({'op': 'send', 'cwd': folder, 'project': project, 'text': message,
                                   'model': 'stub/stub-1', 'mode': 'ask-first'})
        session.check('Lever started a separate Ask first thread', sent.get('reply') == 'sent')
        thread = sent['thread']

        def waiting():
            view = session.agent_view()
            rows = [t for t in view['state']['threads'] if t['thread'] == thread and t.get('project') == project
                    and t['cwd'] == folder and t.get('waiting')]
            links = [link for link in waiting_links(view) if link['thread'] == thread]
            return rows and len(links) == 1 and links[0]

        return session.wait('the new thread asks for its chapter check', waiting, timeout=45)

    def in_draft(text):
        return session.wait('the original draft has the keyboard and keeps its text',
                            lambda: (v := session.agent_view()) and v['drawer_up'] and stub.control(v, 'send')
                            and not v['state'].get('thread') and not v['state']['list_view'] and v['draft'] == text and v)

    def at_request(link):
        return session.wait('only the selected owner opens at its own command',
                            lambda: (v := session.agent_view()) and v['state'].get('thread') == link['thread']
                            and not stub.control(v, 'close-waiting') and stub.control(v, 'request-back')
                            and (request := stub.waiting_request(v)) and request['request'] == link['request']
                            and request['detail'] == 'echo PROJECT_REQUEST_OK'
                            and stub.control(v, 'answer:' + link['request'] + ':once') and v)

    def choices(first, second):
        return session.wait('both requests have separate controls in the chooser',
                            lambda: (v := session.agent_view()) and stub.control(v, 'close-waiting')
                            and all(stub.control(v, waiting_control(link)) for link in (first, second)) and v)

    def has_request(summary, link):
        origin = f"Thread {link['thread']} · Turn {link['turn']} · request {link['request']}"
        return origin in summary and 'crowbar-agent --resume ' + link['thread'] in summary

    first = send(repo, 'first')
    second = send(book, 'second')
    hidden = session.agent_view()
    session.check('two requests in folded work leave the drawer down and the terminal focused',
                  first['thread'] != second['thread'] and len(waiting_links(hidden)) == 2
                  and hidden['state']['mark'] == 'waiting' and not hidden['drawer_up']
                  and session.snapshot()['active']['address'] == terminal)
    summary = stub.crowbar_agent('decisions')
    session.check('the terminal distinguishes both projects without showing the command',
                  summary.count('Waiting for an answer') == 2 and 'PROJECT_REQUEST_OK' not in summary
                  and all(catalog[path][0] in summary for path in (repo, book))
                  and all(has_request(summary, link) for link in (first, second)))
    frame(session, '19-waiting-away', terminal=terminal)
    preview_activity(session, terminal)
    session.key(*AGENT_SUMMON)
    session.wait('the drawer opens by request', lambda: session.agent_view()['drawer_up'])
    session.key('ctrl', 'n')
    in_draft('')
    text = 'Keep these notes'
    session.type(text)
    in_draft(text)
    session.key('ctrl', 'l')
    listed = session.wait('the list offers both folded project counts, the global count and Stop all',
                          lambda: (v := session.agent_view()) and v['state']['list_view']
                          and stub.control(v, 'waiting') and stub.control(v, 'stop-all')
                          and all(stub.control(v, 'project-waiting:' + catalog[path][0])
                                  for path in (repo, book)) and v)
    session.check('neither project had to unfold to reveal its waiting work',
                  len(waiting_links(listed)) == 2 and not any(stub.control(listed, 'thread:' + link['thread'])
                                                              for link in (first, second)))
    folded = frame(session, '20-folded-requests', min_canvas=0.28)
    click('waiting')
    choices(first, second)
    frame(session, '21-choose-request', previous=folded, dialog_control='close-waiting')
    click(waiting_control(second))
    at_request(second)
    frame(session, '22-selected-request', min_canvas=0.24)
    click('answer:' + second['request'] + ':once')
    answered = session.wait('only the chosen chapter check finishes',
                            lambda: (v := session.agent_view()) and v['state'].get('thread') == second['thread']
                            and len(v['state']['turns']) == 1 and (turn := v['state']['turns'][0])
                            and turn['state']['kind'] == 'done' and waiting_links(v) == [first] and turn, timeout=45)
    session.check('the selected thread alone has the command result',
                  answered['message'] == 'project-request second' and 'PROJECT_REQUEST_OK' in answered['answer']
                  and sum('PROJECT_REQUEST_OK' in (entry.get('tool_output') or '')
                          for entry in stub.stub_requests()) == 1)
    summary = stub.crowbar_agent('decisions')
    session.check('the answered request disappears once and the other project still waits',
                  summary.count('Waiting for an answer') == 1 and has_request(summary, first)
                  and f"Thread {second['thread']} ·" not in summary)
    click('request-back')
    in_draft(text)
    session.type(' here')
    text += ' here'
    in_draft(text)
    session.key('ctrl', 'shift', 'l')
    at_request(first)
    frame(session, '23-one-request', min_canvas=0.24)
    session.key('alt', 'left')
    in_draft(text)
    withdrawn = send(book, 'withdrawn')
    session.key('ctrl', 'shift', 'l')
    picker = choices(first, withdrawn)
    target = stub.control(picker, waiting_control(withdrawn))
    session.key('home' if target['y'] < stub.control(picker, waiting_control(first))['y'] else 'end')
    selected = frame(session, '24-before-withdrawal', dialog_control='close-waiting')
    stopped = stub.lever_surface({'op': 'stop', 'thread': withdrawn['thread'], 'turn': withdrawn['turn']})
    session.check('Lever accepted Stop for the selected request', stopped.get('reply') == 'ok')
    session.wait('withdrawal leaves the same chooser open and the other request waiting',
                 lambda: (v := session.agent_view()) and waiting_links(v) == [first]
                 and stub.control(v, waiting_control(withdrawn)) and stub.control(v, 'close-waiting'))
    session.key('ret')
    frame(session, '25-withdrawn', previous=selected, dialog_control='close-waiting')
    choices(first, withdrawn)
    session.key('esc')
    in_draft(text)
    session.type(' too')
    in_draft(text + ' too')
    frame(session, '26-returned')
    session.key('ctrl', 'l')
    click('project-disclosure:' + catalog[repo][0])
    click('stop-thread:' + first['thread'])
    session.wait('Stop in the list ends the remaining thread without opening it',
                 lambda: (v := session.agent_view()) and v['state']['list_view'] and not waiting_links(v)
                 and not stub.control(v, 'waiting') and not stub.control(v, 'stop-thread:' + first['thread'])
                 and any(t['thread'] == first['thread'] and t['state'] == 'stopped' for t in v['state']['threads']))
    session.check('the withdrawn requests are gone in the terminal',
                  'No decisions waiting.' in stub.crowbar_agent('decisions'))
    frame(session, '27-stopped', min_canvas=0.28)
    click('close')
    session.wait('the terminal regains focus after the last request',
                 lambda: not session.agent_view()['drawer_up'] and session.snapshot()['active']['address'] == terminal)
    frame(session, '28-closed', terminal=terminal)
    finish_under_pointer(stub, lambda: send(repo, 'last'))


def exercise_private_requests(stub, terminal):
    session = stub.session

    def click(control):
        stub.click_control(control, click=session.click)

    def private(view):
        return all(sample not in json.dumps(view) for sample in PRIVATE_INPUTS)

    def open_request(rule):
        sent = stub.lever_surface({'op': 'send', 'text': rule['match'], 'model': 'stub/stub-1', 'mode': 'ask-first'})
        session.check('Lever started the private request in Ask first', sent.get('reply') == 'sent')
        thread = sent['thread']

        def waiting():
            view = session.agent_view()
            links = waiting_links(view)
            return (view['state']['mark'] == 'waiting' and len(links) == 1 and links[0]['thread'] == thread
                    and links[0]['request'])

        request = session.wait('the mark and Waiting for you include the private request', waiting, timeout=45)
        summary = stub.crowbar_agent('decisions')
        form = rule['tool_call']['arguments']
        session.check('the private request has a destination without exposing the label or reason',
                      'Private input' in summary and request in summary and thread in summary
                      and form['label'] not in summary and form['reason'] not in summary)
        if not session.agent_view()['drawer_up']:
            session.key(*AGENT_SUMMON)
            session.wait('the drawer opens for the private request', lambda: session.agent_view()['drawer_up'])
        session.key('ctrl', 'shift', 'l')
        session.wait('the shortcut reaches the private fields in the right thread',
                     lambda: (v := session.agent_view()) and v['state'].get('thread') == thread
                     and stub.control(v, 'secret-field:' + request + ':0') and stub.control(v, 'secret-submit:' + request)
                     and stub.control(v, 'secret-decline:' + request))
        return thread, request

    def settled(thread, request, outcome, stage, *, interrupted=False):
        view = session.wait('the card settles with a private receipt',
                            lambda: (v := session.agent_view()) and v['state'].get('thread') == thread
                            and not waiting_links(v) and v['state']['turns'][0]['state']['kind'] == 'done'
                            and not stub.control(v, 'secret-submit:' + request) and v, timeout=45)
        receipts = [r for r in view['state']['turns'][0]['requests'] if r['request'] == request]
        session.check('the receipt, drawer and scripted Model contain no supplied input',
                      len(receipts) == 1 and receipts[0].get('answer') == outcome and 'secret' not in receipts[0]
                      and private(view) and not any(r.get('forbidden_found') for r in stub.stub_requests()))
        if interrupted:
            session.type(PRIVATE_INPUTS[2])
            after = session.agent_view()
            session.check('typing after an interrupted private answer stays out of chat',
                          after['draft'] == '' and private(after))
        frame(session, stage, min_canvas=0.24)

    paper = CANVAS['warm-paper']
    page = f'<title>Reading list</title><body style="background:rgb{paper}"><h1>Reading list</h1>'
    session.run(f"mkdir -p {stub.tmp}/local-site && "
                f"echo {shlex.quote(page)} > {stub.tmp}/local-site/index.html\n"
                f"setsid -f timeout 90 python3 -m http.server 18634 --bind 127.0.0.1 "
                f"--directory {stub.tmp}/local-site </dev/null >{stub.tmp}/web.log 2>&1")
    thread, request = open_request(PRIVATE_REQUESTS[0])
    session.check('the sign-in link and per-field reveal buttons match the form',
                  all(stub.control(session.agent_view(), control) for control in
                      ('secret-open:' + request, 'secret-reveal:' + request + ':1', 'secret-reveal:' + request + ':2'))
                  and not stub.control(session.agent_view(), 'secret-reveal:' + request + ':0'))
    frame(session, '29-private-fields', min_canvas=0.20)
    click('secret-open:' + request)
    browser = session.wait('the local reading list opens in the default browser',
                           lambda: next((c for c in session.snapshot()['clients']
                                         if c['title'] == 'Reading list - Chromium'), None), timeout=45)
    session.check("the link opens in the person's workspace outside a thread",
                  not browser.get('thread') and browser['workspace']['id'] != 0)
    session.wait('Chromium paints the local reading list',
                 lambda: like(session.pixel('drawer-29a-browser', 240, 250), paper), timeout=15)
    session.click(240, 250)
    session.wait('Chromium takes focus', lambda: session.snapshot()['active']['address'] == browser['address'])
    session.key('ctrl', 'w')
    session.wait('the reading list closes',
                 lambda: all(c['address'] != browser['address'] for c in session.snapshot()['clients']))
    if not session.agent_view()['drawer_up']:
        session.key(*AGENT_SUMMON)
    session.wait('the private fields remain available after opening the link',
                 lambda: (v := session.agent_view()) and v['drawer_up'] and stub.control(v, 'secret-submit:' + request))
    click('secret-field:' + request + ':0')
    session.type(PRIVATE_INPUTS[0])
    session.key('tab')
    session.type(PRIVATE_INPUTS[1])
    masked = frame(session, '30-masked', min_canvas=0.20)
    session.key('tab')
    session.key('spc')
    frame(session, '31-revealed', previous=masked, min_canvas=0.20)
    session.check('revealing a field keeps its text out of the drawer state', private(session.agent_view()))
    session.key('spc')
    session.key('tab')
    session.key('ret')
    settled(thread, request, 'provided', '32-provided')
    click('request-back')
    thread, request = open_request(PRIVATE_REQUESTS[1])
    click('secret-field:' + request + ':0')
    session.type(PRIVATE_INPUTS[1])
    frame(session, '33-pairing', min_canvas=0.24)
    session.key('esc')
    settled(thread, request, 'declined', '34-declined')
    click('request-back')
    thread, request = open_request(PRIVATE_REQUESTS[1])
    click('secret-field:' + request + ':0')
    session.type(PRIVATE_INPUTS[1])
    reply = stub.lever_surface({'op': 'answer-secret', 'thread': thread, 'request': request, 'values': None})
    session.check('a different client can decline while the drawer is editing', reply.get('reply') == 'ok')
    settled(thread, request, 'declined', '35-other-client', interrupted=True)
    click('request-back')
    thread, request = open_request(PRIVATE_REQUESTS[2])
    click('secret-field:' + request + ':0')
    session.type(PRIVATE_INPUTS[1])
    session.wait('the private request stays open after the tool and the first turn finish',
                 lambda: (v := session.agent_view()) and v['state']['turns'][0]['state']['kind'] == 'done'
                 and stub.control(v, 'secret-submit:' + request) and waiting_links(v), timeout=45)
    frame(session, '36-still-open', min_canvas=0.24)
    session.key('ret')
    session.wait('submitting late starts one follow-up turn',
                 lambda: (turns := session.agent_view()['state']['turns']) and len(turns) == 2
                 and turns[1]['state']['kind'] == 'done' and 'The reading list is ready.' in turns[1]['answer'],
                 timeout=45)
    settled(thread, request, 'provided', '36a-provided')
    click('close')
    session.wait('the terminal regains focus after private input',
                 lambda: not session.agent_view()['drawer_up'] and session.snapshot()['active']['address'] == terminal)
    frame(session, '37-closed', terminal=terminal)
