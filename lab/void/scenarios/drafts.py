import json
from contextlib import contextmanager
from pathlib import Path
import time

from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from guest import void_base
from scenarios import draft_relay, drawer, portal
from scenarios.agent_threads import StubModelSession
from scenarios.project_timing import register_projects


ARCHIVE = '/home/crowbar-shell/.local/state/crowbaros-shell/drafts-v1.json'
RELAY = '/run/user/1001/draft-check'
SURFACE = '/run/crowbar-lever/surface'
UPSTREAM = SURFACE + '-draft-check'
FIRST = 'Chapter outline'
SECOND = 'Review notes'
HOME = 'Home question'
SOURCE = 'The first chapter opens at dawn.'


def archive(session):
    raw = session.guest.ssh('chpst -u crowbar-shell:crowbar-shell cat ' + ARCHIVE, check=False)
    return json.loads(raw.stdout)


def row(record, text):
    matches = [draft for draft in record['drafts'] if draft['text'] == text]
    return matches[0] if len(matches) == 1 else None


def on_disk(session, text):
    return session.wait('the shell saves this draft under its own ID',
                        lambda: (record := archive(session)) and (d := row(record, text))
                        and record['active'] == d['id'] and d)


def show_drawer(session, *keys):
    shown = 'agent surface shown output=Virtual-1'
    before = session.count(shown)
    session.key(*keys)
    session.wait('the drawer is visible and has the keyboard',
                 lambda: session.count(shown) > before and (v := session.agent_view())
                 and v['drawer_up'] and not v['popped_out'] and v['drawer_output'] == 'Virtual-1'
                 and not session.snapshot()['active']['address'])


def open_drawer(session):
    session.ready()
    if not session.agent_view()['drawer_up']:
        show_drawer(session, *AGENT_SUMMON)
    else:
        session.wait('the drawer takes the keyboard', lambda: session.agent_view()['drawer_up']
                     and not session.snapshot()['active']['address'])


def restart_shell(session, *, connected=True):
    old = session.run('pgrep -x crowbaros-shell').strip()
    session.run('sv restart crowbar-shell')
    session.wait('another shell takes over the drawer',
                 lambda: (v := session.agent_view()) and v['state']['connected'] == connected
                 and session.run('pgrep -x crowbaros-shell').strip() != old)
    open_drawer(session)


def composer(session, text, folder=None):
    return session.wait('the message box has the expected draft and destination',
                        lambda: (v := session.agent_view()) and v['drawer_up'] and not v['state']['list_view']
                        and not v['state']['thread'] and not v['state']['turns'] and v['draft'] == text
                        and v['state'].get('cwd') == folder and v)


def listing(stub, project, ids=()):
    session = stub.session
    if not session.agent_view()['state']['list_view']:
        session.key('ctrl', 'l')
    if ids:
        drawer.expand_project(stub, project)
    return session.wait('the thread list has each Draft row once',
                        lambda: (v := session.agent_view()) and v['state']['list_view']
                        and sorted(c['id'] for c in v['controls'] if c['id'].startswith('draft:')) == sorted(ids) and v)


def open_row(stub, draft, text, folder=None):
    stub.click_control(draft, click=stub.session.click)
    return composer(stub.session, text, folder)


def pick(stub, query, model, *, effort):
    session = stub.session
    session.type('/model ' + query)
    session.wait('the requested Model is the only choice',
                 lambda: stub.listed(session.agent_view()).get('items') == ['choice:' + model], timeout=60)
    session.key('ret')
    session.wait('the selected Model belongs to this draft',
                 lambda: (v := session.agent_view()) and v['state']['pending_model'] == model.split(':')[-1]
                 and v['draft'] in ('', '/effort '))
    session.wait('the Model offers the chosen Effort',
                 lambda: (v := session.agent_view()) and v['draft'] == '/effort '
                 and ('choice:' + effort) in stub.listed(v).get('items', []))
    session.type(effort)
    session.wait('the Effort is singled out',
                 lambda: stub.listed(session.agent_view()).get('items') == ['choice:' + effort])
    session.key('ret')
    session.wait('the draft keeps the chosen Effort',
                 lambda: (v := session.agent_view()) and v['state']['pending_effort'] == effort and not v['draft'])


