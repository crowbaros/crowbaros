"""Text size: the person's one size for text, saved apart from display scale.

At the largest and the smallest size the shell's bar, Quick Settings, the
launcher, the Agent drawer and Studio Settings are captured, a new foot
window's font and the portal's factor for GTK are read, and the display's
scale is read again to see it did not move. Then a running GTK app, the
lab-only libadwaita demo, is watched as the size changes. Run it alone with
`lab/void/desktop_check.py --only text-size`."""
import shlex
import time

from desktop_session import AGENT_SUMMON, APPEARANCE_CONFIG
from scenarios import compact_notifications, launcher_entries, portal

FOOT_THEME = '.config/foot/theme.ini'
# Each size, the font line foot's generated settings carry for it, and GTK's factor.
SIZES = ((20, 'font=IBM Plex Mono:size=16', 17 / 11), (11, 'font=IBM Plex Mono:size=9', 9 / 11))
# The least share of a window's pixels that moves when its text is laid out at another size.
TEXT_CHANGE = 0.02


def foot_font(theme):
    """The `font` lines of foot's generated settings."""
    return [line for line in theme.splitlines() if line.startswith('font=')]


def _saved(session):
    return (session.preferences() or {}).get('text_size')


def _foot_theme(session):
    _, home = session.person()
    return session.run(f'cat {shlex.quote(home + "/" + FOOT_THEME)} 2>/dev/null || true')


def _set(session, size):
    session.run(session.appearance_command('set', '--text-size', str(size)))
    session.wait(f'{size} px is saved', lambda: _saved(session) == size)
    time.sleep(1.5)


def _quick_settings(session, name):
    log = session.shell_log()
    opens, ready, closes = (log.count(f'SHELL quick-settings {state}')
                            for state in ('open=true', 'devices=ready', 'open=false'))
    session.click(1259, 12)
    session.wait('Quick Settings opens', lambda: session.shell_log().count('SHELL quick-settings open=true') > opens)
    session.wait('Quick Settings finishes checking devices',
                 lambda: session.shell_log().count('SHELL quick-settings devices=ready') > ready)
    time.sleep(0.5)
    session.capture(name)
    session.key('esc')
    session.wait('Quick Settings closes', lambda: session.shell_log().count('SHELL quick-settings open=false') > closes)


def _launcher(session, name):
    launcher_entries._command(session, 'text size')
    session.key('ret')
    time.sleep(0.5)
    session.capture(name)
    session.key('esc')
    session.key('esc')
    time.sleep(0.5)


def _drawer(session, name):
    session.key(*AGENT_SUMMON)
    session.wait('the drawer opens', lambda: session.agent_view()['drawer_up'])
    time.sleep(1)
    session.capture(name)
    session.key(*AGENT_SUMMON)
    session.wait('the drawer closes', lambda: not session.agent_view()['drawer_up'])


def _settings(session, name):
    launcher_entries._open_launcher(session)
    session.type(':resolution')
    offset = len(session.app_log())
    session.key('ret')
    window = session.wait('Studio Settings opens', lambda: portal._client(session, portal.SETTINGS_CLASS))
    session.wait('Studio Settings takes focus', lambda: session.snapshot()['active']['address'] == window['address'])
    session.wait('Studio Settings loads Displays',
                 lambda: 'STUDIO event=displays-loaded' in session.app_log()[offset:], timeout=20)
    time.sleep(1)
    session.capture(name)
    portal._close_settings(session)


def _running_gtk_app(session):
    """A GTK app that is already open lays out its text again at 20 px,
    through the portal, in the same process."""
    desktop = portal._display(session, 'text-size-gtk-desktop')
    before = portal._classes(session)
    log = '/tmp/text-size-gtk.log'
    portal._start_app(session, portal.APP, log)
    app = portal._new_client(session, before, log)
    area, plain = portal._app_window(session, desktop, 'text-size-gtk-13', log)
    pid = portal._app_pid(session)
    _set(session, 20)
    larger = portal.crop(portal._display(session, 'text-size-gtk-20'), portal.WIDTH, area)
    share = portal.changed_share(plain, larger)
    session.check('a running GTK app lays out its text again when the text size becomes 20 px',
                  share > TEXT_CHANGE, f'{share:.1%} of its window changed')
    session.check('the GTK app ran as one process throughout', bool(pid) and portal._app_pid(session) == pid)
    portal._close_app(session, app['class'])


def text_size(session):
    scale = compact_notifications.output(session)['scale']
    with session.backup_config(APPEARANCE_CONFIG):
        for size, font, factor in SIZES:
            _set(session, size)
            session.capture(f'text-size-{size}-desktop')
            _quick_settings(session, f'text-size-{size}-quick-settings')
            _launcher(session, f'text-size-{size}-launcher')
            _drawer(session, f'text-size-{size}-drawer')
            _settings(session, f'text-size-{size}-settings')
            session.check(f'{size} px leaves the display scale alone',
                          compact_notifications.output(session)['scale'] == scale)
            fonts = foot_font(_foot_theme(session))
            session.check(f"a new terminal's font follows {size} px", fonts == [font], str(fonts))
            reported = portal.text_scaling(session)
            session.check(f'the portal gives GTK the factor for {size} px',
                          reported is not None and abs(reported - factor) < 0.001, str(reported))
        _set(session, 13)
        fonts = foot_font(_foot_theme(session))
        session.check("at 13 px a new terminal keeps Base's own font", fonts == [], str(fonts))
        session.check('at 13 px the portal gives GTK a factor of one', portal.text_scaling(session) == 1.0)
        session.capture('text-size-13-desktop')
        _running_gtk_app(session)
