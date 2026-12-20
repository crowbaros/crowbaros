"""Focused document checks on the default 1280 × 960 desktop."""
import base64
import re
import shlex
import struct

from desktop_session import canvas_fraction, frames_differ, like
import guest
from scenarios import apps, default_apps, notifications, visual_quote


NOTE = '# Field notes\n\nStatus: **draft**\n\n- Check the route\n- Pack water\n'


def focused(session, app, filename):
    active = session.snapshot()['active']
    return (active.get('class') == 'com.crowbaros.' + app
            and active.get('title') == f'{filename} — {app}' and active.get('address'))


def open_document(session, app, path, log):
    filename = path.rsplit('/', 1)[-1]
    session.as_app('xdg-open ' + shlex.quote(path), log)
    return session.wait(f'{app} opens {filename} and takes focus', lambda: focused(session, app, filename))


def close_document(session, app, key):
    session.key('ctrl', key)
    session.wait(f'{app} closes', lambda: not any(
        c['class'] == 'com.crowbaros.' + app for c in session.snapshot()['clients']))


def frame(session, app, filename, window, stage, ready, previous=None):
    name = f'{app.lower()}-{stage}'
    candidate = None

    def painted():
        nonlocal candidate
        session.capture(name)
        width, height, rows = guest.png_pixels(session.work / f'{name}.png')
        if (width, height) != (1280, 960):
            raise AssertionError(f'{name}.png expected 1280 × 960, got {width} × {height}')
        body = [row[64 * 3:940 * 3] for row in rows[80:670]]
        if not ready(body) or (previous is not None and not frames_differ(previous, body, channels=1500)):
            candidate = None
            return None
        settled = candidate is not None and not frames_differ(candidate, body)
        candidate = body
        return body if settled else None

    pixels = session.wait(f'{name}.png settles with {filename} visible', painted, timeout=15)
    session.check(f'{name}.png shows {filename} with keyboard focus', focused(session, app, filename) == window)
    return pixels


def note_visible(body):
    return (0.50 < canvas_fraction(body, 'dark') < 0.95
            and sum(channel > 180 for row in body[100:230] for channel in row[:900]) > 300)


def editor(session):
    person, _ = session.person()
    with session.backup_config((), prefix='editor-') as directory:
        path = directory + '/notes.md'
        session.python(f'from pathlib import Path; Path({path!r}).write_text({NOTE!r})', person)
        window = open_document(session, 'Editor', path, '/tmp/editor-open.log')

        def capture(stage, previous=None):
            return frame(session, 'Editor', 'notes.md', window, stage, note_visible, previous)

        def read_note():
            return base64.b64decode(session.run('base64 ' + shlex.quote(path)))

        opened = capture('01-open')
        session.key('ctrl', 'h')
        session.type('draft')
        session.tap('ret')
        session.type('ready')
        prompt = capture('02-replace', opened)
        session.tap('ret')
        edited = capture('03-edited', prompt)
        session.key('ctrl', 'w')
        discard = capture('04-discard', edited)
        session.tap('esc')
        session.key('ctrl', 'shift', 'p')
        preview = capture('05-preview', discard)
        session.check('Preview differs from the edited source', frames_differ(edited, preview, channels=1500))
        session.check('Replace, cancel close and preview leave the file untouched', read_note() == NOTE.encode())

        session.key('ctrl', 'shift', 'p')
        session.key('ctrl', 's')
        saved = NOTE.replace('draft', 'ready').encode()
        session.wait('Editor writes the replacement', lambda: read_note() == saved)
        capture('06-saved', preview)
        close_document(session, 'Editor', 'w')
        session.check('Save changes only the requested word', read_note() == saved)

        window = open_document(session, 'Editor', path, '/tmp/editor-reopen.log')
        capture('07-reopened')
        session.key('ctrl', 'a')
        session.key('ctrl', 'c')
        copied = session.wait('Editor copies the reopened buffer',
                              lambda: session.clipboard('text/plain;charset=utf-8', 'com.crowbaros.Editor'))
        session.check('The reopened buffer matches the entire saved note', copied == saved)
        close_document(session, 'Editor', 'w')


def viewer(session):
    with session.backup_config((), prefix='viewer-') as directory:
        apps.write_viewer_fixtures(session, directory)
        viewer_images(session, directory)
        viewer_pdf(session, directory)
        viewer_quotes(session, directory)
        viewer_reading(session, directory)
        viewer_signing(session, directory)
        viewer_quiet(session, directory)
        viewer_folder(session, directory)
        viewer_media(session, directory)
        viewer_proofing(session, directory)


