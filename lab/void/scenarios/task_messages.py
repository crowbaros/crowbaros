import json

from scenarios import drafts, drawer, group_stop, side

EXCHANGE = [
    ('Question for parent · Draft', 'Which section needs a check?'),
    ('Parent’s answer to Draft', 'Check the recovery section.'),
    ('Direct · Draft to Examples', 'How many recovery examples are there?'),
    ('Group · Examples · Relayed from Draft', 'Both examples are covered.'),
]
DECISION = 'Which draft may I quote?'


def in_terminal(text, waiting):
    lines = [line.strip() for line in text.splitlines()]
    expected = [piece for pair in EXCHANGE for piece in pair]
    return ([line for line in lines if line in expected] == expected and DECISION not in text
            and text.count('Waiting for you') == int(waiting)
            and ('crowbar-agent stop-group ' in text) == waiting)


def in_drawer(view, parent, waiting):
    if not side.visible(view, parent):
        return None
    turns = view['state']['turns']
    tasks = [t for turn in turns for t in turn.get('tasks', [])]
    if len(tasks) != 2 or any(turn.get('requests') for turn in turns):
        return None
    draft, examples = tasks
    if (draft['group'] != examples['group'] or draft.get('waiting', False) != waiting
            or examples.get('waiting') or examples.get('discussion') or examples['state'] != 'done'
            or draft['state'] != ('working' if waiting else 'done')):
        return None
    messages = (draft.get('discussion') or {}).get('messages', [])
    if [m['text'] for m in messages] != [body for _, body in EXCHANGE]:
        return None
    child, other = draft['child']['thread'], examples['child']['thread']
    identities = [(m['sender']['thread'], m.get('to'), m['kind']) for m in messages]
    if (identities == [(child, parent, 'question'), (parent, child, 'answer'),
                       (child, other, 'message'), (other, None, 'message')]
            and all(m['origin'] == draft['child'] for m in messages)
            and [m.get('reply_to') for m in messages] == [None] + [m['id'] for m in messages[:-1]]):
        return child
    return None


def run(session):
    with side.scripted_codex(session) as stub:
        side.fixture_file(stub, 'with-forks')
        drafts.open_drawer(session)
        parent = group_stop.open_parent(stub, 'Review the chapter')
        assignments = [dict(side.TARGET, brief='Check the draft.', purpose='Draft'),
                       dict(side.TARGET, brief='Count the examples.', purpose='Examples')]
        request = dict(key='draft', purpose='Review the draft', report='group', messages=True,
                       assignments=assignments)
        side.fixture_file(stub, 'discussion', json.dumps(request))
        side.send(stub, 'Discuss the draft', parent)
        child = session.wait('the group shows a question, answer, direct message and relay',
                             lambda: in_drawer(session.agent_view(), parent, True), timeout=45)
        session.check('only Draft needs a decision and the terminal agrees on the discussion',
                      in_terminal(stub.crowbar_agent('tasks ' + parent), True))
        summary = stub.crowbar_agent('decisions')
        session.check('the routine discussion stays with the parent and only the private choice is listed',
                      summary.count('Waiting for an answer') == 1 and 'crowbar-agent --resume ' + child in summary
                      and DECISION not in summary and all(body not in summary for _, body in EXCHANGE))
        decision = stub.crowbar_agent('--resume ' + child + ' </dev/null 2>&1')
        session.check('the terminal opens the protected decision in Draft with its parent link',
                      all(piece in decision for piece in (parent, DECISION, 'Published draft', 'Neither'))
                      and EXCHANGE[0][1] not in decision)
        session.wait('the mark points to just the child',
                     lambda: [r['thread'] for r in drawer.waiting_links(session.agent_view())] == [child])
        first = drawer.frame(session, 'messages-01-group', min_canvas=0.20)
        session.key('ctrl', 'shift', 'l')
        session.wait('the shortcut opens the protected question in Draft',
                     lambda: (v := session.agent_view()) and side.visible(v, child)
                     and 'request-back' in side.controls(v) and (ask := stub.waiting_request(v))
                     and ask['questions'][0]['prompt'] == DECISION)
        opened = drawer.frame(session, 'messages-02-question', previous=first, min_canvas=0.20)
        session.key('alt', '1')
        session.wait('Published draft settles the original request',
                     lambda: (v := session.agent_view()) and side.visible(v, child)
                     and not drawer.waiting_links(v)
                     and v['state']['turns'][0]['answer'] == 'Checked the published draft.')
        settled = drawer.frame(session, 'messages-03-answered', previous=opened, min_canvas=0.20)
        session.key('alt', 'left')
        session.wait('Back returns to the same discussion with both assignments settled',
                     lambda: in_drawer(session.agent_view(), parent, False) == child)
        session.check('the terminal keeps the messages after the decision',
                      in_terminal(stub.crowbar_agent('tasks ' + parent), False))
        drawer.frame(session, 'messages-04-parent', previous=settled, min_canvas=0.20)
