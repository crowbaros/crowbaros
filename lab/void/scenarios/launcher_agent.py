from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from scenarios import launcher_entries
from scenarios.agent_threads import StubModelSession


def run(session):
    question = 'why is my fan loud'
    review = 'check the ferry timetable'
    note = 'keep this note'
    tmp = '/tmp/crowbar-drawer-check'
    release = f'{tmp}/launcher-release'
    rules = [
        {'match': question, 'reply': 'LAUNCHER_FAN_OK'},
        {'match': 'editor', 'reply': 'LAUNCHER_EDITOR_OK'},
        {'match': review, 'hold_until': release,
         'tool_call': {'name': 'shell', 'arguments': {
             'command': 'echo NO_CMD_RAN', 'description': 'Check the ferry timetable'}},
         'after_tool': 'Timetable checked'},
    ]
    with StubModelSession(session, tmp=tmp, seed_clipboard=False, rules=rules) as stub:
        def hide():
            session.key(*AGENT_SUMMON)
            session.wait('the Agent surface closes', lambda: not session.agent_view()['drawer_up'])

        def ask(query):
            launcher_entries._open_launcher(session)
            session.type(query)

        def answer(marker):
            def done():
                view = session.agent_view()
                turns = view['state']['turns']
                return (view['drawer_up'] and len(turns) == 1 and turns[0]['state']['kind'] == 'done'
                        and marker in turns[0].get('answer', '') and view)

            return session.wait('the scripted answer arrives in a new thread', done, timeout=45)

        def sends():
            return [request for request in stub.stub_requests() if request['has_tools']]

        session.key(*AGENT_SUMMON)
        session.wait('the Agent reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        session.wait('the first drawer paints controls before a Model starts', lambda: session.agent_view().get('controls'))
        stub.write_opencode_cfg(include_spare=False, allow_spare=True)
        stub.refresh_lever_models()
        session.wait('only the local stub Model is available to send to',
                     lambda: (v := session.agent_view()) and v['drawer_up'] and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        hide()

        ask(question)
        session.capture('launcher-agent-01-fallback')
        session.check('typing a question makes no Model request', not stub.stub_requests())
        session.key('ret')
        first = answer('LAUNCHER_FAN_OK')
        thread = first['state']['thread']
        session.check('Enter sends the fallback exactly once',
                      len(sends()) == 1 and first['state']['turns'][0]['message'] == question)
        session.capture('launcher-agent-02-answer')
        hide()

        ask('editor')
        session.capture('launcher-agent-03-app')
        session.key('ctrl', 'ret')
        second = answer('LAUNCHER_EDITOR_OK')
        session.check('Ctrl+Enter sends a strong app match in a separate thread',
                      len(sends()) == 2 and second['state']['thread'] != thread
                      and second['state']['turns'][0]['message'] == 'editor')
        session.capture('launcher-agent-04-shortcut')
        hide()

        draft = 'summarize my downloads'
        ask(draft)
        session.tap('ctrl', 'shift', 'ret')
        session.tap('spc')
        session.tap('t')
        session.tap('x')
        session.tap('backspace')
        view = session.wait('the composer keeps the first letters and correction after the shortcut',
                            lambda: (v := session.agent_view()) and v['drawer_up'] and v['draft'] == draft + ' t' and v)
        session.check('Shift+Ctrl+Enter starts a draft without sending',
                      len(sends()) == 2 and not view['state']['thread'] and not view['state']['turns'])
        session.type('oday')
        session.wait('typing continues at the end of the draft', lambda: session.agent_view()['draft'] == draft + ' today')
        session.check('the composer takes the keyboard without a click or a send', len(sends()) == 2)
        session.capture('launcher-agent-05-draft')
        hide()

        launcher_entries._open_launcher(session)
        session.key('shift', '2')
        session.type('done')
        session.capture('launcher-agent-06-threads')
        session.key('ret')
        reopened = session.wait('Enter reopens a completed thread',
                                lambda: (v := session.agent_view()) and v['drawer_up']
                                and v['state']['thread'] in (thread, second['state']['thread'])
                                and v['state']['turns'] and v)
        session.check('opening a thread sends no prompt',
                      len(sends()) == 2 and reopened['state']['turns'][0]['message'] in (question, 'editor'))
        session.capture('launcher-agent-07-reopened')
        hide()

        ask('@#9')
        session.key('ret')
        session.capture('launcher-agent-07a-missing')
        session.check('a missing thread number leaves the drawer closed',
                      not session.agent_view()['drawer_up'] and len(sends()) == 2)
        session.key('ctrl', 'a')
        session.type('@#2')
        session.capture('launcher-agent-07b-number')
        session.key('ret')
        numbered = session.wait('the second matching thread opens',
                                lambda: (v := session.agent_view()) and v['drawer_up']
                                and v['state']['thread'] == second['state']['thread']
                                and v['state']['turns'] and v)
        session.check('the same search opens thread two without sending',
                      len(sends()) == 2 and numbered['state']['turns'][0]['message'] == 'editor')
        hide()

        folder = stub.tmp + '/LauncherBook'
        session.python(f'from pathlib import Path\nPath({folder!r}).mkdir()', stub.person)
        saved = stub.lever_surface({'op': 'open-project', 'path': folder})
        session.check('Lever saves the LauncherBook project', saved['reply'] == 'project-saved')
        action = {'id': 'proof', 'name': 'Build proof', 'command': 'pwd > proof.txt'}
        updated = stub.lever_person({'op': 'update-project', 'project': saved['project'], 'scripts': [action]})
        session.check('Lever saves the named action', updated['reply'] == 'project-updated')
        session.wait('the shell lists LauncherBook',
                     lambda: any(p['id'] == saved['project'] for p in session.agent_view().get('projects', [])))

        launcher_entries._open_launcher(session)
        session.key('shift', '2')
        session.type('build proof')
        session.capture('launcher-agent-08-action')
        session.key('tab')
        session.check('review leaves the saved command unexecuted',
                      session.guest.ssh(f'test ! -e {folder}/proof.txt', check=False).returncode == 0)
        session.capture('launcher-agent-09-review')
        session.key('up')
        session.key('ret')
        session.wait('Run executes the action in the saved folder',
                     lambda: session.guest.ssh(f'cat {folder}/proof.txt', check=False).stdout.strip() == folder)
        session.check('the named action runs without a prompt', len(sends()) == 2)
        session.capture('launcher-agent-10-result')
        session.key('esc')

        saved = stub.lever_person({'op': 'set-default-mode', 'mode': 'ask-first'})
        session.check('new threads ask before commands', saved.get('mode') == 'ask-first')
        ask('@working')
        session.key('ret')
        session.capture('launcher-agent-10a-no-work')
        session.check('an empty activity search sends no prompt',
                      not session.agent_view()['drawer_up'] and len(sends()) == 2)
        session.key('ctrl', 'a')
        session.type(review)
        session.key('ctrl', 'ret')
        working = session.wait('the third thread starts working',
                               lambda: (v := session.agent_view()) and v['drawer_up']
                               and v['state']['mark'] == 'working' and len(sends()) == 3 and v, timeout=45)
        session.type(note)
        session.wait('the follow-up is unsent', lambda: session.agent_view()['draft'] == note)
        hide()
        ask('@working')
        session.capture('launcher-agent-10b-working')
        session.run(f'touch {release}')
        waiting = session.wait('the scripted command waits for a decision',
                               lambda: (v := session.agent_view()) and not v['drawer_up'] and stub.waiting_request(v)
                               and v['state']['mark'] == 'waiting' and v, timeout=45)
        request = stub.waiting_request(waiting)['request']
        session.capture('launcher-agent-10c-updated')
        session.key('ret')
        returned = session.wait('the selected thread opens for review',
                                lambda: (v := session.agent_view()) and v['drawer_up']
                                and stub.control(v, f'answer:{request}:no') and v)
        session.check('Enter keeps the same request and draft when the activity changes',
                      returned['state']['thread'] == working['state']['thread'] and returned['draft'] == note
                      and stub.waiting_request(returned)['request'] == request and len(sends()) == 3)
        session.capture('launcher-agent-10d-review')
        hide()
        launcher_entries._open_launcher(session)
        session.capture('launcher-agent-11-waiting-home')
        session.key('shift', '2')
        session.type('waiting')
        session.capture('launcher-agent-12-waiting-filter')
        session.key('ret')
        opened = session.wait('the selected thread still has the original request',
                              lambda: (v := session.agent_view()) and v['drawer_up']
                              and stub.control(v, f'answer:{request}:no') and v)
        session.check('opening a waiting thread leaves the decision to the person',
                      opened['state']['thread'] == waiting['state']['thread']
                      and stub.waiting_request(opened)['request'] == request and len(sends()) == 3)
        session.capture('launcher-agent-13-decision')
        session.key('alt', '3')
        turn = session.wait('the person declines the command',
                            lambda: (t := session.agent_view()['state']['turns'][0])
                            and t['state']['kind'] != 'working' and t)
        session.check('the declined command did not run', turn['requests'][0]['answer'] == 'no'
                      and not any(act.get('state') == 'done' for act in turn.get('acts', [])))
        hide()
