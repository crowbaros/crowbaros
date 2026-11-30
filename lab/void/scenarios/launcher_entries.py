"""The person's own launcher entry (ADR 0040): written in their home, it is in
the launcher with its own icon, in Dark and in Light, with no restart of the
shell, and it starts from there.

Run it alone with `lab/void/desktop_check.py --only launcher`."""
import shlex
import time

from scenarios import portal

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
)
# Magenta, which no theme's accent is, so the icon is told from the generic one.
MAGENTA = (224, 33, 138)
ICON = ('<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">'
        '<rect x="4" y="4" width="56" height="56" rx="14" fill="#e0218a"/>'
        '<circle cx="32" cy="32" r="12" fill="#ffffff"/></svg>')
# The first result's icon, as the launcher draws it on the guest's display.
FIRST_ICON = (398, 116, 28, 28)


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
    # The shell reads its entries again each time the launcher opens. A shell
    # that does not, as before this change, logs nothing, and is given a moment.
    try:
        session.wait('the shell reads its entries again', lambda: session.shell_log().count('SHELL apps total=') > read,
                     timeout=10)
    except TimeoutError:
        pass
    time.sleep(1)
    lines = [line for line in session.shell_log().splitlines() if 'SHELL apps total=' in line]
    return lines[-1] if lines else ''


def _in_theme(session, theme):
    # Recorded, not stopped at, so a shell without the change is captured too.
    read = _open_launcher(session)
    session.record(f"the shell lists the person's entry in {theme}", 'person=1' in read, read or 'no SHELL apps line')
    session.capture(f'launcher-entries-{theme}')
    session.type('sample')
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
        session.run(f'pkill -u 1003 -f -- {shlex.quote("--app-id=" + APP_ID)} || true')
        session.wait('the entry\'s window closes', lambda: _client(session) is None)
    else:
        session.key('escape')


def launcher_entries(session):
    with session.backup_config(portal.SAVED):
        portal._save_dark(session)
        session.wait('the shell follows Dark', lambda: 'SHELL appearance theme=Dark' in session.shell_log())
        _write_entry(session)
        try:
            _in_theme(session, 'dark')
            portal._open_settings(session)
            portal._choose(session, 'Light', [[('tab',), ('spc',)], [('tab',), ('tab',), ('spc',)]])
            portal._close_settings(session)
            session.wait('the shell follows Light', lambda: 'SHELL appearance theme=Light' in session.shell_log())
            time.sleep(2)
            _in_theme(session, 'light')
        finally:
            _remove_entry(session)
