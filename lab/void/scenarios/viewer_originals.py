"""Exercise large originals, native detail, and consent in a fresh Void desktop."""
import base64
from itertools import pairwise
import json
from pathlib import Path
import re
import shlex

from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle, frames_differ
import guest
from scenarios import apps, default_apps, documents, project_desktop, viewer_actions, visual_quote
from scenarios.agent_threads import StubModelSession


PEAK_KIB = 1024 * 1024
BLUE = bytes((30, 87, 116))
GOLD = bytes((230, 161, 62))


def run(session):
    with session.backup_config(('crowbaros/appearance',), prefix='viewer-originals-') as root:
        user = session.person()[0]
        apps.write_viewer_fixtures(session, root)
        apps.write_media_fixtures(session, root)
        script = root + '/viewer_sources.py'
        session.guest.ssh(shlex.join(['chpst', '-u', user, 'tee', script]) + ' >/dev/null',
                          input=Path(__file__).with_name('viewer_sources.py').read_text())

        def command(action):
            return shlex.join(['chpst', '-u', user, 'python3', script, action, root])

        def phase(name):
            session.run(shlex.join(['chpst', '-u', user, 'sh', '-c', 'echo "$1" > "$2"', 'phase', name, root + '/phase']))

        before = json.loads(session.run(command('create'), timeout=90))
        session.check('The fixtures exceed the old file limits',
                      before['Photos/poster.png'][0] > 64 << 20 and before['scan.pdf'][0] > 64 << 20
                      and before['Clips/Colors.mp4'][0] > 256 << 30)
        phase('opening')
        session.run(command('sample') + ' </dev/null >' + shlex.quote(root + '/sample.log') + ' 2>&1 &')
        try:
            pictures(session, root, phase)
            scan(session, root, phase)
            motion(session, root, phase)
            sharing(session, root, phase)
            markup(session, root, phase)
        finally:
            phase('done')
        peaks = session.wait('The memory sampler finishes', lambda: json.loads(
            session.run('cat ' + shlex.quote(root + '/peaks.json'))), timeout=8)
        session.log(f"Peak Viewer and child process RSS (KiB) {peaks['resident']}")
        session.log(f"Peak temporary filesystem growth (KiB) {peaks['temporary']}")
        session.log(f"Peak RSS plus temporary filesystem growth (KiB) {peaks['combined']}")
        session.check('Viewer and temporary files stay within the memory budget in every phase',
                      within_budget(peaks['resident']) and within_budget(peaks['combined']),
                      json.dumps(peaks, sort_keys=True))
        after = json.loads(session.run(command('fingerprint'), timeout=60))
        session.check('The hashes, lengths and allocated blocks of the originals are unchanged', after == before)


def within_budget(peaks):
    expected = {'opening', 'zooming', 'panning', 'switching', 'scan', 'animation', 'seeking', 'sharing', 'marking', 'rotating'}
    return peaks.keys() == expected and all(0 < p <= PEAK_KIB for p in peaks.values())


def drag(session, start, end):
    session.qmp.pointer(start[0] / 1280, start[1] / 960)
    session.button(True)
    try:
        session.qmp.pointer(end[0] / 1280, end[1] / 960)
    finally:
        session.button(False)


def checker(rows):
    red = bytes((230, 15, 50))
    green = bytes((10, 200, 85))
    return sum(row.count((red + green) * 8) for row in rows) >= 1000