def viewer_quotes(session, directory):
    filename = 'sample.png'
    window = open_document(session, 'Viewer', directory + '/' + filename, '/tmp/viewer-quotes.log')
    for theme in ('dark', 'light'):
        notifications.use_theme(session, theme)
        name = 'viewer-' + theme
        frame(session, 'Viewer', filename, window, theme + '-08-picture',
              lambda body: color_size(body, (221, 163, 74))[0] > 90)
        visual_quote.offer(session, name + '-09')
        session.key('ctrl', 'shift', 'l')
        session.key('right')
        session.key('shift', 'down')
        session.capture(name + '-10-lasso')
        visual_quote.review_capture(session, name + '-11-area', lambda: session.key('ret'))
        session.key('esc')
        session.tap('d')
        session.qmp.pointer(480 / 1280, 400 / 960)
        session.button(True)
        try:
            session.qmp.pointer(570 / 1280, 480 / 960)
        finally:
            session.button(False)
        session.wait('Redact obscures the center of the picture',
                     lambda: session.region(name + '-12-redact', 505, 425, 32, 32) == bytes(32 * 32 * 3))
        visual_quote.review_capture(session, name + '-13-marked', lambda: session.key('ctrl', 'shift', 'a'))
        if theme == 'light':
            original = 'sha256sum ' + shlex.quote(directory + '/' + filename)
            digest = session.run(original)
            session.key('ctrl', 'shift', 'p')
            session.wait('Files offers to save the edited picture',
                         lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Files')
            session.capture(name + '-13-save-edit')
            session.tap('ret')
            review_theme(session, name + '-13-theme', redacted_preview)
            session.check('Creating a theme preserves the original picture', session.run(original) == digest)
        else:
            session.key('ctrl', 'z')
            session.key('esc')
        session.wait('Quote returns focus to the original Viewer window', lambda: focused(session, 'Viewer', filename) == window)
    close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'dark')
    window = open_document(session, 'Viewer', directory + '/sample.pdf', '/tmp/viewer-page-quote.log')
    frame(session, 'Viewer', 'sample.pdf', window, '14-page', lambda body: color_size(body, (38, 64, 97))[0] > 300)
    session.key('ctrl', 'shift', 'l')

    def lasso():
        session.qmp.pointer(390 / 1280, 170 / 960)
        session.button(True)
        try:
            session.qmp.pointer(700 / 1280, 300 / 960)
            session.capture('viewer-15-page-lasso')
        finally:
            session.button(False)

    card = visual_quote.opening(session, 'viewer-16-page-quote', lasso)
    session.check('Quote shows the blue heading from the selected PDF region', card.count(bytes((38, 64, 97))) > 400)
    visual_quote.dismiss(session, 'viewer-16-page-quote', card)
    session.key('esc')
    session.key('esc')
    close_document(session, 'Viewer', 'q')


def color_size(body, color):
    matches = [sum(like(row[x:x + 3], color) for x in range(0, len(row), 24)) for row in body[::8]]
    return max(matches) * 8, sum(count > 0 for count in matches) * 8


def viewer_images(session, directory):
    log = '/tmp/viewer-image.log'
    window = open_document(session, 'Viewer', directory + '/sample.png', log)
    media_library(session, False)
    session.check('Images leave media controls free', default_apps.player_absent(session))
    gold = (221, 163, 74)
    blue = (74, 163, 221)

    def capture(filename, stage, color, width, height):
        def painted(body):
            w, h = color_size(body, color)
            return abs(w - width) <= 8 and abs(h - height) <= 8

        frame(session, 'Viewer', filename, window, stage, painted)

    capture('sample.png', '01-image', gold, 110, 200)
    session.key('ctrl', 'r')
    session.key('ctrl', 'i')
    capture('sample.png', '02-rotated', gold, 200, 110)
    session.key('ctrl', 'c')
    copied = session.wait('Viewer copies the rotated image', lambda: session.clipboard('image/png'))
    session.check('The rotated PNG on the clipboard is 200 × 320',
                  copied.startswith(b'\x89PNG\r\n\x1a\n') and copied[16:24] == struct.pack('!2I', 200, 320))
    session.key('ctrl', 'i')
    session.tap('right')
    session.wait('Right opens the sibling in the same window',
                 lambda: focused(session, 'Viewer', 'sibling.png') == window)
    capture('sibling.png', '03-sibling', blue, 200, 320)
    close_document(session, 'Viewer', 'q')


def viewer_pdf(session, directory):
    log = '/tmp/viewer-pdf.log'
    window = open_document(session, 'Viewer', directory + '/sample.pdf', log)
    media_library(session, False)
    session.check('PDFs leave media controls free', default_apps.player_absent(session))

    def logged(*events):
        lines = session.run('cat ' + log).splitlines()
        return all(event in lines for event in events)

    def thumbnails(first):
        events = [f'VIEWER thumbnail page={i}' for i in range(first, first + 4)]
        session.wait(f'Viewer renders four visible thumbnails starting at page {first}', lambda: logged(*events))

    def capture(stage, previous=None):
        return frame(session, 'Viewer', 'sample.pdf', window, stage,
                     lambda body: color_size(body, (38, 64, 97))[0] > 300, previous)

    thumbnails(1)
    page = capture('04-pdf')
    session.key('ctrl', 't')
    session.tap('esc')
    session.key('ctrl', 'f')
    session.type('CrowbarOS')
    session.tap('ret')
    session.wait('Viewer finds 24 matches and opens the first on page one',
                 lambda: logged('VIEWER search matches=24')
                 and 'VIEWER search match=1 page=1 ' in session.run('cat ' + log))
    first = capture('05-first-match', page)
    session.tap('esc')
    offset = len(session.run('cat ' + log))
    session.tap('f3')
    session.wait('F3 advances within page one',
                 lambda: 'VIEWER search match=2 page=1 ' in session.run('cat ' + log)[offset:])
    second = capture('06-next-match', first)
    session.check('F3 moves the highlight between the two printed lines', match_highlights(first, second))
    session.check('Search finds 24 matches and advances to the second on page one',
                  logged('VIEWER search matches=24') and frames_differ(first, second))
    session.key('ctrl', 'g')
    session.type('12')
    session.tap('ret')
    session.wait('Viewer renders page twelve', lambda: logged('VIEWER page=12'))
    thumbnails(9)
    capture('07-last-page', second)
    session.key('ctrl', 'shift', 'c')
    copied = session.wait('Viewer copies the current page', lambda: session.clipboard('text/plain;charset=utf-8'))
    session.check('The last page and its copied text agree',
                  b'CrowbarOS Viewer - page 12' in copied and b'CrowbarOS makes room to read.' in copied)
    close_document(session, 'Viewer', 'q')


def match_highlights(first, second):
    def fading_rows(before, after):
        for y in range(220, 510):
            old, new = before[y], after[y]
            if sum(new[x] - old[x] > 24 and abs(new[x + 2] - old[x + 2]) < 20
                   for x in range(170 * 3, 490 * 3, 3)) >= 20:
                yield y

    fading = list(fading_rows(first, second))
    deepening = list(fading_rows(second, first))
    return len(fading) >= 4 and len(deepening) >= 4 and fading[-1] + 15 < deepening[0]


