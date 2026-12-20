"""The portal: an app that asks it draws as the desktop looks, and
follows a change made in Studio Settings with no restart, and a file picker
asked for through it opens and returns the chosen file.

The app is libadwaita's demo, from the lab-only `libadwaita-demo`:
libadwaita asks the portal for the colour scheme and follows its changes.
Run it alone with `lab/void/desktop_check.py --only portal`."""
import json
import shlex
import time

from desktop_session import APPEARANCE_CONFIG

SETTINGS_CLASS = 'com.crowbaros.StudioSettings'
APP = '/usr/bin/adwaita-1-demo'
PICKER_CLASS = 'com.crowbaros.Files'
PICKED = 'portal-pick.txt'
CALL_LOG = '/tmp/portal-call.log'
# GLib D-Bus FileChooser caller: stays on the bus for Response because the portal closes abandoned requests.
ASK_FOR_A_FILE = '''
import ctypes, sys, time
gio = ctypes.CDLL("libgio-2.0.so.0")
P = ctypes.c_void_p
gio.g_bus_get_sync.restype = P
gio.g_variant_new_parsed.restype = P
gio.g_dbus_connection_call_sync.restype = P
gio.g_dbus_connection_call_sync.argtypes = [P, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p,
    ctypes.c_char_p, P, P, ctypes.c_int, ctypes.c_int, P, P]
gio.g_variant_print.restype = ctypes.c_char_p
gio.g_variant_print.argtypes = [P, ctypes.c_int]
gio.g_main_context_iteration.argtypes = [P, ctypes.c_int]
ON_SIGNAL = ctypes.CFUNCTYPE(None, P, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p, P, P)
gio.g_dbus_connection_signal_subscribe.argtypes = [P, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p,
    ctypes.c_char_p, ctypes.c_char_p, ctypes.c_int, ON_SIGNAL, P, P]
answered = []
def on_response(conn, sender, path, iface, member, params, data):
    print(path.decode() + ": org.freedesktop.portal.Request.Response " + gio.g_variant_print(params, 1).decode(),
          flush=True)
    answered.append(True)
handler = ON_SIGNAL(on_response)
bus = gio.g_bus_get_sync(2, None, None)
gio.g_dbus_connection_signal_subscribe(bus, b"org.freedesktop.portal.Desktop", b"org.freedesktop.portal.Request",
    b"Response", None, None, 0, handler, None, None)
args = gio.g_variant_new_parsed(b"('', 'Open a file', @a{sv} {})")
reply = gio.g_dbus_connection_call_sync(bus, b"org.freedesktop.portal.Desktop", b"/org/freedesktop/portal/desktop",
    b"org.freedesktop.portal.FileChooser", b"OpenFile", args, None, 0, -1, None, None)
print(gio.g_variant_print(reply, 0).decode() if reply else "no reply", flush=True)
end = time.monotonic() + float(sys.argv[1])
while reply and not answered and time.monotonic() < end:
    if not gio.g_main_context_iteration(None, 0):
        time.sleep(0.05)
'''
WIDTH, HEIGHT = 1280, 960
# Luminance thresholds between libadwaita's light (~0.9) and dark (~0.15) window backgrounds.
LIGHT, DARK = 0.6, 0.35
# The factor the portal gives GTK at the largest text size, 20 px: 17 of its 11 points.
LARGEST_TEXT = 17 / 11
# The least share of a window's pixels that moves when its text is laid out at another size.
TEXT_CHANGE = 0.02


def luminance(pixels):
    """The mean luminance, 0 to 1, of RGB bytes."""
    count = len(pixels) // 3
    total = sum(0.2126 * pixels[i] + 0.7152 * pixels[i + 1] + 0.0722 * pixels[i + 2]
                for i in range(0, count * 3, 3))
    return total / count / 255 if count else 0.0


