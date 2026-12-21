"""Drive the person's screenshot overlay and compare its disk and clipboard PNGs."""
import hashlib
import json
import shlex
import subprocess
import time

import guest
from scenarios import visual_quote


def opened(session, *chord):
    shell_from = len(session.shell_log())
    compositor_from = len(session.compositor_log())
    session.key(*chord)
    session.wait('screenshot overlay opens', lambda: 'SHELL screenshot open=true' in session.shell_log()[shell_from:])
    session.wait('first frame of the screenshot overlay',
                 lambda: 'first frame shown: layer crowbaros-capture ' in session.compositor_log()[compositor_from:])


def drag(session, start, end, *, slide=None, evidence=None):
    session.qmp.pointer(start[0] / 1280, start[1] / 960)
    session.button(True)
    try:
        session.qmp.pointer(end[0] / 1280, end[1] / 960)
        if slide:
            session.qmp.key('spc', True)
            try:
                session.qmp.pointer(slide[0] / 1280, slide[1] / 960)
            finally:
                session.qmp.key('spc', False)
        if evidence:
            session.capture(evidence)
    finally:
        session.button(False)


def precision(session, theme):
    session.qmp.pointer(850 / 1280, 610 / 960)
    opened(session, 'sysrq')
    session.capture(f'screenshot-{theme}-initial-guides')
    session.qmp.key('alt', True)
    try:
        session.capture(f'screenshot-{theme}-loupe')
    finally:
        session.qmp.key('alt', False)
    session.key('z')
    session.scroll(1250, 850, 'up')
    time.sleep(.25)
    session.capture(f'screenshot-{theme}-loupe-edge')
    session.qmp.pointer(850 / 1280, 610 / 960)
    session.key('z')
    session.key('m')
    session.key('right')
    session.key('ret')
    session.key('ret')
    session.key('shift', 'right')
    session.key('right')
    session.key('shift', 'down')
    session.key('up')
    session.capture(f'screenshot-{theme}-anchored')
    session.key('ret')


def empty_recall(session, theme):
    session.lock()
    session.unlock()
    session.wait('unlock after capturing', lambda: not session.snapshot().get('locked'))
    before = len(session.compositor_log())
    session.key('shift', 'sysrq')
    session.wait('empty recall shows a notice after lock',
                 lambda: 'first frame shown: layer crowbaros-capture-notice ' in session.compositor_log()[before:])
    session.capture(f'screenshot-{theme}-empty-recall')
    session.check('empty recall opens no editor',
                  'first frame shown: layer crowbaros-capture ' not in session.compositor_log()[before:])