def heading_bounds(body):
    blue = bytes((38, 64, 97))
    spans = [(y + 80, 254 + row[190 * 3:].find(blue) // 3)
             for y, row in enumerate(body) if row[190 * 3:].count(blue) > 300]
    if not spans or spans[-1][0] - spans[0][0] < 90:
        raise AssertionError('the PDF heading is not visible')
    return min(x for _, x in spans), spans[0][0], (spans[-1][0] - spans[0][0] + 1) / 100


def heading_selected(before, after, bounds):
    left, top, scale = bounds

    def changed(x):
        start = (left - 64 + round(x * scale)) * 3
        y = top - 80 + round(44 * scale)
        return sum(abs(a - b) > 14 for a, b in zip(before[y][start:start + 30], after[y][start:start + 30])) >= 5

    return all(changed(x) for x in (19, 48, 91, 116)) and not any(changed(x) for x in (7, 139, 168))


def viewer_reading(session, directory):
    log = '/tmp/viewer-reading.log'
    window = open_document(session, 'Viewer', directory + '/sample.pdf', log)
    session.wait('Viewer loads the page', lambda: 'VIEWER loaded kind=pdf' in session.run('cat ' + log))

    def capture(stage, previous=None, width=300):
        return frame(session, 'Viewer', 'sample.pdf', window, stage,
                     lambda body: color_size(body, (38, 64, 97))[0] > width, previous)

    body = capture('17-text')
    left, top, scale = heading_bounds(body)
    y = (top + 45 * scale) / 960
    session.qmp.pointer((left + 21 * scale) / 1280, y)
    session.button(True)
    try:
        session.qmp.pointer((left + 108 * scale) / 1280, y)
    finally:
        session.button(False)
    frame(session, 'Viewer', 'sample.pdf', window, '18-selection',
          lambda candidate: heading_selected(body, candidate, (left, top, scale)))
    session.key('ctrl', 'c')

    def read_selection():
        return session.clipboard('text/plain;charset=utf-8', refocus=(380, 96))

    copied = session.wait('Viewer copies the selected words', read_selection)
    session.check('Dragging on the page copies just three words', copied == b'A quiet place')
    session.key('shift', 'right')
    session.key('ctrl', 'c')
    session.wait('Shift+Right extends the selection by one word', lambda: read_selection() == b'A quiet place to')
    visual_quote.review_capture(session, 'viewer-18-text-quote', lambda: session.key('ctrl', 'shift', 'a'))
    session.tap('esc')
    for _ in range(7):
        session.key('ctrl', 'equal')
    session.wait('Viewer renders the zoomed page in viewport tiles', lambda: re.search(
        r'VIEWER tile page=1 dpi=(\d+) zoom=300\b', session.run('cat ' + log)))
    session.tap('down')
    session.tap('down')
    capture('19-tiles', body, 540)
    session.key('ctrl', '0')
    notifications.use_theme(session, 'light')
    session.key('ctrl', 'shift', 'o')
    rail = capture('20-outline', body)
    session.click(293, 202)
    session.wait('The second bookmark opens the last page', lambda: 'VIEWER page=12' in session.run('cat ' + log))
    end = capture('21-bookmark', rail)
    session.key('ctrl', 'shift', 'c')
    session.wait('The bookmarked page has the last chapter text', lambda:
                 b'CrowbarOS Viewer - page 12' in (session.clipboard('text/plain;charset=utf-8') or b''))
    first = session.count('VIEWER page=1$', log)
    session.key('ctrl', 'shift', 'o')
    session.key('ctrl', 'shift', 'o')
    session.tap('up')
    session.tap('ret')
    session.wait('The keyboard opens the first bookmark', lambda: session.count('VIEWER page=1$', log) > first)
    capture('21-return', end)
    session.key('ctrl', 'shift', 'c')
    session.wait('The first bookmark restores the heading', lambda:
                 b'A quiet place to read' in (session.clipboard('text/plain;charset=utf-8') or b''))
    close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'dark')


def filled_page(body):
    left, top, scale = heading_bounds(body)
    y = top - 80 - round(42 * scale)

    def has_ink(x):
        center = left - 64 + round(x * scale)
        return sum(v < 100 for row in body[y-24:y+24] for v in row[3*(center-55):3*(center+55):3]) >= 70

    return all(has_ink(x) for x in (70, 180, 279))


