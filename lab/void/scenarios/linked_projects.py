from contextlib import contextmanager
import json
from pathlib import Path
import shlex

from scenarios import drafts, drawer, linked_owner, side


ORIGINAL = 'Local plan'
DRAFT = 'Keep these notes'
FIRST = 'Study the lighthouse'
NEXT = 'Check the ending'


def owned(record, folder, messages):
    turns = record.get('turns', [])
    return (record.get('cwd') == folder and record.get('instance') == 'fixture'
            and [turn['message'] for turn in turns] == messages
            and all(turn['state'] == 'done' for turn in turns))


@contextmanager
def owner(stub, *, threads=False, tasks=False):
    session = stub.session
    root = stub.tmp + '/Writer'
    script = stub.tmp + '/owner.py'
    route = 'threads' if threads else 'project'
    session.guest.ssh(f'cat > {shlex.quote(script)} && chmod 644 {shlex.quote(script)}',
                      input=Path(linked_owner.__file__).read_text())
    session.python(f"""
from pathlib import Path
import shutil, subprocess
root = Path({root!r})
root.mkdir(mode=0o700)
if {tasks!r}:
    (root / 'tasks').touch()
shutil.copyfile(root.parent / 'codex_stub.py', root / 'codex_stub.py')
(root / 'settings.json').write_text({json.dumps(side.settings(root))!r})
(root / 'settings.json').chmod(0o600)
with (root / 'log').open('w') as log:
    subprocess.Popen(['python3', {script!r}, str(root), {side.PERSON!r}, {route!r}], cwd=root, stdin=subprocess.DEVNULL,
                     stdout=log, stderr=log, start_new_session=True)
""", stub.person)

    def exists(file):
        return session.guest.ssh('test -f ' + shlex.quote(root + '/' + file), check=False).returncode == 0

    try:
        session.wait('the two disposable services open the requested loopback route', lambda: exists('ready'))
        yield json.loads(side.read(stub, 'Writer/ready'))
    finally:
        side.fixture_file(stub, 'Writer/disconnect', '')
        if tasks:
            for key in ('reconnect', 'disconnect-stop', 'follow-up'):
                side.fixture_file(stub, 'Writer/' + key, '')
        side.fixture_file(stub, 'Writer/finish', '')
        session.wait('the disposable owner exits', lambda: exists('finished'))


def start(stub, *, conversation=False):
    session = stub.session
    folder = stub.tmp + '/Book'
    session.python(f"""
import subprocess
subprocess.run(['git', 'init', '-q', {folder!r}], check=True)
subprocess.run(['git', '-C', {folder!r}, 'remote', 'add', 'origin', 'git@example.org:books/story.git'], check=True)
""", stub.person)
    project = side.person(stub, op='open-project', path=folder)['project']
    if conversation:
        side.person(stub, op='models', instance='fixture', cwd=folder)
        local = side.person(stub, op='send', project=project, cwd=folder, conversation=project,
                            draft_key='first', mode='unrestricted', text=ORIGINAL, instance='fixture')['thread']
    else:
        local = side.person(stub, op='launch-thread', project=project, message=ORIGINAL, instance='fixture')['thread_id']
    session.wait('the local project has its own completed thread',
                 lambda: any(row['thread'] == local and row.get('project') == project and row['state'] == 'done'
                             for row in session.agent_view()['state']['threads']))
    if not session.agent_view()['state']['list_view']:
        session.key('ctrl', 'l')
    if conversation:
        stub.click_control('project-heading:' + project, click=session.click)
    else:
        if not stub.control(session.agent_view(), 'thread:' + local):
            drawer.expand_project(stub, project)
        stub.click_control('thread:' + local, click=session.click)
    session.wait('the original local thread opens', lambda: side.visible(session.agent_view(), local))
    if conversation:
        send = session.wait('the conversation is ready for a draft', lambda: stub.control(session.agent_view(), 'send'))
        session.click(send['x'] - 224, send['y'] - 52)
    session.type(DRAFT)
    session.wait('the local draft is ready', lambda: session.agent_view()['draft'] == DRAFT)
    return project, local


