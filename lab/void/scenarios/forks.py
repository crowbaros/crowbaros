import time

from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from scenarios import drafts, drawer, project_timing
from scenarios.agent_threads import StubModelSession


FIRST = 'Check the meeting day'
CORRECT = 'Correct the date'
LATE = 'Check the time'
DRAFT = 'Save the agenda'
LATEST = 'Use the correction'
EARLY = 'Try the original'
STOP = 'Check the room'
MONDAY = 'We meet on Monday.'
TUESDAY = 'Correction. We meet on Tuesday.'
FRIDAY = 'Visitors arrive on Friday.'


def rules():
    def check(prompt, answer):
        return {'match': prompt, 'tool_call': {'name': 'shell', 'arguments': {
            'command': 'echo checking', 'description': prompt}}, 'after_tool': answer}

    return [{'match': LATEST, 'reply': 'Tuesday it is.'}, {'match': EARLY, 'reply': 'Monday it is.'},
            check(FIRST, MONDAY), {'match': CORRECT, 'reply': TUESDAY}, check(LATE, FRIDAY), check(STOP, 'Room 4.')]


def run(session):
    with StubModelSession(session, seed_clipboard=False, rules=rules()) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (v := session.agent_view())
                     and stub.control(v, 'send') and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        root = stub.tmp + '/Folders'
        drawer.project_fixture(stub, root)
        repo = root + '/CrowbarOS'
        project = project_timing.register_projects(stub.lever_surface, [repo])[repo]
        exercise(stub, repo, project)


def tree(stub, repo):
    return stub.session.python(f"""
import hashlib
from pathlib import Path
import subprocess
repo = Path({repo!r})
for path in sorted(repo.rglob('*')):
    if '.git' not in path.parts and path.is_file():
        print(path.relative_to(repo), path.stat().st_mode, hashlib.sha256(path.read_bytes()).hexdigest())
for args in (['for-each-ref', '--format=%(refname) %(objectname)', 'refs/heads'], ['worktree', 'list', '--porcelain']):
    subprocess.run(['git', *args], cwd=repo, check=True)
""", stub.person)


def copy_matches(stub, copies, repo, folder, original):
    if len(copies) != 1:
        return False
    copy = copies[0]['copy']
    branch = (copy.get('git') or {}).get('branch')
    return (copy['working']['path'] == folder and folder != repo and copy['source']['path'] == repo
            and bool(branch) and f'branch refs/heads/{branch}' in tree(stub, folder).splitlines()
            and tree(stub, repo) == original)


def owns_allowances(view, source):
    state = view['state']
    return (state.get('root_allowances') == [source] and not state.get('yolo_mode')
            and [(a['thread'], a['kind']) for a in state.get('active_allowances', [])] == [(source, 'clipboard')])


def inherited(view, source, project, turn):
    state = view['state']
    row = next((t for t in state['threads'] if t['thread'] == state['thread']), None)
    if not row or row['thread'] == source or row.get('project') != project:
        return False
    origin = row.get('fork') or {}
    return (origin.get('thread') == source and origin.get('point') == {'turn': turn, 'message': 'reply'}
            and not state['list_view'] and not view['draft']
            and [t['answer'].strip() for t in state['turns']] == [MONDAY, TUESDAY][:turn]
            and all(t['state']['kind'] == 'done' and not any(t.get(k) for k in ('requests', 'queued', 'shares', 'acts'))
                    for t in state['turns']))


def handed_off(requests, text, turn):
    prompts = [r['prompt'] for r in requests if r['has_tools'] and text in r['prompt']]
    if len(prompts) != 1:
        return False
    _, start, tail = prompts[0].partition('<thread-history>')
    history, end, _ = tail.partition('</thread-history>')
    return bool(start and end and len((start + history + end).encode()) <= 64 * 1024
                and MONDAY in history and (TUESDAY in history) == (turn == 2)
                and 'omitted' in history and not any(s in history for s in (FRIDAY, LATE, DRAFT, STOP, 'echo checking')))