def configure(stub, op, instance):
    result = stub.session.ask_framed(f'/run/user/{void_base.PERSON_UID}/crowbar-lever/person',
                                     {'op': op, 'instance': instance}, user=stub.person)
    if result.get('reply') != 'instance' or result['instance']['enabled'] != instance['enabled']:
        raise AssertionError(f'Lever did not accept {op} for the scripted harness')


def harnesses(stub):
    result = stub.session.ask_framed(f'/run/user/{void_base.PERSON_UID}/crowbar-lever/person',
                                     {'op': 'instances'}, user=stub.person)
    original, = [i for i in result['instances'] if i['enabled']]
    primary = {key: original[key] for key in ('id', 'kind', 'name', 'program', 'args', 'enabled') if key in original}
    folder = stub.home + '/.config/crowbaros/harnesses/work'
    stub.session.python(f'from pathlib import Path; Path({folder!r}).mkdir(parents=True, exist_ok=True)', stub.person)
    stub.write_opencode_cfg(include_spare=False, folder=folder)
    work = dict(primary, id='work', name='Work', config_dir=folder)
    configure(stub, 'add-instance', work)
    stub.session.wait('both harness instances are available',
                      lambda: len(stub.session.agent_view()['state']['harnesses']) == 2)
    return primary, work


def stage(stub, first, note):
    session = stub.session
    card = (480, 330, 320, 80)
    before = session.region('before-quote', *card)
    accepted = session.ask_framed('/run/crowbar-quote/socket',
                                  {'op': 'submit', 'text': SOURCE, 'metadata': {
                                      'app': 'com.crowbaros.Editor', 'title': 'Chapter',
                                      'file_path': note, 'line_start': 1}}, user=stub.person)
    session.check('the Quote popover accepts an excerpt', accepted['reply'] == 'ok')
    session.wait('the Quote popover is visible', lambda: session.region('quote-ready', *card) != before)
    session.key('ctrl', 'ret')
    session.wait('the excerpt is staged on the project draft',
                 lambda: archive(session)['quotes'].get(first))
    stub.click_control('attach-files', click=session.click)
    session.wait('Files opens the attachment picker',
                 lambda: session.snapshot()['active']['class'] == portal.PICKER_CLASS, timeout=60)
    time.sleep(1)
    session.key('ctrl', 'l')
    time.sleep(0.5)
    session.type(note)
    session.key('ret')
    session.wait('the selected document is staged on that same draft',
                 lambda: archive(session)['documents'].get(first))
    open_drawer(session)


def intact(record, first, second, home, project, folder, note, *, home_instance):
    rows = {draft['id']: draft for draft in record['drafts']}
    if len(record['drafts']) != 3 or len(rows) != 3 or set(rows) != {first, second, home}:
        return False
    one, two, outside = rows[first], rows[second], rows[home]
    return (all(d['project'] and d['project']['id'] == project and d['project']['primary'] == folder for d in (one, two))
            and not one['inherited_instance'] and not two['inherited_instance']
            and outside['project'] is None and outside['inherited_instance'] and outside['instance'] == home_instance
            and outside['model'] is None and outside['effort'] is None
            and (one['instance'], one['model'], one['effort']) == ('opencode', 'spare/spare-1', 'high')
            and (two['instance'], two['model'], two['effort']) == ('work', 'stub/stub-1', 'low')
            and list(record['quotes']) == [first] and len(record['quotes'][first]) == 1
            and record['quotes'][first][0]['markdown'] == SOURCE
            and record['quotes'][first][0]['source']['file_path'] == note
            and list(record['documents']) == [first] and len(record['documents'][first]) == 1
            and record['documents'][first][0]['path'] == note and record['pending'] is None)