def window_area(desktop, shown, width, height, least=100, inset=6):
    """Where a window that opened between two captures of the same still
    desktop is, as (x, y, width, height), or None: the longest runs of rows
    and of columns in which at least `least` pixels changed, so the bar's
    title and clock, which change a few, are left out. It is drawn in by
    `inset` on each side, past the window's border."""
    rows, columns = [0] * height, [0] * width
    stride = width * 3
    for y in range(height):
        before, after = desktop[y * stride:(y + 1) * stride], shown[y * stride:(y + 1) * stride]
        if before == after:
            continue
        for x in range(width):
            if before[3 * x:3 * x + 3] != after[3 * x:3 * x + 3]:
                rows[y] += 1
                columns[x] += 1

    def longest(counts):
        best, start = None, None
        for i, count in enumerate(counts + [0]):
            if count >= least and start is None:
                start = i
            elif count < least and start is not None:
                if best is None or i - start > best[1] - best[0]:
                    best = (start, i)
                start = None
        return best

    across, down = longest(columns), longest(rows)
    if across is None or down is None:
        return None
    x, y = across[0] + inset, down[0] + inset
    w, h = across[1] - across[0] - 2 * inset, down[1] - down[0] - 2 * inset
    return (x, y, w, h) if w > 0 and h > 0 else None


def crop(pixels, width, area):
    """The RGB bytes of `area`, (x, y, width, height), of a capture `width`
    pixels wide."""
    x, y, w, h = area
    stride = width * 3
    return b''.join(pixels[row * stride + 3 * x:row * stride + 3 * (x + w)] for row in range(y, y + h))


def one_pid(out):
    """The one process ID `pgrep` printed, or '' if it printed none or more."""
    pids = out.split()
    return pids[0] if len(pids) == 1 and pids[0].isdigit() else ''


def response_uris(monitor):
    """The response code and the URIs of the portal's first `Response`, as
    GLib prints it, or None if there is none."""
    for line in monitor.splitlines():
        if 'org.freedesktop.portal.Request.Response' not in line:
            continue
        body = line.split('org.freedesktop.portal.Request.Response', 1)[1].strip()
        code = body.lstrip('(').split(',', 1)[0].replace('uint32', '').strip()
        uris = []
        if "'uris': <[" in body:
            inside = body.split("'uris': <[", 1)[1].split(']>', 1)[0]
            uris = [part.strip().strip("'") for part in inside.split(',') if part.strip()]
        return code, uris
    return None


def scheme(session):
    """The colour scheme the portal gives the person: 1 dark, 2 light."""
    out = session.run(_as_app('dbus-send --session --print-reply=literal '
                              '--dest=org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop '
                              'org.freedesktop.portal.Settings.ReadOne '
                              'string:org.freedesktop.appearance string:color-scheme'), timeout=40)
    return out.split()[-1] if out.split() else ''


def scaling_factor(reply):
    """The double `dbus-send` printed last, or None."""
    words = reply.split()
    try:
        return float(words[-1])
    except (IndexError, ValueError):
        return None


def text_scaling(session):
    """GTK's text scaling factor, as the portal gives it to the person."""
    out = session.run(_as_app('dbus-send --session --print-reply=literal '
                              '--dest=org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop '
                              'org.freedesktop.portal.Settings.ReadOne '
                              'string:org.gnome.desktop.interface string:text-scaling-factor'), timeout=40)
    return scaling_factor(out)


def changed_share(before, after):
    """The share, 0 to 1, of the pixels of one area that differ between two
    captures of it."""
    count = min(len(before), len(after)) // 3
    changed = sum(1 for i in range(0, count * 3, 3) if before[i:i + 3] != after[i:i + 3])
    return changed / count if count else 0.0


def _as_app(command):
    """A guest command that runs `command` as the launcher runs an app: as
    the person, with their groups, in the apps' environment and their home."""
    return (f'u=$(getent passwd 1003 | cut -d: -f1); '
            f'chpst -u "$u:$(id -Gn "$u" | tr " " :)" /usr/local/bin/crowbar-launcher as-app '
            f'/bin/sh -c {shlex.quote(command)}')


def _start_app(session, command, out):
    # The redirections are setsid's own, so SSH is not kept waiting on them.
    session.run('setsid -f sh -c ' + shlex.quote(_as_app(command)) + f' >{out} 2>&1 </dev/null')


def _client(session, cls):
    return next((c for c in session.snapshot()['clients'] if c['class'] == cls), None)


