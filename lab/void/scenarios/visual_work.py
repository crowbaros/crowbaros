import base64
import json
from pathlib import Path
import shlex

import guest
from scenarios import side, visual_turn


def compare(stage, frame, before):
    width, height, rows = frame
    if (width < visual_turn.WIDTH or height < visual_turn.HEIGHT or len(rows) != height
            or any(len(row) != width * 3 for row in rows)):
        return 'retry'

    def band(top, bottom, color):
        left, right = width // 4, width // 2
        expected = bytes(color) * (right - left)
        return all(row[3 * left:3 * right] == expected for row in rows[top:bottom])

    if stage == 'before':
        blue = band(height // 5, height // 3, visual_turn.BLUE)
        green = band(height * 3 // 4, height * 5 // 6, visual_turn.GREEN)
        return 'edit' if blue and green else 'retry'
    if not before or before[:2] != frame[:2]:
        return 'retry'
    wanted = [row.replace(bytes(visual_turn.BLUE), bytes(visual_turn.GOLD)) for row in before[2]]
    if stage == 'defect':
        brown = [row.replace(bytes(visual_turn.GREEN), bytes(visual_turn.BROWN)) for row in wanted]
        return 'restore' if rows == brown else 'retry'
    return 'verified' if stage == 'corrected' and rows == wanted else 'retry'


def undisturbed(snapshot, person, thread, window=None):
    landscape = [(c['address'], c.get('thread'), c['workspace']['id']) for c in snapshot['clients']
                 if c['class'] == visual_turn.APP]
    return (snapshot['workspace'] == 1 and not snapshot.get('visiting') and not snapshot['locked']
            and snapshot['active']['address'] == person
            and landscape == ([(window, thread, 0)] if window else []))


def calls_match(calls, window):
    keys, captures = [], [0]
    for name, args in calls:
        if name == 'desktop_context' and not args:
            continue
        if args.get('id') != window:
            return False
        if name == 'capture_window' and args.get('fresh') is True:
            captures[-1] += 1
        elif name == 'key' and args.get('capture') is False:
            keys.append(args.get('key'))
            captures.append(0)
        else:
            return False
    return keys == ['g', 'r'] and all(1 <= count <= visual_turn.ATTEMPTS for count in captures)


def inputs(stub):
    return [line[6:] for line in side.read(stub, 'input.log').splitlines() if line.startswith('input ')]


def settled(read, prior):
    last = None

    def probe():
        nonlocal last
        events, before = read(), last
        last = events
        return events if events == before and events.count('MouseMove') > prior.count('MouseMove') else None

    return probe


def inspect(stub, stage, name, before):
    session = stub.session
    path = session.work / f'visual-work-{name}-{stage}.png'
    for attempt in range(visual_turn.ATTEMPTS):
        base = f'{stage}-{attempt}'
        command = 'base64 -w0 ' + shlex.quote(f'{stub.tmp}/{base}.png')
        data = session.wait(f'The thread returns a fresh {stage} image',
                            lambda: session.guest.ssh(command, check=False).stdout.strip())
        path.write_bytes(base64.b64decode(data, validate=True))
        frame = guest.png_pixels(path)
        verdict = compare(stage, frame, before)
        if verdict != 'retry':
            return frame, base, verdict
        side.fixture_file(stub, base + '.txt', verdict)
    raise AssertionError(f'Missing or stale {stage} pixels')


def completed(stub, thread, number):
    def finished():
        turns = side.record(stub, thread)['turns']
        if len(turns) == number and turns[-1]['state'] != 'working':
            if turns[-1]['state'] != 'done':
                raise AssertionError(f'Turn {number} ended in {turns[-1]["state"]}')
            return turns[-1]

    return stub.session.wait(f'Turn {number} finishes', finished)


def kept_out(card, turn, window):
    replies = json.loads(turn['answer'])['replies']
    return (card['kind'] == 'use_window' and card.get('target') == window
            and len(replies) == 1 and 'error' in replies[0])


def borrow(stub, parent):
    session = stub.session
    side.fixture_file(stub, 'tool-calls', json.dumps(
        [{'name': 'apps_start', 'arguments': {'id': 'com.crowbaros.Editor.desktop'}}]))
    sent = side.person(stub, op='send', text='Use the review tools', thread=parent)
    window = session.wait('The thread opens Editor', lambda: next((
        c['address'] for c in session.snapshot()['clients']
        if c['class'] == 'com.crowbaros.Editor' and c.get('thread') == parent), None))
    completed(stub, parent, sent['turn'])
    side.fixture_file(stub, 'window-calls', json.dumps([{'name': 'key', 'arguments': {'id': window, 'key': 'Return'}}]))
    receipt = side.person(stub, op='work', thread=parent, turn=sent['turn'], key='borrow', instance='fixture',
                          model='fixture', effort='high', brief='Open the sample app.')
    session.check('Lever accepts work for a child', receipt['reply'] == 'work-accepted')
    child = receipt['child']
    card = session.wait('The child asks for its own share', lambda: next((
        card for card in side.record(stub, child)['turns'][0].get('share_requests', [])
        if card['state'] == 'waiting'), None))
    stub.lever_surface({'op': 'answer-share', 'thread': child, 'request': card['request'], 'answer': 'no'})
    session.check('A child cannot act on its parent’s window', kept_out(card, completed(stub, child, 1), window))


def exercise(stub, person):
    session = stub.session
    session.qmp.pointer(0.45, 0.5)
    prior = inputs(stub)
    session.qmp.pointer(0.55, 0.5)
    baseline = session.wait('The personal window receives pointer motion', settled(lambda: inputs(stub), prior))
    session.capture('visual-work-01-person')
    sent = side.person(stub, op='send', text=visual_turn.EDIT, cwd='/tmp', instance='fixture')
    session.check('Lever accepts an ordinary edit', sent['reply'] == 'sent')
    thread = sent['thread']
    window = session.wait('The thread opens its own landscape', lambda: next((
        c['address'] for c in session.snapshot()['clients']
        if c['class'] == visual_turn.APP and c.get('thread') == thread), None))
    before = None
    for index, stage in enumerate(('before', 'defect', 'corrected')):
        frame, base, verdict = inspect(stub, stage, f'{2 + index * 2:02}', before)
        if stage == 'before':
            before = frame
        session.capture(f'visual-work-{3 + index * 2:02}-person')
        session.check(f'{stage} keeps the same Agent window, personal workspace, focus and pointer',
                      undisturbed(session.snapshot(), person, thread, window)
                      and inputs(stub) == baseline)
        session.check(f'{stage} landscape comparison', verdict == ('edit', 'restore', 'verified')[index], verdict)
        side.fixture_file(stub, base + '.txt', verdict)
    turn = completed(stub, thread, 1)
    session.check('One request includes the correction and recheck',
                  turn['message'] == visual_turn.EDIT and 'restored the green' in turn['answer']
                  and not turn.get('requests'))
    calls = [json.loads(line) for line in side.read(stub, 'visual-calls').splitlines()]
    session.check('Only the thread window receives input and fresh captures', calls_match(calls, window))
    session.wait('The thread closes the landscape', lambda: not any(
        c['address'] == window for c in session.snapshot()['clients']))
    for number, (message, expected) in enumerate(((visual_turn.SKIP, 'skipped the visual check'),
                                                  (visual_turn.COUNT, '576 pixels'),
                                                  (visual_turn.EDIT, '32 by 18. The colors remain visually unverified')), 2):
        if message == visual_turn.EDIT:
            side.fixture_file(stub, 'text-only', '')
        reply = side.person(stub, op='send', text=message, thread=thread)
        session.check(f'Turn {number} stays in the thread', reply['reply'] == 'sent' and reply['thread'] == thread)
        result = completed(stub, thread, number)
        session.check(f'{message} — {expected}', expected in result['answer'] and not result.get('requests')
                      and not result.get('acts') and undisturbed(session.snapshot(), person, thread))
    session.capture('visual-work-08-person')
    session.check('Opt-out, nonvisual work and unavailable images take no further desktop actions',
                  [json.loads(line) for line in side.read(stub, 'visual-calls').splitlines()] == calls
                  and inputs(stub) == baseline)
    session.qmp.click()
    session.tap('p')
    session.wait('The personal window receives P', lambda: 'P' in inputs(stub)[len(baseline):])
    session.check('The person can still click and type without moving',
                  inputs(stub) == baseline + ['MouseButtonPress', 'P'])
    borrow(stub, thread)


def run(session):
    with side.scripted_codex(session) as stub:
        script = shlex.quote(stub.tmp + '/visual_turn.py')
        session.guest.ssh(f'cat > {script} && chmod 644 {script}', input=Path(visual_turn.__file__).read_text())
        try:
            person = session.probe_window(f'python3 {script} person', visual_turn.PERSON_APP,
                                          shlex.quote(stub.tmp + '/input.log'))
            exercise(stub, person['address'])
        finally:
            session.run(f"pkill -f '^python3 {script} person$' || true")
