import shlex

from scenarios import drafts, drawer, linked_projects, side


MESSAGE = 'Choose the heading'
REMOTE = 'Check the ending'


def received(record, source):
    return (record.get('thread') not in (None, source) and record.get('mode') == 'choose-access'
            and record.get('project') is None and record.get('instance') == 'fixture'
            and [(turn['message'], turn['state']) for turn in record.get('turns', [])] == [(MESSAGE, 'done')])


def run(session):
    with side.scripted_codex(session) as stub:
        drafts.open_drawer(session)
        fleet = side.person(stub, op='fleet', action='list')
        if fleet.get('local') or fleet.get('pairs'):
            raise RuntimeError('Use a new disposable guest without a fleet identity')
        _, original = linked_projects.start(stub)
        local = side.send(stub, MESSAGE)
        with linked_projects.owner(stub, threads=True) as remote:
            exercise(stub, original, local, remote)


def exercise(stub, original, local, remote):
    session = stub.session
    machine = remote['machine']
    path = stub.tmp + '/Writer/runtime/crowbar-lever/person'

    def there(**request):
        return session.ask_framed(path, request, user=stub.person, timeout=30)

    def present(control):
        def visible():
            view = session.agent_view()
            return (side.visible(view, original) and view['draft'] == linked_projects.DRAFT
                    and stub.control(view, control))
        session.wait('the local draft remains with ' + control, visible)

    def click(control):
        present(control)
        stub.click_control(control, click=session.click)

    def frame(name, control):
        present(control)
        drawer.frame(session, 'paired-' + name, dialog_control=control)

    def local_only():
        return (any(row['thread'] == local and not row.get('archived')
                    for row in side.person(stub, op='list')['threads'])
                and [row['thread'] for row in there(op='list')['threads']] == [first]
                and [turn['message'] for turn in side.record(stub, local)['turns']] == [MESSAGE])

    first = there(op='launch-thread', project=remote['project'], message=REMOTE, instance='fixture')['thread_id']
    session.wait('Writer finishes a project thread', lambda: linked_projects.owned(
        there(op='resume', thread=first), remote['folder'], [REMOTE]))
    session.check('pairing keeps the two owners', local_only())
    session.key('alt', 't')
    frame('01-owners', 'paired-address:' + machine)
    click('paired-address:' + machine)
    present('paired-input')
    session.type(remote['address'])
    session.key('ret')
    present('paired-online:' + machine)
    frame('02-online', 'paired-read:' + machine + ':' + first)
    click('paired-read:' + machine + ':' + first)
    frame('03-read', 'paired-latest')
    session.check('a read never transfers or starts work', local_only())
    session.key('esc')
    click('paired-move:' + local)
    click('paired-review:' + machine)
    frame('04-review', 'paired-confirm')
    click('paired-cancel')
    present('paired-move:' + local)
    session.check('backing out of review keeps the owners', local_only())
    click('paired-move:' + local)
    click('paired-review:' + machine)
    click('paired-confirm')
    frame('05-receipt', 'paired-done')
    moved, = [row['thread'] for row in there(op='list')['threads'] if row['thread'] != first]
    session.check('the destination requires a new access choice and keeps all ordinary text',
                  received(there(op='resume', thread=moved), local))
    session.check('the archive cannot become a second owner',
                  side.person(stub, op='archive', thread=local, archived=False)['reply'] == 'error')
    session.key('esc')
    present('paired-online:' + machine)
    present('paired-read:' + machine + ':' + moved)
    side.fixture_file(stub, 'Writer/disconnect', '')
    session.wait('the paired thread route closes',
                 lambda: session.guest.ssh('test -f ' + shlex.quote(stub.tmp + '/Writer/offline'), check=False).returncode == 0)
    click('paired-refresh')
    present('paired-offline:' + machine)
    session.type(moved)
    frame('06-offline', 'paired-offline:' + machine)
    session.check('the saved row has no remote read button',
                  not stub.control(session.agent_view(), 'paired-read:' + machine + ':' + moved))
    session.key('esc')
    session.wait('the draft has focus after closing Paired threads',
                 lambda: (v := session.agent_view()) and side.visible(v, original)
                 and v['draft'] == linked_projects.DRAFT and not stub.control(v, 'project-close'))
    session.type(' here')
    session.wait('typing continues in the original draft',
                 lambda: session.agent_view()['draft'] == linked_projects.DRAFT + ' here')
    drawer.frame(session, 'paired-07-back', min_canvas=0.15)