def _new_client(session, before, log):
    """The first window whose class is not in `before`. If none shows, the
    app's `log` goes in the evidence."""
    try:
        return session.wait('the app is on screen', lambda: next(
            (c for c in session.snapshot()['clients'] if c['class'] not in before), None))
    except TimeoutError:
        session.run(f'cat {log} || true')
        raise


def _classes(session):
    return {c['class'] for c in session.snapshot()['clients']}


def _display(session, name):
    """Captures the whole display as `name`, once what it shows has settled."""
    time.sleep(2)
    return session.region(name, 0, 0, WIDTH, HEIGHT)


def _app_window(session, desktop, name, log):
    """Captures the display as `name` with the app's window on it, and gives
    where the window is, from what changed since `desktop`, and its pixels."""
    shown = _display(session, name)
    area = window_area(desktop, shown, WIDTH, HEIGHT)
    if area is None or area[2] < 200 or area[3] < 150:
        session.run(f'cat {log} || true')
        raise RuntimeError(f'the app\'s window is not found in {name}.png: {area}')
    return area, crop(shown, WIDTH, area)


def _window_luminance(session, cls, area, name):
    """Captures the display as `name`, with the app's window, which has not
    moved, still on it, and gives the mean luminance inside the window."""
    if _client(session, cls) is None:
        raise RuntimeError(f'the app\'s window closed before {name}')
    return luminance(crop(_display(session, name), WIDTH, area))


def _app_pid(session):
    """The one process running the app as the person, or ''."""
    return one_pid(session.run(f'pgrep -u 1003 -x -f {shlex.quote(APP)} || true'))


def _close_app(session, cls):
    session.run(f'pkill -u 1003 -f {shlex.quote(APP)} || true')
    session.wait('the app closes', lambda: _client(session, cls) is None)


def _save_dark(session):
    session.save_appearance('dark', reduced_motion=True)


def _open_settings(session):
    session.click(720, 935)
    settings = session.wait('Settings launched', lambda: _client(session, SETTINGS_CLASS))
    session.wait('Settings focus', lambda: session.snapshot()['active']['address'] == settings['address'])
    time.sleep(1)


def _choose(session, theme, keys):
    """Tries each key sequence in `keys` until Studio Settings previews
    `theme`, then saves it."""
    for sequence in keys:
        log = len(session.app_log())
        for key in sequence:
            session.key(*key)
        try:
            session.wait(f'{theme} preview', lambda: f'event=preview theme={theme}' in session.app_log()[log:],
                         timeout=5)
            break
        except TimeoutError:
            continue
    else:
        raise TimeoutError(f'Studio Settings never previewed {theme}')
    session.key('ctrl', 's')
    session.wait(f'Settings saves {theme}', lambda: (session.preferences() or {}).get('theme') == theme.lower())


def _close_settings(session):
    session.key('ctrl', 'q')
    session.wait('Settings closes', lambda: _client(session, SETTINGS_CLASS) is None)