def exercise(stub, repo, project):
    session = stub.session

    def click(name):
        stub.click_control(name, click=session.click)

    def show(name):
        session.wait(f'the drawer shows {name}', lambda: stub.control(session.agent_view(), name))

    def open_row(thread):
        if not session.agent_view()['state']['list_view']:
            session.key('ctrl', 'l')
        drawer.expand_project(stub, project)
        click('thread:' + thread)
        return opened(thread)

    def opened(thread):
        return session.wait('the selected thread opens', lambda: (v := session.agent_view())
                            and v['state']['thread'] == thread and not v['state']['list_view']
                            and v['state']['turns'] and not v['state']['loading'] and v)

    def send(text, **destination):
        result = stub.lever_surface({'op': 'send', 'text': text, **destination})
        session.check('the scripted message starts a turn', result['reply'] == 'sent')
        return result['thread']

    def done(thread, count, kind='done'):
        return session.wait(f'turn {count} is {kind}', lambda: (v := session.agent_view())
                            and v['state']['thread'] == thread and len(v['state']['turns']) == count
                            and v['state']['turns'][-1]['state']['kind'] == kind and v, timeout=60)

    def pending():
        return session.wait('the source has a waiting command', lambda: stub.waiting_request(session.agent_view()),
                            timeout=45)['request']

    def palette():
        session.key('ctrl', 'k')
        show('thread-menu:fork')
        session.type('fork')
        session.wait('only Fork matches', lambda: (v := session.agent_view()) and stub.control(v, 'thread-menu:fork')
                     and not stub.control(v, 'thread-menu:new'))

    def focus_composer():
        session.key('ctrl', 'k')
        show('thread-menu:fork')
        session.key('esc')
        session.wait('the command menu closes', lambda: not stub.control(session.agent_view(), 'thread-menu:fork'))

    def child(turn):
        view = session.wait(f'a new thread inherits only through reply {turn}',
                            lambda: (v := session.agent_view()) and inherited(v, source, project, turn)
                            and stub.control(v, f'fork-origin:{source}:{turn}') and v)
        session.check('only the source holds the clipboard and root allowances',
                      owns_allowances(view, source) and not stub.control(view, 'share-clipboard-active'))
        session.check('the files, branches and worktrees did not change', tree(stub, repo) == original)
        session.type('x')
        session.wait('the fork opens with keyboard focus in the empty composer',
                     lambda: session.agent_view()['draft'] == 'x')
        stub.empty_the_box()
        return view['state']['thread']

    source = send(FIRST, cwd=repo, project=project, mode='ask-first')
    open_row(source)
    first = pending()
    click('thread-more')
    show(f'fork:{source}:0')
    drawer.frame(session, 'forks-01-first', min_canvas=0.20)
    session.key('esc')
    palette()
    session.key('ret')
    show('thread-menu:fork')
    session.key('esc')
    click(f'answer:{first}:once')
    done(source, 1)
    send(CORRECT, thread=source)
    done(source, 2)
    click('share-clipboard')
    click('share-clipboard-allowance')
    show('share-clipboard-active')
    focus_composer()
    session.type(DRAFT)
    session.wait('the source has an unsent draft', lambda: session.agent_view()['draft'] == DRAFT)
    click('thread-more')
    click('root-allowance')
    session.wait('Fulcrum raises the source allowance ask',
                 lambda: session.count(f"a root allowance for {source} asks for the person's yes"))
    time.sleep(1)
    session.key('ctrl', 'alt', 'ret')
    session.wait('the source alone holds both allowances', lambda: owns_allowances(session.agent_view(), source))
    send(LATE, thread=source)
    waiting = pending()
    original = tree(stub, repo)
    click('thread-more')
    show(f'fork:{source}:2')
    session.key('esc')
    palette()
    drawer.frame(session, 'forks-02-live', min_canvas=0.20)
    session.key('ret')
    latest = child(2)
    session.wait('the source draft is saved on disk', lambda: drafts.archive(session)['followups'].get(source) == DRAFT)
    drawer.frame(session, 'forks-03-latest', min_canvas=0.20)
    click(f'fork-origin:{source}:2')
    view = opened(source)
    session.check('returning finds the original draft and command',
                  view['draft'] == DRAFT and pending() == waiting and owns_allowances(view, source))
    click(f'answer:{waiting}:once')
    session.check('the source finishes before either child sends',
                  FRIDAY in done(source, 3)['state']['turns'][-1]['answer'])
    session.scroll(1080, 420, direction='up', count=12)
    click('message-menu:1:reply')
    show('thread-menu:branch')
    drawer.frame(session, 'forks-04-branch', min_canvas=0.20)
    click('thread-menu:branch')
    earlier = child(1)
    session.check('the two forks have their own IDs', earlier != latest)
    click('work-folder')
    show('copy-new:current')
    drawer.frame(session, 'forks-05-choice', min_canvas=0.20)
    click('copy-new:current')
    copy = session.wait('a separate copy is selected', lambda: (v := session.agent_view())
                        and stub.control(v, 'work-folder') and v['state']['cwd'] != repo and v['state']['cwd'])
    copies = stub.lever_surface({'op': 'project-copies', 'project': project})['copies']
    session.check('the separate copy has its own branch and leaves the source unchanged',
                  copy_matches(stub, copies, repo, copy, original))
    drawer.frame(session, 'forks-06-copy', min_canvas=0.20)
    click(f'fork-origin:{source}:1')
    opened(source)
    click('share-clipboard-off')
    click('root-allowance')
    session.wait('the source gives up its allowances', lambda: drafts.no_access(session.agent_view()))
    send(STOP, thread=source)
    pending()
    click('stop')
    done(source, 4, 'stopped')
    session.run('sv restart crowbar-lever')
    drafts.restart_shell(session)
    for turn, thread, folder, text, number in [(1, earlier, copy, EARLY, 7), (2, latest, repo, LATEST, 9)]:
        open_row(thread)
        session.wait('the saved boundary and folder survive Stop and both restarts',
                     lambda: (v := session.agent_view()) and inherited(v, source, project, turn)
                     and v['state']['thread'] == thread and v['state']['cwd'] == folder)
        click(f'fork-origin:{source}:{turn}')
        view = opened(source)
        session.check('the source still has its draft', view['draft'] == DRAFT)
        show(f'fork-child:{thread}')
        drawer.frame(session, f'forks-{number:02d}-source', min_canvas=0.20)
        click(f'fork-child:{thread}')
        opened(thread)
        focus_composer()
        before = len(stub.stub_requests())
        session.type(text)
        session.wait('the empty composer took the first keystroke', lambda: session.agent_view()['draft'] == text)
        session.key('ret')
        done(thread, turn + 1)
        session.check('the scripted Model received the pinned conversation with omissions disclosed',
                      handed_off(stub.stub_requests()[before:], text, turn))
        drawer.frame(session, f'forks-{number + 1:02d}-continued', min_canvas=0.20)
