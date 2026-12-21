"""Exercise floating window placement on a disposable desktop."""
import json
import shlex
import time

STUDIO = 'com.crowbaros.StudioSettings'
GUIDE = STUDIO + '.PlacementGuide'
EDITOR = 'com.crowbaros.Editor'
FILES = 'com.crowbaros.Files'


def _command(session, *args):
    person, home = session.person()
    return shlex.join(['chpst', '-u', f'{person}:{person}', 'env', '-i', f'HOME={home}',
                       'PATH=/usr/local/bin:/usr/bin:/bin', 'crowbar', 'windows', *args, '--json'])


def _cli(session, *args):
    return json.loads(session.run(_command(session, *args)))


def _settings(session):
    report = _cli(session, 'placement', 'get')
    return report['settings'] if report['live'] else {}


def _window(session, app):
    return next((w for w in _cli(session, 'list')['windows'] if w['app_id'] == app), None)


def _focused(session, app):
    return session.wait(f'{app} takes focus', lambda: w if (w := _window(session, app)) and w['focused'] else None)


def _frame(window):
    return tuple(window['geometry'][k] for k in ('x', 'y', 'width', 'height'))


def _placement(window):
    return {**{k: window['geometry'][k] for k in ('x_bp', 'y_bp', 'width_bp', 'height_bp')}, 'apply_size': True}


def _keys(session, *keys):
    for key in keys:
        session.key(*key.split('+'))
        time.sleep(0.2)


def _drag(session, x, y, dx, dy):
    for step in range(6):
        session.qmp.pointer((x + dx * step / 5) / 1280, (y + dy * step / 5) / 960)
        time.sleep(0.15)
        if not step:
            session.button(True)
    session.button(False)


def _launch(session, query):
    opens = session.shell_log().count('SHELL launcher open=true')
    session.key('meta_l', 'spc')
    session.wait('Super+Space opens the launcher', lambda: session.shell_log().count('SHELL launcher open=true') > opens)
    session.type(query)
    time.sleep(0.35)


def _capture(session, name, head=0):
    time.sleep(0.45)
    session.capture('windows-' + name, head)


def _guide(session):
    session.as_app('crowbaros-studio-settings --page windows', '/tmp/windows.log')
    studio = _focused(session, STUDIO)
    session.wait('the Windows page is live', lambda: session.count('STUDIO event=windows-loaded live=true', '/tmp/windows.log'))
    _capture(session, '01-defaults')
    session.click(351, 372)
    guide = _focused(session, GUIDE)
    session.check('the unset guide is centered in the usable area', _frame(guide) == (256, 133, 768, 622), str(_frame(guide)))
    _capture(session, '02-guide')
    _drag(session, 520, 175, -100, -40)
    _drag(session, 923, 738, 48, -22)
    guide = _focused(session, GUIDE)
    frame = _frame(guide)
    session.check('dragging and resizing updates the guide frame', frame == (156, 93, 816, 600), str(frame))
    _capture(session, '03-moved')
    session.key('ret')
    _focused(session, STUDIO)
    saved = _settings(session)
    session.check('Enter saves the exact guide and returns to Settings',
                  saved.get('global') == _placement(guide) and _window(session, GUIDE) is None, str(saved))
    _capture(session, '04-saved')
    _keys(session, 'ret')
    session.check('the guide reopens at the saved position and size', _frame(_focused(session, GUIDE)) == frame)
    _keys(session, 'esc')
    _focused(session, STUDIO)
    _keys(session, 'right', 'right', 'spc')
    session.wait('the size switch turns off', lambda: _settings(session)['global']['apply_size'] is False)
    _capture(session, '05-position-only')
    _keys(session, 'spc')
    session.wait('size is restored without moving the frame', lambda: _settings(session) == saved)
    return studio, frame


