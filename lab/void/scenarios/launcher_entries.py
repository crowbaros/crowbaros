import shlex
import time

from desktop_session import APPEARANCE_CONFIG, frames_differ
from scenarios import compact_notifications, lever_settings, portal

APP_ID = 'com.example.SampleVendor'
ENTRY = f'{APP_ID}.desktop'
ENTRY_TEXT = (
    '[Desktop Entry]\n'
    'Type=Application\n'
    'Name=Sample Vendor App\n'
    "Comment=A person's own launcher entry\n"
    f'Exec=foot --app-id={APP_ID}\n'
    f'StartupWMClass={APP_ID}\n'
    f'Icon={APP_ID}\n'
    'Actions=extra;\n'
    '[Desktop Action extra]\n'
    'Name=Extra terminal\n'
    f'Exec=foot --app-id={APP_ID}.Extra\n'
)
# Magenta, which no theme's accent is, so the icon is told from the generic one.
MAGENTA = (224, 33, 138)
ICON = ('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">'
        '<rect x="4" y="4" width="56" height="56" rx="14" fill="#e0218a"/>'
        '<circle cx="32" cy="32" r="12" fill="#ffffff"/></svg>')
# The first result's icon, as the launcher draws it on the guest's display.
FIRST_ICON = (354, 112, 40, 40)
# The dock of a fresh guest: Applications · Files · Chromium · Terminal · Settings.
APPLICATIONS = (560, 935)


def _write_entry(session):
    person, home = session.person()
    session.python(
        'import os\n'
        f'a = os.path.join({home!r}, ".local/share/applications")\n'
        f'i = os.path.join({home!r}, ".local/share/icons/hicolor/scalable/apps")\n'
        'os.makedirs(a, exist_ok=True); os.makedirs(i, exist_ok=True)\n'
        f'open(os.path.join(a, {ENTRY!r}), "w").write({ENTRY_TEXT!r})\n'
        f'open(os.path.join(i, {APP_ID + ".svg"!r}), "w").write({ICON!r})\n',
        person)


def _remove_entry(session):
    person, home = session.person()
    session.python(
        'import os\n'
        f'for p in [{home!r} + "/.local/share/applications/" + {ENTRY!r},\n'
        f'          {home!r} + "/.local/share/icons/hicolor/scalable/apps/" + {APP_ID + ".svg"!r}]:\n'
        '    if os.path.exists(p): os.remove(p)\n',
        person)


def _magenta(pixels):
    """How many pixels of RGB bytes are the icon's magenta."""
    return sum(1 for i in range(0, len(pixels) - 2, 3)
               if all(abs(pixels[i + k] - MAGENTA[k]) < 40 for k in range(3)))


def _client(session):
    return next((c for c in session.snapshot()['clients'] if c['class'] == APP_ID), None)


def _open_launcher(session):
    opens = session.shell_log().count('SHELL launcher open=true')
    read = session.shell_log().count('SHELL apps total=')
    session.key('meta_l')
    session.wait('Super opens the launcher', lambda: session.shell_log().count('SHELL launcher open=true') > opens)
    # Allow timeout if the shell does not reload entries on open so _in_theme records the failure.
    try:
        session.wait('the shell reads its entries again', lambda: session.shell_log().count('SHELL apps total=') > read,
                     timeout=10)
    except TimeoutError:
        pass
    time.sleep(1)
    lines = [line for line in session.shell_log().splitlines() if 'SHELL apps total=' in line]
    return lines[-1] if lines else ''