def appearance(session):
    """Before: the app with the portal shut off, as Base was without one,
    draws light on the dark desktop. After: through the portal it draws
    dark, and follows Light and then Dark saved in Studio Settings, with no
    restart. Each reading is inside the app's window, found by what its
    opening changed on the dark desktop, with Settings closed."""
    _save_dark(session)
    session.wait('the portal reports dark', lambda: scheme(session) == '1')
    desktop = _display(session, 'portal-00-desktop')
    # libadwaita's own switch: it asks no portal.
    before_classes = _classes(session)
    _start_app(session, f'ADW_DISABLE_PORTAL=1 GDK_DEBUG=no-portals {APP}', '/tmp/portal-app-before.log')
    app = _new_client(session, before_classes, '/tmp/portal-app-before.log')
    area, window = _app_window(session, desktop, 'portal-01-before-no-portal-light', '/tmp/portal-app-before.log')
    before = luminance(window)
    session.check('with no portal asked, the app draws light on a dark desktop', before > LIGHT,
                  f'mean luminance {before:.2f} inside its window, at {area}, '
                  f'where the desktop reads {luminance(crop(desktop, WIDTH, area)):.2f}')
    _close_app(session, app['class'])

    _start_app(session, APP, '/tmp/portal-app.log')
    app = _new_client(session, before_classes, '/tmp/portal-app.log')
    area, window = _app_window(session, desktop, 'portal-02-after-portal-dark', '/tmp/portal-app.log')
    dark = luminance(window)
    session.check('through the portal, the same app draws dark on the dark desktop', dark < DARK,
                  f'mean luminance {dark:.2f} inside its window, at {area}, against {before:.2f} with no portal')
    pid = _app_pid(session)

    _open_settings(session)
    _choose(session, 'Light', [[('tab',), ('spc',)]])
    session.wait('the portal reports light', lambda: scheme(session) == '2')
    session.capture('portal-03-settings-saved-light-live')
    _close_settings(session)
    light = _window_luminance(session, app['class'], area, 'portal-04-light-live')
    session.check('the running app turns light when Light is saved in Studio Settings', light > LIGHT,
                  f'mean luminance {light:.2f} inside its window, against {dark:.2f} dark')
    _open_settings(session)
    # Reopening Settings may focus Dark or Light, so try all three navigation paths.
    _choose(session, 'Dark', [[('spc',)], [('shift', 'tab'), ('spc',)], [('tab',), ('spc',)]])
    session.wait('the portal reports dark again', lambda: scheme(session) == '1')
    session.capture('portal-05-settings-saved-dark-live')
    _close_settings(session)
    again = _window_luminance(session, app['class'], area, 'portal-06-dark-live')
    session.check('and dark again when Dark is saved, with no restart', again < DARK,
                  f'mean luminance {again:.2f} inside its window, against {light:.2f} light')
    plain = crop(_display(session, 'portal-06a-text-13'), WIDTH, area)
    try:
        session.run(session.appearance_command('set', '--text-size', '20'))
        session.wait('the portal reports larger text',
                     lambda: abs((text_scaling(session) or 0) - LARGEST_TEXT) < 0.001)
        larger = changed_share(plain, crop(_display(session, 'portal-06b-text-20-live'), WIDTH, area))
        session.check('the running app lays out its text again when the text size becomes 20 px',
                      larger > TEXT_CHANGE, f'{larger:.1%} of its window changed')
    finally:
        session.run(session.appearance_command('set', '--text-size', '13'))
    session.wait('the portal reports the default text size again', lambda: text_scaling(session) == 1.0)
    after = _app_pid(session)
    session.check('the app ran as one process throughout', bool(pid) and after == pid,
                  f'{pid or "none"} then {after or "none"}')
    _close_app(session, app['class'])


def picker(session):
    """A file picker asked for through the portal, as an app asks: it opens,
    the person picks a file, and the portal answers with it."""
    person, home = session.person()
    path = f'{home}/{PICKED}'
    session.python(f'open({path!r}, "w").write("picked through the portal\\n")', person)
    session.run(f'rm -f {CALL_LOG}')
    _start_app(session, f'python3 -c {shlex.quote(ASK_FOR_A_FILE)} 120', CALL_LOG)
    handle = session.wait('the portal takes the request', lambda: session.run(f'head -n 1 {CALL_LOG}').strip())
    session.check('the portal takes the request for a file', '/org/freedesktop/portal/desktop/request/' in handle,
                  handle)
    session.wait('the picker opens', lambda: _client(session, PICKER_CLASS), timeout=60)
    time.sleep(2)
    session.capture('portal-07-picker-open')
    session.key('ctrl', 'l')
    time.sleep(0.5)
    session.type(path)
    time.sleep(0.5)
    session.key('ret')
    answer = session.wait('the portal answers', lambda: response_uris(session.run(f'cat {CALL_LOG}')))
    session.capture('portal-08-picker-answered')
    code, uris = answer
    session.check('the picker returns the chosen file', code == '0' and uris == [f'file://{path}'],
                  json.dumps({'response': code, 'uris': uris}))
    session.run(f'pkill -u 1003 -f "Open a file" || true; '
                f'rm -f {shlex.quote(path)}')


def portal(session):
    with session.backup_config(APPEARANCE_CONFIG):
        appearance(session)
        picker(session)