def _stack(session, frame):
    session.as_app('crowbaros-editor', '/tmp/windows-editor.log')
    editor = _focused(session, EDITOR)
    session.check('Editor takes the saved outer frame', _frame(editor) == frame, str(_frame(editor)))
    session.as_app('crowbaros-files', '/tmp/windows-files.log')
    files = _focused(session, FILES)
    x, y, width, height = frame
    session.check('Files staggers exactly one titlebar step', _frame(files) == (x + 32, y + 32, width, height),
                  str(_frame(files)))
    _capture(session, '06-stagger')
    _launch(session, 'default opening')
    _capture(session, '07-focused-command')
    session.key('ret')
    session.wait('the focused command captures Files', lambda: _settings(session).get('global') == _placement(files))
    _launch(session, 'untitled')
    _keys(session, 'tab', 'down', 'down', 'down', 'down')
    _capture(session, '08-window-actions')
    session.key('ret')
    session.wait('the Tab action captures only Editor', lambda: _settings(session)['apps'].get(EDITOR) ==
                 {'mode': 'custom', 'placement': _placement(editor)})
    session.check('the per-app command leaves the global rule alone', _settings(session)['global'] == _placement(files))
    _cli(session, 'placement', 'capture', '--window', editor['id'])
    _cli(session, 'minimize', editor['id'])
    session.wait('Editor is minimized', lambda: _window(session, EDITOR)['minimized'])
    refused = session.guest.ssh(_command(session, 'placement', 'capture', '--window', editor['id']), check=False)
    session.check('a minimized window cannot be captured', refused.returncode != 0 and
                  'Float or snap' in refused.stdout + refused.stderr)
    session.as_app('env LANG=C.UTF-8 foot', '/tmp/windows-terminal.log')
    terminal = _focused(session, 'foot')
    session.check('minimizing Editor frees the first slot', _frame(terminal)[:2] == (x, y), str(_frame(terminal)))
    _capture(session, '09-backfill')
    _keys(session, 'meta_l+left')
    snapped = _focused(session, 'foot')
    session.check('a snapped terminal reports its visible frame', snapped['geometry']['state'] == 'snapped',
                  str(_frame(snapped)))
    return snapped


def _picker(session, studio, snapped):
    _cli(session, 'focus', studio['id'])
    _focused(session, STUDIO)
    _keys(session, 'f5', 'home', 'right', 'ret')
    session.wait('the open-window picker has loaded', lambda: session.count('STUDIO event=windows-loaded live=true',
                 '/tmp/windows.log') >= 3)
    choices = [w for w in reversed(_cli(session, 'list')['windows'])
               if w['geometry']['state'] in ('floating', 'snapped')]
    index = next(i for i, w in enumerate(choices) if w['id'] == snapped['id'])
    _keys(session, 'home', *(['down'] * index))
    _capture(session, '10-picker')
    session.key('ret')
    session.wait('Studio Settings captures the snapped terminal', lambda: _settings(session)['global'] == _placement(snapped))
    _capture(session, '11-snapped')
    _keys(session, 'home', 'right', 'right', 'right', 'ret')
    session.wait('reset clears only the global rule', lambda: _settings(session)['global'] is None)
    session.check('Editor still has its own rule', EDITOR in _settings(session)['apps'])
    _keys(session, 'end', 'up', 'spc')
    session.wait('the app can opt out', lambda: _settings(session)['apps'][EDITOR] == {'mode': 'app_default'})
    _capture(session, '12-opt-out')
    _keys(session, 'end', 'ret')
    session.wait('removing the override restores inheritance', lambda: not _settings(session)['apps'])


def _compact(session):
    _cli(session, 'placement', 'set', '--x-bp=2000', '--y-bp=1500', '--width-bp=6000', '--height-bp=7000')
    _cli(session, 'placement', 'set', '--app-id', FILES, '--mode=app_default')
    _keys(session, 'meta_l+w')
    session.wait('Settings closes', lambda: _window(session, STUDIO) is None)
    session.displays({'op': 'configure_output', 'name': 'Virtual-1', 'scale': 360})
    session.wait('the display reaches 300%', lambda: session.displays({'op': 'outputs'})['outputs'][0]['scale'] == 360)
    _launch(session, ':windows')
    session.key('ret')
    _focused(session, STUDIO)
    _capture(session, '13-compact')
    _keys(session, 'tab', 'ret')
    guide = _focused(session, GUIDE)
    session.check('the guide resolves against the scaled display', _frame(guide) == (85, 37, 256, 174), str(_frame(guide)))
    _capture(session, '14-compact-guide')
    _keys(session, 'esc', 'right', 'ret')
    _capture(session, '15-compact-picker')
    _keys(session, 'esc', 'end', 'up')
    _capture(session, '16-compact-app')
    session.displays({'op': 'configure_output', 'name': 'Virtual-1', 'scale': 120})
    session.wait('the display returns to 100%', lambda: session.displays({'op': 'outputs'})['outputs'][0]['scale'] == 120)


