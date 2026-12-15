from pathlib import Path
import tempfile

from desktop_session import APPEARANCE_CONFIG, CANVAS, encode_recording
import guest
from scenarios.notifications import logged_since, send, use_theme, wait_logged_since


SIZE = (640, 400)
CASES = {f'{theme}-{scale * 100 // 120}': (theme, scale)
         for theme in ('dark', 'light') for scale in range(120, 361, 30)}
PROBE = 'org.crowbaros.ProbePaste'
BUILD_CHECK = 'the shell, compositor, notification service and probe match the build'
RESTORE_CHECK = 'the original display configuration is restored'


def output(session):
    display, = session.displays({'op': 'outputs'})['outputs']
    return display


def configure(session, settings):
    reply = session.displays({'op': 'configure_output', **settings})
    if reply.get('reply') != 'ok':
        raise RuntimeError(f'Could not set {settings}: {reply}')
    session.wait(f'the display reports {settings}', lambda: settings.items() <= output(session).items())


def card_bounds(before, after):
    cards = []
    for y, (old, new) in enumerate(zip(before, after, strict=True)):
        if old == new:
            continue
        changed = [i // 3 for i in range(0, len(old), 3) if old[i:i + 3] != new[i:i + 3]]
        left, right = changed[0], changed[-1] + 1
        continuing = cards and cards[-1][3] == y
        if len(changed) < len(old) // 12:
            if not continuing or len(changed) < max(3, len(old) // 96):
                continue
            x, _, end, _ = cards[-1]
            if left >= x + (end - x) // 4 or right <= end - (end - x) // 4:
                continue
        if continuing:
            x, top, end, _ = cards.pop()
            cards.append((min(x, left), top, max(end, right), y + 1))
        else:
            cards.append((left, y, right, y + 1))
    return cards


def pixels(session, name):
    session.capture(name)
    return read_pixels(session.work / f'{name}.png')


def read_pixels(path):
    width, height, rows = guest.png_pixels(path)
    if (width, height) != SIZE:
        raise ValueError(f'{path.name} is {width} × {height}, expected {SIZE}')
    return rows


def has_canvas(rows, bounds, theme):
    left, top, right, bottom = bounds
    canvas = bytes(CANVAS[theme])
    matching = sum(row[left * 3:right * 3].count(canvas) for row in rows[top:bottom])
    return matching * 2 > (right - left) * (bottom - top)


def changed_inside(before, after, bounds):
    left, top, right, bottom = bounds
    for y in range(top + 1, bottom - 1):
        if before[y] == after[y]:
            continue
        for i in range((left + 1) * 3, (right - 1) * 3, 3):
            old = before[y][i:i + 3]
            new = after[y][i:i + 3]
            if old == new or max(abs(a - b) for a, b in zip(old, new)) < 128:
                continue
            for rows, color in ((before, old), (after, new)):
                if all(row[i - 3:i + 6] == color * 3 for row in rows[y - 1:y + 2]):
                    return True
    return False


def clearance_check(name):
    return f'{name} stays inside the edges and clear of the bar and dock'


def dock_top(scale):
    return SIZE[1] - 48 * scale // 120


def measure(session, before, name, count, scale, replacing=None):
    def capture():
        rows = pixels(session, name)
        boxes = card_bounds(before, rows)
        if len(boxes) == count and (replacing is None or changed_inside(replacing, rows, boxes[0])):
            return rows, boxes

    rows, boxes = session.wait(f'{name} has {count} separate cards', capture, timeout=10)
    width = SIZE[0]
    session.check(clearance_check(name),
                  all(0 < x < end < width and width - end <= 20 * scale / 120
                      and 24 * scale / 120 < top < bottom < dock_top(scale)
                      for x, top, end, bottom in boxes), boxes)
    return rows, boxes


def examine_stack(session, theme, scale):
    percent = scale * 100 // 120
    name = f'notifications-{theme}-{percent}'

    def focused_probe():
        active = session.snapshot().get('active')
        return active if active and active.get('class') == PROBE else None

    session.qmp.pointer(.01, .01)
    active = session.wait('the probe owns the keyboard', focused_probe)
    start = len(session.shell_log())
    before = pixels(session, name + '-before')
    ids = []
    for app in ('Files', 'Editor', 'Monitor'):
        number = send(session, '-u', 'critical', '-a', app, 'Task complete', 'Three documents copied.')
        wait_logged_since(session, start, f'{name} shows {app}', f'SHELL notification show id={number} app="{app}"')
        ids.append(number)
    session.check(f'{name} shows three different notifications', len(set(ids)) == 3, ids)
    stack, bounds = measure(session, before, name + '-stack', 3, scale)
    session.check(f'{name} draws each card in the {theme} theme',
                  all(has_canvas(stack, box, theme) for box in bounds))
    session.check(f'{name} leaves focus on the probe', session.snapshot()['active']['address'] == active['address'])

    newest = ids[-1]
    replaced = send(session, '-r', newest, '-u', 'critical', '-a', 'Calculator', 'Copied 42', 'Ready to paste.')
    session.check(f'{name} replaces the newest ID', replaced == newest, f'{newest} → {replaced}')
    wait_logged_since(session, start, f'{name} shows the replacement',
                      f'SHELL notification show id={newest} app="Calculator"')
    replacement, updated = measure(session, before, name + '-replaced', 3, scale, replacing=stack)
    left, top, right, bottom = updated[0]
    session.check(f'{name} changes only the top card',
                  updated == bounds and not any(changed_inside(stack, replacement, box) for box in bounds[1:]))
    session.click((left + right) / 2, (top + bottom) / 2, size=SIZE)
    wait_logged_since(session, start, f'{name} dismisses the replacement',
                      f'SHELL notification hide id={newest} reason=dismissed')
    session.qmp.pointer(.01, .01)
    _, remaining = measure(session, before, name + '-dismissed', 2, scale)
    session.check(f'{name} dismisses only the clicked card',
                  logged_since(session, start, 'SHELL notification hide id=') == 1, f'ID {newest}')
    session.check(f'{name} keeps keyboard focus after dismissal',
                  session.snapshot()['active']['address'] == active['address'])

    session.run('/usr/local/bin/crowbar-unlock lock')
    wait_logged_since(session, start, f'{name} locks', 'SHELL lock open=true')
    session.wait('the lock screen is visible', session.lock_screen_shown)
    session.check(f'{name} clears both remaining cards on lock',
                  all(logged_since(session, start, f'SHELL notification hide id={n} reason=locked') == 1
                      for n in ids[:-1]), ids[:-1])
    session.capture(name + '-locked')
    session.unlock()
    session.wait('the session unlocks', lambda: not session.snapshot()['locked'])
    session.wait('the probe regains focus after unlock', focused_probe)
    session.check(f'{name} leaves no cards after unlocking',
                  session.wait('the unlocked desktop is clear',
                               lambda: not card_bounds(before, pixels(session, name + '-unlocked')), timeout=10))
    return {'theme': theme, 'percent': percent, 'size': SIZE, 'ids': ids, 'bounds': bounds,
            'replacement': replaced, 'replacement_bounds': updated, 'remaining_bounds': remaining,
            'dismissed': newest, 'cleared_on_lock': ids[:-1], 'capture': name}


def compact(session, case=None):
    selected = [CASES[case]] if case else CASES.values()
    display = output(session)
    original = {key: display[key] for key in ('name', 'width', 'height', 'refresh', 'x', 'y', 'scale')}
    cases = []
    with session.backup_config(APPEARANCE_CONFIG, prefix='notify-check-'):
        try:
            session.guest.plug_monitor(0, *SIZE)
            session.wait('the monitor offers 640 × 400',
                         lambda: any((m['width'], m['height']) == SIZE for m in output(session)['modes']))
            session.probe_window('crowbar-probe paste', PROBE, '/tmp/notification-probe.log')
            for theme, scale in selected:
                use_theme(session, theme)
                configure(session, dict(name=display['name'], width=SIZE[0], height=SIZE[1], scale=scale))
                cases.append(examine_stack(session, theme, scale))
        finally:
            session.guest.plug_monitor(0, original['width'], original['height'])
            configure(session, original)
            session.check(RESTORE_CHECK, original.items() <= output(session).items())
    return cases


def recording(work, cases):
    with tempfile.TemporaryDirectory(dir=work) as folder:
        frame = 0
        for case in cases:
            for stage in ('before', 'stack', 'replaced', 'dismissed', 'locked', 'unlocked'):
                source = work / f"{case['capture']}-{stage}.png"
                (Path(folder) / f'frame-{frame:03d}.png').symlink_to(source.resolve())
                frame += 1
        encode_recording(Path(folder), work / 'notifications.mp4')