def viewer_signing(session, directory):
    person, _ = session.person()
    photo = directory + '/paper.png'
    encoded = base64.b64encode(apps.paper_signature()).decode('ascii')
    session.python(f'import base64; from pathlib import Path; Path({photo!r}).write_bytes(base64.b64decode({encoded!r}))',
                   person)
    path = shlex.quote(directory + '/sample.pdf')
    destination = directory + '/sample-signed.pdf'
    copy = shlex.quote(destination)
    sha = session.run('sha256sum ' + path)
    library = shlex.quote(directory + '/data/crowbaros-viewer/signatures')
    session.as_app('XDG_DATA_HOME=' + shlex.quote(directory + '/data') + ' crowbaros-viewer ' + path,
                   '/tmp/viewer-signing.log')
    window = session.wait('Viewer opens the form', lambda: focused(session, 'Viewer', 'sample.pdf'))

    def picker():
        return session.snapshot()['active'].get('class') == 'com.crowbaros.Files'

    def page(body):
        return color_size(body, (38, 64, 97))[0] > 300

    before = frame(session, 'Viewer', 'sample.pdf', window, '22-original', page)
    session.key('ctrl', 'shift', 's')
    form = frame(session, 'Viewer', 'sample.pdf', window, '23-fill', page, before)
    left, top, scale = heading_bounds(form)

    def spot(x):
        session.click(round(left + x * scale), round(top - 42 * scale))

    spot(70)
    session.key('s')
    session.key('i')
    session.wait('Files opens the signature picker', picker)
    session.key('ctrl', 'l')
    session.type(photo)
    session.key('ret')
    session.wait('Viewer returns to the form', lambda: focused(session, 'Viewer', 'sample.pdf') == window)
    preview = frame(session, 'Viewer', 'sample.pdf', window, '24-paper', page, form)
    session.key('left')
    session.key('left')
    session.capture('viewer-25-threshold')
    session.click(910, 144)
    session.wait('Viewer keeps a private signature', lambda: session.run(
        'stat -c %a ' + library + ' ' + library + '/*.png').splitlines() == ['700', '600'])
    frame(session, 'Viewer', 'sample.pdf', window, '26-ink', page, preview)
    session.key('shift', 'right')
    session.key('right')
    spot(180)
    session.key('t')
    session.type('Receipt')
    session.key('ret')
    spot(279)
    session.key('d')
    frame(session, 'Viewer', 'sample.pdf', window, '27-entries', filled_page)
    notifications.use_theme(session, 'light')
    frame(session, 'Viewer', 'sample.pdf', window, '28-light', filled_page)
    session.key('ctrl', 's')
    session.wait('Files opens the signed copy picker', picker)
    session.capture('viewer-29-save')
    session.tap('ret')
    session.wait('Viewer returns from the save picker', lambda: focused(session, 'Viewer', 'sample.pdf') == window)
    session.wait('Viewer saves the suggested copy', lambda: session.run('test -s ' + copy + ' && echo saved'))
    session.run('qpdf --check ' + copy)
    text = session.run('pdftotext -f 1 -l 1 ' + copy + ' -')
    session.check('The original PDF has the same SHA-256', session.run('sha256sum ' + path) == sha)
    session.check('The original text, entry and date remain searchable',
                  'CrowbarOS makes room to read.' in text and 'Receipt' in text
                  and bool(re.search(r'\d{1,4}[-./]\d{1,2}[-./]\d{1,4}', text)))
    close_document(session, 'Viewer', 'q')
    signed = open_document(session, 'Viewer', destination, '/tmp/viewer-signed.log')
    frame(session, 'Viewer', 'sample-signed.pdf', signed, '30-reopened', filled_page)
    close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'dark')


def gold_band(body):
    row = body[300]
    match = re.search(b'(?:' + bytes((221, 163, 74)) + b'){12,}', row)
    if not match or match.start() % 3:
        return None
    return (64 + match.start() // 3, len(match.group()) // 3)


def landscape_preview(pixels):
    return pixels.count(bytes((221, 163, 74))) > 300 and pixels.count(bytes((74, 163, 221))) > 1500


def redacted_preview(pixels):
    return pixels.count(bytes((221, 163, 74))) > 1200 and pixels.count(bytes(3)) > 170


def review_theme(session, name, preview):
    session.wait('Viewer opens the picture in Theme Studio',
                 lambda: (active := session.snapshot()['active']).get('class') == 'com.crowbaros.ThemeStudio'
                 and active.get('title') == 'Untitled — Theme Studio')
    session.wait('The new theme includes the chosen picture',
                 lambda: preview(session.region(name, 330, 575, 146, 75)))
    session.key('ctrl', 'q')
    session.tap('tab')
    session.tap('ret')


def viewer_quiet(session, directory):
    person, _ = session.person()
    path = directory + '/landscape.png'
    session.python(f"""
from pathlib import Path
import struct, zlib

def chunk(name, data):
    return struct.pack('!I', len(data)) + name + data + struct.pack('!I', zlib.crc32(name + data))

rows = bytearray()
for y in range(1800):
    sky = bytes((42 + y // 30, 68 + y // 18, 130))
    rows.append(0)
    rows.extend(sky * 1950 + bytes((221, 163, 74)) * 180 + bytes((74, 163, 221)) * 870)
header = struct.pack('!2I5B', 3000, 1800, 8, 2, 0, 0, 0)
camera = b'Lab Camera' + bytes(1)
exif = struct.pack('<2sHIHHHIII', b'II', 42, 8, 1, 0x110, 2, len(camera), 26, 0) + camera
Path({path!r}).write_bytes(bytes.fromhex('89504e470d0a1a0a') + chunk(b'IHDR', header) + chunk(b'eXIf', exif)
                          + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))
""", person)
    log = '/tmp/viewer-quiet.log'
    window = open_document(session, 'Viewer', path, log)
    for theme in ('dark', 'light'):
        notifications.use_theme(session, theme)

        def capture(step, check, previous=None):
            return frame(session, 'Viewer', 'landscape.png', window, theme + '-quiet-' + step, check, previous)

        picture = capture('01-fit', lambda body: gold_band(body) and gold_band(body)[1] > 36)
        x, width = gold_band(picture)
        session.scroll(x, 380, direction='up', count=3, delay=0.15)
        zoomed = capture('02-wheel', lambda body: gold_band(body) and gold_band(body)[1] > width * 1.4, picture)
        session.check('The off-center gold stripe stays under the pointer', abs(gold_band(zoomed)[0] - x) < 8)
        session.tap('0')
        session.tap('i')
        tools = capture('03-tools', lambda body: gold_band(body) and gold_band(body)[1] < width - 5, zoomed)
        session.tap('tab')
        quiet = capture('04-hidden', lambda body: gold_band(body) and gold_band(body)[1] >= width, tools)
        session.tap('f')
        full = capture('05-full', lambda body: gold_band(body) and gold_band(body)[1] > width * 1.15, quiet)
        session.key('shift', 'slash')
        help_view = capture('06-keys', lambda body: not gold_band(body), full)
        session.tap('pgdn')
        more_keys = capture('06-more-keys', lambda body: not gold_band(body), help_view)
        session.tap('esc')
        capture('07-no-sheet', lambda body: gold_band(body) and gold_band(body)[1] > width * 1.15, more_keys)
        session.tap('esc')
        capture('08-window', lambda body: gold_band(body) and abs(gold_band(body)[1] - width) <= 4)
        session.tap('esc')
        capture('09-restored', lambda body: gold_band(body) and gold_band(body)[1] < width - 5)
        session.tap('i')
        session.key('ctrl', 'shift', 'w')
        session.wait('Pinning the picture sets the wallpaper', lambda: (session.preferences() or {}).get('custom_wallpaper'))
        session.key('ctrl', 'alt', 'w')
        session.wait('Viewer returns to the theme wallpaper',
                     lambda: (session.preferences() or {}).get('custom_wallpaper') is False)
        session.key('ctrl', 'shift', 'p')
        review_theme(session, 'viewer-' + theme + '-quiet-10-design', landscape_preview)
        session.wait('Discarding the new theme returns to Viewer',
                     lambda: focused(session, 'Viewer', 'landscape.png') == window)
    close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'dark')


