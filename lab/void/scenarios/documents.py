"""Focused document checks on the default 1280 × 960 desktop."""
import base64
import shlex

from desktop_session import canvas_fraction, frames_differ
import guest


NOTE = '# Field notes\n\nStatus: **draft**\n\n- Check the route\n- Pack water\n'


def focused(session, app, filename):
    active = session.snapshot()['active']
    return (active.get('class') == 'com.crowbaros.' + app
            and active.get('title') == f'{filename} — {app}' and active.get('address'))


def open_document(session, app, path, log):
    filename = path.rsplit('/', 1)[-1]
    session.as_app('xdg-open ' + shlex.quote(path), log)
    return session.wait(f'{app} opens {filename} and takes focus', lambda: focused(session, app, filename))


def close_document(session, app, key):
    session.key('ctrl', key)
    session.wait(f'{app} closes', lambda: not any(
        c['class'] == 'com.crowbaros.' + app for c in session.snapshot()['clients']))


def frame(session, app, filename, window, stage, ready, previous=None):
    name = f'{app.lower()}-{stage}'
    candidate = None

    def painted():
        nonlocal candidate
        session.capture(name)
        width, height, rows = guest.png_pixels(session.work / f'{name}.png')
        if (width, height) != (1280, 960):
            raise AssertionError(f'{name}.png expected 1280 × 960, got {width} × {height}')
        body = [row[64 * 3:940 * 3] for row in rows[80:670]]
        if not ready(body) or (previous is not None and not frames_differ(previous, body, channels=1500)):
            candidate = None
            return None
        settled = candidate is not None and not frames_differ(candidate, body)
        candidate = body
        return body if settled else None

    pixels = session.wait(f'{name}.png settles with {filename} visible', painted, timeout=15)
    session.check(f'{name}.png shows {filename} with keyboard focus', focused(session, app, filename) == window)
    return pixels


def note_visible(body):
    return (0.50 < canvas_fraction(body, 'dark') < 0.95
            and sum(channel > 180 for row in body[100:230] for channel in row[:900]) > 300)


def editor(session):
    person, _ = session.person()
    with session.backup_config((), prefix='editor-') as directory:
        path = directory + '/notes.md'
        session.python(f'from pathlib import Path; Path({path!r}).write_text({NOTE!r})', person)
        window = open_document(session, 'Editor', path, '/tmp/editor-open.log')

        def capture(stage, previous=None):
            return frame(session, 'Editor', 'notes.md', window, stage, note_visible, previous)

        def read_note():
            return base64.b64decode(session.run('base64 ' + shlex.quote(path)))

        opened = capture('01-open')
        session.key('ctrl', 'h')
        session.type('draft')
        session.tap('ret')
        session.type('ready')
        prompt = capture('02-replace', opened)
        session.tap('ret')
        edited = capture('03-edited', prompt)
        session.key('ctrl', 'w')
        discard = capture('04-discard', edited)
        session.tap('esc')
        session.key('ctrl', 'shift', 'p')
        preview = capture('05-preview', discard)
        session.check('Preview differs from the edited source', frames_differ(edited, preview, channels=1500))
        session.check('Replace, cancel close and preview leave the file untouched', read_note() == NOTE.encode())

        session.key('ctrl', 'shift', 'p')
        session.key('ctrl', 's')
        saved = NOTE.replace('draft', 'ready').encode()
        session.wait('Editor writes the replacement', lambda: read_note() == saved)
        capture('06-saved', preview)
        close_document(session, 'Editor', 'w')
        session.check('Save changes only the requested word', read_note() == saved)

        window = open_document(session, 'Editor', path, '/tmp/editor-reopen.log')
        capture('07-reopened')
        session.key('ctrl', 'a')
        session.key('ctrl', 'c')
        copied = session.wait('Editor copies the reopened buffer',
                              lambda: session.clipboard('text/plain;charset=utf-8', 'com.crowbaros.Editor'))
        session.check('The reopened buffer matches the entire saved note', copied == saved)
        close_document(session, 'Editor', 'w')
