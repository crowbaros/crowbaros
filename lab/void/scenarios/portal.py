"""The portal (ADR 0041): an app that asks it draws as the desktop looks, and
follows a change made in Studio Settings with no restart, and a file picker
asked for through it opens and returns the chosen file.

The app is GTK 4's widget factory, from the lab-only `gtk4-demo`: GTK 4 asks
the portal for the colour scheme and follows its changes. Run it alone with
`lab/void/desktop_check.py --only portal`."""
import json
import shlex
import time

SETTINGS_CLASS = 'com.crowbaros.StudioSettings'
FACTORY_CLASS = 'org.gtk.WidgetFactory4'
FACTORY = '/usr/bin/gtk4-widget-factory'
PICKER_CLASS = 'xdg-desktop-portal-gtk'
PICKED = 'portal-pick.txt'
# What the check writes in the guest, as the person.
MONITOR_LOG = '/tmp/portal-monitor.log'
CALL_LOG = '/tmp/portal-call.log'
# An app asking for a file, as GLib's D-Bus does it: it prints the request's
# path, and stays on the bus, as the portal closes a request whose app has
# left. The answer comes as a signal, which `gdbus monitor` records.
ASK_FOR_A_FILE = '''
import ctypes, sys, time
gio = ctypes.CDLL("libgio-2.0.so.0")
gio.g_bus_get_sync.restype = ctypes.c_void_p
gio.g_variant_new_parsed.restype = ctypes.c_void_p
gio.g_dbus_connection_call_sync.restype = ctypes.c_void_p
gio.g_dbus_connection_call_sync.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p,
    ctypes.c_char_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p]
gio.g_variant_print.restype = ctypes.c_char_p
gio.g_variant_print.argtypes = [ctypes.c_void_p, ctypes.c_int]
bus = gio.g_bus_get_sync(2, None, None)
args = gio.g_variant_new_parsed(b"('', 'Open a file', @a{sv} {})")
reply = gio.g_dbus_connection_call_sync(bus, b"org.freedesktop.portal.Desktop", b"/org/freedesktop/portal/desktop",
    b"org.freedesktop.portal.FileChooser", b"OpenFile", args, None, 0, -1, None, None)
print(gio.g_variant_print(reply, 0).decode() if reply else "no reply", flush=True)
time.sleep(float(sys.argv[1]))
'''
# Studio Settings' saved appearance and what saving it generates.
SAVED = ['crowbaros/appearance.json', 'crowbaros/current-theme.json', 'foot', 'gtk-3.0', 'gtk-4.0']


def luminance(pixels):
    """The mean luminance, 0 to 1, of RGB bytes."""
    count = len(pixels) // 3
    total = sum(0.2126 * pixels[i] + 0.7152 * pixels[i + 1] + 0.0722 * pixels[i + 2]
                for i in range(0, count * 3, 3))
    return total / count / 255 if count else 0.0


def response_uris(monitor):
    """The response code and the URIs of the portal's first `Response` in a
    `gdbus monitor` log, or None if there is none."""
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


# A strip of the widget factory's header bar, between its tabs and its menu
# button, on a 1280 by 960 display. The shell's snapshot gives no window's
# place; the factory opens larger than the display, at its top left, and
# Studio Settings opens over its left half.
HEADER_STRIP = (940, 82, 260, 28)


def _window_luminance(session, name, cls, log='/tmp/portal-factory.log'):
    """Captures the display as `name` once the window of class `cls` shows,
    and gives the mean luminance of the factory's header bar. If the window
    never shows, the app's `log` goes in the evidence."""
    try:
        session.wait(f'{cls} is on screen', lambda: _client(session, cls))
    except TimeoutError:
        session.run(f'cat {log} || true')
        raise
    return luminance(session.region(name, *HEADER_STRIP))


def _close_factory(session):
    session.run(f'pkill -u 1003 -f {shlex.quote(FACTORY)} || true')
    session.wait('the widget factory closes', lambda: _client(session, FACTORY_CLASS) is None)


def _save_dark(session):
    """Saves Dark the way Studio Settings writes its file, so the run starts
    from a dark desktop whatever was saved before."""
    person, home = session.person()
    session.python(
        'import json, os\n'
        f'd = os.path.join({home!r}, ".config/crowbaros"); os.makedirs(d, exist_ok=True)\n'
        'tmp = os.path.join(d, ".portal-scenario")\n'
        'with open(tmp, "w") as f: json.dump({"schema_version": 1, "theme": "dark", '
        '"wallpaper": "signal-feather", "studio": False, "reduced_motion": True}, f)\n'
        'os.chmod(tmp, 0o600); os.replace(tmp, os.path.join(d, "appearance.json"))\n',
        person)