def _in_theme(session, theme):
    # Use session.record instead of failing early so the failure state is still captured.
    read = _open_launcher(session)
    session.record(f"the shell lists the person's entry in {theme}", 'person=1' in read, read or 'no SHELL apps line')
    home = session.region(f'launcher-entries-{theme}', 354, 112, 40, 64)
    if theme == 'light':
        session.record('Home remembers the chosen app across a shell restart', _magenta(home) > 60)
        session.key('ret')
        chosen = session.wait('Enter on Home opens the most recent app', lambda: _client(session), timeout=20)
        session.wait('the recent app takes focus', lambda: session.snapshot()['active']['address'] == chosen['address'])
        session.check('The first recent app has the initial keyboard selection', chosen['class'] == APP_ID)
        _close_entry(session)
        _open_launcher(session)
    session.type('smplvndr' if theme == 'dark' else 'sample')
    time.sleep(1)
    icon = session.region(f'launcher-entries-{theme}-filtered', *FIRST_ICON)
    found = _magenta(icon)
    session.record(f"the person's entry is drawn with its own icon in {theme}", found > 60,
                  f'{found} magenta pixels where the first result\'s icon is')
    session.key('ret')
    client = None
    try:
        client = session.wait(f"the person's entry starts from the launcher in {theme}", lambda: _client(session),
                              timeout=20)
    except TimeoutError:
        pass
    session.record(f"the person's entry starts from the launcher in {theme}", bool(client),
                  f"window {client['address']} of class {client['class']}" if client else 'no window')
    if client:
        time.sleep(1)
        session.capture(f'launcher-entries-{theme}-started')
        if theme == 'dark':
            _calculation(session, client)
        _close_entry(session)
    else:
        session.key('esc')


def _close_entry(session):
    session.run(f'pkill -u 1003 -f -- {shlex.quote("--app-id=" + APP_ID)} || true')
    session.wait("the entry's windows close", lambda: not any(
        c['class'] in (APP_ID, APP_ID + '.Extra') for c in session.snapshot()['clients']))


def _calculation(session, client):
    session.wait('the chosen app takes focus', lambda: session.snapshot()['active']['address'] == client['address'])
    opens = session.shell_log().count('SHELL launcher open=true')
    session.key('meta_l', 'spc')
    session.wait('Super+Space opens the launcher', lambda: session.shell_log().count('SHELL launcher open=true') > opens)
    session.type('1280 * 1.25')
    session.capture('launcher-entries-calculation')
    session.key('ret')
    session.wait('the app regains focus', lambda: session.snapshot()['active']['address'] == client['address'])
    session.check('Enter copies the answer', session.clipboard('text/plain;charset=utf-8', APP_ID) == b'1600')


def _settings_pages(session):
    address = None
    for query, page, events in [
        (':resolution', 'displays', ('displays-loaded',)),
        (':sound', 'sound', ('sound-loaded', 'sound-unavailable')),
    ]:
        _open_launcher(session)
        session.type(query)
        session.capture(f'launcher-entries-settings-{page}-search')
        offset = len(session.app_log())
        session.key('ret')
        window = session.wait('Studio Settings opens', lambda: portal._client(session, portal.SETTINGS_CLASS))
        session.wait('Studio Settings takes focus', lambda: session.snapshot()['active']['address'] == window['address'])
        session.wait(f'Studio Settings loads {page}', lambda: any(
            f'STUDIO event={event}' in session.app_log()[offset:] for event in events), timeout=20)
        session.capture(f'launcher-entries-settings-{page}')
        clients = [c['address'] for c in session.snapshot()['clients'] if c['class'] == portal.SETTINGS_CLASS]
        if address is None:
            address = window['address']
            session.check('Displays opens in a single Studio Settings window', clients == [address])
            _open_launcher(session)
            session.type('smplvndr')
            session.key('ret')
            other = session.wait('the sample app opens over Settings', lambda: _client(session))
            session.wait('the sample app takes focus', lambda: session.snapshot()['active']['address'] == other['address'])
        else:
            session.check('Sound refocuses the same Studio Settings window', clients == [address])
    portal._close_settings(session)
    _close_entry(session)


def _lever_pages(session):
    address = None
    prior = None
    for page in ('harnesses', 'capabilities'):
        _open_launcher(session)
        session.type(':' + page)
        session.capture(f'launcher-entries-lever-{page}-search')
        session.key('ret')
        active = session.wait('Lever Settings takes focus', lambda: (window := session.snapshot()['active'])
                              and window['class'] == lever_settings.APP_ID and window['address'])
        time.sleep(0.6)
        heading = session.region(f'launcher-entries-lever-{page}', 310, 120, 720, 120)
        windows = [c['address'] for c in session.snapshot()['clients'] if c['class'] == lever_settings.APP_ID]
        if prior is None:
            address = active
            prior = heading
            session.check('Harnesses opens in one Lever Settings window', windows == [address])
            _open_launcher(session)
            session.type('smplvndr')
            session.key('ret')
            session.wait('the sample app takes focus', lambda: session.snapshot()['active']['class'] == APP_ID)
        else:
            session.check('Capabilities changes the page in the same Lever Settings window',
                          windows == [address] and active == address and frames_differ([prior], [heading]))
    session.key('ctrl', 'q')
    session.wait('Lever Settings closes', lambda: portal._client(session, lever_settings.APP_ID) is None)
    _close_entry(session)