def fresh(stub):
    drafts.open_drawer(stub.session)
    fleet = side.person(stub, op='fleet', action='list')
    if fleet.get('local') or fleet.get('pairs'):
        raise RuntimeError('Use a new disposable guest without a fleet identity')


def run(session):
    with side.scripted_codex(session) as stub:
        fresh(stub)
        project, original = start(stub)
        with owner(stub) as remote:
            exercise(stub, project, original, remote)


def exercise(stub, project, original, remote):
    session = stub.session
    machine = remote['machine']
    path = stub.tmp + '/Writer/runtime/crowbar-lever/person'

    def there(**request):
        return session.ask_framed(path, request, user=stub.person, timeout=30)

    def present(control):
        def ready():
            view = session.agent_view()
            return (side.visible(view, original) and view['draft'] == DRAFT and not stub.control(view, 'linked-busy')
                    and stub.control(view, control))
        session.wait('the original draft stays in place at ' + control, ready)

    def click(control):
        present(control)
        stub.click_control(control, click=session.click)

    def frame(stage):
        drawer.frame(session, 'linked-' + stage, min_canvas=0.15)

    session.key('ctrl', 'shift', 'p')
    present('project-machines')
    session.key('alt', 'm')
    click('linked-address:' + machine)
    present('linked-address')
    session.type(remote['address'])
    session.key('ret')
    present('linked-link')
    frame('01-folders')
    click('linked-link')
    present('linked-visit:' + machine)
    frame('02-machines')
    session.check('linking alone starts no work', not there(op='list')['threads'])
    click('linked-visit:' + machine)
    click('linked-new')
    present('linked-message')
    session.type(FIRST)
    frame('03-destination')
    side.fixture_file(stub, 'Writer/hold-open', '')
    try:
        session.key('ctrl', 'ret')
        thread = session.wait('only the owner starts the requested thread',
                              lambda: (rows := there(op='list')['threads']) and len(rows) == 1 and rows[0]['thread'])
        present('linked-stop')
        session.check('the owner is still working', there(op='resume', thread=thread)['turns'][0]['state'] == 'working')
        frame('03-working')
    finally:
        side.fixture_file(stub, 'Writer/hold-open')
    session.wait('the owner records the first turn', lambda: owned(there(op='resume', thread=thread), remote['folder'], [FIRST]))
    click('linked-refresh')
    present('linked-reply')
    frame('04-owner')
    click('linked-reply')
    present('linked-message')
    session.type(NEXT)
    click('linked-send')
    session.wait('the same owner records the reply', lambda: owned(there(op='resume', thread=thread), remote['folder'], [FIRST, NEXT]))
    click('linked-refresh')
    present('linked-reply')
    frame('05-reply')
    session.key('esc')
    present('linked-query')
    session.type('ending')
    session.key('ret')
    present('linked-open:' + thread)
    frame('06-search')
    click('linked-open:' + thread)
    present('linked-reply')
    session.key('esc')
    present('linked-query')
    side.fixture_file(stub, 'Writer/disconnect', '')
    session.wait('the owner closes just the project route',
                 lambda: session.guest.ssh('test -f ' + shlex.quote(stub.tmp + '/Writer/offline'), check=False).returncode == 0)
    click('linked-search')
    present('linked-error')
    frame('07-incomplete')
    session.key('esc')
    click('linked-unlink:' + machine)
    click('linked-confirm-unlink')
    present('linked-address:' + machine)
    click('project-close')
    session.wait('the local message box still has the draft',
                 lambda: (v := session.agent_view()) and side.visible(v, original) and v['draft'] == DRAFT
                 and not stub.control(v, 'project-close'))
    frame('08-back')
    session.check('the local project has no link', not side.person(stub, op='linked-project', action='links', local=project)['links'])
    session.check('the visitor kept only its own history',
                  [row['thread'] for row in side.person(stub, op='list')['threads']] == [original]
                  and [turn['message'] for turn in side.record(stub, original)['turns']] == [ORIGINAL])
    session.check('unlinking preserved the owner’s thread and both turns',
                  owned(there(op='resume', thread=thread), remote['folder'], [FIRST, NEXT]))
