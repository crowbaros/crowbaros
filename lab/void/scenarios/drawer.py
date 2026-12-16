from desktop_session import AGENT_TERMINAL_SETUP, canvas_fraction, drawer_reached_lever_idle, frames_differ
import guest
from scenarios.agent_threads import StubModelSession


DRAFT = 'please\nshow-markdown'


def frame(session, stage, *, previous=None, terminal=None, min_canvas=0.50):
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
        if not visible or (previous is not None and not frames_differ(previous, right, channels=1500)):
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
    folders = frame(session, '01d-folders', previous=folder)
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

    def review(remote, destination=None):
        click('project-clone-remote')
        session.key('ctrl', 'a')
        session.type(remote)
        if destination:
            session.key('tab')
            session.key('ctrl', 'a')
            session.type(destination)
        session.key('ret')
        wait_control('project-clone-confirm')

    def unchanged(reason):
        view = wait_control('project-clone-error')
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
    unchanged('cancelling the running clone leaves no folder or project')
    cancelled = frame(session, '01f1-cancelled', previous=listing, min_canvas=0.32)
    review(repo, root + '/Occupied')
    click('project-clone-confirm')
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
    opened = frame(session, '01f5-cloned', previous=preview)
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
    restored = frame(session, '01g-restored', previous=opened)
    click('project-close')
    wait_control('open-lever-settings')
    return restored


def run(session):
    with StubModelSession(session, seed_clipboard=False) as stub:
        exercise(stub)


def exercise(stub):
    session = stub.session
    session.key('meta_l', 'ret')
    terminal = session.wait('Super+Enter focuses foot',
                            lambda: (a := session.snapshot()['active']) and a['class'] == 'foot' and a['address'])
    session.type(AGENT_TERMINAL_SETUP)
    session.key('ret')
    session.key('meta_l', 'spc')
    first = session.wait('the first summon reaches idle Lever',
                         lambda: (v := session.agent_view()) and drawer_reached_lever_idle(v)
                         and stub.control(v, 'open-lever-settings') and v)
    session.check('the first summon offers Lever Settings without a composer',
                  first['state'].get('models_chosen') is False and not stub.control(first, 'send'))
    card = exercise_projects(stub, frame(session, '01-first'))

    stub.write_opencode_cfg(include_spare=False)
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

    session.key('meta_l', 'spc')
    put_away('04-away')
    session.key('meta_l', 'spc')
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
