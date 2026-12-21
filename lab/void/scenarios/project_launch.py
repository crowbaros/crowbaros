from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from scenarios import drawer
from scenarios.agent_threads import StubModelSession


def completed(view, message):
    state = view['state']
    turns = state['turns']
    return (view['drawer_up'] and not state['list_view'] and not state['loading'] and state.get('thread')
            and len(turns) == 1 and turns[0]['message'] == message and turns[0]['state']['kind'] == 'done')


def run(session):
    with StubModelSession(session, seed_clipboard=False) as stub:
        session.key('meta_l', 'ret')
        terminal = session.wait('a terminal has focus', lambda: (app := session.snapshot()['active'])
                                and app.get('class') == 'foot' and app['address'])
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available',
                     lambda: (v := session.agent_view()) and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        folders = [stub.tmp + '/' + name for name in ('first/Books', 'second/Books', 'Garden')]
        session.python(f"""
import subprocess
for folder in {folders!r}:
    subprocess.run(['git', 'init', '-q', folder], check=True)
""", stub.person)
        for folder in folders:
            result = stub.lever_surface({'op': 'open-project', 'path': folder})
            session.check('Lever saved an empty project', result.get('reply') == 'project-saved')
        projects = session.wait('both Books projects and Garden appear',
                                lambda: (p := session.agent_view().get('projects', []))
                                and {i['primary'] for i in p} == set(folders) and {i['primary']: i['id'] for i in p})
        session.key('ctrl', 'n')
        source = 'Plan the afternoon'
        session.type(source)
        session.key('ret')
        original = session.wait('the source thread has one completed turn',
                                lambda: (v := session.agent_view()) and completed(v, source)
                                and v['state']['thread'], timeout=45)
        exercise(stub, original, folders, projects)
        session.key(*AGENT_SUMMON)
        session.wait('the terminal gets focus back', lambda: session.snapshot()['active'].get('address') == terminal)
        terminal_launch(stub, terminal)


def exercise(stub, original, folders, projects):
    session = stub.session

    def expect(name, check):
        return session.wait(name, lambda: (v := session.agent_view()) and v['drawer_up']
                            and v['state']['thread'] == original and check(v), timeout=30)

    def destinations(view):
        return {c['id'] for c in view['controls'] if c['id'].startswith('launch-in:')}

    def receipt(view):
        return next((c['id'] for c in view['controls'] if c['id'].startswith('launched-thread:')), None)

    def choose(message, query, matches):
        session.type('/launch ' + message)
        session.key('ret')
        expect('the launch chooser includes No project', lambda v: 'launch-in:none' in destinations(v))
        session.type(query)
        expect('the project results match the name',
               lambda v: destinations(v) == {'launch-in:' + projects[folder] for folder in matches})

    first = 'Check the ending'
    second = 'Count the plants'
    choose(first, 'Books', folders[:2])
    session.key('ret')
    expect('Enter alone cannot choose between two Books folders',
           lambda v: len(destinations(v)) == 2 and len(v['state']['threads']) == 1)
    drawer.frame(session, 'launch-01-folders')
    stub.click_control('launch-in:' + projects[folders[1]], click=session.click)
    link = expect('a link appears without leaving the source', receipt)
    draft = 'Keep these notes'
    session.type(draft)
    expect('typing still goes to the source', lambda v: v['draft'] == draft and receipt(v) == link)
    drawer.frame(session, 'launch-02-link')
    stub.click_control(link, click=session.click)
    session.wait('the link opens the one message in the chosen folder',
                 lambda: (v := session.agent_view()) and completed(v, first)
                 and v['state']['thread'] == link.split(':', 1)[1] and v['state']['cwd'] == folders[1]
                 and stub.control(v, 'request-back'), timeout=45)
    drawer.frame(session, 'launch-03-target')
    stub.click_control('request-back', click=session.click)
    expect('Back restores the source and its draft', lambda v: v['draft'] == draft)
    drawer.frame(session, 'launch-04-back')
    session.key('ctrl', 'a')
    session.key('backspace')
    expect('the source is ready for another command', lambda v: not v['draft'])
    choose(second, 'Garden', folders[2:])
    drawer.frame(session, 'launch-05-keyboard')
    session.key('ret')
    next_link = expect('Enter launches the sole match', lambda v: receipt(v) != link and receipt(v))
    target = next_link.split(':', 1)[1]
    expect('both independent threads finish with the source still in front',
           lambda v: len(v['state']['threads']) == 3 and any(t['thread'] == target and t['state'] == 'done'
                                                            for t in v['state']['threads']))
    session.check('each launch reached the scripted Model once', drawer.separate_starts(stub.stub_requests(), [first, second]))
    drawer.frame(session, 'launch-06-independent')


def terminal_launch(stub, terminal):
    session = stub.session
    refused = stub.crowbar_agent('launch Books 2>&1; test "$?" -eq 1')
    session.check('the terminal asks for a project ID when a name is ambiguous', 'crowbar-agent projects' in refused)
    command = 'launch Garden --title Review --key garden-once'
    link = stub.crowbar_agent(command).strip()
    session.check('repeating a terminal launch returns the same link',
                  link.startswith('[Review](crowbar-thread://') and stub.crowbar_agent(command).strip() == link)
    thread = link.split('://', 1)[1].removesuffix(')')
    session.wait('only one terminal thread appears, without opening the drawer',
                 lambda: (v := session.agent_view()) and not v['drawer_up'] and len(v['state']['threads']) == 4
                 and any(t['thread'] == thread for t in v['state']['threads']))
    session.check('the terminal kept focus', session.snapshot()['active'].get('address') == terminal)
