from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle, qmp_keys_for_text
from scenarios.agent_threads import StubModelSession
from scenarios.drawer import frame


CHAPTER = 'chapters/04-the-ferry-crossing-at-dawn.txt'
PROMPT = 'Revise the crossing and add a map'
QUESTION = 'Remind me when the ferry leaves'
DRAFT = 'Keep the map on the next page'
BEFORE = 'The ferry leaves at dawn.'
AFTER = 'The ferry leaves at noon.'
COMMAND = (f"printf 'Early draft.\\n' > {CHAPTER} && printf '{AFTER}\\n' > {CHAPTER} && "
           "printf 'Changed' > notes.txt && printf 'Keep' > notes.txt && printf '\\000west' > map.bin")
RULE = {'match': PROMPT, 'tool_call': {'name': 'shell', 'arguments': {
    'command': COMMAND, 'description': PROMPT}},
    'after_tool': 'The chapter and map are ready.'}
LAYOUT = 'chapters/05-the-last-crossing-before-the-lighthouse-goes-dark.txt'
PARAGRAPH = ('At the far end of the pier the passengers turn towards the lighthouse. '
             'The map on the same page shows the last crossing before the light goes out.')
REVISION = PARAGRAPH.replace('same page', 'next page')
PAGES = (f"printf '{REVISION}\\n' > {LAYOUT} && mkdir pages && mv chapters/layout-draft.txt pages/00.txt && "
         "for page in 01 02 03 04 05 06 07 08; do printf 'Page %s\\n' \"$page\" > \"pages/$page.txt\"; done")
LAYOUT_RULE = {'match': DRAFT, 'tool_call': {'name': 'shell', 'arguments': {
    'command': PAGES, 'description': 'Lay out the pages'}},
    'after_tool': 'The map is on the following page.'}