def pictures(session, root, phase):
    path = root + '/Photos/poster.png'
    details = viewer_actions.act(session, 'viewer', 'info', path)
    session.check('The action reads the original 100 megapixels',
                  (details['width'], details['height']) == (10000, 10000))
    address = documents.open_document(session, 'Viewer', path, '/tmp/poster.log')

    def spread(rows):
        data = b''.join(rows)
        return min(data.count(BLUE), data.count(GOLD)) > 20000

    fit = documents.frame(session, 'Viewer', 'poster.png', address, 'originals-01-fit', spread)
    phase('zooming')
    session.tap('1')
    zoom = documents.frame(session, 'Viewer', 'poster.png', address, 'originals-02-native', checker, fit)
    phase('panning')
    drag(session, (847, 430), (147, 430))
    documents.frame(session, 'Viewer', 'poster.png', address, 'originals-03-pan', checker, zoom)
    phase('switching')
    session.tap('right')
    session.wait('Another picture opens in the same window',
                 lambda: documents.focused(session, 'Viewer', 'strip.png') == address)
    documents.frame(session, 'Viewer', 'strip.png', address, 'originals-04-strip', spread)
    session.tap('left')
    session.wait('The first picture returns', lambda: documents.focused(session, 'Viewer', 'poster.png') == address)
    session.tap('1')
    session.tap('right')
    session.wait('Switching interrupts the pending detail request',
                 lambda: documents.focused(session, 'Viewer', 'strip.png') == address)
    documents.frame(session, 'Viewer', 'strip.png', address, 'originals-05-return', spread)
    documents.close_document(session, 'Viewer', 'q')


def scan_detail(rows):
    gray = [row[200 * 3::3] for row in rows[30:-40]]
    corners = sum(abs(here - right) > 32 and abs(here - below) > 32
                  for row, following in pairwise(gray)
                  for here, right, below in zip(row, row[1:], following))
    return corners >= 10000


def scan(session, root, phase):
    phase('scan')
    path = root + '/scan.pdf'
    info = viewer_actions.act(session, 'viewer', 'info', path)
    session.check('The scanned PDF has one page', info['pages'] == 1)
    crop = root + '/scan-detail.png'
    viewer_actions.act(session, 'viewer', 'page', path, '--page', '1', '--dpi', '288',
                       '--region', '684,100,128,128', '-o', crop)
    result = session.work / 'viewer-originals-06-scan-detail.png'
    result.write_bytes(base64.b64decode(session.run('base64 ' + shlex.quote(crop))))
    width, height, rows = guest.png_pixels(result)
    expected = [bytes((38,) * 3 + (229,) * 3) * 64, bytes((229,) * 3 + (38,) * 3) * 64] * 64
    session.check('The page action preserves each pixel in the scan', (width, height) == (128, 128) and rows == expected)
    address = documents.open_document(session, 'Viewer', path, '/tmp/scan.log')
    before = documents.frame(session, 'Viewer', 'scan.pdf', address, 'originals-06-scan',
                             lambda rows: b''.join(rows).count(bytes((198,)) * 3) > 5000)
    for _ in range(13):
        session.key('ctrl', 'equal')
    documents.frame(session, 'Viewer', 'scan.pdf', address, 'originals-07-tile', scan_detail, before)
    documents.close_document(session, 'Viewer', 'q')


def motion(session, root, phase):
    phase('animation')
    session.save_appearance('dark', reduced_motion=True)
    path = root + '/loop.gif'
    session.check('Viewer recognizes the long animation', viewer_actions.act(session, 'viewer', 'info', path)['animated'])
    address = documents.open_document(session, 'Viewer', path, '/tmp/loop.log')
    session.wait('The animation starts on the blue frame', lambda: session.region(
        'viewer-originals-08-blue', 300, 260, 500, 340).count(BLUE) > 7000)
    session.tap('spc')
    session.wait('The animation advances to the gold frame', lambda: session.region(
        'viewer-originals-09-gold', 300, 260, 500, 340).count(GOLD) > 7000)
    session.check('The animation keeps focus', documents.focused(session, 'Viewer', 'loop.gif') == address)
    documents.close_document(session, 'Viewer', 'q')
    phase('seeking')
    video = root + '/Clips/Colors.mp4'
    viewer_actions.act(session, 'viewer', 'open', video, '--at', '1')
    session.wait('The padded movie opens', lambda: documents.focused(session, 'Viewer', 'Colors.mp4'))
    wid = session.wait('The movie has a window ID', lambda: viewer_actions.window(session))
    session.wait('The player publishes its position',
                 lambda: 950000 <= int(default_apps.player_property(session, 'Position').split()[-1]) <= 1050000)
    answer = viewer_actions.act(session, 'viewer', 'jump', wid, '--at', '5')
    session.wait('The original blue frame appears', lambda: documents.frame_color(
        session.region('viewer-originals-10-seek', 250, 250, 500, 240), 2) > 235000)
    session.check('The seek into the sparse movie stays paused on the cited frame',
                  answer['status'] == 'jumped' and 'Paused' in default_apps.player_property(session, 'PlaybackStatus')
                  and 4950000 <= int(default_apps.player_property(session, 'Position').split()[-1]) <= 5050000)
    documents.close_document(session, 'Viewer', 'q')


