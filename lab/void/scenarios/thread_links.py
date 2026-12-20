from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from scenarios.agent_threads import StubModelSession
from scenarios.drawer import frame


def run(session):
    with StubModelSession(session, seed_clipboard=False) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('the local Model is ready', lambda: (v := session.agent_view()) and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        exercise(stub)


def links(view):
    return [c['id'] for c in view['controls'] if c['id'].startswith('thread-link:')]


def exercise(stub):
    session = stub.session

    def send(text):
        sent = stub.lever_surface({'op': 'send', 'text': text, 'cwd': stub.home})
        session.check('Lever accepted a scripted message', sent['reply'] == 'sent')
        thread = sent['thread']
        session.wait('the drawer lists the completed thread',
                     lambda: any(t['thread'] == thread and t['state'] == 'done'
                                 for t in session.agent_view()['state']['threads']), timeout=45)
        return thread

    def open_source():
        session.key('ctrl', 'l')
        stub.click_control('thread:' + source, click=session.click)
        return session.wait('the answer has one live thread link',
                            lambda: (v := session.agent_view()) and v['state']['thread'] == source
                            and links(v) == [control] and v)

    def at_target():
        state = session.agent_view()['state']
        return (state['thread'] == target and len(state['turns']) == 1
                and state['turns'][0]['message'] == question)

    question = 'Count the pears'
    target = send(question)
    control = 'thread-link:' + target
    citation = f'[Old name](crowbar-thread://{target})'
    source = send(f'See {citation} or [Missing](crowbar-thread://t-missing).')
    opened = open_source()
    answer = opened['state']['turns'][0]['answer']
    session.check('the local Model echoed the citation into the answer', citation in answer)
    frame(session, 'links-01-answer')

    title = 'Pear count for chapter two'
    reply = stub.lever_surface({'op': 'rename', 'thread': target, 'title': title})
    session.check('Lever accepted the new title', reply['reply'] == 'ok')
    session.wait('the title changes while the answer stays in front',
                 lambda: (v := session.agent_view()) and v['state']['thread'] == source and links(v) == [control]
                 and any(t['thread'] == target and t['title'] == title for t in v['state']['threads']))
    draft = 'keep these notes'
    session.type(draft)
    session.wait('the source has an unsent draft', lambda: session.agent_view()['draft'] == draft)
    for _ in range(3):
        session.key('shift', 'tab')
    focused = frame(session, 'links-02-focused')
    session.key('ret')
    session.wait('moving past the reply actions and pressing Enter opens the named thread', at_target)
    frame(session, 'links-03-open', previous=focused)
    session.check('returning to the source restores its draft', open_source()['draft'] == draft)
    stub.click_control(control, click=session.click)
    session.wait('clicking opens the same thread', at_target)
    open_source()

    deleted = stub.lever_surface({'op': 'delete', 'thread': target})
    session.check('Lever deleted the target', deleted['reply'] == 'deleted')
    stale = session.wait('the deleted thread loses its link',
                         lambda: (v := session.agent_view()) and v['state']['thread'] == source
                         and not links(v) and not any(t['thread'] == target for t in v['state']['threads']) and v)
    frame(session, 'links-04-unavailable')
    session.check('deletion preserves the draft and the original answer',
                  stale['draft'] == draft and stale['state']['turns'][0]['answer'] == answer)
    transcript = stub.lever_surface({'op': 'transcript', 'thread': source})
    session.check('the transcript keeps the original Markdown in the answer',
                  transcript['reply'] == 'transcript' and transcript['thread'] == source
                  and transcript['markdown'].endswith(f"**Agent**\n\n{answer.strip()}\n"))
    session.check('neither jump sent another message', sum(r['has_tools'] for r in stub.stub_requests()) == 2)