def preview_pair(body, previous, current):
    def pixels(start, end, color):
        return sum(row[start * 3:end * 3].count(bytes(color)) for row in body[100:515:4])

    return (pixels(0, 430, previous) > 280 and pixels(510, 876, current) > 280
            and pixels(0, 430, current) < 60 and pixels(510, 876, previous) < 60)


def portrait_fits(body, blue, caption_y):
    width, height = color_size(body, blue)
    return (width >= 48 and abs(height - width * 1.6) < 20
            and not any(bytes(blue) * 12 in row for row in body[caption_y:]))


def viewer_folder(session, directory):
    person, _ = session.person()
    folder = directory + '/Roll'
    gold, blue = (221, 163, 74), (74, 163, 221)
    before, after = (38, 64, 97), (38, 140, 71)
    first, second, pages = (folder + '/' + name for name in ('01.png', '02.png', '03.pdf'))
    data = directory + '/grid-data'
    command = 'XDG_DATA_HOME=' + shlex.quote(data) + ' crowbaros-viewer '
    log = '/tmp/viewer-folder.log'
    session.python(f"""
from pathlib import Path
root = Path({directory!r})
roll = root / 'Roll'
roll.mkdir()
for src, dest in (('sample.png', '01.png'), ('sibling.png', '02.png'), ('sample.pdf', '03.pdf')):
    (roll / dest).write_bytes((root / src).read_bytes())
""", person)

    def start(paths, title):
        session.as_app(command + shlex.join(paths), log)
        return session.wait('Viewer opens ' + title, lambda: focused(session, 'Viewer', title))

    def capture(title, step, check, previous=None):
        return frame(session, 'Viewer', title, window, 'folder-' + step, check, previous)

    def tiles(body):
        return color_size(body, gold)[0] >= 24 and color_size(body, blue)[0] >= 48 and color_size(body, before)[0] >= 48

    window = start([folder], 'Roll')
    grid = capture('Roll', '01-grid', tiles)
    session.key('ctrl', 'equal')
    larger = capture('Roll', '02-bigger', tiles, grid)
    session.check('The portrait fits above its filename at both grid sizes',
                  portrait_fits(grid, blue, 204) and portrait_fits(larger, blue, 260))
    session.check('Enlarging grid tiles grows the portrait preview',
                  color_size(larger, blue)[0] > color_size(grid, blue)[0] + 8)
    session.key('ctrl', 'minus')
    session.tap('home')
    session.tap('ret')
    session.wait('Enter opens the first tile', lambda: focused(session, 'Viewer', '01.png') == window)
    picture = capture('01.png', '03-first', lambda body: color_size(body, gold)[0] > 95)
    session.key('ctrl', 'm')
    capture('Roll', '04-return', tiles, picture)
    session.tap('delete')

    def trash_state():
        return session.python(f"""
from pathlib import Path
from urllib.parse import unquote
root = Path({data!r}) / 'Trash'
source = Path({first!r})
expected = Path({directory!r}, 'sample.png').read_bytes()
entry = root / 'files/01.png'
info = root / 'info/01.png.trashinfo'
if entry.is_file() and info.is_file() and not source.exists() and entry.read_bytes() == expected:
    if 'Path=' + str(source) in unquote(info.read_text()).splitlines():
        print('trashed')
elif not entry.exists() and not info.exists() and source.is_file() and source.read_bytes() == expected:
    print('restored')
""", person).strip()

    session.wait('Delete moves the file and records its original path', lambda: trash_state() == 'trashed')
    deleted = capture('Roll', '05-trash', lambda body: color_size(body, gold)[0] < 8 and color_size(body, blue)[0] > 48)
    session.key('ctrl', 'z')
    session.wait('Undo restores the same bytes and clears the Trash entry', lambda: trash_state() == 'restored')
    capture('Roll', '06-restored', tiles, deleted)
    close_document(session, 'Viewer', 'q')

    window = start([second, first], '02.png')
    session.tap('right')
    session.wait('The playlist follows argument order', lambda: focused(session, 'Viewer', '01.png') == window)
    session.key('ctrl', 'equal')
    zoomed = capture('01.png', '07-zoom', lambda body: color_size(body, gold)[0] > 120)
    session.python(f"""
from pathlib import Path
new = Path({folder!r}) / 'next'
new.write_bytes(Path({second!r}).read_bytes())
new.replace({first!r})
""", person)
    changed = capture('01.png', '08-updated', lambda body: color_size(body, blue)[0] > 220, zoomed)
    session.check('The replacement keeps the manual zoom', abs(color_size(changed, blue)[0] - 240) <= 8)
    session.key('ctrl', 'shift', 'd')
    split = capture('Compare', '09-swipe', lambda body: proofing_colors(body)[0] < 100
                    and proofing_colors(body)[1] > 40000, changed)
    session.tap('1')
    capture('Compare', '09-compare', lambda body: preview_pair(body, gold, blue), split)
    close_document(session, 'Viewer', 'q')

    notifications.use_theme(session, 'light')
    window = start([pages], '03.pdf')
    session.key('ctrl', 'g')
    session.type('12')
    session.tap('ret')
    session.wait('The PDF is on page twelve', lambda: 'VIEWER page=12' in session.run('cat ' + log))
    original = capture('03.pdf', '10-document', lambda body: color_size(body, before)[0] > 300)
    session.python(f"""
from pathlib import Path
path = Path({pages!r})
pdf = path.read_bytes().replace(b'The next page', b'Freshly saved').replace(b'0.15 0.25 0.38 rg', b'0.15 0.55 0.28 rg')
path.write_bytes(pdf)
""", person)
    saved = capture('03.pdf', '11-reloaded', lambda body: color_size(body, after)[0] > 300, original)
    session.key('ctrl', 'shift', 'c')
    copied = session.wait('Viewer copies the saved page', lambda: session.clipboard('text/plain;charset=utf-8'))
    session.check('Saving in place keeps page twelve and updates its text', b'Freshly saved - 12' in copied)
    session.key('ctrl', 'shift', 'd')
    capture('Compare', '12-document-compare', lambda body: preview_pair(body, before, after), saved)
    close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'dark')


