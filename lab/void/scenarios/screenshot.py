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

    def drag(x1, y1, x2, y2, evidence=None):
        session.qmp.pointer(x1 / 1280, y1 / 960)
        session.button(True)
        try:
            session.qmp.pointer(x2 / 1280, y2 / 960)
            if evidence:
                time.sleep(.25)
                session.capture(f'screenshot-{theme}-{evidence}')
        finally:
            session.button(False)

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
    visual_quote.review_capture(session, f'screenshot-{theme}-area-quote', lambda: drag(240, 180, 600, 420))
    session.wait('Quote returns focus to Calculator', focused)
    session.check('quoting a selection creates no screenshot', files() == before)

    opened(session, 'sysrq')
    session.key('e')
    offset = len(session.shell_log())
    drag(240, 180, 600, 420)
    session.wait('edit before quoting', lambda: 'SHELL screenshot edit=true' in session.shell_log()[offset:])
    session.key('d')
    drag(600, 440, 680, 520)
    visual_quote.review_capture(session, f'screenshot-{theme}-edited-quote', lambda: session.key('ctrl', 'shift', 'a'))
    session.wait('Quote returns focus after markup', focused)
    session.check('quoting an edit creates no screenshot', files() == before)

    opened(session, 'meta_l', 'shift', 's')
    drag(240, 180, 600, 420, 'region-overlay')
    saved(before, (360, 240), 'region', tolerance=1)

    before = files()
    opened(session, 'meta_l', 'ctrl', 'alt', 'c')
    session.key('e')
    offset = len(session.shell_log())
    drag(240, 180, 600, 420)
    session.wait('the screenshot editor opens', lambda: 'SHELL screenshot edit=true' in session.shell_log()[offset:])
    session.check('editing first leaves no unedited file', files() == before)
    session.key('d')
    drag(600, 440, 680, 520)
    session.key('ctrl', 'z')
    session.key('ctrl', 'shift', 'z')
    time.sleep(.25)
    session.capture(f'screenshot-{theme}-editor')
    session.key('ret')
    edited = saved(before, (360, 240), 'edited', tolerance=1)
    width, height, rows = guest.png_pixels(edited)
    center = b''.join(row[3 * (width//2 - 16):3 * (width//2 + 16)] for row in rows[height//2 - 16:height//2 + 16])
    session.check('redo restores a solid black redaction in the exported PNG', center == bytes(32 * 32 * 3))

    target = session.ask_framed('/run/crowbar-trusted/compositor/control', '{"op":"prepare_screenshot"}', user='crowbar-shell')
    before = files()
    opened(session, 'sysrq')
    session.key('w')
    left, top, width, height = target['windows'][0]
    session.click(left + width//2, top + height//2)
    saved(before, (width, height), 'window')

    before = files()
    reference = session.region('screenshot-' + theme + '-desktop', 460, 24, 300, 36)
    offset = len(session.shell_log())
    session.key('meta_l')
    session.wait('launcher has opened', lambda: 'SHELL launcher open=true' in session.shell_log()[offset:])
    # A short unique term keeps virtual-key repeat out of the search text.
    session.type('shot')
    time.sleep(.25)
    opened(session, 'ret')
    session.key('d')
    session.key('ret')
    display = saved(before, (1280, 960), 'display')
    _, _, rows = guest.png_pixels(display)
    toolbar = b''.join(row[3*460:3*760] for row in rows[24:60])
    session.check('the saved display excludes the overlay toolbar', toolbar == reference)
    # wl-paste maps an ordinary surface to request the clipboard.
    session.click(left + width//2, top + height//2)
    session.wait('Calculator regains focus after wl-paste', focused)
    session.key('ctrl', 'q')
    session.wait('Calculator closes after capture', lambda: all(c['address'] != address for c in session.snapshot()['clients']))