def _persistence(session):
    person, home = session.person()
    path = shlex.quote(home + '/.config/crowbaros/windows.json')
    saved = _settings(session)
    session.check("the person's private file matches the live placement", saved == json.loads(session.run(f'cat {path}'))
                  and session.run(f'stat -c "%a %U" {path}').strip() == f'600 {person}')
    for service in ('crowbar-shell', 'crowbar-compositor'):
        session.displays({'op': 'clear_window_placement', 'all': True})
        session.check('live placement is empty before restarting ' + service, not _settings(session)['apps'])
        before = session.run('pgrep -x crowbaros-shell').strip()
        session.run('sv restart ' + service)
        session.wait('a new shell connects', lambda: session.run('pgrep -x crowbaros-shell').strip() not in ('', before)
                     and session.snapshot().get('connected'), timeout=60)
        session.wait('placement replay after restarting ' + service, lambda: _settings(session) == saved)
        session.check('live rules survive restarting ' + service, True)
    boot = session.run('cat /proc/sys/kernel/random/boot_id').strip()
    session.run("nohup sh -c 'sleep 1; reboot' >/dev/null 2>&1 &")
    session.wait('new boot after clean reboot',
                 lambda: (r := session.guest.ssh('cat /proc/sys/kernel/random/boot_id', check=False, timeout=6)).returncode == 0
                 and r.stdout.strip() != boot, timeout=180)
    session.ready()
    session.wait('placement replay after reboot', lambda: _settings(session) == saved)
    session.check('the global default and app opt-out survive reboot', True)
    session.unlock()
    session.wait('desktop unlocks after reboot', lambda: not session.snapshot()['locked'])


def _second_display(session):
    session.guest.plug_monitor(1, 1024, 768)
    session.wait('the second display connects', lambda: len(session.displays({'op': 'outputs'})['outputs']) == 2)
    time.sleep(1)
    session.qmp.pointer(1800 / 2304, 300 / 960)
    session.as_app('crowbaros-editor', '/tmp/windows-second.log')
    editor = _focused(session, EDITOR)
    _capture(session, '17-second-display', 1)
    session.check("Editor opens proportionally on the pointer's display",
                  editor['display'] == 'Virtual-2' and _frame(editor) == (205, 115, 614, 538), str(_frame(editor)))
    _keys(session, 'meta_l+w')
    session.wait('Editor closes', lambda: _window(session, EDITOR) is None)
    session.displays({'op': 'configure_output', 'name': 'Virtual-2', 'scale': 150})
    session.wait('the second display reaches 125%', lambda: any(o['name'] == 'Virtual-2' and o['scale'] == 150
                 for o in session.displays({'op': 'outputs'})['outputs']))
    session.qmp.pointer(1700 / 2099, 300 / 960)
    session.as_app('crowbaros-editor', '/tmp/windows-scaled.log')
    editor = _focused(session, EDITOR)
    _capture(session, '18-scaled-display', 1)
    g = editor['geometry']
    session.check('the same rule resolves against the second display at 125%',
                  editor['display'] == 'Virtual-2' and (g['usable_width'], g['usable_height']) == (819, 614)
                  and _frame(editor) == (164, 92, 491, 430), str(_frame(editor)))


def run(session):
    studio, frame = _guide(session)
    snapped = _stack(session, frame)
    _picker(session, studio, snapped)
    _compact(session)
    _persistence(session)
    _second_display(session)