def review(stub):
    session = stub.session
    session.key(*AGENT_SUMMON)
    session.wait('The drawer reaches Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
    stub.write_opencode_cfg(include_spare=False)
    session.python(f"""
import json
from pathlib import Path
path = Path({stub.home!r}) / '.config/opencode/opencode.json'
config = json.loads(path.read_text())
config['provider']['stub']['models']['stub-1'].update(attachment=True, modalities=dict(input=['text','image'], output=['text']))
path.write_text(json.dumps(config))
""", stub.person)
    stub.refresh_lever_models()
    session.wait('Only the scripted Model can receive the synthetic crop',
                 lambda: (v := session.agent_view()) and stub.control(v, 'send')
                 and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
    session.type('check a strip')
    session.wait('The first request is ready', lambda: session.agent_view()['draft'] == 'check a strip')
    session.tap('ret')
    tid = session.wait('The review thread starts', lambda: session.agent_view()['state']['thread'])
    session.wait('The review thread is ready', lambda: project_desktop.completed(session.agent_view(), tid, 1), timeout=60)
    stub.lever_surface({'op': 'rename', 'thread': tid, 'title': 'Strip review'})
    session.wait('The review thread has a name', lambda: any(
        t['thread'] == tid and t['title'] == 'Strip review' for t in session.agent_view()['state']['threads']))
    project_desktop.close_drawer(stub)
    return tid


def confirm(stub, tid, comment, stage):
    session = stub.session
    before = len(project_desktop.turns(stub))
    session.key('ctrl', 'p')
    session.type('Strip review')
    session.tap('ret')
    session.type(comment)
    session.capture('viewer-originals-' + stage + '-review')
    session.key('ctrl', 'ret')
    staged = session.wait('The chosen thread receives the staged Quote',
                          lambda: (v := session.agent_view()) and v['drawer_up'] and v['state']['thread'] == tid
                          and any(c['id'].startswith('staged-quote:') for c in v['controls']) and v)
    count = len(staged['state']['turns'])
    session.check('Nothing reaches the Model while the Quote is staged', len(project_desktop.turns(stub)) == before)
    session.capture('viewer-originals-' + stage + '-staged')
    project_desktop.click(stub, 'send')
    sent = session.wait('The scripted Model replies to the confirmed Quote',
                        lambda: (v := session.agent_view()) and project_desktop.completed(v, tid, count + 1) and v,
                        timeout=60)
    session.capture('viewer-originals-' + stage + '-sent')
    turn = sent['state']['turns'][-1]
    session.check('The message contains the comment and the original name',
                  comment in turn['message'] and 'strip.png' in turn['message'])
    return turn


def split_preview(card, *, half_width, min_rows):
    stride = 400 * 3
    rows = 0
    for offset in range(0, len(card), stride):
        row = card[offset:offset + stride]
        blue = row[:stride // 2].count(BLUE)
        gold = row[stride // 2:].count(GOLD)
        if abs(blue - half_width) <= 5 and abs(gold - half_width) <= 5:
            rows += 1
    return rows >= min_rows


def sharing(session, root, phase):
    phase('sharing')
    address = documents.open_document(session, 'Viewer', root + '/Photos/strip.png', '/tmp/strip.log')
    rules = [{'match': prompt, 'reply': 'Received.'} for prompt in ('check a strip', 'only the path', 'check this crop')]
    with StubModelSession(session, seed_clipboard=False, rules=rules, forbidden=['data:image/png;base64,']) as stub:
        tid = review(stub)
        session.wait('The strip regains focus', lambda: documents.focused(session, 'Viewer', 'strip.png') == address)
        before = session.region('viewer-originals-11-source', 130, 240, 800, 320)
        card = visual_quote.opening(session, 'viewer-originals-12-optional', lambda: session.key('ctrl', 'shift', 'a'))
        session.key('ctrl', 'i')
        attached = session.wait('Pixel consent previews the entire strip', lambda: (frame := session.region(
            'viewer-originals-13-preview', 440, 244, 400, 330)) and split_preview(frame, half_width=196, min_rows=32)
            and frames_differ([frame], [card], channels=1000) and frame)
        visual_quote.dismiss(session, 'viewer-originals-13-preview', attached)
        session.wait('The original view survives dismissal', lambda: not frames_differ(
            [before], [session.region('viewer-originals-14-return', 130, 240, 800, 320)], channels=100))
        session.check('Dismissing Quote keeps the original window and sends nothing',
                      documents.focused(session, 'Viewer', 'strip.png') == address and len(project_desktop.turns(stub)) == 1)
        visual_quote.opening(session, 'viewer-originals-15-path', lambda: session.key('ctrl', 'shift', 'a'))
        bare = confirm(stub, tid, 'only the path', '16')
        session.check('A bare request contains no attached image at Lever or the Model',
                      not bare.get('images') and not any(call['forbidden_found'] for call in stub.stub_requests()))
        project_desktop.close_drawer(stub)
        session.wait('The strip is active', lambda: documents.focused(session, 'Viewer', 'strip.png') == address)
        toolbar = session.region('viewer-originals-17-source', 70, 82, 810, 34)
        session.key('ctrl', 'shift', 'l')
        session.wait('Markup shows the lasso', lambda: frames_differ(
            [toolbar], [session.region('viewer-originals-18-lasso', 70, 82, 810, 34)], channels=2000))
        crop = visual_quote.opening(session, 'viewer-originals-19-crop',
                                    lambda: drag(session, (870, 398), (931, 445)))
        session.check('Only the gold end of the picture appears in the preview',
                      crop.count(GOLD) > 1500 and crop.count(BLUE) < 10)
        sent = confirm(stub, tid, 'check this crop', '20')
        match = re.search(r'(\d+) × (\d+) px at (\d+), (\d+)', sent['message'])
        session.check('The crop has a source location', match is not None)
        width, height, x, y = map(int, match.groups())
        image, = sent['images']
        session.check('The attachment fits while its source location exceeds the old coordinate bound',
                      32768 < x < x + width <= 40960 and y + height <= 4096
                      and max(image['width'], image['height']) <= 1920
                      and abs(width * image['height'] - height * image['width']) < max(width, height))
        path = session.work / 'viewer-originals-21-attachment.png'
        path.write_bytes(base64.b64decode(image['thumbnail_base64'], validate=True))
        w, h, rows = guest.png_pixels(path)
        session.check('The sent picture matches the preview and reaches the Model only on Send',
                      b''.join(rows).count(GOLD) >= w * h * 0.98
                      and project_desktop.turns(stub)[-1]['forbidden_found'])
        project_desktop.close_drawer(stub)
    session.tap('esc')
    documents.close_document(session, 'Viewer', 'q')


def redacted_poster(card):
    stride = 400 * 3
    covered = 0
    for offset in range(0, len(card), stride):
        row = card[offset:offset + stride]
        left = row.find(BLUE * 10)
        black = row.find(bytes(40 * 3), left + 30)
        if left >= 0 and black >= 0 and row.find(GOLD * 10, black + 120) >= 0:
            covered += 1
    return covered >= 30


def markup(session, root, phase):
    phase('marking')
    path = root + '/Photos/poster.png'
    address = documents.open_document(session, 'Viewer', path, '/tmp/marked-poster.log')
    documents.frame(session, 'Viewer', 'poster.png', address, 'originals-22-poster',
                    lambda rows: b''.join(rows).count(GOLD) > 20000)
    card = visual_quote.opening(session, 'viewer-originals-23-offer', lambda: session.key('ctrl', 'shift', 'a'))
    session.key('ctrl', 'i')
    preview = session.wait('The whole poster fits the attachment budget', lambda: (frame := session.region(
        'viewer-originals-24-preview', 440, 244, 400, 330)) and split_preview(frame, half_width=71, min_rows=80)
        and frames_differ([frame], [card], channels=1000) and frame)
    session.check('The poster preview has no redaction', not redacted_poster(preview))
    visual_quote.dismiss(session, 'viewer-originals-24-preview', preview)
    session.wait('The poster regains focus', lambda: documents.focused(session, 'Viewer', 'poster.png') == address)
    toolbar = session.region('viewer-originals-25-source', 70, 82, 810, 34)
    session.key('ctrl', 'e')
    session.wait('Markup opens on the poster', lambda: frames_differ(
        [toolbar], [session.region('viewer-originals-26-tools', 70, 82, 810, 34)], channels=2000))
    session.tap('d')
    drag(session, (385, 317), (620, 529))
    session.wait('The redaction covers the pattern', lambda: session.region(
        'viewer-originals-27-drawn', 466, 386, 91, 91) == bytes(91 * 91 * 3))
    marked = visual_quote.opening(session, 'viewer-originals-28-marked', lambda: session.key('ctrl', 'shift', 'a'))
    session.check('The black redaction separates blue and gold in the full poster preview', redacted_poster(marked))
    visual_quote.dismiss(session, 'viewer-originals-28-marked', marked)
    session.wait('The redaction remains editable', lambda: session.region(
        'viewer-originals-29-return', 466, 386, 91, 91) == bytes(91 * 91 * 3))
    session.key('ctrl', 'z')
    session.wait('Undo restores the original pixels', lambda: session.region(
        'viewer-originals-30-undo', 466, 386, 91, 91).count(BLUE) > 3000)
    session.tap('esc')
    phase('rotating')
    rotate_copy(session, root, address)
    documents.close_document(session, 'Viewer', 'q')


def rotate_copy(session, root, address):
    def clockwise(rows):
        top = b''.join(rows[:180])
        return top.count(BLUE) > 6000 and top.count(GOLD) < 100 and b''.join(rows[-120:]).count(GOLD) > 6000

    session.key('ctrl', 'r')
    documents.frame(session, 'Viewer', 'poster.png', address, 'originals-31-rotated', clockwise)
    session.key('ctrl', 's')
    session.wait('Files offers to save a copy', lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Files')
    session.capture('viewer-originals-32-save')
    session.tap('ret')
    session.wait('Viewer returns to the poster', lambda: documents.focused(session, 'Viewer', 'poster.png') == address)
    copy = root + '/Photos/poster-edited.png'
    session.wait('Viewer saves the rotated copy', lambda: session.run('test -s ' + shlex.quote(copy) + ' && echo saved'),
                 timeout=100)
    session.capture('viewer-originals-33-saved')
    info = viewer_actions.act(session, 'viewer', 'info', copy)
    session.check('The rotated copy has all 100 megapixels', (info['width'], info['height']) == (10000, 10000))

    def pixel(x, y):
        command = ['chpst', '-u', session.person()[0], 'vips', 'getpoint', copy + '[access=sequential]', str(x), str(y)]
        return bytes(int(channel) for channel in session.run(shlex.join(command)).split()[:3])

    session.check('The saved copy has blue above gold', pixel(1000, 1000) == BLUE and pixel(1000, 9000) == GOLD)
    session.check('The rotated copy preserves adjacent red and green pixels',
                  pixel(5199, 4800) == bytes((230, 15, 50)) and pixel(5199, 4801) == bytes((10, 200, 85)))