def media_library(session, loaded):
    state = session.python("""
from pathlib import Path
active = []
for proc in Path('/proc').glob('[0-9]*'):
    try:
        if (proc / 'exe').readlink().name == 'crowbaros-viewer':
            active.append('libmpv.so.' in (proc / 'maps').read_text())
    except FileNotFoundError:
        continue
print(active)
""").strip()
    session.check('Only media loads the playback library in Viewer', state == str([loaded]), state)


def frame_color(data, channel):
    count = 0
    for i in range(0, len(data) - 2, 48):
        pixel = data[i:i+3]
        if pixel[channel] > 195 and sum(pixel) - pixel[channel] < 65:
            count += 1
    return count * 48


def blue_chapter(pixels, *, captioned):
    if not pixels or frame_color(pixels, 2) < len(pixels) * 0.8:
        return False
    light = sum(min(rgb) > 115 for rgb in zip(pixels[::3], pixels[1::3], pixels[2::3]))
    return light > 400 if captioned else light == 0


def timeline_has_focus(pixels):
    stride = 800 * 3
    rows = [pixels[i:i + stride] for i in range(0, len(pixels), stride)]

    def dashed(row):
        colors = list(zip(row[::3], row[1::3], row[2::3]))
        return sum(a != b for a, b in zip(colors, colors[1:])) > 100

    return len(rows) == 12 and all(dashed(row) for row in (rows[0], rows[-1])) and not dashed(rows[6])


def viewer_playback(session, directory):
    clips = directory + '/Clips'

    def show(path, title):
        session.as_app(shlex.join(['crowbar-launcher', 'as-app', 'crowbaros-viewer', path]), '/tmp/viewer-playback.log')
        return session.wait('Viewer opens ' + title, lambda: focused(session, 'Viewer', title))

    def sample(name, rect, channel, minimum):
        def painted():
            pixels = session.region('viewer-player-' + name, *rect)
            return pixels if frame_color(pixels, channel) >= minimum else None
        return session.wait('Viewer paints ' + name, painted, timeout=12)

    def property_value(name):
        return default_apps.player_property(session, name).split()[-1]

    def position():
        return int(property_value('Position')) // 1000

    def set_volume(volume):
        default_apps.bus_call(session, default_apps.MPRIS, '/org/mpris/MediaPlayer2',
                              'org.freedesktop.DBus.Properties.Set', 'string:org.mpris.MediaPlayer2.Player',
                              'string:Volume', f'variant:double:{volume}')
        session.wait(f'Viewer accepts {volume:.0%} volume', lambda: abs(float(property_value('Volume')) - volume) < 0.01)

    for mime in ('video/mp4', 'audio/mpeg', 'audio/vnd.wave'):
        handler = session.run(f"su -s /bin/sh {session.person()[0]} -c 'xdg-mime query default {mime}'").strip()
        session.check('Viewer handles ' + mime, handler == 'com.crowbaros.Viewer.desktop', handler)
    session.wait('The last player closed', lambda: default_apps.player_absent(session))
    window = show(clips, 'Clips')
    tile = (72, 132, 155, 112)
    sample('01-clips', tile, 0, 12000)
    session.qmp.pointer(157 / 1280, 180 / 960)
    sample('02-scrub', tile, 2, 12000)
    session.qmp.pointer(218 / 1280, 180 / 960)
    sample('03-end', tile, 1, 12000)
    session.check('Grid previews stay silent and keep focus in the folder',
                  default_apps.player_absent(session) and focused(session, 'Viewer', 'Clips') == window)
    close_document(session, 'Viewer', 'q')
    window = show(clips + '/Chapters.mkv', 'Chapters.mkv')
    session.wait('Viewer publishes the clip on MPRIS', lambda: 'Chapters.mkv' in
                 default_apps.player_property(session, 'Metadata'))
    timeline = (120, 704, 800, 12)
    session.tap('f')
    sample('04-full', timeline, 0, 26000)
    session.tap('f6')
    session.wait('One F6 from fullscreen focuses the timeline', lambda: timeline_has_focus(
        session.region('viewer-player-04-focus', *timeline)))
    session.key('shift', 'right')
    session.wait('A focused timeline seeks a second', lambda: 900 <= position() <= 1100)
    session.tap('f6')
    session.wait('F6 returns focus to the clip', lambda: not timeline_has_focus(
        session.region('viewer-player-04-canvas', *timeline)))
    session.qmp.pointer(549 / 1280, 707 / 960)
    hover = sample('04-timeline', (460, 440, 180, 244), 2, 10000)
    session.check('The blue preview clears the subtitle line', frame_color(hover[-180 * 60 * 3:], 2) == 0)
    session.qmp.pointer(50 / 1280, 50 / 960)
    session.tap('pgdn')
    session.wait('Page Down reaches the second chapter', lambda: 2900 <= position() <= 3200, timeout=8)
    sample('05-chapter', (245, 250, 540, 200), 2, 240000)
    caption = (280, 533, 520, 149)
    session.wait('English sibling subtitles appear on French audio', lambda: blue_chapter(
        session.region('viewer-player-06-subtitles', *caption), captioned=True), timeout=8)
    session.tap('c')
    session.wait('C hides the subtitles without changing chapters', lambda: blue_chapter(
        session.region('viewer-player-07-hidden', *caption), captioned=False), timeout=8)
    session.tap('dot')
    session.wait('A frame step advances the paused video', lambda: 3050 < position() < 3300, timeout=8)
    session.tap('comma')
    session.wait('The previous frame returns to the chapter', lambda: 2900 <= position() <= 3050, timeout=8)
    set_volume(1.5)
    session.capture('viewer-player-08-volume')
    session.tap('down')
    session.wait('Down lowers the playing stream', lambda: abs(float(property_value('Volume')) - 1.45) < 0.01)
    set_volume(0.65)
    session.tap('down')
    session.wait('The stream can play below normal volume', lambda: abs(float(property_value('Volume')) - 0.6) < 0.01)
    session.tap('spc')
    session.wait('The quiet clip plays', lambda: 'Playing' in property_value('PlaybackStatus') and position() > 3500)
    session.check('Volume survives audio output startup', abs(float(property_value('Volume')) - 0.6) < 0.01)
    session.tap('spc')
    session.wait('The quiet clip pauses', lambda: 'Paused' in property_value('PlaybackStatus'))
    set_volume(1.0)
    session.check('Playback controls keep focus on the clip', focused(session, 'Viewer', 'Chapters.mkv') == window)
    close_document(session, 'Viewer', 'q')
    session.wait('Closing the video releases MPRIS', lambda: default_apps.player_absent(session))


