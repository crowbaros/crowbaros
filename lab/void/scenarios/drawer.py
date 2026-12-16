from desktop_session import CANVAS, drawer_reached_lever_idle
from scenarios.agent_threads import StubModelSession


DRAFT = 'please\nshow-markdown'
DRAWER = (853, 0, 427, 960)


def changed(left, right):
    return sum(abs(a - b) > 48 for a, b in zip(left, right, strict=True)) >= 1500


def frame(session, stage, *, previous=None, terminal=None):
    name = 'drawer-' + stage
    candidate = None

    def painted():
        nonlocal candidate
        pixels = session.region(name, *DRAWER)
        canvas = pixels.count(bytes(CANVAS['dark'])) * 3 / len(pixels)
        if terminal is not None:
            return pixels if canvas < 0.50 else None
        if not 0.50 < canvas < 0.99 or (previous is not None and not changed(previous, pixels)):
            candidate = None
            return None
        settled = candidate is not None and not changed(candidate, pixels)
        candidate = pixels
        return pixels if settled else None

    pixels = session.wait(f'{name}.png shows the expected change on the right', painted, timeout=15)
    active = session.snapshot()['active']['address']
    view = session.agent_view()
    if terminal is not None:
        session.check(f'{name}.png shows the drawer put away with focus back in the same terminal',
                      not view['drawer_up'] and active == terminal)
    else:
        session.check(f'{name}.png shows the drawer with the keyboard',
                      view['drawer_up'] and view['drawer_output'] == 'Virtual-1' and not active)
    return pixels


def completed(view):
    state = view['state']
    turns = state['turns']
    return (view['drawer_up'] and not state['list_view'] and state.get('thread')
            and len(turns) == 1 and turns[0]['state']['kind'] == 'done'
            and not any(c['id'] == 'stop' for c in view['controls'])
            and any(c['id'].startswith('copy:md-') for c in view['controls']))


def run(session):
    with StubModelSession(session, seed_clipboard=False) as stub:
        exercise(stub)


def exercise(stub):
    session = stub.session
    session.key('meta_l', 'ret')
    terminal = session.wait('Super+Enter focuses foot',
                            lambda: (a := session.snapshot()['active']) and a['class'] == 'foot' and a['address'])
    session.key('meta_l', 'spc')
    first = session.wait('the first summon reaches idle Lever',
                         lambda: (v := session.agent_view()) and drawer_reached_lever_idle(v)
                         and stub.control(v, 'open-lever-settings') and v)
    session.check('the first summon offers Lever Settings without a composer',
                  first['state'].get('models_chosen') is False and not stub.control(first, 'send'))
    card = frame(session, '01-first')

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

    session.key('ctrl', 'l')
    row = 'thread:' + thread
    session.wait('Ctrl+L lists the completed thread', lambda: (v := session.agent_view())
                 and v['state']['list_view'] and stub.control(v, row))
    listing = frame(session, '07-list', previous=answer)
    stub.click_control(row, click=session.click)
    opened = session.wait('clicking the row opens the answer',
                          lambda: (v := session.agent_view()) and completed(v) and v)
    session.check('the same thread reopens with its original message and answer',
                  opened['state']['thread'] == thread and opened['state']['turns'][0]['message'] == DRAFT
                  and opened['state']['turns'][0]['answer'] == turn['answer'])
    frame(session, '08-reopened', previous=listing)