def prepare(stub):
    session = stub.session
    folder = stub.tmp + '/Manuscript'
    other = stub.tmp + '/Artwork'
    note = folder + '/chapter.txt'
    session.python(f"""
from pathlib import Path
import subprocess
Path({folder!r}).mkdir()
subprocess.run(['git', 'init', '-q', {folder!r}], check=True)
Path({other!r}).mkdir()
Path({note!r}).write_text({SOURCE!r})
""", stub.person)
    stub.write_opencode_cfg(include_spare=False, allow_spare=True)
    stub.refresh_lever_models()
    session.wait('the local stub is the only home Model',
                 lambda: (v := session.agent_view()) and stub.control(v, 'send')
                 and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
    stub.write_opencode_cfg(include_spare=True, folder=folder)
    projects = register_projects(stub.lever_surface, [folder, other])
    project = projects[folder]
    plus = 'new-thread-in:' + project
    listing(stub, project)
    stub.click_control(plus, click=session.click)
    composer(session, '', folder)
    pick(stub, 'spare', 'spare/spare-1', effort='high')
    session.type(FIRST)
    first = on_disk(session, FIRST)['id']
    stage(stub, first, note)
    drawer.frame(session, 'drafts-01-material')
    session.key('ctrl', 'n')
    composer(session, '')
    session.type(HOME)
    home = on_disk(session, HOME)['id']
    primary, work = harnesses(stub)
    listing(stub, project, [home, first])
    stub.click_control(plus, click=session.click)
    composer(session, '', folder)
    pick(stub, 'work:stub', 'work:stub/stub-1', effort='low')
    session.type(SECOND)
    second = on_disk(session, SECOND)['id']
    ids = [first, second, home]
    listing(stub, project, ids)
    session.check('each Draft has an independent destination, harness, Model and staged material',
                  intact(archive(session), *ids, project, folder, note, home_instance=primary['id']))
    drawer.frame(session, 'drafts-02-list', min_canvas=0.30)
    stub.click_control('new-thread-in:' + projects[other], click=session.click)
    composer(session, '', other)
    listing(stub, project, ids)
    open_row(stub, first, FIRST, folder)
    session.key(*AGENT_SUMMON)
    session.wait('the drawer is hidden', lambda: not session.agent_view()['drawer_up'])
    open_drawer(session)
    session.type('a')
    composer(session, FIRST + 'a', folder)
    session.key('ctrl', 'o')
    session.wait('the Agent has its own window and keyboard',
                 lambda: session.agent_view()['popped_out']
                 and session.snapshot()['active']['class'] == 'com.crowbaros.Agent')
    session.type('b')
    composer(session, FIRST + 'ab', folder)
    session.capture('drawer-drafts-03-window')
    show_drawer(session, 'ctrl', 'o')
    session.type('c')
    on_disk(session, FIRST + 'abc')
    configure(stub, 'update-instance', dict(primary, enabled=False))
    session.wait('only Work is available', lambda: session.agent_view()['state']['harnesses'] == [work['name']])
    configure(stub, 'update-instance', dict(work, enabled=False))
    session.wait('no harness is available', lambda: session.agent_view()['state']['no_harness'])
    session.run('sv restart crowbar-lever')
    session.wait('Lever is back with the harnesses off', lambda: (v := session.agent_view())
                 and v['state']['connected'] and v['state']['no_harness'])
    restart_shell(session)
    composer(session, FIRST + 'abc', folder)
    session.type('d')
    view = composer(session, FIRST + 'abcd', folder)
    session.check('the first keystroke, explicit Model and Effort survive both restarts',
                  view['state']['pending_model'] == 'spare/spare-1' and view['state']['pending_effort'] == 'high')
    drawer.frame(session, 'drafts-04-offline')
    listing(stub, project, ids)
    open_row(stub, second, SECOND, folder)
    session.type('x')
    on_disk(session, SECOND + 'x')
    listing(stub, project, ids)
    open_row(stub, home, HOME)
    session.type('z')
    on_disk(session, HOME + 'z')
    session.check('offline edits leave all three drafts intact and have sent nothing',
                  intact(archive(session), *ids, project, folder, note, home_instance=work['id'])
                  and not stub.stub_requests() and not stub.lever_surface({'op': 'list'})['threads'])
    configure(stub, 'update-instance', primary)
    session.wait('only OpenCode is available', lambda: session.agent_view()['state']['harnesses'] == [primary['name']])
    listing(stub, project, ids)
    open_row(stub, second, SECOND + 'x', folder)
    session.key('ret')
    session.type('y')
    view = composer(session, SECOND + 'xy', folder)
    session.check('a disabled harness is never replaced on send', on_disk(session, SECOND + 'xy')['instance'] == 'work'
                  and not view['state']['sending'] and not stub.stub_requests() and not archive(session)['pending']
                  and not stub.lever_surface({'op': 'list'})['threads'])
    listing(stub, project, ids)
    open_row(stub, home, HOME + 'z')
    on_disk(session, HOME + 'z')
    drawer.frame(session, 'drafts-05-home')
    return project, ids


@contextmanager
def interruptible_surface(session):
    session.run('sv down crowbar-shell')
    try:
        session.run(f'install -d -o crowbar-shell -g crowbar-shell -m 700 {RELAY}')
        session.guest.ssh(f'cat > {RELAY}/relay.py', input=Path(draft_relay.__file__).read_text())
        session.run(f'setsid -f chpst -u crowbar-shell:crowbar-shell python3 {RELAY}/relay.py {RELAY} {UPSTREAM} '
                    f'>{RELAY}/relay.log 2>&1 </dev/null')
        session.wait('the local test relay is listening',
                     lambda: session.guest.ssh(f'test -e {RELAY}/ready', check=False).returncode == 0)
        session.run(f'mv {SURFACE} {UPSTREAM} && ln -s {RELAY}/socket {SURFACE} && sv up crowbar-shell')
        session.wait('the drawer reconnects through the relay', lambda: session.agent_view()['state']['connected'])
        open_drawer(session)
        yield
    finally:
        session.run(f'sv down crowbar-shell; if test -S {UPSTREAM}; then mv -f {UPSTREAM} {SURFACE}; fi; '
                    f'if test -f {RELAY}/pid; then chpst -u crowbar-shell:crowbar-shell '
                    f'sh -c \'kill "$(cat {RELAY}/pid)"\'; fi; sv up crowbar-shell')


def no_access(view):
    return not any(view['state'].get(name) for name in
                   ('active_allowances', 'active_uses', 'active_streams', 'root_allowances', 'yolo_mode'))


def cut(stub, when, text):
    session = stub.session
    session.run(f'printf %s {when} > {RELAY}/cut')
    session.key('ret')
    result = session.wait('the relay cuts the designated first send',
                          lambda: json.loads(session.guest.ssh(f'cat {RELAY}/paused', check=False).stdout), timeout=60)
    session.wait('the drawer observes the disconnection and holds no live permissions',
                 lambda: (v := session.agent_view()) and not v['state']['connected'] and no_access(v))
    session.check('the connection was cut at the requested boundary', result['when'] == when)
    if when == 'after':
        session.wait('acknowledging the message retires its draft before reconnect',
                     lambda: (record := archive(session)) and not record['pending'] and not row(record, text))
    else:
        record = archive(session)
        session.check('the interrupted draft still owns the first send',
                      record['pending']['key'] == result['key'] and record['pending']['owner'] == row(record, text)['id'])
        if when == 'before':
            restart_shell(session, connected=False)
            composer(session, text)
    session.run(f'rm {RELAY}/paused')
    session.wait('Lever and the shell agree on the saved message',
                 lambda: session.agent_view()['state']['connected'] and not archive(session)['pending'])
    if when == 'unsent':
        view = composer(session, text)
        session.check('an undelivered draft remains editable with no grant and no launch',
                      no_access(view) and not stub.control(view, 'share-clipboard-active')
                      and not stub.stub_requests() and not stub.lever_surface({'op': 'list'})['threads'])
    else:
        view = session.wait('one message finishes in the thread Lever saved',
                            lambda: (v := session.agent_view()) and v['state'].get('thread') == result['thread']
                            and len(v['state']['turns']) == 1 and v['state']['turns'][0]['state']['kind'] == 'done'
                            and not v['draft'] and v, timeout=60)
        prompts = [r for r in drawer.first_messages(stub.stub_requests()) if text in r['prompt']]
        session.check('one first turn reached the home Model and no grant was restored',
                      no_access(view) and view['state']['turns'][0]['message'] == text
                      and [r['model'] for r in prompts] == ['stub-1'])
    return result


def same_reply(view, thread, original):
    state = view['state']
    turns = state['turns']
    return (view['drawer_up'] and not state['list_view'] and state['thread'] == thread
            and len(turns) == 1 and turns[0]['state']['kind'] == 'done'
            and all(turns[0][key] == original[key] for key in ('turn', 'message', 'answer'))
            and StubModelSession.control(view, 'reply-copy:' + str(original['turn'])) is not None)


def restart_with_followup(session, thread):
    original, = session.agent_view()['state']['turns']
    text = 'Check the reference'
    session.type(text)
    session.wait('the reply draft belongs to this thread on disk',
                 lambda: archive(session)['followups'].get(thread) == text)
    restart_shell(session)
    session.wait('the saved reply and its draft return together',
                 lambda: (v := session.agent_view()) and same_reply(v, thread, original) and v['draft'] == text)
    session.tap('s')
    view = session.wait('the next letter appends to the draft',
                        lambda: (v := session.agent_view()) and v['draft'] == text + 's' and v)
    session.check('recovery keeps the follow-up unsent and restores no allowance',
                  no_access(view) and same_reply(view, thread, original))
    drawer.frame(session, 'drafts-09-followup')


def interruptions(stub, project, ids):
    session = stub.session
    first, second, _ = ids
    text = HOME + 'z'
    with interruptible_surface(session):
        composer(session, text)
        stub.click_control('share-clipboard', click=session.click)
        stub.click_control('share-clipboard-allowance', click=session.click)
        session.wait('the clipboard allowance is staged for the first send',
                     lambda: stub.control(session.agent_view(), 'share-clipboard-active'))
        unsent = cut(stub, 'unsent', text)
        drawer.frame(session, 'drafts-06-undelivered')
        session.type('q')
        text += 'q'
        on_disk(session, text)
        before = cut(stub, 'before', text)
        drawer.frame(session, 'drafts-07-before')
        session.key('ctrl', 'n')
        composer(session, '')
        last = 'A second home question'
        session.type(last)
        on_disk(session, last)
        after = cut(stub, 'after', last)
        drawer.frame(session, 'drafts-08-after')
        restart_with_followup(session, after['thread'])
        events = [json.loads(line) for line in session.run(f'cat {RELAY}/events').splitlines()]
        keys = [r['key'] for r in (unsent, before, after)]
        sends = [event['key'] for event in events if event['op'] == 'send']
        lookups = [event['key'] for event in events if event['op'] == 'resolve-draft']
        threads = stub.lever_surface({'op': 'list'})['threads']
        session.check('three deliberate sends used distinct keys and only two created a thread',
                      sends == keys and len(set(keys)) == 3 and lookups == keys[:2] and len(threads) == 2
                      and {t['thread'] for t in threads} == {before['thread'], after['thread']}
                      and all(t['turns'] == 1 and t.get('cwd') == stub.home and not t.get('project') for t in threads)
                      and drawer.separate_starts(stub.stub_requests(), [text, last]))
        session.check('both home threads use the restored OpenCode harness',
                      all(t.get('instance') == 'opencode' for t in threads))
        listing(stub, project, [first, second])
        session.check('the two untouched project drafts still have their own work',
                      row(archive(session), FIRST + 'abcd')['id'] == first
                      and row(archive(session), SECOND + 'xy')['id'] == second)
        drawer.frame(session, 'drafts-10-remaining', min_canvas=0.30)


def run(session):
    with StubModelSession(session, seed_clipboard=False) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        project, ids = prepare(stub)
        interruptions(stub, project, ids)