def _windows(session):
    def samples():
        return [c['address'] for c in session.snapshot()['clients'] if c['class'] == APP_ID]

    def choose(query, *keys):
        _open_launcher(session)
        session.type(query)
        session.key(*keys)

    choose('sample vendor app', 'ret')
    first = session.wait('the sample app opens', lambda: _client(session))['address']
    session.wait('the sample app takes focus', lambda: session.snapshot()['active']['address'] == first)
    choose('#workspace 2', 'ret')
    session.wait('the launcher switches to Workspace 2', lambda: session.snapshot()['workspace'] == 2)
    _open_launcher(session)
    session.type('#sample')
    session.capture('launcher-entries-window-search')
    session.key('tab')
    session.capture('launcher-entries-window-actions')
    session.key('esc')
    session.key('ret')
    session.wait('Enter focuses the selected window', lambda: session.snapshot()['active']['address'] == first)
    session.check('Enter returns to the window on Workspace 1', session.snapshot()['workspace'] == 1)
    choose('sample vendor app', 'shift', 'ret')
    session.wait('Shift+Enter opens a second window', lambda: len(samples()) == 2)
    session.wait('the new window takes focus', lambda: session.snapshot()['active']['address'] in set(samples()) - {first})
    session.check('Shift+Enter keeps the original window', first in samples())
    session.capture('launcher-entries-window-new')
    _open_launcher(session)
    session.type('sample vendor app')
    session.key('tab')
    session.capture('launcher-entries-app-actions')
    session.type('extra')
    session.key('ret')
    session.wait('the desktop action starts an extra terminal',
                 lambda: session.snapshot()['active']['class'] == APP_ID + '.Extra')
    session.check('the desktop action leaves both other windows open', len(samples()) == 2)
    _close_entry(session)


def _command(session, text):
    ready = session.shell_log().count('SHELL launcher devices=ready')
    _open_launcher(session)
    session.wait('the launcher reads live device state',
                 lambda: session.shell_log().count('SHELL launcher devices=ready') > ready)
    session.type(text)


def _confirmation(session, compact=False):
    name = 'compact-shutdown' if compact else 'restart'
    act = 'poweroff' if compact else 'reboot'
    offset = len(session.shell_log())
    _command(session, 'shutdown' if compact else 'restart')
    session.capture(f'launcher-entries-{name}')
    session.key('ret')
    session.wait('Enter asks for confirmation', lambda: f'SHELL launcher confirming={act}' in session.shell_log()[offset:])
    session.capture(f'launcher-entries-{name}-confirm')
    session.key('down' if compact else 'esc')
    time.sleep(0.3)
    session.capture(f'launcher-entries-{name}-cancel')
    session.key('esc')
    session.check(f'Canceling {name} leaves the power request unsent', 'SHELL launcher power=' not in session.shell_log()[offset:])


def _tools(session):
    for query, name, opened in [
        ('>paste', 'clipboard', 'picker open=true kind=History'),
        ('>emoji', 'characters', 'picker open=true kind=Characters'),
        ('>snip', 'screenshot', 'screenshot open=true'),
        ('>quick themes', 'quick-themes', 'theme-switcher open=true'),
        ('>yolo', 'yolo', 'yolo-menu open=true'),
    ]:
        _command(session, query)
        offset = len(session.shell_log())
        session.key('ret')
        session.wait(f'{name} opens', lambda: 'SHELL ' + opened in session.shell_log()[offset:])
        time.sleep(0.4)
        session.capture(f'launcher-entries-{name}')
        session.key('esc')
        time.sleep(0.4)
    session.wait('YOLO duration picker closes', lambda: 'SHELL yolo-menu open=false' in session.shell_log()[offset:])
    session.check('The shell tools open and YOLO mode stays off',
                  'SHELL yolo-menu duration=' not in session.shell_log()[offset:])


