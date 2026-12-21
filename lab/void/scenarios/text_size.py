"""Text size: the person's one size for text, saved apart from display scale.

At the largest and the smallest size the shell's bar, Quick Settings, the
launcher, the Agent drawer and Studio Settings are captured, a new foot
window's font and the portal's factor for GTK are read, and the display's
scale is read again to see it did not move. GSettings is read for the
factor GTK 3 apps take. Then a running GTK 4 app, the lab-only libadwaita
demo, is watched as the size changes, and Chromium and a GTK 3 window are
each started at 13 px and again at 20 px. Run it alone with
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
CHROMIUM_PAGE = ('data:text/html,<title>Text size</title><body style="font:16px sans-serif">'
                 '<p>The quick brown fox jumps over the lazy dog.</p>')
# A GTK 3 window with one line of text, large enough to be found on the display.
GTK3_WINDOW = '''
import ctypes
gtk = ctypes.CDLL("libgtk-3.so.0")
P = ctypes.c_void_p
gtk.gtk_window_new.restype = P
gtk.gtk_label_new.restype = P
gtk.gtk_label_new.argtypes = [ctypes.c_char_p]
gtk.gtk_window_set_title.argtypes = [P, ctypes.c_char_p]
gtk.gtk_container_add.argtypes = [P, P]
gtk.gtk_window_set_default_size.argtypes = [P, ctypes.c_int, ctypes.c_int]
gtk.gtk_widget_show_all.argtypes = [P]
gtk.gtk_init(None, None)
window = gtk.gtk_window_new(0)
gtk.gtk_window_set_title(window, b"GTK 3 text")
gtk.gtk_window_set_default_size(window, 560, 320)
gtk.gtk_container_add(window, gtk.gtk_label_new(b"The quick brown fox jumps over the lazy dog."))
gtk.gtk_widget_show_all(window)
gtk.gtk_main()
'''


def foot_font(theme):
    """The `font` lines of foot's generated settings."""
    return [line for line in theme.splitlines() if line.startswith('font=')]


def _saved(session):
    return (session.preferences() or {}).get('text_size')


def gsettings_factor(session):
    """GTK's text scaling factor as GSettings gives it to the person's apps."""
    out = session.run(portal._as_app('gsettings get org.gnome.desktop.interface text-scaling-factor'), timeout=40)
    return portal.scaling_factor(out)


def text_width(pixels, width):
    """How wide what is drawn over the background is, in the middle rows of a
    window's RGB bytes, where its frame's title bar is not."""
    stride = width * 3
    height = len(pixels) // stride if stride else 0
    rows = range(height * 3 // 10, height * 7 // 10)
    if not rows:
        return 0
    background = pixels[rows.start * stride:rows.start * stride + 3]
    drawn = [x for x in range(width)
             if any(abs(pixels[y * stride + 3 * x + k] - background[k]) > 48 for y in rows for k in range(3))]
    return drawn[-1] - drawn[0] + 1 if drawn else 0


def drawn_larger(before, after):
    """Whether a window captured twice, each as (area, pixels), is drawn
    larger the second time: a larger window, or wider text in one as large."""
    (first, plain), (second, scaled) = before, after
    if first[2:] == second[2:]:
        return text_width(scaled, second[2]) > 1.2 * text_width(plain, first[2])
    return second[2] * second[3] > 1.1 * first[2] * first[3]


def _started(session, command, name, settle, stop):
    """Starts an app, captures the display as `name` once it has settled,
    and stops it. Gives where its window was and the window's pixels."""
    desktop = portal._display(session, f'{name}-desktop')
    before = portal._classes(session)
    log = f'/tmp/{name}.log'
    portal._start_app(session, command, log)
    app = portal._new_client(session, before, log)
    time.sleep(settle)
    window = portal._app_window(session, desktop, name, log)
    session.run(f'{stop}; true')
    session.wait(f'{name} closes', lambda: portal._client(session, app['class']) is None)
    return window


def _chromium(session, name):
    return _started(session, f'chromium --no-first-run {shlex.quote(CHROMIUM_PAGE)}', name, 5, 'pkill -x chromium')


def _gtk3(session, name):
    return _started(session, f'python3 -c {shlex.quote(GTK3_WINDOW)}', name, 2, 'pkill -u 1003 -f "GTK 3 text"')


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
            session.wait(f'GSettings takes the factor for {size} px',
                         lambda: abs((gsettings_factor(session) or 0) - factor) < 0.001)
            session.check(f'GSettings gives GTK 3 apps the factor for {size} px',
                          abs(gsettings_factor(session) - factor) < 0.001, str(gsettings_factor(session)))
        _set(session, 13)
        fonts = foot_font(_foot_theme(session))
        session.check("at 13 px a new terminal keeps Base's own font", fonts == [], str(fonts))
        session.check('at 13 px the portal gives GTK a factor of one', portal.text_scaling(session) == 1.0)
        session.capture('text-size-13-desktop')
        session.wait('GSettings takes a factor of one', lambda: gsettings_factor(session) == 1.0)
        try:
            chromium = _chromium(session, 'text-size-chromium-13')
            gtk3 = _gtk3(session, 'text-size-gtk3-13')
            _running_gtk_app(session)
            session.wait('GSettings takes the factor for 20 px',
                         lambda: abs((gsettings_factor(session) or 0) - 17 / 11) < 0.001)
            for name, plain, start in (('Chromium', chromium, _chromium), ('a GTK 3 window', gtk3, _gtk3)):
                scaled = start(session, f'text-size-{"chromium" if start is _chromium else "gtk3"}-20')
                session.check(f'{name} started at 20 px is drawn larger than at 13 px',
                              drawn_larger(plain, scaled), f'{plain[0]} then {scaled[0]}')
        finally:
            _set(session, 13)
            session.wait('GSettings returns to a factor of one', lambda: gsettings_factor(session) == 1.0)