def viewer_media(session, directory):
    apps.write_media_fixtures(session, directory)
    viewer_playback(session, directory)

    def show(name):
        session.as_app('crowbar-launcher as-app crowbaros-viewer ' + shlex.quote(directory + '/' + name),
                       '/tmp/viewer-media.log')
        filename = name.rsplit('/', 1)[-1]
        window = session.wait('Viewer opens ' + filename, lambda: focused(session, 'Viewer', filename))
        media_library(session, True)
        return window

    def picker():
        return session.snapshot()['active'].get('class') == 'com.crowbaros.Files'

    def blue_card(card):
        return frame_color(card[:400 * 225 * 3], 2) > 7000

    def frame_image(source):
        path = session.work / source
        width, height, rows = guest.png_pixels(path)
        return (width, height) == (320, 180) and frame_color(b''.join(rows), 2) > 150000

    window = show('Clips/Colors.mp4')
    red = frame(session, 'Viewer', 'Colors.mp4', window, 'media-01-start',
                lambda body: frame_color(b''.join(body), 0) > 160000)
    session.tap('right')
    blue = frame(session, 'Viewer', 'Colors.mp4', window, 'media-02-seek',
                 lambda body: frame_color(b''.join(body), 2) > 160000, red)
    session.key('ctrl', 'i')
    frame(session, 'Viewer', 'Colors.mp4', window, 'media-03-tracks',
          lambda body: frame_color(b''.join(body), 0) > 7000 and frame_color(b''.join(body), 2) > 80000, blue)
    session.key('ctrl', 'i')
    session.key('ctrl', 'c')
    data = session.wait('Viewer copies a frame', lambda: session.clipboard('image/png', refocus=(380, 96)))
    (session.work / 'copied-frame.png').write_bytes(data)
    session.check('The copied frame has the original size and the color after the seek', frame_image('copied-frame.png'))
    session.key('ctrl', 's')
    session.wait('Files offers a frame name', picker)
    session.capture('viewer-media-04-save')
    session.tap('ret')
    saved = shlex.quote(directory + '/Clips/Colors-frame.png')
    session.wait('Viewer saves a separate frame', lambda: session.run('test -s ' + saved + ' && echo saved'))
    (session.work / 'saved-frame.png').write_bytes(base64.b64decode(session.run('base64 ' + saved)))
    session.check('The saved frame and the clipboard have identical pixels',
                  frame_image('saved-frame.png') and guest.png_pixels(session.work / 'copied-frame.png')
                  == guest.png_pixels(session.work / 'saved-frame.png'))
    session.key('ctrl', 'shift', 'w')
    session.wait('Viewer pins the captured frame', lambda: (session.preferences() or {}).get('custom_wallpaper'))
    session.key('ctrl', 'alt', 'w')
    session.wait('Viewer follows the theme again', lambda: not (session.preferences() or {}).get('custom_wallpaper'))
    name = 'viewer-media-05-path'
    bare = visual_quote.opening(session, name, lambda: session.key('ctrl', 'shift', 'a'))
    session.check('Quote first offers the playback position alone', not blue_card(bare))
    session.key('ctrl', 'i')

    def preview():
        card = session.region('viewer-media-06-frame', 440, 244, 400, 330)
        return card if blue_card(card) else None

    attached = session.wait('Quote previews the paused blue frame', preview)
    visual_quote.dismiss(session, name, attached)
    tools = session.region('viewer-media-06-return', 70, 82, 811, 34)
    session.key('ctrl', 'shift', 'l')
    session.wait('The frame opens in Markup', lambda: frames_differ(
        [tools], [session.region('viewer-media-07-markup', 70, 82, 811, 34)], channels=2800))
    session.tap('right')
    name = 'viewer-media-08-area'
    crop = visual_quote.opening(session, name, lambda: session.tap('ret'))
    session.check('Quote previews the selected part of the paused frame', blue_card(crop))
    visual_quote.dismiss(session, name, crop)
    session.tap('esc')
    session.tap('esc')
    close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'light')
    window = show('Clips/Chapters.mkv')
    frame(session, 'Viewer', 'Chapters.mkv', window, 'media-09-light',
          lambda body: frame_color(b''.join(body), 0) > 160000)
    session.key('ctrl', 'shift', 'p')
    session.wait('Files offers a PNG for Theme Studio', picker)
    session.tap('ret')
    session.wait('Theme Studio receives the red frame',
                 lambda: session.snapshot()['active'].get('title') == 'Untitled — Theme Studio')
    session.capture('viewer-media-10-design')
    session.key('ctrl', 'q')
    session.tap('tab')
    session.tap('ret')
    session.wait('The clip keeps its own window', lambda: focused(session, 'Viewer', 'Chapters.mkv') == window)
    close_document(session, 'Viewer', 'q')
    window = show('Album/Tone.wav')
    session.wait('The audio player is available', lambda: 'Tone.wav' in default_apps.player_property(session, 'Metadata'))
    session.check('Album artwork is not a track', all(default_apps.player_property(session, key).endswith('false')
                  for key in ('CanGoNext', 'CanGoPrevious')))
    session.capture('viewer-media-11-audio')
    session.tap('spc')
    start, end = session.wait('Space starts audio playback', lambda: default_apps.playback_sample(session, 'Tone.wav'))
    session.check('The playback clock advances', end > start)
    session.capture('viewer-media-12-playing')
    default_apps.bus_call(session, default_apps.MPRIS, '/org/mpris/MediaPlayer2',
                          'org.mpris.MediaPlayer2.Player.Pause')
    session.wait('MPRIS pauses the track', lambda: 'Paused' in default_apps.player_property(session, 'PlaybackStatus'))
    session.capture('viewer-media-13-paused')
    session.check('Audio playback keeps keyboard focus', focused(session, 'Viewer', 'Tone.wav') == window)
    close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'dark')


