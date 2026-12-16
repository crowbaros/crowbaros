"""Observe real Editor changes at the guest display using one host monotonic clock."""
from pathlib import Path
import re
import tempfile
import time

from scenarios import documents


WHEEL_STEPS = 36
WHEEL_HZ = 60
SCREEN_WIDTH = 1280
ROW_BYTES = SCREEN_WIDTH * 3
TOP = 170
HEIGHT = 220
NOTE = '\n# Route notes\n\n' + ''.join(f'- {n:04d}  ' + 'landmark ' * (1 + n % 6) + '\n' for n in range(800))
INK = bytes(int(i > 140) for i in range(256))


def read_screen(qmp, path):
    qmp.command('screendump', filename=str(path), device='gpu0', head=0, format='ppm')
    with path.open('rb') as stream:
        if [stream.readline() for _ in range(3)] != [b'P6\n', b'1280 960\n', b'255\n']:
            raise AssertionError('expected a 1280 × 960 RGB display')
        stream.seek(TOP * ROW_BYTES, 1)
        pixels = stream.read(HEIGHT * ROW_BYTES)
        if len(pixels) != HEIGHT * ROW_BYTES:
            raise AssertionError('incomplete display capture')
        return pixels


def ink(pixels, left, top, width, height):
    start = (top - TOP) * ROW_BYTES + left * 3 + 1
    offsets = range(start, start + height * ROW_BYTES, ROW_BYTES)
    return b''.join(pixels[y:y + 3 * width:3] for y in offsets).translate(INK)


def typed(pixels):
    return ink(pixels, 120, 179, 200, 10).count(1)


def preview(pixels):
    return ink(pixels, 60, 215, 100, 30).count(1) > 160


def visible_rows(pixels):
    return ink(pixels, 85, 265, 210, 110)


def rows_moved(before, after):
    return (int.from_bytes(before, 'little') ^ int.from_bytes(after, 'little')).bit_count() > 100


def button(qmp, name):
    qmp.command('input-send-event', events=[
        {'type': 'btn', 'data': {'down': down, 'button': name}} for down in (True, False)])


def elapsed(start):
    return round((time.monotonic() - start) * 1000, 3)


def response(send, read, ready, action):
    start = time.monotonic()
    send()
    polls = []
    while elapsed(start) < 3000:
        pixels = read()
        polls.append(elapsed(start))
        if ready(pixels):
            return {'polls_ms': polls}
    raise TimeoutError(f'no visible {action} within 3 seconds')


def scroll(qmp, read):
    previous = visible_rows(read())
    sent, polls, updates = [], [], []
    start = time.monotonic()
    due = 0
    while len(sent) < WHEEL_STEPS or elapsed(start) < sent[-1] + 200:
        now = elapsed(start)
        if len(sent) < WHEEL_STEPS and now >= due:
            sent.append(now)
            button(qmp, 'wheel-down')
            due = max(due + 1000 / WHEEL_HZ, now + 500 / WHEEL_HZ)
        frame = visible_rows(read())
        polls.append(elapsed(start))
        if rows_moved(previous, frame):
            updates.append(polls[-1])
            previous = frame
    if len(updates) < 2:
        raise AssertionError('wheel input produced no visible movement')
    return {'sent_ms': sent, 'polls_ms': polls, 'updates_ms': updates}, previous


def copy(session):
    session.key('ctrl', 'c')
    return session.clipboard('text/plain;charset=utf-8', 'com.crowbaros.Editor')


def current_row(session):
    session.tap('home')
    session.key('shift', 'end')
    line = copy(session)
    match = re.fullmatch(rb'- (\d{4})  (landmark )+', line)
    if not match:
        raise AssertionError('expected a numbered route line under the pointer')
    return int(match[1])


def exercise(session, read, runs):
    session.wait('the first source line is blank and the list is visible',
                 lambda: (pixels := read()) and typed(pixels) <= 10 and visible_rows(pixels).count(1) > 300)
    session.capture('interaction-01-source')
    keys = []
    for _ in range(runs):
        before = typed(read())
        keys.append(response(lambda: session.tap('m'), read, lambda p: typed(p) > before + 13, 'typed letter'))
        time.sleep(0.08)
    session.capture('interaction-02-typed')
    session.qmp.pointer(323 / 1280, 91 / 960)
    clicks = []
    for i in range(runs):
        if preview(read()):
            raise AssertionError('expected source before clicking Preview')
        clicks.append(response(lambda: button(session.qmp, 'left'), read, preview, 'Markdown heading'))
        if i == 0:
            session.capture('interaction-03-preview')
        button(session.qmp, 'left')
        session.wait('Edit restores the typed source',
                     lambda: not preview(pixels := read()) and typed(pixels) > 13, timeout=5)
    session.key('ctrl', 'a')
    session.check('The entire edited note matches the typed input', copy(session) == ('m' * runs + NOTE).encode())
    session.key('ctrl', 'home')
    session.click(640, 480)
    row = current_row(session)
    session.check('Scroll starts at the top of the note', row == 10)
    bursts = []
    for _ in range(runs):
        burst, last_rows = scroll(session.qmp, read)
        session.qmp.click()
        new_row = current_row(session)
        if rows_moved(last_rows, visible_rows(read())):
            raise AssertionError('scroll position changed after sampling ended')
        burst.update(start_row=row, end_row=new_row)
        if new_row <= row:
            raise AssertionError(f'scroll did not advance the document from row {row}')
        bursts.append(burst)
        row = new_row
    session.capture('interaction-04-scrolled')
    return {'keys': keys, 'clicks': clicks, 'scroll': bursts}


def run(session, runs):
    person, _ = session.person()
    with session.backup_config((), prefix='timing-') as directory, tempfile.TemporaryDirectory(dir='/dev/shm') as tmp:
        path = directory + '/timing.md'
        session.python(f'from pathlib import Path; Path({path!r}).write_text({NOTE!r})', person)
        window = documents.open_document(session, 'Editor', path, '/tmp/editor-timing.log')
        raw = Path(tmp) / 'display.ppm'
        result = exercise(session, lambda: read_screen(session.qmp, raw), runs)
        session.check('The original document still has focus', documents.focused(session, 'Editor', 'timing.md') == window)
        session.key('ctrl', 's')
        documents.close_document(session, 'Editor', 'w')
        return result