def _controls(session):
    person, _ = session.person()
    wpctl = f'chpst -u {person}:{person} env XDG_RUNTIME_DIR=/run/user/$(id -u {person}) wpctl'

    def muted():
        return '[MUTED]' in session.run(f'{wpctl} get-volume @DEFAULT_AUDIO_SINK@')

    original = muted()
    try:
        for state in [not original, original]:
            word = 'mute' if state else 'unmute'
            _command(session, word)
            session.capture(f'launcher-entries-{word}')
            session.key('ret')
            session.wait(f'{word} changes the output', lambda: muted() == state)
            session.check(f'{word} reaches the current output', muted() == state)
    finally:
        if muted() != original:
            session.run(f'{wpctl} set-mute @DEFAULT_AUDIO_SINK@ {int(original)}')
    output = compact_notifications.output(session)
    start = output['scale']
    step = 6 if start < 360 else -6
    try:
        _command(session, 'display scale')
        session.key('ret')
        time.sleep(0.3)
        session.capture('launcher-entries-scale')
        session.key('down' if step > 0 else 'up')
        session.capture('launcher-entries-scale-next')
        session.key('ret')
        session.wait('the launcher applies the next scale step',
                     lambda: compact_notifications.output(session)['scale'] == start + step)
        session.check('Display Scale changes the active output by five points',
                      compact_notifications.output(session)['name'] == output['name'])
    finally:
        compact_notifications.configure(session, dict(name=output['name'], scale=start))
    size = (session.preferences() or {}).get('text_size', 13)
    larger = size < 20
    try:
        _command(session, 'text size')
        session.key('ret')
        time.sleep(0.3)
        session.capture('launcher-entries-text-size')
        session.key('down' if larger else 'up')
        session.capture('launcher-entries-text-size-next')
        session.key('ret')
        session.wait('the launcher saves the next text size',
                     lambda: ((session.preferences() or {}).get('text_size', size) > size) == larger
                     and (session.preferences() or {}).get('text_size') != size)
        time.sleep(0.5)
        session.capture('launcher-entries-text-size-applied')
        session.check('Text Size changes the saved text size and leaves the display scale alone',
                      compact_notifications.output(session)['scale'] == start,
                      f'{size} px to {session.preferences()["text_size"]} px')
    finally:
        session.run(session.appearance_command('set', '--text-size', str(size)))


def _themes(session):
    def themes_since(offset):
        return [line.split('SHELL theme=', 1)[1].strip() for line in session.shell_log()[offset:].splitlines()
                if 'SHELL theme=' in line]

    def visible_since(offset):
        changes = themes_since(offset)
        return changes[-1] if changes else None

    saved = session.published_theme()
    _open_launcher(session)
    session.type('theme')
    session.capture('launcher-entries-themes-search')
    session.key('ret')
    session.capture('launcher-entries-themes-active')
    offset = len(session.shell_log())
    session.key('down')
    session.wait('a different design reaches the desktop',
                 lambda: (active := visible_since(offset)) and active != saved['theme_id'])
    session.capture('launcher-entries-themes-preview')
    session.check('the arrow preview leaves the saved desktop alone', session.published_theme() == saved)
    offset = len(session.shell_log())
    session.key('esc')
    session.wait('Escape restores the saved design', lambda: visible_since(offset) == saved['theme_id'])
    session.capture('launcher-entries-themes-back')
    session.check('canceling the trial leaves the saved revision in place', session.published_theme() == saved)
    session.key('esc')
    _open_launcher(session)
    offset = len(session.shell_log())
    session.type('nullkeel dark')
    session.capture('launcher-entries-themes-typed')
    session.check('typing a theme name leaves the desktop alone',
                  all(theme == saved['theme_id'] for theme in themes_since(offset)) and session.published_theme() == saved)
    offset = len(session.shell_log())
    session.key('ret')
    session.wait('Enter previews the named design in search', lambda: visible_since(offset) == 'nullkeel-dark')
    session.capture('launcher-entries-themes-direct')
    session.check('previewing the named design leaves the saved revision in place', session.published_theme() == saved)
    session.key('ret')
    session.wait('a second Enter keeps the named design', lambda: session.published_theme()['theme_id'] == 'nullkeel-dark')
    session.check('the kept design has a new saved revision', session.published_theme()['revision'] > saved['revision'])
    session.capture('launcher-entries-themes-kept')