def proofing_colors(body):
    return tuple(sum(row.count(bytes(color)) for row in body[80:])
                 for color in ((221, 163, 74), (74, 163, 221), (38, 64, 97)))


def viewer_proofing(session, directory):
    paths = [directory + '/' + name for name in ('sample.png', 'sibling.png', 'sample.pdf')]
    command = shlex.join(['crowbaros-viewer', 'compare', *paths, '--page', '2', '--mode', 'side-by-side'])
    for theme in ('dark', 'light'):
        notifications.use_theme(session, theme)
        session.as_app(command, '/tmp/viewer-compare.log')
        window = session.wait('The Lightbox opens', lambda: focused(session, 'Viewer', 'Compare'))

        def capture(step, check, previous=None):
            return frame(session, 'Viewer', 'Compare', window, theme + '-compare-' + step,
                         lambda body: check(*proofing_colors(body)), previous)

        pair = capture('01-pair', lambda gold, blue, page: min(gold, blue) > 18000 and page < 100)
        session.key('ctrl', 'equal')
        session.key('shift', 'left')
        zoomed = capture('02-zoom', lambda gold, blue, page: min(gold, blue) > 14000, pair)
        session.key('ctrl', '0')
        session.tap('2')
        split = capture('03-swipe', lambda gold, blue, page: gold < 100 and blue > 40000, zoomed)
        session.qmp.pointer(548 / 1280, 410 / 960)
        session.button(True)
        try:
            session.qmp.pointer(401 / 1280, 410 / 960)
        finally:
            session.button(False)
        _, half, _ = proofing_colors(split)
        dragged = capture('04-drag', lambda gold, blue, page: blue > half * 1.5, split)
        session.tap('3')
        blend = capture('05-onion', lambda gold, blue, page: gold > 12000 and blue < 100, dragged)
        session.tap('up')
        session.tap('up')
        session.tap('spc')
        blink = capture('06-blink', lambda gold, blue, page: blue > 100000 and gold < 100, blend)
        session.tap('spc')
        capture('07-original', lambda gold, blue, page: gold > 100000 and blue < 100, blink)
        session.tap('4')
        session.tap('x')
        session.tap('right')
        session.tap('p')
        capture('08-grid', lambda gold, blue, page: min(gold, blue) > 10000 and page > 1800)
        name = 'viewer-' + theme + '-compare-09-pick'
        bare = visual_quote.opening(session, name, lambda: session.key('ctrl', 'shift', 'a'))
        blue = bytes((74, 163, 221))
        session.check('The pick offers a decision without sending pixels', bare.count(blue) < 10)
        session.key('ctrl', 'i')

        def preview():
            pixels = session.region(name + '-attached', 440, 244, 400, 330)
            return pixels if pixels.count(blue) > 1000 else None

        card = session.wait('The image preview shows the blue winner', preview)
        visual_quote.dismiss(session, name, card)
        tools = session.region(name + '-return', 70, 82, 811, 34)
        session.key('ctrl', 'shift', 'l')
        session.wait('The winner opens in Markup', lambda: frames_differ(
            [tools], [session.region(name + '-markup', 70, 82, 811, 34)], channels=2800))
        session.tap('right')
        name = 'viewer-' + theme + '-compare-10-crop'
        crop = visual_quote.opening(session, name, lambda: session.tap('ret'))
        session.check('Quote shows the selected part of the winner', crop.count(blue) > 1000)
        visual_quote.dismiss(session, name, crop)
        session.tap('esc')
        session.tap('esc')
        session.wait('Redlining returns to the original comparison',
                     lambda: focused(session, 'Viewer', 'Compare') == window)
        close_document(session, 'Viewer', 'q')
    notifications.use_theme(session, 'dark')
