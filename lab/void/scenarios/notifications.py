"""Notifications (ADR 0041): `notify-send` as the person, drawn by the shell
as plain-text cards at the top right, in a theme; a click dismisses one,
locking takes them down, and what comes while locked is dropped."""
import json
import shlex
import time

from desktop_session import encode_recording
import guest

void_base = guest.void_base

# The cards' layer: 320 pixels wide, 12 from the right edge and 12 under the
# 24-pixel bar, on a 1280-pixel display.
CARDS = (948, 36, 320, 120)
# A point on the newest card.
NEWEST = (1100, 52)


def bus():
    return f'unix:path=/run/user/{void_base.PERSON_UID}/bus'


def send(session, *args):
    """Sends a notification as the person, as an app on their bus would, and
    returns its ID."""
    person, _ = session.person()
    words = ' '.join(shlex.quote(a) for a in args)
    return session.run(f'chpst -u {person} env DBUS_SESSION_BUS_ADDRESS={bus()} notify-send -p {words}').strip()


def logged(session, text):
    return session.shell_log().count(text)


def logged_since(session, start, text):
    """How often the shell logged `text` after the first `start` characters
    of its log. IDs start again when the service does, and the log is kept
    across a reboot, so a theme's pass reads only what it caused."""
    return session.shell_log()[start:].count(text)


def wait_logged_since(session, start, name, text, before=0, timeout=20):
    session.wait(name, lambda: logged_since(session, start, text) > before, timeout=timeout)


def cards_log(session):
    """The shell's lines about notifications and the lock, for a check's
    detail."""
    return '\n'.join(line for line in session.shell_log().splitlines()
                     if 'SHELL notification' in line or 'SHELL lock' in line)


def wait_logged(session, name, text, before=0, timeout=20):
    session.wait(name, lambda: logged(session, text) > before, timeout=timeout)


def use_theme(session, theme):
    """Saves `theme` as the person's appearance and waits for the shell to
    follow it."""
    person, home = session.person()
    label = theme.capitalize()
    if (session.preferences() or {}).get('theme', 'dark') == theme:
        return
    before = logged(session, f'SHELL appearance theme={label}')
    prefs = json.dumps({'schema_version': 1, 'theme': theme, 'studio': False, 'reduced_motion': False})
    session.python('import os; from pathlib import Path; '
                   f'd = Path({home + "/.config/crowbaros"!r}); d.mkdir(parents=True, exist_ok=True); '
                   f'p = d / "appearance.json.tmp"; p.write_text({prefs!r}); '
                   'os.replace(p, d / "appearance.json")', person)
    wait_logged(session, f'the shell follows the {label} appearance', f'SHELL appearance theme={label}', before)


def notification_cards(session, theme):
    """Shows cards in `theme`, captures them, dismisses one with a click,
    records a short burst, and checks the lock drops and takes them down."""
    with session.backup_config(('crowbaros/appearance.json',), prefix='notify-check-'):
        use_theme(session, theme)
        start = len(session.shell_log())
        time.sleep(1)
        before = session.region(f'notifications-{theme}-before', *CARDS)

        one = send(session, '-a', 'Files', 'Copy finished',
                   'Copied 3 files to Documents. The largest, <b>report.pdf</b>, took 2 seconds. '
                   '<a href="https://example.org">Open the folder</a>')
        wait_logged_since(session, start, f'a card shows in {theme}', f'SHELL notification show id={one} app="Files"')
        time.sleep(0.5)
        session.check(f'a notification from notify-send is drawn at the top right in {theme}',
                      session.region(f'notifications-{theme}-one', *CARDS) != before)

        two = send(session, '-a', 'Editor', '-u', 'critical', 'Unsaved changes',
                   'notes.md has changes that are not saved.')
        three = send(session, '-a', 'Monitor', '-u', 'low', 'Battery at 20%')
        wait_logged_since(session, start, f'three cards show in {theme}', f'SHELL notification show id={three} app="Monitor"')
        session.check('a critical card stays until clicked',
                      logged_since(session, start, f'SHELL notification show id={two} app="Editor" urgency=critical '
                                      'stays=until-clicked') == 1, f'id {two!r}\n' + cards_log(session))
        time.sleep(0.5)
        session.capture(f'notifications-{theme}-three')
        log = session.shell_log()
        session.check("the shell's log never holds a card's words",
                      'Copy finished' not in log and 'report.pdf' not in log and 'notes.md' not in log)

        # The recording: a fourth card pushes out the oldest that is not
        # critical, and a click dismisses the newest.
        frames = session.work / f'notifications-{theme}-frames'
        frames.mkdir(exist_ok=True)
        n = 0

        def frame():
            nonlocal n
            session.qmp.screendump(frames / f'frame-{n:03d}.png', 0)
            n += 1

        for _ in range(3):
            frame()
        four = send(session, '-a', 'Calculator', 'Copied 42', 'The result is on the clipboard.')
        wait_logged_since(session, start, 'a fourth card shows', f'SHELL notification show id={four} app="Calculator"')
        for _ in range(4):
            frame()
        session.check('a fourth card pushes out the oldest that is not critical',
                      logged_since(session, start, f'SHELL notification hide id={one} reason=pushed-out') == 1,
                      cards_log(session))
        # The pointer moves onto the card, as a person's does: one left
        # still where a new layer opened has not entered it.
        session.qmp.pointer(0.5, 0.5)
        session.click(*NEWEST)
        wait_logged_since(session, start, 'a click dismisses a card', f'SHELL notification hide id={four} reason=dismissed')
        for _ in range(4):
            frame()
        encode_recording(frames, session.work / f'notifications-{theme}.mp4')

        # Locking takes every card down, and what comes while locked is
        # dropped and never drawn after.
        locked = logged_since(session, start, 'SHELL lock open=true')
        session.run('/usr/local/bin/crowbar-unlock lock')
        wait_logged_since(session, start, 'the desktop locks', 'SHELL lock open=true', locked)
        session.check('locking takes the cards down',
                      logged_since(session, start, f'SHELL notification hide id={two} reason=locked') == 1,
                      cards_log(session))
        while_locked = send(session, '-a', 'Files', 'While locked')
        wait_logged_since(session, start, 'what comes while locked is dropped',
                    f'SHELL notification dropped id={while_locked} reason=locked')
        session.capture(f'notifications-{theme}-locked')
        session.unlock()
        session.wait('the password unlocks', lambda: not session.snapshot().get('locked'))
        time.sleep(1)
        session.capture(f'notifications-{theme}-after-unlock')
        session.check('nothing sent while locked is drawn after',
                      logged_since(session, start, f'SHELL notification show id={while_locked}') == 0)
