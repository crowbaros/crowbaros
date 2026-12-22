"""Time format: the person's choice of 12-hour or 24-hour time.

The bar and the lock screen are captured in each format, at the display's own
size and on a compact one with the timer running. The choice is made with
`crowbar time-format set`, so the running shell hears it from the launcher
service. Run it alone with `lab/void/desktop_check.py --only time-format`."""
import json
import shlex
import time

from scenarios import compact_notifications

FORMATS = ('12-hour', '24-hour')
BAR = 24
CLOCK = 120
QUIET = range(3, 40)


def _command(session, *args):
    person, home = session.person()
    return session.run(shlex.join(['chpst', '-u', f'{person}:{person}', 'env', '-i', f'HOME={home}',
                                   'PATH=/usr/local/bin:/usr/bin:/bin', 'crowbar', 'time-format', *args]))


def _saved(session):
    return json.loads(_command(session, 'get', '--json'))['format']


def _clock(session, width):
    """The bar's clock alone: no timer, shield or window title."""
    return session.region('time-format-clock', (width - CLOCK) // 2, 0, CLOCK, BAR)


def _now(session):
    return int(session.run('date +%s'))


def _set(session, choice, width):
    session.wait('the minute is far from turning', lambda: _now(session) % 60 in QUIET, timeout=70)
    minute = _now(session) // 60
    before = _clock(session, width)
    _command(session, 'set', choice)
    session.wait(f'the clock changes to {choice}', lambda: _clock(session, width) != before, timeout=10)
    session.check(f'the clock changes to {choice} with no minute turning', _now(session) // 60 == minute)
    session.check(f'the choice of {choice} is saved', _saved(session) == choice)
    time.sleep(1)


def _formats(session, size, width):
    for choice in reversed(FORMATS):
        _set(session, choice, width)
        session.capture(f'time-format-{size}-{choice}-bar')
        session.lock()
        session.wait('the session locks', lambda: session.snapshot().get('locked'))
        session.wait('the lock screen is shown', session.lock_screen_shown)
        time.sleep(1)
        session.capture(f'time-format-{size}-{choice}-lock')
        session.unlock()
        session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))


def time_format(session):
    session.check('times start in 12-hour', _saved(session) == FORMATS[0])
    original = {key: compact_notifications.output(session)[key]
                for key in ('name', 'width', 'height', 'refresh', 'scale')}
    _formats(session, 'full', original['width'])
    width, height = compact_notifications.SIZE
    session.click(original['width'] // 2, BAR // 2)
    session.wait('Calendar opens from the bar clock', lambda: 'SHELL calendar open=true' in session.shell_log())
    session.wait('Calendar takes keyboard focus', lambda: not session.snapshot()['active']['address'])
    session.key('shift', 'tab')
    session.key('ret')
    session.key('esc')
    session.wait('Escape closes Calendar', lambda: 'SHELL calendar open=false' in session.shell_log())
    try:
        session.guest.plug_monitor(0, width, height)
        compact_notifications.configure(session, dict(name=original['name'], width=width, height=height, scale=120))
        _formats(session, 'compact', width)
    finally:
        session.guest.plug_monitor(0, original['width'], original['height'])
        compact_notifications.configure(session, original)