def captures(session, theme):
    person, home = session.person()
    app = 'com.crowbaros.Calc'
    previous = {c['address'] for c in session.snapshot()['clients']}
    session.as_app('crowbaros-calc', '/tmp/screenshot-calc.log')

    def new_calculator():
        active = session.snapshot().get('active', {})
        if active.get('class') == app and active['address'] not in previous:
            return active['address']

    address = session.wait('Calculator takes focus before capture', new_calculator)

    def focused():
        return session.snapshot().get('active', {}).get('address') == address

    def launcher(query):
        offset = len(session.shell_log())
        session.key('meta_l', 'spc')
        session.wait('launcher has opened', lambda: 'SHELL launcher open=true' in session.shell_log()[offset:])
        session.type(query)
        time.sleep(.25)
        opened(session, 'ret')

    def close_edit():
        session.key('esc')
        session.wait('leaving the editor restores Calculator focus', focused)

    def files():
        return set(json.loads(session.python(
            f'from pathlib import Path; import json; print(json.dumps(sorted(p.name for p in '
            f'(Path({home!r})/"Pictures/Screenshots").glob("screenshot-*.png"))))', person)))

    def saved(before, expected, mode, tolerance=0):
        session.wait('capture restores Calculator focus', focused)
        added = session.wait('a screenshot appears in Pictures', lambda: files() - before)
        session.check('one new screenshot for ' + mode, len(added) == 1)
        name = added.pop()
        # Compare SHA-256 digests so only hashes and dimensions enter SSH output and logs.
        data = subprocess.check_output(session.guest.ssh_args() + ['cat ' + shlex.quote(home + '/Pictures/Screenshots/' + name)])
        path = session.work / f'screenshot-{theme}-{mode}-saved.png'
        path.write_bytes(data)
        w, h, _ = guest.png_pixels(path)
        session.check(f'{mode} PNG dimensions', abs(w - expected[0]) <= tolerance and abs(h - expected[1]) <= tolerance,
                      f'{w} × {h}')
        digest = session.python("""
import hashlib, os, subprocess
p = subprocess.run(['wl-paste','--no-newline','--type','image/png'],
                   env=dict(os.environ,XDG_RUNTIME_DIR='/run/user/1003',WAYLAND_DISPLAY='wayland-0'),
                   stdout=subprocess.PIPE,check=True,timeout=10)
print(hashlib.sha256(p.stdout).hexdigest())
""", person).strip()
        session.check(f'{mode} clipboard PNG matches the saved file byte for byte', digest == hashlib.sha256(data).hexdigest())
        return path

    before = files()
    opened(session, 'sysrq')
    offset = len(session.shell_log())
    session.key('esc')
    session.wait('Escape closes the overlay without a pointer click',
                 lambda: 'SHELL screenshot open=false' in session.shell_log()[offset:])
    session.wait('Escape restores Calculator focus', focused)
    session.check('cancelling creates no screenshot', files() == before)

    opened(session, 'sysrq')
    session.key('ctrl', 'shift', 'a')
    visual_quote.review_capture(session, f'screenshot-{theme}-area-quote', lambda: drag(session, (240, 180), (600, 420)))
    session.wait('Quote returns focus to Calculator', focused)
    session.check('quoting a selection creates no screenshot', files() == before)

    opened(session, 'sysrq')
    session.key('e')
    offset = len(session.shell_log())
    drag(session, (240, 180), (600, 420))
    session.wait('edit before quoting', lambda: 'SHELL screenshot edit=true' in session.shell_log()[offset:])
    session.key('d')
    drag(session, (600, 440), (680, 520))
    visual_quote.review_capture(session, f'screenshot-{theme}-edited-quote', lambda: session.key('ctrl', 'shift', 'a'))
    session.wait('Quote returns focus after markup', focused)
    session.check('quoting an edit creates no screenshot', files() == before)

    precision(session, theme)
    crop = saved(before, (11, 9), 'keyboard')
    _, _, rows = guest.png_pixels(crop)
    before = files()
    opened(session, 'sysrq')
    session.key('c')
    session.wait('the eyedropper restores Calculator focus', focused)
    color = session.clipboard('text/plain;charset=utf-8', app, refocus=(100, 100))
    session.check('C copies the color at the anchored corner', color == b'#' + rows[0][:3].hex().upper().encode())
    session.check('sampling a color creates no screenshot', files() == before)

    opened(session, 'meta_l', 'shift', 's')
    drag(session, (200, 140), (560, 380), slide=(600, 420), evidence=f'screenshot-{theme}-region-overlay')
    saved(before, (360, 240), 'region', tolerance=1)

    before = files()
    opened(session, 'meta_l', 'ctrl', 'alt', 'c')
    session.key('e')
    offset = len(session.shell_log())
    drag(session, (240, 180), (600, 420))
    session.wait('the screenshot editor opens', lambda: 'SHELL screenshot edit=true' in session.shell_log()[offset:])
    session.check('editing first leaves no unedited file', files() == before)
    session.key('a')
    session.key('tab')
    session.capture(f'screenshot-{theme}-arrow-options')
    session.key('d')
    drag(session, (600, 440), (680, 520))
    session.key('ctrl', 'z')
    session.key('ctrl', 'shift', 'z')
    time.sleep(.25)
    session.capture(f'screenshot-{theme}-editor')
    session.key('ret')
    edited = saved(before, (360, 240), 'edited', tolerance=1)
    width, height, rows = guest.png_pixels(edited)
    center = b''.join(row[3 * (width//2 - 16):3 * (width//2 + 16)] for row in rows[height//2 - 16:height//2 + 16])
    session.check('redo restores a solid black redaction in the exported PNG', center == bytes(32 * 32 * 3))

    def black_center(stage):
        return session.region(f'screenshot-{theme}-{stage}', 636, 476, 8, 8) == bytes(8 * 8 * 3)

    before = files()
    opened(session, 'shift', 'sysrq')
    session.wait('Shift+Print reopens the redaction', lambda: black_center('recalled'))
    session.key('ctrl', 'z')
    session.wait('undo exposes the original pixels', lambda: not black_center('recalled-undo'))
    session.key('ctrl', 'shift', 'z')
    session.wait('redo restores the recalled layer', lambda: black_center('recalled-redo'))
    close_edit()
    session.qmp.pointer(1235 / 1280, 886 / 960)
    time.sleep(5.25)
    session.capture(f'screenshot-{theme}-hovered-notice')
    visual_quote.review_capture(session, f'screenshot-{theme}-notice-quote', lambda: session.click(1235, 886))
    session.wait('Ask on the preview returns to Calculator after Escape', focused)
    opened(session, 'meta_l', 'shift', 'e')
    session.wait('Super+Shift+E reopens the redaction', lambda: black_center('super-recall'))
    close_edit()
    launcher('edit last')
    session.wait('Edit Last Screenshot opens the redaction', lambda: black_center('launcher-recall'))
    close_edit()
    session.check('recalling and quoting create no additional files', files() == before)

    target = session.ask_framed('/run/crowbar-trusted/compositor/control', '{"op":"prepare_screenshot"}', user='crowbar-shell')
    before = files()
    opened(session, 'sysrq')
    session.key('w')
    session.capture(f'screenshot-{theme}-window-overlay')
    left, top, width, height = target['windows'][0]
    session.click(left + width//2, top + height//2)
    saved(before, (width, height), 'window')

    before = files()
    reference = session.region('screenshot-' + theme + '-desktop', 460, 24, 300, 36)
    launcher('shot')
    session.key('d')
    session.capture(f'screenshot-{theme}-display-overlay')
    session.key('ret')
    display = saved(before, (1280, 960), 'display')
    _, _, rows = guest.png_pixels(display)
    toolbar = b''.join(row[3*460:3*760] for row in rows[24:60])
    session.check('the saved display excludes the overlay toolbar', toolbar == reference)
    before = files()
    opened(session, 'sysrq')
    session.capture(f'screenshot-{theme}-recents')
    session.key('h')
    session.capture(f'screenshot-{theme}-recent-choices')
    session.key('esc')
    offset = len(session.shell_log())
    session.click(1230, 480)
    session.wait('the third thumbnail opens the editor', lambda: 'SHELL screenshot edit=true' in session.shell_log()[offset:])
    session.wait('the thumbnail keeps the redaction', lambda: black_center('thumbnail-recall'))
    close_edit()
    empty_recall(session, theme)
    session.check('locking and empty recall leave saved screenshots alone', files() == before)
    # wl-paste maps an ordinary surface to request the clipboard.
    session.click(left + width//2, top + height//2)
    session.wait('Calculator regains focus after wl-paste', focused)
    session.key('ctrl', 'q')
    session.wait('Calculator closes after capture', lambda: all(c['address'] != address for c in session.snapshot()['clients']))