def run(session):
    rules = [RULE, {'match': QUESTION, 'reply': AFTER}, LAYOUT_RULE]
    with StubModelSession(session, seed_clipboard=False, rules=rules) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('the local Model is ready', lambda: (v := session.agent_view()) and stub.control(v, 'send')
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        exercise(stub)


def saved_diff(stub, thread):
    request = {'op': 'read-changes', 'thread': thread, 'turn': 1}
    files = stub.lever_surface(request)
    stub.session.check('only the revised chapter and added binary map remain in the file list',
                       files.get('files') == [dict(path=CHAPTER, kind='modified', detail='text'),
                                              dict(path='map.bin', kind='added', detail='binary')]
                       and 'diff' not in files)
    patch = stub.lever_surface(dict(request, file=0)).get('diff', '')
    stub.session.check('the saved diff shows only the original and final lines',
                       [line for line in patch.splitlines() if line.startswith(('-', '+'))
                        and not line.startswith(('---', '+++'))] == ['-' + BEFORE, '+' + AFTER])
    return patch


def type_draft(session, text):
    for keys in qmp_keys_for_text(text):
        if len(keys) == 1:
            session.tap(keys[0])
        else:
            session.key(*keys)
    session.wait(f'the composer holds “{text}”', lambda: session.agent_view()['draft'] == text)


def exercise(stub):
    session = stub.session
    book = stub.tmp + '/Book'
    session.python(f"""
from pathlib import Path
book = Path({book!r})
(book / 'chapters').mkdir(parents=True)
(book / {CHAPTER!r}).write_text({BEFORE!r} + '\\n')
(book / 'notes.txt').write_text('Keep')
""", stub.person)
    project = stub.lever_surface({'op': 'open-project', 'path': book})['project']
    session.key('ctrl', 'l')
    stub.click_control('new-thread-in:' + project, click=session.click)
    session.wait('the draft targets the book', lambda: (v := session.agent_view())
                 and v['state'].get('cwd') == book and stub.control(v, 'send'))
    type_draft(session, PROMPT)
    session.tap('ret')
    thread = session.wait('Lever starts the project thread', lambda: session.agent_view()['state']['thread'])
    stub.finish_pwd_turn(thread, book, PROMPT, first=True, click=session.click)
    type_draft(session, QUESTION)
    session.tap('ret')
    stub.finish_pwd_turn(thread, book, QUESTION, click=session.click)
    session.wait('the second turn has a complete comparison with no changes',
                 lambda: session.agent_view()['state']['turns'][-1].get('changes') == dict(files=0, incomplete=False))
    for width in (379, 360):
        session.key('ctrl', 'alt', 'right')
        session.wait(f'the drawer narrows to {width} pixels', lambda: (edge := stub.control(session.agent_view(), 'resize'))
                     and edge['x'] - 1 == 1280 - width)

    def visible(control):
        return session.wait('the saved turn shows ' + control, lambda: (v := session.agent_view())
                            and v['state']['connected'] and v['state']['thread'] == thread
                            and (item := stub.control(v, control)) and 920 <= item['x'] < item['x'] + item['w'] <= 1280
                            and v)

    def expand():
        stub.click_control('change-view', click=session.click)
        listed = visible('change-file:1:0')
        session.check('the file list has its own view outside the conversation',
                      not any(c['id'].startswith('burst:') for c in listed['controls']))
        session.check('the chapter diff stays folded and the map is marked binary',
                      not stub.control(listed, 'change-diff:1:0') and stub.control(listed, 'change-binary:1:1'))

    def show_diff():
        stub.click_control('change-file:1:0', click=session.click)
        visible('change-diff:1:0')

    type_draft(session, DRAFT)
    summary = visible('change-view')
    first_burst = next((c['id'] for c in summary['controls'] if c['id'].startswith('burst:')), None)
    session.check('two saved changes add no details to the conversation',
                  summary['state']['turns'][0]['changes'] == dict(files=2, incomplete=False)
                  and bool(first_burst) and bool(stub.control(summary, 'changes:1'))
                  and not stub.control(summary, 'changes:2') and not stub.control(summary, 'change-file:1:0'))
    folded = frame(session, 'changes-01-thread', min_canvas=0.25)
    expand()
    files = frame(session, 'changes-02-files', previous=folded, min_canvas=0.25)
    stub.click_control('changes:2', click=session.click)
    latest = visible('changes:1')
    session.check('the later turn has its own empty file list and leaves the draft intact',
                  latest['draft'] == DRAFT and not stub.control(latest, 'change-file:1:0'))
    empty = frame(session, 'changes-03-empty', previous=files, min_canvas=0.25)
    stub.click_control('changes:1', click=session.click)
    visible('change-file:1:0')
    show_diff()
    frame(session, 'changes-04-diff', previous=empty, min_canvas=0.25)
    patch = saved_diff(stub, thread)
    sends = sum(r['has_tools'] for r in stub.stub_requests())

    session.tap('esc')
    returned = visible(first_burst)
    session.check('Escape returns to the thread with its draft intact',
                  returned['draft'] == DRAFT and not stub.control(returned, 'change-file:1:0'))
    frame(session, 'changes-05-returned', min_canvas=0.25)
    session.python(f"from pathlib import Path\nPath({book + '/' + CHAPTER!r}).write_text('Later edit')", stub.person)
    session.run('sv stop /var/service/crowbar-lever')
    try:
        session.wait('the drawer loses its connection', lambda: not session.agent_view()['state']['connected'])
    finally:
        session.run('sv start /var/service/crowbar-lever')
    visible('change-view')
    expand()
    show_diff()
    frame(session, 'changes-06-restored', min_canvas=0.25)
    session.check('a later edit and Lever restart leave the saved comparison intact', saved_diff(stub, thread) == patch)
    session.check('opening the saved comparison starts no harness and sends no message',
                  not stub.lever_surface({'op': 'status'})['harness_started']
                  and sum(r['has_tools'] for r in stub.stub_requests()) == sends)
    stub.click_control('change-view', click=session.click)
    session.check('closing Changes returns to the saved draft', visible(first_burst)['draft'] == DRAFT)
    session.python(f"""
from pathlib import Path
book = Path({book!r})
(book / {LAYOUT!r}).write_text({PARAGRAPH!r} + '\\n')
(book / 'chapters/layout-draft.txt').write_text('Opening page')
""", stub.person)
    session.tap('ret')
    session.wait('the saved draft starts a third turn', lambda: len(session.agent_view()['state']['turns']) == 3)
    stub.finish_pwd_turn(thread, book, DRAFT, click=session.click)
    session.wait('the layout has eleven changed files',
                 lambda: session.agent_view()['state']['turns'][-1].get('changes') == dict(files=11, incomplete=False))
    stub.click_control('change-view', click=session.click)
    stub.click_control('change-file:3:0', click=session.click)
    visible('change-diff:3:0')
    visible('change-file:3:1')
    layout = frame(session, 'changes-07-layout', min_canvas=0.25)
    session.tap('end')
    visible('change-file:3:10')
    stub.click_control('change-file:3:10', click=session.click)
    last = visible('change-diff:3:10')
    session.check('the last file opens above the composer and folds the first comparison',
                  stub.control(last, 'change-file:3:10') and not stub.control(last, 'change-diff:3:0'))
    opened = frame(session, 'changes-08-last', previous=layout, min_canvas=0.25)
    session.key('shift', 'tab')
    session.tap('ret')
    previous = visible('change-diff:3:9')
    session.check('Shift+Tab and Enter open the previous page from the last clicked file',
                  stub.control(previous, 'change-file:3:9') and not stub.control(previous, 'change-diff:3:10'))
    frame(session, 'changes-09-keyboard', previous=opened, min_canvas=0.25)