def appearance(session):
    """Before: the app with the portal shut off, as Base was without one,
    draws light on the dark desktop. After: through the portal it draws dark, and follows Light
    and then Dark saved in Studio Settings, with no restart."""
    _save_dark(session)
    session.wait('the portal reports dark', lambda: scheme(session) == '1')
    # GTK's own switch: it asks no portal.
    _start_app(session, f'GDK_DEBUG=no-portals {FACTORY}', '/tmp/portal-factory-before.log')
    time.sleep(3)
    before = _window_luminance(session, 'portal-01-before-no-portal-light', FACTORY_CLASS,
                               '/tmp/portal-factory-before.log')
    session.check('with no portal asked, a GTK app draws light on a dark desktop', before > 0.5,
                  f'mean luminance {before:.2f}')
    _close_factory(session)

    _start_app(session, FACTORY, '/tmp/portal-factory.log')
    time.sleep(3)
    dark = _window_luminance(session, 'portal-02-after-portal-dark', FACTORY_CLASS)
    session.check('through the portal, the same app draws dark on the dark desktop', dark < 0.35,
                  f'mean luminance {dark:.2f}')

    # Studio Settings, as the person changes it: Tab, Space chooses Light,
    # Ctrl+S saves; Shift+Tab, Space chooses Dark again.
    session.click(720, 935)
    settings = session.wait('Settings launched', lambda: _client(session, SETTINGS_CLASS))
    session.wait('Settings focus', lambda: session.snapshot()['active']['address'] == settings['address'])
    log = len(session.app_log())
    session.key('tab')
    session.key('spc')
    session.wait('Light preview', lambda: 'event=preview theme=Light' in session.app_log()[log:])
    session.key('ctrl', 's')
    session.wait('Settings saves Light', lambda: (session.preferences() or {}).get('theme') == 'light')
    session.wait('the portal reports light', lambda: scheme(session) == '2')
    time.sleep(2)
    light = _window_luminance(session, 'portal-03-settings-light-live', FACTORY_CLASS)
    session.check('the running app turns light when Light is saved in Studio Settings', light > 0.5,
                  f'mean luminance {light:.2f}')
    log = len(session.app_log())
    session.key('shift', 'tab')
    session.key('spc')
    session.wait('Dark preview', lambda: 'event=preview theme=Dark' in session.app_log()[log:])
    session.key('ctrl', 's')
    session.wait('Settings saves Dark', lambda: (session.preferences() or {}).get('theme') == 'dark')
    session.wait('the portal reports dark again', lambda: scheme(session) == '1')
    time.sleep(2)
    again = _window_luminance(session, 'portal-04-settings-dark-live', FACTORY_CLASS)
    session.check('and dark again when Dark is saved, with no restart', again < 0.35,
                  f'mean luminance {again:.2f}')
    pid = session.run(f'pgrep -u 1003 -f {shlex.quote(FACTORY)} | wc -l').strip()
    session.check('the app ran once throughout', pid == '1', pid)
    session.key('ctrl', 'q')
    _close_factory(session)


def picker(session):
    """A file picker asked for through the portal, as an app asks: it opens,
    the person picks a file, and the portal answers with it."""
    person, home = session.person()
    path = f'{home}/{PICKED}'
    session.python(f'open({path!r}, "w").write("picked through the portal\\n")', person)
    session.run(f'rm -f {MONITOR_LOG} {CALL_LOG}')
    _start_app(session, 'gdbus monitor --session --dest org.freedesktop.portal.Desktop', MONITOR_LOG)
    time.sleep(1)
    _start_app(session, f'python3 -c {shlex.quote(ASK_FOR_A_FILE)} 120', CALL_LOG)
    handle = session.wait('the portal takes the request', lambda: session.run(f'cat {CALL_LOG}').strip())
    session.check('the portal takes the request for a file', '/org/freedesktop/portal/desktop/request/' in handle,
                  handle)
    session.wait('the picker opens', lambda: _client(session, PICKER_CLASS), timeout=60)
    time.sleep(2)
    session.capture('portal-05-picker-open')
    session.key('ctrl', 'l')
    time.sleep(0.5)
    session.type(path)
    time.sleep(0.5)
    session.key('ret')
    answer = session.wait('the portal answers', lambda: response_uris(session.run(f'cat {MONITOR_LOG}')))
    session.capture('portal-06-picker-answered')
    code, uris = answer
    session.check('the picker returns the chosen file', code == '0' and uris == [f'file://{path}'],
                  json.dumps({'response': code, 'uris': uris}))
    session.run(f'pkill -u 1003 -f "gdbus monitor" || true; pkill -u 1003 -f "Open a file" || true; '
                f'rm -f {shlex.quote(path)}')


def portal(session):
    with session.backup_config(SAVED):
        appearance(session)
        picker(session)
