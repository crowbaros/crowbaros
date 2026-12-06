"""Drive the person's screenshot overlay and compare its disk and clipboard PNGs.

The overlay saves in the display's own pixels, which on a display at a scale
above 1 are more than its logical ones. What each saved PNG should measure is
read from the run's own captures of the display and from Fulcrum's scale.
"""
import hashlib
import json
import math
import shlex
import subprocess
import time

import guest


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

    def opened(*chord):
        offset = len(session.shell_log())
        session.key(*chord)
        session.wait('screenshot overlay opens', lambda: 'SHELL screenshot open=true' in session.shell_log()[offset:])

    def files():
        return set(json.loads(session.python(
            f'from pathlib import Path; import json; print(json.dumps(sorted(p.name for p in '
            f'(Path({home!r})/"Pictures/Screenshots").glob("screenshot-*.png"))))', person)))

    def saved(before, expected, mode, tolerance=0):
        session.wait('capture restores Calculator focus', focused)
        added = session.wait('a screenshot appears in Pictures', lambda: files() - before)
        session.check('one new screenshot for ' + mode, len(added) == 1)
        name = added.pop()
        # Decode PNG scanlines on the host; read the clipboard as an ordinary
        # Wayland client. Only hashes and dimensions go into the evidence log.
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
    opened('sysrq')
    offset = len(session.shell_log())
    session.key('esc')
    session.wait('Escape closes the overlay without a pointer click',
                 lambda: 'SHELL screenshot open=false' in session.shell_log()[offset:])
    session.wait('Escape restores Calculator focus', focused)
    session.check('cancelling creates no screenshot', files() == before)

    opened('meta_l', 'shift', 's')
    session.point(240, 180)
    session.button(True)
    session.point(600, 420)
    session.button(False)
    time.sleep(.25)
    session.capture(f'screenshot-{theme}-region-overlay')
    session.key('ret')
    # The box dragged over, in the display's pixels, from where each end of
    # the drag landed: 360 by 240 on the lab's display.
    start = session.box(f'screenshot-{theme}-region-overlay', 240, 180, 1, 1)
    end = session.box(f'screenshot-{theme}-region-overlay', 600, 420, 1, 1)
    saved(before, (end[0] - start[0], end[1] - start[1]), 'region', tolerance=max(1, start[2]))

    target = session.ask_framed('/run/crowbar-trusted/compositor/control', '{"op":"prepare_screenshot"}', user='crowbar-shell')
    before = files()
    opened('sysrq')
    session.key('w')
    # The window's place within its display, in logical pixels, and the display's scale.
    left, top, width, height = target['windows'][0]
    scale = target['scale_120'] / 120
    session.click_in(target['output'], left + width//2, top + height//2)
    saved(before, (round(width * scale), round(height * scale)), 'window',
          tolerance=0 if scale == 1 else math.ceil(scale))

    before = files()
    reference = session.region('screenshot-' + theme + '-desktop', 460, 24, 300, 36)
    offset = len(session.shell_log())
    session.key('meta_l')
    session.wait('launcher has opened', lambda: 'SHELL launcher open=true' in session.shell_log()[offset:])
    # A short unique term keeps virtual-key repeat out of the search text.
    session.type('shot')
    time.sleep(.25)
    offset = len(session.shell_log())
    session.key('ret')
    session.wait('launcher opens the screenshot overlay', lambda: 'SHELL screenshot open=true' in session.shell_log()[offset:])
    session.key('d')
    session.key('ret')
    whole = guest.png_pixels(session.work / f'screenshot-{theme}-desktop.png')[:2]
    display = saved(before, whole, 'display')
    _, _, rows = guest.png_pixels(display)
    x, y, w, h = session.box('screenshot-' + theme + '-desktop', 460, 24, 300, 36)
    toolbar = b''.join(row[3*x:3*(x + w)] for row in rows[y:y + h])
    session.check('the saved display excludes the overlay toolbar', toolbar == reference)
    # wl-paste maps an ordinary surface to request the clipboard.
    session.click_in(target['output'], left + width//2, top + height//2)
    session.wait('Calculator regains focus after wl-paste', focused)
    session.key('ctrl', 'q')
    session.wait('Calculator closes after capture', lambda: all(c['address'] != address for c in session.snapshot()['clients']))
