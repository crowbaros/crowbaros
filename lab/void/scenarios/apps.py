"""Default app scenarios: Editor, Monitor, Viewer, Calculator, Theme Studio,
Studio Settings, Files, and Chromium defaults."""
import base64
import json
import re
import shlex
import struct
import time
import zlib

from desktop_session import APPEARANCE_CONFIG, canvas_fraction, encode_recording, frames_differ, like
import guest
from scenarios import shell as shell_scenarios


def rgb_png(width, height, rows):
    def chunk(kind, body):
        return struct.pack('!I', len(body)) + kind + body + struct.pack('!I', zlib.crc32(kind + body))

    return (b'\x89PNG\r\n\x1a\n'
            + chunk(b'IHDR', struct.pack('!2I5B', width, height, 8, 2, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b''))


def paper_signature():
    rows = bytearray()
    for y in range(60):
        rows.append(0)
        for x in range(240):
            ink = 12 <= x < 228 and abs(y - 10 - abs((x - 12) % 72 - 36)) < 3
            rows.extend(bytes([18 if ink else 248]) * 3)
    return rgb_png(240, 60, rows)


def viewer_fixtures():
    """Real images and a PDF longer than the visible thumbnail rail."""
    width, height = 320, 200
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            rows.extend((42 + x // 2, 68 + y // 2, 130) if x < 210 else (221, 163, 74))

    png = rgb_png(width, height, rows)
    pages = 12
    font = 3 + pages
    outline = font + 1 + pages
    objects = [
        f'<< /Type /Catalog /Pages 2 0 R /Outlines {outline} 0 R >>'.encode(),
        (f'<< /Type /Pages /Kids [{" ".join(f"{n} 0 R" for n in range(3, font))}] '
         f'/Count {pages} >>').encode(),
    ]
    for index in range(pages):
        objects.append((f'<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 560] '
                        f'/Resources << /Font << /F1 {font} 0 R >> >> '
                        f'/Contents {font + 1 + index} 0 R >>').encode())
    objects.append(b'<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>')
    for number in range(1, pages + 1):
        title = 'A quiet place to read' if number == 1 else f'The next page - {number}'
        stream = (f'0.15 0.25 0.38 rg 36 380 348 100 re f\n'
                  f'0.95 0.97 0.98 rg BT /F1 20 Tf 52 430 Td ({title}) Tj ET\n'
                  f'0.1 0.1 0.1 rg BT /F1 14 Tf 36 340 Td '
                  f'(CrowbarOS Viewer - page {number}) Tj ET\n'
                  f'BT /F1 14 Tf 36 300 Td (CrowbarOS makes room to read.) Tj ET\n').encode('ascii')
        objects.append(f'<< /Length {len(stream)} >>\nstream\n'.encode() + stream + b'endstream')
    objects += [
        (f'<< /Type /Outlines /First {outline + 1} 0 R /Last {outline + 2} 0 R /Count 2 >>').encode(),
        (f'<< /Title (Opening) /Parent {outline} 0 R /Next {outline + 2} 0 R /Dest [3 0 R /Fit] >>').encode(),
        (f'<< /Title (Final chapter) /Parent {outline} 0 R /Prev {outline + 1} 0 R /Dest [{font - 1} 0 R /Fit] >>').encode(),
    ]
    pdf = bytearray(b'%PDF-1.4\n')
    offsets = [0]
    for number, obj in enumerate(objects, 1):
        offsets.append(len(pdf))
        pdf.extend(f'{number} 0 obj\n'.encode() + obj + b'\nendobj\n')
    xref = len(pdf)
    pdf.extend(f'xref\n0 {len(offsets)}\n0000000000 65535 f \n'.encode())
    for offset in offsets[1:]:
        pdf.extend(f'{offset:010} 00000 n \n'.encode())
    pdf.extend(f'trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n'.encode())
    # Use distinct dimensions (200x320 vs 320x200) so sibling navigation cannot pass without switching.
    sibling = rgb_png(200, 320, (b'\0' + bytes((74, 163, 221)) * 200) * 320)
    return {'sample.png': png, 'sibling.png': sibling, 'sample.pdf': bytes(pdf)}


def choose_studio_pictures(session, first, second):
    def ready(title):
        active = session.snapshot()['active']
        return active.get('class') == 'com.crowbaros.ThemeStudio' and active.get('title') == title

    def pick(keys, picture, label):
        session.key(*keys)
        session.wait('Theme Studio opens Files', lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Files')
        session.key('ctrl', 'l')
        session.type(picture)
        session.key('ret')
        session.wait('Theme Studio shows ' + label, lambda: ready(label + ' — Theme Studio'))

    pick(('ctrl', 'o'), first, 'Untitled')
    session.type('Native Palette')
    pick(('ctrl', 'shift', 'o'), second, 'Native Palette')


def save_studio_palette(session, appearance, before):
    person, home = session.person()
    prefix = f'chpst -u {person} env HOME={home} '

    def native_palette(rows):
        return next((row for row in rows if row['id'] == 'native-palette'), None)

    def draft():
        return native_palette(json.loads(session.run(prefix + 'crowbar theme drafts --json'))['drafts'])

    def personal_theme():
        return native_palette(json.loads(session.run(prefix + 'crowbaros-theme-studio --list-themes')))

    def applied():
        state = session.published_theme()
        return state if state['theme_id'] == 'native-palette' else None

    if appearance == 'light':
        session.key('ctrl', 'l')
    session.capture(f'themes-{appearance}-extracted')
    session.key('ctrl', 'q')
    session.capture(f'themes-{appearance}-close-protection')
    session.check('closing an unsaved palette preserves its window',
                  session.snapshot()['active'].get('class') == 'com.crowbaros.ThemeStudio')
    session.key('esc')
    session.key('ctrl', 's')
    saved = session.wait('Theme Studio saves the private draft', draft)
    session.check('the draft keeps both pictures, the selection and the chosen tone',
                  saved['revision'] == 1 and saved['pictures'] == 2
                  and saved['selected'] == 1 and saved['variant'] == appearance)
    session.check('Save draft leaves the catalog and desktop unchanged',
                  personal_theme() is None and session.published_theme() == before)
    session.capture(f'themes-{appearance}-draft')
    session.key('ctrl', 'shift', 's')
    session.key('ret')
    theme = session.wait('Theme Studio saves a personal theme', personal_theme)
    session.check('the personal theme leads with the selected picture',
                  theme['backgrounds'] == ['nightwatch.png', 'wallpaper.png'] and theme['appearance'] == appearance)
    session.check('Save as new theme leaves the desktop unchanged', session.published_theme() == before)
    session.capture(f'themes-{appearance}-saved')
    session.key('tab')
    session.key('tab')
    session.key('ret')
    current = session.wait('Apply selects the personal theme', applied)
    session.check('Apply publishes the palette and selected picture in a new revision',
                  current['revision'] > before['revision'] and current['colors'] == theme['colors']
                  and current['background'] == 'nightwatch.png')
    session.capture(f'themes-{appearance}-applied')


def theme_studio_check(session, appearance):
    """Theme bundles, bounded backgrounds, native switching, and the app."""
    person, home = session.person()
    prefix = f'chpst -u {person} env HOME={home} crowbaros-theme-studio '
    with session.backup_config(('crowbaros', 'foot', 'gtk-3.0', 'gtk-4.0'), prefix='theme-studio-check-'):
        session.capture(f'themes-{appearance}-before')
        reply = session.ask_framed(
            '/run/crowbar-trusted/unlock/compositor',
            '{"op":"set_theme","focused":"#112233","unfocused":"#445566","background":"#778899"}',
            timeout=5,
            parse_json=False,
        )
        session.check('the unlock authority cannot change the desktop theme', '"reply":"error"' in reply)
        themes = json.loads(session.run(prefix + '--list-themes'))
        shipped = {'nullkeel-dark', 'nullkeel-light', 'nullkeel-black', 'nullkeel-paper', 'nullkeel-mono',
                   'warm-paper', 'catppuccin-mocha', 'tokyo-night', 'nord', 'gruvbox-dark'}
        session.check('Theme Studio discovers the built-in bundles and their backgrounds',
                      shipped <= {t['id'] for t in themes if len(t['backgrounds']) >= 2})
        palettes = {entry['id']: entry['colors'] for entry in themes}
        for theme in ['nord', 'nullkeel-light', 'nullkeel-dark']:
            offset = len(session.shell_log())
            session.run(prefix + '--apply-theme ' + theme)
            session.wait('shell applies ' + theme, lambda: ('SHELL theme=' + theme) in session.shell_log()[offset:])
            current = session.published_theme()
            session.check('applying ' + theme + ' saves its ID and palette',
                          current['theme_id'] == theme and current['colors'] == palettes[theme])
        session.run(f'chpst -u {person} env HOME={home} foot --check-config')
        session.check('generated foot configuration passes foot --check-config', True)
        first = '/usr/share/crowbaros-shell/wallpaper.png'
        second = '/usr/share/crowbaros-shell/nightwatch.png'
        session.run(prefix + f'--extract {first} "Lab Palette" {appearance} {second}')
        offset = len(session.shell_log())
        session.run(prefix + '--apply-theme lab-palette')
        first_state = session.published_theme()
        session.run(prefix + '--cycle-background')
        next_state = session.published_theme()
        session.check('an extracted two-background theme cycles and keeps its palette',
                      first_state['colors'] == next_state['colors']
                      and first_state['background'] != next_state['background'])
        session.wait('the shell receives extracted palette colors',
                     lambda: 'SHELL theme=lab-palette' in session.shell_log()[offset:])
        time.sleep(2)
        offset = len(session.shell_log())
        session.click(1208, 12)
        session.wait('Quick Theme Switcher opens', lambda: 'SHELL theme-switcher open=true' in session.shell_log()[offset:])
        session.capture(f'themes-{appearance}-switcher')
        session.key('shift', 'tab')
        session.key('ret')
        session.wait('Create theme opens Theme Studio as an ordinary app',
                     lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.ThemeStudio')
        time.sleep(1)
        session.capture(f'themes-{appearance}-studio')
        choose_studio_pictures(session, first, second)
        save_studio_palette(session, appearance, next_state)
        session.key('ctrl', 'q')
        session.wait('Theme Studio closes',
                     lambda: not any(c['class'] == 'com.crowbaros.ThemeStudio' for c in session.snapshot()['clients']))
        session.capture(f'themes-{appearance}-after')
    time.sleep(2)


def packages_check(session, theme):
    """The ordinary Packages window loads the guest's XBPS database."""
    app_class = 'com.crowbaros.Software'
    logfile = f'/tmp/packages-{theme}.log'
    expected = int(session.python(
        "import subprocess; print(len(subprocess.check_output(['xbps-query', '-l']).splitlines()))"))
    session.check('the guest has installed packages', expected > 0)
    session.capture(f'packages-{theme}-before')
    session.as_app('env CROWBAR_PACKAGES_CHECK=1 crowbaros-software', logfile)
    session.wait(f'Packages opens in {theme}',
                 lambda: session.snapshot()['active'].get('class') == app_class)
    session.wait('Packages loads the installed inventory',
                 lambda: f'PACKAGES loaded={expected}' in session.run('cat ' + logfile).splitlines())
    session.capture(f'packages-{theme}-installed')
    session.key('ctrl', 'q')
    session.wait('Packages closes',
                 lambda: all(c['class'] != app_class for c in session.snapshot()['clients']))


def calculator_check(session, theme):
    """Real keyboard expressions and inter-client copying, in both themes."""
    session.capture(f'calc-{theme}-before')
    logfile = f'/tmp/calc-{theme}.log'
    app_class = 'com.crowbaros.Calc'
    session.as_app('env CROWBAR_CALC_CHECK=1 crowbaros-calc', logfile)
    session.wait('Calculator opens and takes keyboard focus',
                 lambda: session.snapshot()['active'].get('class') == app_class)
    for mode, expression, answer in [('Standard', '1280 * 1.25', '1600'),
                                     ('Scientific', 'sqrt(81) + log(100)', '11'),
                                     ('Programmer', '0xff XOR 0x0f', '240')]:
        session.key('alt', str(['Standard', 'Scientific', 'Programmer'].index(mode) + 1))
        session.key('ctrl', 'l')
        session.key('ctrl', 'a')
        session.type(expression)
        session.key('ret')
        session.wait(f'Calculator evaluates {mode} keyboard input in {theme}',
                     lambda: f'CALC mode={mode} width=64 result={answer}' in session.run('cat ' + logfile))
        session.capture(f'calc-{theme}-{mode.lower()}')
        session.key('ctrl', 'c')
        copied = session.clipboard('text/plain;charset=utf-8', app_class)
        session.check(f'Calculator copies the {mode} answer in {theme}', copied == answer.encode())
    for point in [(138, 340), (632, 630), (424, 534), (424, 726), (632, 726)]:
        session.click(*point)
    session.wait('Programmer pointer keys evaluate an 8-bit NOT',
                 lambda: 'CALC mode=Programmer width=8 result=255' in session.run('cat ' + logfile))
    session.capture(f'calc-{theme}-programmer-pointer')
    for point in [(214, 151), (200, 688), (632, 348), (450, 490), (294, 444), (450, 640)]:
        session.click(*point)
    session.wait('Scientific pointer keys evaluate a square root',
                 lambda: 'CALC mode=Scientific width=8 result=3' in session.run('cat ' + logfile))
    for point in [(110, 151), (200, 592), (294, 490), (608, 540), (450, 490), (450, 540)]:
        session.click(*point)
    session.wait('Standard pointer keys evaluate an addition',
                 lambda: 'CALC mode=Standard width=8 result=5' in session.run('cat ' + logfile))
    kept = session.count('CALC mode=Standard width=8 result=5', logfile)
    session.key('alt', '3')
    session.click(800, 280)
    session.key('ret')
    session.wait('clicking history restores its expression and mode',
                 lambda: session.count('CALC mode=Standard width=8 result=5', logfile) > kept)
    session.capture(f'calc-{theme}-history')
    session.key('alt', '1')
    session.key('ctrl', 'l')
    session.key('ctrl', 'a')
    session.type('1/0')
    session.capture(f'calc-{theme}-error')
    session.key('ctrl', 'a')
    session.type('(2+3)*4')
    session.key('ret')
    session.wait('Calculator recovers after an invalid expression',
                 lambda: 'CALC mode=Standard width=8 result=20' in session.run('cat ' + logfile))
    session.capture(f'calc-{theme}-after')
    frames = session.work / f'calc-{theme}-typing-frames'
    frames.mkdir()
    session.key('ctrl', 'l')
    session.key('ctrl', 'a')
    for index, character in enumerate('1280*1.25'):
        session.type(character)
        session.capture(f'{frames.name}/frame-{index:03d}')
    encode_recording(frames, session.work / f'calc-{theme}-typing.mp4')
    for frame in frames.iterdir():
        frame.unlink()
    frames.rmdir()
    for expression, answer in [('1280 * 1.25', '1600'), ('0xff + 16', '271')]:
        opened = session.shell_log().count('SHELL launcher open=true')
        session.key('meta_l')
        session.wait('launcher opens for inline math',
                     lambda: session.shell_log().count('SHELL launcher open=true') > opened)
        session.type(expression)
        session.capture(f'calc-{theme}-launcher-{answer}')
        session.key('ret')
        session.wait('copying launcher math returns focus to Calculator',
                     lambda: session.snapshot()['active'].get('class') == app_class)
        copied = session.clipboard('text/plain;charset=utf-8', app_class)
        session.check(f'launcher copies {answer} in {theme}', copied == answer.encode())
    session.key('ctrl', 'q')
    session.wait('Calculator closes',
                 lambda: not any(c['class'] == app_class for c in session.snapshot()['clients']))


def monitor_check(session, theme):
    """Exercise the real window as the person, using disposable child processes."""
    person, _ = session.person()
    session.run("logger -t monitor-check 'Monitor log visibility check'")
    session.wait('socklog records the Monitor fixture',
                 lambda: 'Monitor log visibility check' in session.run('tail -30 /var/log/socklog/everything/current'))
    sample = json.loads(session.run(f"su -s /bin/sh {person} -c 'crowbaros-monitor --sample'"))
    session.check(f'Monitor reads live metrics without root in {theme}',
                  sample['memory']['total'] > 0 and 'cpu' in sample['cpu']
                  and len(sample['processes']) > 0 and bool(sample['details']['storage']))
    session.check('Monitor reads runit status through services list without access to its controls',
                  any(service['name'] == 'crowbar-compositor' and service['state'] == 'run'
                      and service['kept_up']
                      for service in sample['details']['services'].get('Ok', [])))
    access = session.run(
        f"su -s /bin/sh {person} -c 'test -r /run/crowbar-monitor/services && "
        "test ! -w /run/crowbar-monitor/services && "
        "test ! -w /var/service/crowbar-compositor/supervise/control && echo read-only'"
    )
    session.check('Monitor status grants read access without service control', access.strip() == 'read-only')
    session.check('Monitor reads recent socklog lines as the person',
                  'Monitor log visibility check' in sample['details']['logs'])
    session.capture(f'monitor-{theme}-before')
    logfile = f'/tmp/monitor-{theme}.log'
    session.as_app('env CROWBAR_MONITOR_CHECK=1 crowbaros-monitor', logfile)
    session.wait('Monitor opens and takes focus',
                 lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Monitor')

    def log():
        return session.run('cat ' + logfile)

    session.wait('Monitor receives live CPU deltas and memory',
                 lambda: 'MONITOR sample cpu=true memory=true' in log())
    session.capture(f'monitor-{theme}-after')
    frames = []
    for frame in range(18):
        name = f'monitor-{theme}-motion-{frame:02d}'
        session.capture(name)
        frames.append(session.work / f'{name}.png')
        time.sleep(1 / 3)
    encode_recording(
        session.work,
        session.work / f'monitor-{theme}-motion.mp4',
        pattern=f'monitor-{theme}-motion-%02d.png',
    )
    for frame in frames:
        frame.unlink()
    session.key('alt', '2')
    session.wait('Monitor opens Processes', lambda: 'MONITOR page=processes' in log())
    session.capture(f'monitor-{theme}-processes')
    for force in (False, True):
        pidfile = f'/tmp/monitor-child-{theme}-{int(force)}.pid'
        session.as_app('sh -c ' + shlex.quote(f'echo $$ > {pidfile}; exec sleep 120'),
                       '/tmp/monitor-child.log')
        pid = session.wait('Monitor test child starts',
                           lambda: session.guest.ssh('cat ' + pidfile, check=False).stdout.strip())

        def alive():
            return session.guest.ssh('kill -0 ' + pid, check=False).returncode == 0

        try:
            before = log().count('MONITOR sample')
            session.wait('Monitor refreshes its process list', lambda: log().count('MONITOR sample') > before)
            session.key('ctrl', 'f')
            session.key('ctrl', 'a')
            session.type(pid)
            session.key('esc')
            session.key('down')
            if force:
                session.key('ctrl', 'k')
                session.wait('Force Quit asks for confirmation', lambda: 'confirmation=true' in log())
                session.capture(f'monitor-{theme}-force-confirmation')
                session.key('esc')
                session.check('Cancel Force Quit leaves the child running', alive())
                session.key('ctrl', 'k')
                session.key('ctrl', 'ret')
            else:
                session.key('ctrl', 'e')
            session.wait('Monitor ends its selected owned child', lambda: not alive())
            session.check(f'Monitor {"force quits" if force else "terminates"} an owned process in {theme}', True)
        finally:
            session.guest.ssh('kill ' + pid, check=False)
    session.key('ctrl', 'f')
    session.key('ctrl', 'a')
    session.type('1')
    session.key('esc')
    session.key('down')
    session.capture(f'monitor-{theme}-system-process')
    before = len(log())
    session.key('ctrl', 'k')
    session.wait('Monitor refuses Force Quit for a system process',
                 lambda: 'MONITOR page=processes confirmation=false' in log()[before:])
    session.check('System PID 1 remains running',
                  session.guest.ssh('kill -0 1', check=False).returncode == 0)
    session.key('alt', '3')
    session.wait('Monitor opens Services & Storage', lambda: 'MONITOR page=services' in log())
    session.wait('Monitor receives read-only system details', lambda: 'details=true' in log())
    session.capture(f'monitor-{theme}-services')
    session.key('ctrl', 'q')
    session.wait('Monitor closes', lambda: not any(c['class'] == 'com.crowbaros.Monitor'
                                                   for c in session.snapshot()['clients']))


def editor_check(session, theme):
    person, _ = session.person()
    handler = session.run(f"su -s /bin/sh {person} -c 'xdg-mime query default text/plain'").strip()
    session.check(f'Editor handles plain text in {theme}', handler == 'com.crowbaros.Editor.desktop', handler)
    path = session.python("""
import tempfile
with tempfile.NamedTemporaryFile(mode='w', suffix='.txt', delete=False) as note:
    note.write('Notes from the desktop')
    print(note.name)
""", person).strip()
    session.capture(f'editor-{theme}-before')
    session.as_app('xdg-open ' + shlex.quote(path), '/tmp/editor-open.log')
    session.wait('Editor opens the note and takes focus',
                 lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Editor')
    session.key('ctrl', 'a')
    session.type('saved note')
    session.key('ctrl', 's')
    session.wait('Editor saves the edited note', lambda: session.run('cat ' + shlex.quote(path)) == 'saved note')
    session.capture(f'editor-{theme}-after')
    session.key('ctrl', 'w')
    session.wait('Editor closes the saved note',
                 lambda: not any(c['class'] == 'com.crowbaros.Editor' for c in session.snapshot()['clients']))
    session.check(f'Editor opens, edits, saves and closes a file in {theme}', True)


def _viewer_pan(session, theme):
    session.key('meta_l', 'f')
    session.key('ctrl', '0')
    session.key('ctrl', 'equal')
    session.key('ctrl', 'equal')
    frames = session.work / f'viewer-image-{theme}-motion'
    frames.mkdir()
    session.qmp.pointer(640 / 1280, 480 / 960)
    session.button(True)
    try:
        for frame in range(18):
            step = max(0, min(frame - 2, 12))
            session.qmp.pointer((640 - step * 24) / 1280, (480 - step * 12) / 960)
            session.qmp.screendump(frames / f'frame-{frame:03d}.png', 0)
    finally:
        session.button(False)
    _, _, before = guest.png_pixels(frames / 'frame-000.png')
    _, _, after = guest.png_pixels(frames / 'frame-017.png')
    session.check(f'Viewer pans the zoomed image in {theme}',
                  before[480][640 * 3:641 * 3] != after[480][640 * 3:641 * 3])
    encode_recording(frames, session.work / f'viewer-image-{theme}-motion.mp4')
    session.key('ctrl', '0')
    session.key('meta_l', 'f')


def write_viewer_fixtures(session, directory):
    person, _ = session.person()
    for name, contents in viewer_fixtures().items():
        path = directory + '/' + name
        encoded = base64.b64encode(contents).decode('ascii')
        session.python(f'import base64; from pathlib import Path; '
                       f'Path({path!r}).write_bytes(base64.b64decode({encoded!r}))', person)


def write_media_fixtures(session, directory):
    session.python(f"""
from pathlib import Path
import subprocess

root = Path({directory!r})
clips = root / 'Clips'
clips.mkdir(exist_ok=True)
album = root / 'Album'
album.mkdir(exist_ok=True)
(album / 'cover.png').write_bytes((root / 'sample.png').read_bytes())
chapters = clips / 'chapters.txt'
chapters.write_text(';FFMETADATA1\\n' + ''.join(
    f'[CHAPTER]\\nTIMEBASE=1/1000\\nSTART={{start}}000\\nEND={{end}}000\\ntitle={{title}}\\n'
    for start, end, title in [(0, 3, 'Red'), (3, 7, 'Blue'), (7, 9, 'Green')]))
tone = 'sine=frequency=440:sample_rate=16000:duration=9'
video = ('color=red:s=320x180:r=10:d=3[r];color=blue:s=320x180:r=10:d=4[b];'
         'color=lime:s=320x180:r=10:d=2[g];[r][b][g]concat=n=3:v=1:a=0')

def encode(*args):
    subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-y', *args], check=True, timeout=30)

encode('-f', 'lavfi', '-i', tone, '-c:a', 'pcm_s16le', album / 'Tone.wav')
encode('-f', 'lavfi', '-i', video, '-f', 'lavfi', '-i', tone, '-i', chapters,
       '-map', '0:v', '-map', '1:a', '-map_chapters', '2', '-c:v', 'mpeg4', '-threads', '1',
       '-c:a', 'aac', '-metadata:s:a:0', 'language=fra', clips / 'Colors.mp4')
encode('-i', clips / 'Colors.mp4', '-map', '0:v', '-map', '0:a', '-map_chapters', '0',
       '-c', 'copy', clips / 'Chapters.mkv')
(clips / 'Chapters.en.srt').write_text('1\\n00:00:00,000 --> 00:00:08,900\\nOnly in the captions.\\n')
""", session.person()[0])


def viewer_check(session, theme):
    """Exercise Viewer for PNG and PDF MIME defaults, clipboard, wallpaper, and thumbnails."""
    person, _ = session.person()
    with session.backup_config(APPEARANCE_CONFIG, prefix='viewer-check-') as directory:
        write_viewer_fixtures(session, directory)
        for mime in ('image/png', 'application/pdf'):
            handler = session.run(f'su -s /bin/sh {person} -c '
                                  + shlex.quote('xdg-mime query default ' + mime)).strip()
            session.check(f'Viewer handles {mime} in {theme}', handler == 'com.crowbaros.Viewer.desktop', handler)
        for tool in ('pdfinfo', 'pdftoppm', 'pdftotext'):
            linked = session.run('ldd /usr/bin/' + tool)
            session.check(tool + ' linked libraries resolve', '=> /' in linked and 'not found' not in linked)
        for kind, filename in (('image', 'sample.png'), ('pdf', 'sample.pdf')):
            path = directory + '/' + filename
            info = json.loads(session.run(f'su -s /bin/sh {person} -c '
                                          + shlex.quote('crowbaros-viewer --inspect ' + shlex.quote(path))))
            session.check(f'Viewer reads the {kind} fixture as the person',
                          info.get('kind') == kind and
                          ((info.get('width'), info.get('height')) == (320, 200)
                           if kind == 'image' else info.get('pages') == 12), info)
            session.capture(f'viewer-{kind}-{theme}-before')
            logfile = f'/tmp/viewer-{kind}-{theme}.log'
            session.as_app('xdg-open ' + shlex.quote(path), logfile)
            session.wait(f'Viewer opens the {kind} and takes focus',
                         lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Viewer')
            session.wait(f'Viewer renders the {kind}',
                         lambda: f'VIEWER loaded kind={kind}' in session.run('cat ' + logfile))
            session.key('ctrl', 'equal')
            session.key('ctrl', '0')
            if kind == 'image':
                loaded = session.count('VIEWER loaded kind=image', logfile)
                session.key('right')
                session.wait('Viewer opens the next sibling image',
                             lambda: session.snapshot()['active'].get('title') == 'sibling.png — Viewer'
                             and session.count('VIEWER loaded kind=image', logfile) > loaded)
                session.key('ctrl', 'c')
                copied = session.wait('Viewer puts the sibling image on the clipboard',
                                      lambda: session.clipboard('image/png'))
                session.check(f'Viewer copies the sibling image pixels in {theme}',
                              copied.startswith(b'\x89PNG\r\n\x1a\n')
                              and struct.unpack('!2I', copied[16:24]) == (200, 320))
                loaded = session.count('VIEWER loaded kind=image', logfile)
                session.key('left')
                session.wait('Viewer returns to the previous sibling image',
                             lambda: session.snapshot()['active'].get('title') == 'sample.png — Viewer'
                             and session.count('VIEWER loaded kind=image', logfile) > loaded)
                session.key('ctrl', 'shift', 'w')
                session.wait('Viewer saves the image as wallpaper',
                             lambda: 'VIEWER wallpaper=saved' in session.run('cat ' + logfile))
                session.check(f'Viewer publishes the wallpaper override in {theme}',
                              (session.preferences() or {}).get('custom_wallpaper') is True)
                session.wait('the shell displays Viewer wallpaper',
                             lambda: 'SHELL wallpaper=custom' in session.shell_log())
                _viewer_pan(session, theme)
                session.key('ctrl', 'r')
                session.key('ctrl', 'i')
            else:
                session.key('ctrl', 'g')
                session.type('2')
                session.key('ret')
                session.wait('Viewer renders the requested PDF page',
                             lambda: 'VIEWER page=2' in session.run('cat ' + logfile))
                first_page = session.count('VIEWER page=1', logfile)
                session.scroll(550, 450, direction='up')
                session.wait('scrolling above page two follows the actual PDF row height',
                             lambda: session.count('VIEWER page=1', logfile) > first_page)
                session.check(f'Viewer follows continuous PDF scrolling in {theme}', True)
                session.key('ctrl', 'f')
                session.type('CrowbarOS')
                session.key('ret')
                session.wait('Viewer finds text in the PDF',
                             lambda: 'VIEWER search matches=24' in session.run('cat ' + logfile))
                session.key('esc')
                session.key('f3')
                session.wait('Viewer advances to the next occurrence on the same page',
                             lambda: 'VIEWER search match=2 page=1 ' in session.run('cat ' + logfile))
                before_previous = session.count('VIEWER search match=1 page=1 ', logfile)
                session.key('shift', 'f3')
                session.wait('Viewer returns to the preceding occurrence',
                             lambda: session.count('VIEWER search match=1 page=1 ', logfile) > before_previous)
                session.key('meta_l', 'f')

                def text_panel_drawn():
                    name = f'viewer-pdf-{theme}-selection'
                    session.capture(name)
                    width, height, rows = guest.png_pixels(session.work / f'{name}.png')
                    ink = (216, 229, 236) if theme == 'dark' else (8, 13, 18)
                    count = sum(all(abs(pixel[c] - ink[c]) < 30 for c in range(3))
                                for y in range(220, min(400, height))
                                for x in range(width - 300, width - 32)
                                for pixel in [rows[y][x * 3:x * 3 + 3]])
                    return count > 50

                session.wait('Viewer draws selectable PDF text', text_panel_drawn)
                session.check(f'Viewer draws selectable PDF text in {theme}', True)
                session.key('ctrl', 't')
                session.key('ctrl', 't')
                session.key('ctrl', 'a')
                session.key('ctrl', 'c')
                copied = session.wait('Viewer puts selected PDF text on the clipboard',
                                      lambda: session.clipboard('text/plain;charset=utf-8'))
                session.check(f'Viewer copies selected PDF text in {theme}',
                              b'CrowbarOS Viewer - page 1' in copied
                              and b'CrowbarOS makes room to read.' in copied)
                session.key('esc')
                session.scroll(70, 460, direction='down', count=45, delay=0.04)
                session.wait('Viewer renders a distant thumbnail without visiting its page',
                             lambda: 'VIEWER thumbnail page=12' in session.run('cat ' + logfile))
                session.capture(f'viewer-pdf-{theme}-thumbnails')
                session.click(70, 860)
                session.wait('the last thumbnail navigates to the last PDF page',
                             lambda: 'VIEWER page=12' in session.run('cat ' + logfile))
                session.check(f'Viewer browses and opens distant PDF thumbnails in {theme}', True)
                session.key('meta_l', 'f')
            time.sleep(0.3)
            session.capture(f'viewer-{kind}-{theme}-after')
            session.key('ctrl', 'q')
            session.wait(f'Viewer closes the {kind}',
                         lambda: not any(c['class'] == 'com.crowbaros.Viewer' for c in session.snapshot()['clients']))
            session.check(f'Viewer opens and navigates the {kind} in {theme}', True)
            if kind == 'image':
                expected = (221, 163, 74)
                session.wait('Viewer wallpaper reaches the desktop',
                             lambda: like(session.pixel(f'viewer-wallpaper-{theme}', 1250, 480), expected))
                session.run('sv restart crowbar-shell')
                session.ready()
                session.wait('Viewer wallpaper survives a shell restart',
                             lambda: like(session.pixel(f'viewer-wallpaper-{theme}-restarted', 1250, 480), expected))
                session.check(f'Viewer wallpaper persists after the app and shell close in {theme}', True)
                session.as_app('xdg-open ' + shlex.quote(path), logfile + '-restore')
                session.wait('Viewer opens to restore the built-in wallpaper',
                             lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Viewer')
                session.wait('Viewer finishes reopening the image',
                             lambda: 'VIEWER loaded kind=image' in session.run('cat ' + logfile + '-restore'))
                builtin = session.shell_log().count('SHELL wallpaper=builtin')
                session.key('ctrl', 'alt', 'w')
                session.wait('Viewer restores the built-in wallpaper',
                             lambda: 'VIEWER wallpaper=restored' in session.run('cat ' + logfile + '-restore'))
                session.wait('the shell restores its built-in wallpaper',
                             lambda: session.shell_log().count('SHELL wallpaper=builtin') > builtin)
                session.check(f'Viewer removes the wallpaper override in {theme}',
                              (session.preferences() or {}).get('custom_wallpaper') is False)
                session.key('ctrl', 'q')
                session.wait('Viewer closes after restoring wallpaper',
                             lambda: not any(c['class'] == 'com.crowbaros.Viewer' for c in session.snapshot()['clients']))


def run_theme_apps(session, theme):
    """Run Editor, Monitor, Viewer, Calculator, Theme Studio, and Clipboard Picker in `theme`."""
    editor_check(session, theme)
    monitor_check(session, theme)
    viewer_check(session, theme)
    packages_check(session, theme)
    calculator_check(session, theme)
    theme_studio_check(session, theme)
    shell_scenarios.clipboard_picker_check(session, theme)


SETTINGS_PAGES = (
    ('', 'displays'), ('0', 'windows'), ('a', 'network'), ('b', 'sound'), ('c', 'bluetooth'), ('d', 'input'),
    ('e', 'power'), ('e0', 'date-time'), ('f', 'defaults'), ('g', 'about'), ('h', 'storage'),
)


def launch_settings(session, theme, *, shortcut=False):
    offset = len(session.app_log())
    if shortcut:
        session.key('meta_l', 'shift', 'a')
    else:
        session.click(720, 935)
    session.wait(f'Settings opens in {theme}',
                 lambda: f'STUDIO event=opened theme={theme} ' in session.app_log()[offset:])

    def focused():
        active = session.snapshot()['active']
        return active if active.get('class') == 'com.crowbaros.StudioSettings' else None

    return session.wait('Settings has keyboard focus', focused)


def settings_key(session, event, *keys):
    offset = len(session.app_log())
    if keys == ('right',):
        session.tap('right')
    else:
        session.key(*keys)
    session.wait('Settings ' + event.rstrip(), lambda: 'STUDIO event=' + event in session.app_log()[offset:])
    return offset


def visit_settings_pages(session, theme):
    prefix = '05' if theme == 'light' else '06'
    for suffix, page in SETTINGS_PAGES:
        session.key('ctrl', 'l')
        session.key('tab')
        event = 'system' if page == 'about' else page
        offset = settings_key(session, event + '-loaded ', 'ret')
        if theme == 'light':
            check_settings_page(session, page, offset)
        time.sleep(0.3)
        session.capture(f'{prefix}{suffix}-settings-{page}-{theme}')
        if theme == 'light' and page == 'sound':
            check_sound_controls(session, offset)


def studio_settings_appearance_flow(session, terminal):
    """Visit the dark pages, preview and save Light, undo a preview and relaunch."""
    settings = launch_settings(session, 'Dark')
    session.check('Settings launch through the shell', bool(settings))
    session.capture('02-settings-before')
    session.click(680, 935)
    session.wait('Terminal focus', lambda: session.snapshot()['active']['address'] == terminal['address'])
    session.check('dock focuses an existing app without duplicating it',
                  len([c for c in session.snapshot()['clients'] if c['class'] == 'foot']) == 1)
    session.click(80, 12)
    session.wait('workspace 2', lambda: session.snapshot()['workspace'] == 2)
    session.check('workspace switch clears focus on hidden windows', not session.snapshot()['active']['address'])
    session.click(60, 12)
    session.wait('workspace 1', lambda: session.snapshot()['workspace'] == 1)
    shell_scenarios.bar_follows_workspaces(session)
    session.click(720, 935)
    session.wait('Settings focus', lambda: session.snapshot()['active']['address'] == settings['address'])
    visit_settings_pages(session, 'dark')
    session.key('ctrl', 'l')
    for _ in SETTINGS_PAGES:
        session.key('shift', 'tab')
    session.key('ret')
    return appearance_drafts(session, settings)


def appearance_frame(session, settings, stage, pane, bar, *, preview=None):
    name = 'appearance-' + stage
    previous = None

    def settled():
        nonlocal previous
        session.capture(name)
        width, height, rows = guest.png_pixels(session.work / f'{name}.png')
        if (width, height) != (1280, 960):
            raise AssertionError(f'{name}.png expected 1280 × 960, got {width} × {height}')
        gallery = [row[320 * 3:960 * 3] for row in rows[96:720]]
        inside = canvas_fraction(gallery, pane)
        outside = canvas_fraction(rows[:24], bar)
        body = rows[24:]
        if (not 0.10 < inside < 0.90 or outside <= 0.50
                or (preview is not None and not frames_differ(preview, gallery, channels=1500))):
            previous = None
            return None
        stable = previous is not None and not frames_differ(previous, body)
        previous = body
        return (inside, outside, gallery) if stable else None

    inside, outside, gallery = session.wait(
        f'{name}.png settles with {pane} in Settings and {bar} in the bar', settled, timeout=15)
    focused = session.snapshot()['active']['address'] == settings['address']
    session.check(f'{name}.png shows {pane} in focused Settings and {bar} in the bar',
                  focused,
                  f'gallery {inside:.1%}, bar {outside:.1%}, focused={focused}')
    return gallery


def appearance_drafts(session, settings, *, review=False):
    def capture(stage, pane, bar):
        if review:
            return appearance_frame(session, settings, stage, pane, bar)

    capture('01-dark', 'dark', 'dark')
    session.key('ctrl', 'f')
    session.key('ret')
    shell_offset = len(session.shell_log())
    settings_key(session, 'preview theme=Light ', 'right')
    session.wait('the shell previews Light with its wallpaper',
                 lambda: all(event in session.shell_log()[shell_offset:] for event in
                             ('SHELL appearance theme=Light', 'SHELL wallpaper=custom')))
    preview = capture('02-preview-light', 'light', 'light')
    session.check('preview has not written preferences', session.preferences() is None)
    settings_key(session, 'saved theme=Light ', 'ctrl', 's')
    saved = session.wait('Settings Save', lambda: session.preferences())
    session.check('Save persists Light and its wallpaper',
                  saved['theme'] == 'light' and saved['selected_background'] == 'hoarfrost.png')
    if review:
        appearance_frame(session, settings, '03-saved-light', 'light', 'light', preview=preview)
    else:
        session.capture('03-settings-saved')
    shell_offset = len(session.shell_log())
    settings_key(session, 'preview theme=WarmPaper ', 'right')
    session.wait('the shell previews Warm Paper',
                 lambda: 'SHELL appearance theme=WarmPaper' in session.shell_log()[shell_offset:])
    capture('04-preview-warm-paper', 'warm-paper', 'warm-paper')
    session.check('Warm Paper preview leaves Light saved', session.preferences() == saved)
    shell_offset = len(session.shell_log())
    settings_key(session, 'undo', 'ctrl', 'z')
    session.wait('Undo restores the Light desktop',
                 lambda: 'SHELL appearance theme=Light' in session.shell_log()[shell_offset:])
    capture('05-undo', 'light', 'light')
    session.check('Undo keeps saved preferences unchanged', session.preferences() == saved)
    session.key('ctrl', 'q')
    session.wait('Settings closes cleanly',
                 lambda: not any(c['class'] == settings['class'] for c in session.snapshot()['clients']))
    settings = launch_settings(session, 'Light', shortcut=review)
    capture('06-reopened', 'light', 'light')
    session.check('Settings relaunch restores saved appearance', session.preferences() == saved)
    if review:
        session.key('ctrl', 'shift', 'a')
        session.key('ret')
        session.key('down')
        settings_key(session, 'preview theme=Light ', 'ret')
        capture('07-editor-dark-draft', 'light', 'light')
        session.check('Choosing Always dark for Editor leaves the saved appearance alone',
                      session.preferences() == saved)
        settings_key(session, 'saved theme=Light ', 'ctrl', 's')
        capture('08-editor-dark-saved', 'light', 'light')
        saved = session.preferences()
        editor = saved['apps']['editor']
        session.check('Editor uses Nullkeel Dark and the desktop keeps Nullkeel Light',
                      saved['theme_id'] == 'nullkeel-light' and editor['choice'] == 'always-dark'
                      and editor['available'] and editor['theme_id'] == 'nullkeel-dark')
        saved = appearance_profiles(session, settings, saved)
    return settings, saved


def appearance_profiles(session, settings, light):
    def save(name, count):
        settings_key(session, f'profiles-ready count={count} named=false', 'ctrl', 'p')
        session.type(name)
        settings_key(session, f'profiles-ready count={count + 1} named=false', 'ret')
        settings_key(session, 'profiles-closed', 'esc')

    def compare():
        settings_key(session, 'profiles-ready count=2 named=false', 'ctrl', 'p')
        session.key('ret')
        session.key('ret')
        session.key('down')
        settings_key(session, 'profiles-ready count=2 named=true', 'ret')

    def choices(desktop):
        return {key: value for key, value in desktop.items()
                if key not in ('revision', 'background_revision', 'wallpaper_revision')}

    def change(event, *keys):
        offset = settings_key(session, event, *keys)
        session.wait('Settings refreshes the comparison after ' + event,
                     lambda: 'STUDIO event=profiles-ready count=2 named=true' in session.app_log()[offset:])
        return session.preferences()

    save('Day', 0)
    session.check('Naming Day leaves the Light desktop unchanged', session.preferences() == light)
    session.key('ctrl', 'f')
    session.key('ret')
    settings_key(session, 'preview theme=WarmPaper ', 'right')
    settings_key(session, 'saved theme=WarmPaper ', 'ctrl', 's')
    paper = session.preferences()
    session.check('The second desktop uses Warm Paper and keeps the Editor preference',
                  paper['theme'] == 'warm-paper' and paper['apps']['editor']['choice'] == 'always-dark')
    save('Paper', 1)
    compare()
    preview = json.loads(session.run(session.crowbar_command('profile', 'compare', 'Paper', 'Day', '--json')))
    session.check('The two saved profiles resolve to the same choices in Settings and crowbar',
                  choices(preview['from']['appearance']) == choices(paper)
                  and choices(preview['to']['appearance']) == choices(light)
                  and any(diff['label'] == 'Theme' for diff in preview['differences']))
    appearance_frame(session, settings, '09-profile-comparison', 'warm-paper', 'warm-paper')
    settings_key(session, 'profiles-closed', 'esc')
    session.check('Comparing and cancelling leave the desktop revision and choices untouched',
                  session.preferences() == paper)
    compare()
    applied = change('profile-applied revision=', 'ctrl', 'ret')
    session.check('Applying Day creates one revision with the reviewed choices',
                  applied['revision'] == paper['revision'] + 1 and choices(applied) == choices(light))
    appearance_frame(session, settings, '10-profile-applied', 'light', 'light')
    undone = change('profile-undone', 'ctrl', 'z')
    session.check('Undo restores the previous choices and wallpaper together',
                  undone == dict(paper, revision=applied['revision'] + 1))
    appearance_frame(session, settings, '11-profile-undone', 'warm-paper', 'warm-paper')
    settings_key(session, 'profiles-closed', 'esc')
    return undone


def studio_settings_pages_flow(session, settings, built):
    """Check the saved appearance and the light pages after reboot."""
    restored = launch_settings(session, 'Light')
    session.check('Settings opens after reboot', restored['class'] == settings['class'])
    session.check('post-reboot session uses the same built binaries',
                  session.run('sha256sum /usr/local/bin/crowbaros-studio-settings').startswith(
                      built['crowbaros-studio-settings']))
    session.capture('04-restored-after-reboot')
    visit_settings_pages(session, 'light')


def check_settings_page(session, page, log_offset):
    log = session.app_log()[log_offset:]
    if page == 'displays':
        session.check('Settings Displays page loads live outputs from Fulcrum',
                      bool(re.search(r'STUDIO event=displays-loaded count=[1-9]', log)))
    elif page == 'windows':
        session.check('Settings Windows page reads live placement from Fulcrum',
                      'STUDIO event=windows-loaded live=true' in log)
    elif page == 'network':
        session.check('Settings Network page loads Ethernet and calm Wi-Fi unavailable state',
                      'STUDIO event=network-loaded ethernet=1 wifi=unavailable' in log
                      and 'wifi-scan-failed' not in log)
    elif page == 'sound':
        session.check('Settings Sound page loads live PipeWire output',
                      bool(re.search(r'STUDIO event=sound-loaded sinks=[1-9]', log)))
        person = session.person()[0]
        sync_before = session.app_log()[log_offset:].count('STUDIO event=sound-synced ')
        session.run(f"su -s /bin/sh {person} -c 'XDG_RUNTIME_DIR=/run/user/1003 wpctl set-volume @DEFAULT_AUDIO_SINK@ 0.65'")
        session.wait('Settings Sound syncs external PipeWire volume change',
                     lambda: session.app_log()[log_offset:].count('STUDIO event=sound-synced ') > sync_before)
        session.check('Settings Sound reflects live external PipeWire volume changes', True)
    elif page == 'bluetooth':
        session.check('Settings Bluetooth page shows calm unavailable state without adapter',
                      'STUDIO event=bluetooth-loaded state=unavailable' in log)
    elif page == 'input':
        session.check('Settings Input page loads live configuration from Fulcrum',
                      'STUDIO event=input-loaded live=true' in log)
    elif page == 'power':
        session.check('Settings Power page loads live idle timers from Fulcrum',
                      'STUDIO event=power-loaded live=true' in log)
    elif page == 'date-time':
        session.check('Settings Date & Time page reads the zone and the zones to choose from',
                      bool(re.search(r'STUDIO event=date-time-loaded zones=[1-9][0-9]{2}', log)))
    elif page == 'defaults':
        session.check('Settings Default Apps page loads all six categories',
                      'STUDIO event=defaults-loaded count=6' in log)
    elif page == 'about':
        session.check('Settings About page reports live host summary',
                      'STUDIO event=system-loaded hostname=' in log)
    elif page == 'storage':
        session.check('Settings Storage reads mounted volumes',
                      bool(re.search(r'STUDIO event=storage-loaded volumes=[1-9]', log)))
        session.check('Settings Storage loads on the Base Btrfs root',
                      session.run('findmnt -n -o FSTYPE --target /').strip() == 'btrfs')


def check_sound_controls(session, log_offset):
    person = session.person()[0]
    update_before = session.app_log()[log_offset:].count('STUDIO event=sound-updated ')
    for _ in range(8):
        session.key('tab')
    session.key('left')
    session.wait('Settings Sound volume key updates PipeWire',
                 lambda: session.app_log()[log_offset:].count('STUDIO event=sound-updated ') > update_before)
    vol_after = session.run(f"su -s /bin/sh {person} -c 'XDG_RUNTIME_DIR=/run/user/1003 wpctl get-volume @DEFAULT_AUDIO_SINK@'").strip()
    session.check('Settings Sound mutates live PipeWire volume from the UI',
                  'Volume: 0.60' in vol_after, vol_after)
    mute_before = session.app_log()[log_offset:].count('STUDIO event=sound-updated ')
    session.key('tab')
    session.key('spc')
    session.wait('Settings Sound mute switch updates PipeWire',
                 lambda: session.app_log()[log_offset:].count('STUDIO event=sound-updated ') > mute_before)
    muted_after = session.run(f"su -s /bin/sh {person} -c 'XDG_RUNTIME_DIR=/run/user/1003 wpctl get-volume @DEFAULT_AUDIO_SINK@'").strip()
    session.check('Settings Sound toggles live PipeWire mute from the UI',
                  '[MUTED]' in muted_after, muted_after)
    session.run(
        f"su -s /bin/sh {person} -c 'XDG_RUNTIME_DIR=/run/user/1003 wpctl set-mute @DEFAULT_AUDIO_SINK@ 0 && "
        "XDG_RUNTIME_DIR=/run/user/1003 wpctl set-volume @DEFAULT_AUDIO_SINK@ 1.00'"
    )


def files_archive_roundtrip(session):
    """Create and extract an archive through the Files window."""
    person, _ = session.person()
    def title():
        return session.snapshot()['active'].get('title')

    def close_files():
        address = session.snapshot()['active']['address']
        session.key('ctrl', 'q')
        session.wait('archive window closed',
                     lambda: all(c['address'] != address for c in session.snapshot()['clients']))

    for suffix, key in [('zip', 'z'), ('tar.zst', 't')]:
        folder = session.python("import tempfile; print(tempfile.mkdtemp(prefix='files-archive-'))", person).strip()
        archive = folder + '/Archive.' + suffix
        source = folder + '/readme.txt'
        restored = folder + '/Archive (copy)'
        try:
            session.python(f"""
from pathlib import Path
root = Path({folder!r})
(root / 'Sketches').mkdir()
(root / 'Sketches/draft').write_bytes(b'Sketch')
(root / 'readme.txt').write_bytes(b'Notes')
""", person)
            session.as_app('crowbaros-files ' + shlex.quote(source), '/tmp/files-archive.log')
            session.wait('Files selected readme.txt beside Sketches', lambda: title() == 'Files — ' + folder)
            session.key('shift', 'up')
            session.key('ctrl', 'shift', 'c')
            session.key(key)
            session.wait('Files published ' + suffix,
                         lambda: session.guest.ssh('test -s ' + shlex.quote(archive), check=False).returncode == 0)
            close_files()
            session.python(f"from pathlib import Path; Path({folder!r}, 'Archive').write_bytes(b'Keep')", person)
            if suffix == 'zip':
                session.as_app('xdg-open ' + shlex.quote(archive), '/tmp/files-xdg-open.log')
            else:
                session.as_app('crowbaros-files ' + shlex.quote(archive), '/tmp/files-archive.log')
                session.wait('Files selected the tar archive', lambda: title() == 'Files — ' + folder)
                session.key('ctrl', 'shift', 'e')
            session.wait('Files opened the extracted ' + suffix + ' folder', lambda: title() == 'Files — ' + restored)
            session.check(suffix + ' restored both selected items and preserved the occupied name',
                          session.python(f"""
from pathlib import Path
root, output = Path({folder!r}), Path({restored!r})
print((root/'Archive').read_bytes() == b'Keep' and all((root/p).read_bytes() == (output/p).read_bytes()
      for p in ['readme.txt', 'Sketches/draft']))
""", person).strip() == 'True')
            session.capture('files-archive-roundtrip-' + key)
            close_files()
        finally:
            session.python(f"import shutil; shutil.rmtree({folder!r})", person)


def files_transfers(session):
    """Move files from a Wayland clipboard client, then drag them between Files windows."""
    person, _ = session.person()

    def files(path, folder, side):
        session.as_app('crowbaros-files ' + shlex.quote(path), '/tmp/files-transfers.log')
        session.wait('Files opened ' + folder,
                     lambda: session.snapshot()['active'].get('title') == 'Files — ' + folder)
        session.key('ctrl', '2')
        session.key('meta_l', side)

    with session.backup_config(('crowbaros/files.json',), prefix='files-transfers-'):
        # Use /tmp so Files' title shows the full path (List view coords assume 1280x960).
        folder = session.python("import tempfile; print(tempfile.mkdtemp(prefix='files-transfers-'))", person).strip()
        source, cut, target = (folder + '/' + leaf for leaf in ('Source', 'Cut', 'Target'))
        try:
            session.python(f"""
import os, subprocess
from pathlib import Path
source, cut, target = map(Path, ({source!r}, {cut!r}, {target!r}))
for directory in (source, cut, target):
    directory.mkdir()
first, second = cut/'Alpha note', cut/'Bravo'
first.write_bytes(b'first')
second.write_bytes(b'second')
payload = ('cut\\n' + first.as_uri() + '\\n' + second.as_uri()).encode()
subprocess.run(['wl-copy', '--type', 'x-special/gnome-copied-files'], input=payload,
               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True, timeout=15,
               env=dict(os.environ, WAYLAND_DISPLAY='wayland-0', XDG_RUNTIME_DIR='/run/user/' + str(os.getuid())))
""", person)
            files(source, source, 'left')
            session.key('ctrl', 'v')
            def both(directory):
                return session.guest.ssh('test "$(cat ' + shlex.quote(directory + '/Alpha note')
                                         + ')" = first && test "$(cat ' + shlex.quote(directory + '/Bravo')
                                         + ')" = second', check=False).returncode == 0
            session.wait('cut files arrived', lambda: both(source))
            session.check('Files moved both items from an external cut selection',
                          session.python(f"from pathlib import Path; print(not any(Path({cut!r}).iterdir()))",
                                         person).strip() == 'True')
            session.python(f"from pathlib import Path; "
                           f"[(Path({cut!r})/name).write_bytes(b'replacement') for name in ('Alpha note', 'Bravo')]",
                           person)
            session.key('ctrl', 'v')
            session.key('home')
            session.key('shift', 'down')
            files(target, target, 'right')
            session.qmp.pointer(290 / 1280, 94 / 960)
            session.button(True)
            try:
                for x in range(300, 921, 40):
                    session.qmp.pointer(x / 1280, 94 / 960)
                    time.sleep(0.05)
            finally:
                session.button(False)
            session.wait('the selected files arrived in the other window', lambda: both(target))
            session.check('dragging the selection between Files windows preserved both originals', both(source))
            session.check('a spent cut left replacement files at both original paths',
                          session.python(f"from pathlib import Path; print(all((Path({cut!r})/name).read_bytes() "
                                         "== b'replacement' for name in ('Alpha note', 'Bravo')))", person).strip() == 'True')
            session.capture('files-cross-window-drop')
        finally:
            for x, expected in [(920, target), (290, source)]:
                session.click(x, 460)
                if session.snapshot()['active'].get('title') == 'Files — ' + expected:
                    session.key('ctrl', 'q')
                    session.wait('Files closed ' + expected, lambda: all(
                        c.get('title') != 'Files — ' + expected for c in session.snapshot()['clients']))
            session.python(f"import shutil; shutil.rmtree({folder!r})", person)


def files_and_browser_defaults(session):
    """Verify Files and Chromium MIME defaults and native dock launches."""
    person, person_home = session.person()
    dir_handler = session.run(f"su -s /bin/sh {person} -c 'xdg-mime query default inode/directory'").strip()
    session.check('Files is configured as the default directory handler',
                  dir_handler == 'com.crowbaros.Files.desktop',
                  f'inode/directory={dir_handler!r}')
    with session.backup_config(('mimeapps.list',), prefix='mime-roundtrip-'):
        mime_roundtrip = json.loads(session.python(f"""
import json, os, pathlib, subprocess
home = {person_home!r}
cfg = pathlib.Path(home) / '.config/mimeapps.list'
env = dict(os.environ, HOME=home)
cfg.parent.mkdir(parents=True, exist_ok=True)
cfg.write_text('[Default Applications]\\ntext/plain=foot.desktop\\n')
after = subprocess.check_output(['xdg-mime', 'query', 'default', 'text/plain'], text=True, env=env).strip()
print(json.dumps({{'after': after}}))
""", person))
    session.check('user mimeapps.list updates xdg-mime default queries immediately',
                  mime_roundtrip['after'] == 'foot.desktop',
                  str(mime_roundtrip))
    session.click(600, 935)  # Files dock entry
    files_app = session.wait(
        'Files launched through the shell',
        lambda: next((c for c in session.snapshot()['clients'] if c['class'] == 'com.crowbaros.Files'), None),
        timeout=20,
    )
    session.check('Files launches natively on Fulcrum from the dock', bool(files_app))
    session.wait('Files takes focus', lambda: session.snapshot()['active']['address'] == files_app['address'], timeout=15)
    session.capture('06b-files')
    session.run('pkill -x crowbaros-files; true')
    session.wait('Files closes',
                 lambda: not any(c['class'] == 'com.crowbaros.Files' for c in session.snapshot()['clients']))
    default_browser = session.run(f"su -s /bin/sh {person} -c 'xdg-settings get default-web-browser'").strip()
    https_handler = session.run(f"su -s /bin/sh {person} -c 'xdg-mime query default x-scheme-handler/https'").strip()
    session.check('Chromium is configured as the default browser',
                  default_browser == 'chromium.desktop' and https_handler == 'chromium.desktop',
                  f'browser={default_browser!r} https={https_handler!r}')
    session.click(640, 935)  # Chromium dock entry
    browser = session.wait(
        'Chromium launched through the shell',
        lambda: next((c for c in session.snapshot()['clients'] if 'chromium' in c['class'].lower()), None),
        timeout=30,
    )
    session.check('Chromium launches natively on Fulcrum from the dock', bool(browser))
    session.wait('Chromium takes focus', lambda: session.snapshot()['active']['address'] == browser['address'], timeout=15)
    time.sleep(1.5)
    session.capture('07-chromium')
