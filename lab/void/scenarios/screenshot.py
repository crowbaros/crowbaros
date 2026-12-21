"""Drive the person's screenshot overlay and compare its disk and clipboard PNGs."""
import hashlib
import json
import shlex
import subprocess
import time

import guest
from desktop_session import encode_recording
from scenarios import visual_quote


def opened(session, *chord):
    open_via(session, lambda: session.key(*chord))


def open_via(session, invoke):
    shell_from = len(session.shell_log())
    compositor_from = len(session.compositor_log())
    invoke()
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
    session.wait('the lock screen hides the desktop', session.lock_screen_shown)
    session.capture(f'screenshot-{theme}-locked')
    session.unlock()
    session.wait('unlock after capturing', lambda: not session.snapshot().get('locked'))
    before = len(session.compositor_log())
    session.key('shift', 'sysrq')
    session.wait('empty recall shows a notice after lock',
                 lambda: 'first frame shown: layer crowbaros-capture-status ' in session.compositor_log()[before:])
    session.capture(f'screenshot-{theme}-empty-recall')
    session.check('empty recall opens no editor',
                  'first frame shown: layer crowbaros-capture ' not in session.compositor_log()[before:])


def drag_pin(session, name, start, end):
    frames = session.work / f'{name}-motion'
    frames.mkdir()
    samples = []
    session.qmp.pointer(start[0] / 1280, start[1] / 960)
    session.button(True)
    try:
        for step in range(13):
            x, y = (round(a + (b - a) * step / 12) for a, b in zip(start, end))
            session.qmp.pointer(x / 1280, y / 960)
            samples.append(session.region(f'{frames.name}/frame-{step:03d}', x - 4, y - 4, 8, 8))
    finally:
        session.button(False)
    encode_recording(frames, frames.with_suffix('.mp4'))
    session.check('the pin keeps its redaction under the pointer throughout the drag',
                  all(sample == bytes(8 * 8 * 3) for sample in samples))


def pinned(session, theme, focused, files, saved):
    name = f'screenshot-{theme}-pin'

    def patch(stage, x, y):
        return session.region(f'{name}-{stage}', x - 4, y - 4, 8, 8) == bytes(8 * 8 * 3)

    def hover():
        session.qmp.pointer(568 / 1280, 160 / 960)

    def edit():
        hover()
        open_via(session, lambda: session.click(410, 22))

    def apply_edit(key):
        offset = len(session.shell_log())
        session.key(key)
        session.wait('the pinned editor closes', lambda: 'SHELL screenshot open=false' in session.shell_log()[offset:])

    def workspace(number):
        session.key('meta_l', str(number))
        session.wait(f'switch to workspace {number}', lambda: session.snapshot()['workspace'] == number)

    before = files()
    session.click(1180, 886)
    session.wait('the notice pins the edited picture', lambda: patch('notice', 196, 160))
    session.check('pinning leaves Calculator focused', focused())
    workspace(2)
    session.wait('the reference stays on the second workspace', lambda: patch('workspace', 196, 160))
    workspace(1)
    session.click(800, 610)
    session.wait('clicking outside the pin returns focus to Calculator', focused)
    opened(session, 'sysrq')
    session.key('ctrl', 'a')
    display = saved(before, (1280, 960), 'with-pin')
    _, _, rows = guest.png_pixels(display)
    area = b''.join(row[3*192:3*200] for row in rows[156:164])
    session.check('the next display capture includes the pin', area == bytes(8 * 8 * 3))

    before = files()
    opened(session, 'sysrq')
    session.key('e')
    offset = len(session.shell_log())
    drag(session, (500, 300), (860, 540))
    session.wait('edit a second region', lambda: 'SHELL screenshot edit=true' in session.shell_log()[offset:])
    session.key('d')
    drag(session, (600, 440), (680, 520))
    session.key('ctrl', 'p')
    session.wait('Ctrl+P puts the next pin beside the first', lambda: patch('two', 568, 160))
    session.check('the first pin stays in place', patch('stagger', 196, 160))
    session.check('pinning in the editor preserves focus and creates no file', focused() and files() == before)
    hover()
    session.capture(name + '-controls')
    session.check('hover leaves keyboard focus with Calculator', focused())
    edit()
    session.key('ctrl', 'z')
    session.wait('pinned edits retain undo history', lambda: not patch('edit-undo', 640, 480))
    apply_edit('esc')
    session.wait('Escape updates the pin in place', lambda: not patch('undone', 568, 160))
    edit()
    session.key('ctrl', 'shift', 'z')
    session.wait('the pin also retains redo', lambda: patch('edit-redo', 640, 480))
    apply_edit('ret')
    session.wait('Enter updates the same pin', lambda: patch('redone', 568, 160))
    session.check('re-editing a pin creates no file', files() == before)

    hover()
    session.click(451, 22)
    hover()
    session.click(491, 22)
    session.wait('Save writes the pin to Pictures', lambda: files() - before)
    session.click(920, 510)
    saved(before, (360, 240), 'pin', tolerance=1)
    hover()
    visual_quote.review_capture(session, name + '-quote', lambda: session.click(533, 22))
    session.qmp.pointer(920 / 1280, 510 / 960)
    drag_pin(session, name, (568, 160), (820, 570))
    session.qmp.pointer(1100 / 1280, 660 / 960)
    session.wait('drag moves the pinned picture', lambda: patch('moved', 820, 570))
    session.check('the original position is clear', not patch('vacated', 568, 160))
    session.scroll(820, 570, 'up', count=24, delay=.04)
    session.wait('scroll enlarges the redaction', lambda: patch('zoom-in', 850, 570))
    session.scroll(820, 570, 'down', count=48, delay=.04)
    session.wait('scroll shrinks the redaction', lambda: not patch('zoom-out', 832, 570))
    session.qmp.click()
    session.qmp.click()
    session.wait('double-click restores the original size', lambda: patch('reset', 832, 570))
    session.check('reset stops at the original width', not patch('reset-width', 850, 570))
    session.qmp.pointer(1100 / 1280, 660 / 960)
    ring = session.region(name + '-focused', 636, 522, 3, 32)
    before = files()
    empty_recall(session, theme)
    session.wait('both pins return after unlock', lambda: patch('restored', 820, 570) and patch('first', 196, 160))
    session.check('the focus ring outside the clicked picture clears on lock',
                  session.region(name + '-unfocused', 636, 522, 3, 32) != ring)
    session.check('locking and empty recall leave saved screenshots alone', files() == before)
    session.qmp.pointer(196 / 1280, 160 / 960)
    for down in (True, False):
        session.qmp.command('input-send-event', events=[{'type': 'btn', 'data': {'button': 'middle', 'down': down}}])
    session.qmp.pointer(1100 / 1280, 660 / 960)
    session.wait('middle-click closes one pin', lambda: not patch('one', 196, 160))
    session.wait('closing one of two cards restores Calculator focus', focused)
    session.click(820, 570)
    session.key('esc')
    session.qmp.pointer(1100 / 1280, 660 / 960)
    session.wait('Escape closes the focused pin', lambda: not patch('closed', 820, 570))
    session.wait('closing the last pin restores Calculator focus', focused)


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
    session.check('opening a thumbnail leaves the screenshot folder alone', files() == before)
    pinned(session, theme, focused, files, saved)
    # wl-paste maps an ordinary surface to request the clipboard.
    session.click(left + width//2, top + height//2)
    session.wait('Calculator regains focus after wl-paste', focused)
    session.key('ctrl', 'q')
    session.wait('Calculator closes after capture', lambda: all(c['address'] != address for c in session.snapshot()['clients']))