def _compact(session):
    display = compact_notifications.output(session)
    original = {key: display[key] for key in ('name', 'width', 'height', 'refresh', 'x', 'y', 'scale')}
    size = (640, 400)
    try:
        session.guest.plug_monitor(0, *size)
        session.wait('the monitor offers 640 × 400',
                     lambda: any((m['width'], m['height']) == size for m in compact_notifications.output(session)['modes']))
        compact_notifications.configure(session, dict(name=display['name'], width=size[0], height=size[1], scale=360))
        _open_launcher(session)
        session.capture('launcher-entries-compact-home')
        session.type('smpl')
        icon = session.region('launcher-entries-compact-filtered', 40, 138, 112, 154)
        session.record('the chosen app is visible at 300%', _magenta(icon) > 180)
        session.key('tab')
        time.sleep(0.3)
        session.capture('launcher-entries-compact-menu')
        session.key('down')
        session.capture('launcher-entries-compact-menu-next')
        session.key('esc')
        session.key('esc')
        _confirmation(session, compact=True)
        _command(session, '>dpi')
        session.key('ret')
        time.sleep(0.3)
        session.capture('launcher-entries-compact-scale')
        session.key('backspace')
        session.key('esc')
    finally:
        session.guest.plug_monitor(0, original['width'], original['height'])
        compact_notifications.configure(session, original)


def _applications(session):
    def totals():
        return [int(line.split('SHELL apps total=', 1)[1].split()[0]) for line in session.shell_log().splitlines()
                if 'SHELL apps total=' in line]

    def opened(count):
        return session.shell_log().count('SHELL applications open=true') > count

    opens = session.shell_log().count('SHELL applications open=true')
    session.click(*APPLICATIONS)
    session.wait("the dock's button opens Applications", lambda: opened(opens))
    time.sleep(1)
    before = totals()[-1]
    session.capture('launcher-entries-applications')
    _write_entry(session)
    session.wait('an app installed while Applications is open is read', lambda: totals()[-1] == before + 1)
    time.sleep(1)
    session.type('smplvndr')
    session.capture('launcher-entries-applications-installed')
    session.key('tab')
    time.sleep(0.3)
    session.capture('launcher-entries-applications-actions')
    session.key('esc')
    session.key('esc')
    _remove_entry(session)
    session.wait('an app removed while Applications is open is read', lambda: totals()[-1] == before)
    time.sleep(0.5)
    session.capture('launcher-entries-applications-removed')
    session.key('esc')
    time.sleep(0.5)
    session.capture('launcher-entries-applications-closed')
    _open_launcher(session)
    opens = session.shell_log().count('SHELL applications open=true')
    session.type('apps')
    session.capture('launcher-entries-applications-row')
    session.key('ret')
    session.wait('the Applications row opens the grid', lambda: opened(opens))
    session.key('esc')


def launcher_entries(session):
    with (session.backup_config(APPEARANCE_CONFIG),
          session.backup_config(('crowbaros/launcher.json',), under='.local/state')):
        portal._save_dark(session)
        session.wait('the shell follows Dark', lambda: 'SHELL theme=nullkeel-dark' in session.shell_log())
        try:
            _applications(session)
            _write_entry(session)
            _in_theme(session, 'dark')
            portal._open_settings(session)
            portal._choose(session, 'Light')
            portal._close_settings(session)
            session.wait('the shell follows Light', lambda: 'SHELL theme=nullkeel-light' in session.shell_log())
            time.sleep(2)
            session.run('sv restart crowbar-shell')
            session.ready()
            _in_theme(session, 'light')
            _settings_pages(session)
            _lever_pages(session)
            _windows(session)
            _confirmation(session)
            _tools(session)
            _controls(session)
            _themes(session)
            _compact(session)
        finally:
            _remove_entry(session)
