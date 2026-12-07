"""Shell scenarios: lock screen, launcher, popovers, OSD, clipboard picker,
workspace bar timing, shell restart, and reboot persistence."""
import json
import os
import shlex
import time

import desktop_session
import guest


def boot_lock_and_base_checks(session, built):
    """Verify locked boot, run Base boot checks, check binaries, and unlock."""
    shell_log = session.shell_log
    # The session starts locked, and only the unlock helper's word, on the
    # person's password, unlocks it. The lock screen takes the password
    # at once, with no chord first. Seen before Base's checks, which
    # restart the compositor's service.
    session.wait('the session starts locked',
                 lambda: session.snapshot().get('locked') and 'SHELL lock open=true' in shell_log())
    session.capture('00-locked-at-boot')
    session.check('the session starts locked, behind the lock screen',
                  session.snapshot()['locked'] and 'SHELL lock open=true' in shell_log())
    session.still('a still desktop, locked at boot, commits nothing and draws nothing')
    locks = shell_log().count('SHELL lock open=true')
    session.base_checks()
    session.wait("the shell's lock screen is back after Base's checks restart the compositor",
                 lambda: shell_log().count('SHELL lock open=true') > locks
                 and session.snapshot().get('connected') and session.snapshot().get('locked'), timeout=60)
    session.check('seatd, bluetoothd, and six desktop services supervised',
                  all(line.startswith('run: ') for line in session.run(
                      'sv status seatd bluetoothd crowbar-compositor crowbar-shell crowbar-launcher '
                      'crowbar-unlock crowbar-lever crowbar-pipewire').splitlines()))
    digests = session.run('sha256sum ' + ' '.join('/usr/local/bin/' + n for n in built))
    session.check('guest binaries match this build',
                  all(f'{h}  /usr/local/bin/{n}' in digests for n, h in built.items()))
    for name in built:
        linked = session.run('ldd /usr/local/bin/' + name)
        session.check(name + ' linked libraries resolve', '=> /' in linked and 'not found' not in linked)
    answered = shell_log().count('SHELL unlock ok=false')
    session.unlock('wrong')
    session.wait('a wrong password is answered', lambda: shell_log().count('SHELL unlock ok=false') > answered)
    session.capture('00-wrong-password')
    session.check('the lock screen takes a password with no chord first, and a wrong one leaves the session locked',
                  session.snapshot()['locked'])
    refused = session.shell_unlock()
    session.check("the shell's own word does not unlock",
                  '"reply":"error"' in refused and session.snapshot()['locked'], refused.strip())
    session.unlock()
    session.wait('the password unlocks',
                 lambda: not session.snapshot().get('locked') and 'SHELL lock open=false' in shell_log())
    session.check("the person's password unlocks the session", 'SHELL unlock ok=true' in shell_log())
    session.capture('01-boot')


def clipboard_picker_check(session, theme):
    """Actual Wayland copies, keyboard search/restore, focus, clearing and lock."""
    app_class = 'com.crowbaros.Calc'
    logfile = '/tmp/clipboard-calc.log'
    session.as_app('env CROWBAR_CALC_CHECK=1 crowbaros-calc', logfile)
    session.wait('Calculator opens for clipboard checks',
                 lambda: session.snapshot()['active'].get('class') == app_class)

    history = session.clipboard_history

    def opened(kind, *chord):
        offset = len(session.shell_log())
        session.key(*chord)
        session.wait(kind + ' opens from its chord', lambda:
                     'SHELL picker open=true kind=' + kind in session.shell_log()[offset:])
        if kind == 'History':
            session.wait('history finishes loading', lambda:
                         'SHELL picker history loaded=' in session.shell_log()[offset:])

    def focused():
        session.wait('closing the picker restores the previous app',
                     lambda: session.snapshot()['active'].get('class') == app_class)

    for expression in ['111', '222']:
        session.key('ctrl', 'l')
        session.key('ctrl', 'a')
        session.type(expression)
        session.key('ret')
        session.wait('Calculator prepares copied text ' + expression,
                     lambda: 'result=' + expression in session.run('cat ' + logfile))
        session.key('ctrl', 'c')
        session.wait('history receives copied text ' + expression,
                     lambda: bool(history()) and history()[0] == expression)
    session.key('ctrl', 'c')
    time.sleep(0.2)
    session.check('history deduplicates consecutive copies', history()[:2] == ['222', '111'])
    opened('History', 'meta_l', 'v')
    session.capture(f'clipboard-{theme}-history')
    session.key('down')
    session.key('ret')
    focused()
    session.check('Enter restores the selected earlier text to Wayland',
                  session.clipboard('text/plain;charset=utf-8', app_class) == b'111')
    opened('History', 'meta_l', 'v')
    session.type('222')
    session.capture(f'clipboard-{theme}-filtered')
    session.key('ret')
    focused()
    session.check('history filters copied text and restores it',
                  session.clipboard('text/plain;charset=utf-8', app_class) == b'222')
    opened('History', 'meta_l', 'v')
    session.key('meta_l', 'v')
    focused()
    opened('Characters', 'meta_l', 'dot')
    session.capture(f'characters-{theme}-all')
    session.type('em dash')
    session.capture(f'characters-{theme}-search')
    session.key('ret')
    focused()
    session.check('character name search copies the em dash',
                  session.clipboard('text/plain;charset=utf-8', app_class) == '—'.encode())
    opened('Characters', 'meta_l', 'dot')
    for _ in range(7):
        session.key('down')
    session.capture(f'characters-{theme}-next-page')
    session.key('ret')
    focused()
    session.check('character arrows move beyond the first page',
                  session.clipboard('text/plain;charset=utf-8', app_class) == '’'.encode())
    opened('Characters', 'meta_l', 'dot')
    session.type('thinking')
    time.sleep(0.2)
    session.capture(f'characters-{theme}-thinking')
    _, _, pixels = guest.png_pixels(session.work / f'characters-{theme}-thinking.png')
    colored = sum(1 for y in range(174, 214) for x in range(396, 434)
                  if (lambda r, g, b: r > 160 and g > 75 and r > 1.3 * b and g > 1.3 * b)(
                      *pixels[y][3 * x:3 * x + 3]))
    session.check('the requested emoji family renders Thinking face in ' + theme,
                  colored > 10, f'{colored} colored glyph pixels')
    session.key('esc')
    focused()
    opened('Characters', 'meta_l', 'dot')
    session.type('emoji')
    session.capture(f'characters-{theme}-emoji')
    session.key('esc')
    focused()
    opened('Characters', 'meta_l', 'dot')
    session.type('rocket')
    session.key('ret')
    focused()
    session.check('emoji search copies a complete glyph',
                  session.clipboard('text/plain;charset=utf-8', app_class) == '🚀'.encode())
    opened('Characters', 'meta_l', 'dot')
    session.key('meta_l', 'dot')
    focused()
    opened('Characters', 'meta_l', 'dot')
    session.type('no such character')
    session.capture(f'characters-{theme}-empty')
    session.key('esc')
    focused()
    opened('History', 'meta_l', 'v')
    session.key('tab')
    session.capture(f'clipboard-{theme}-clear-focus')
    session.key('ret')
    session.wait('Clear removes every history item', lambda: not history())
    session.check('Clear removes clipboard history in ' + theme, history() == [])
    time.sleep(0.2)
    session.capture(f'clipboard-{theme}-empty')
    session.key('esc')
    focused()
    session.key('ctrl', 'l')
    session.key('ctrl', 'a')
    session.type('333')
    session.key('ret')
    session.wait('Calculator prepares a copy after Clear', lambda: 'result=333' in session.run('cat ' + logfile))
    session.key('ctrl', 'c')
    session.wait('copy after Clear starts new history', lambda: bool(history()))
    opened('History', 'meta_l', 'v')
    session.key('meta_l', 'l')
    session.wait('locking closes the clipboard overlay', lambda: session.snapshot().get('locked'))
    session.check('lock clears clipboard history', history() == [])
    offset = len(session.shell_log())
    session.key('meta_l', 'v')
    session.key('meta_l', 'dot')
    time.sleep(0.2)
    session.check('both picker chords are refused while locked',
                  'SHELL picker open=true' not in session.shell_log()[offset:])
    session.unlock()
    session.wait('picker check unlocks', lambda: not session.snapshot().get('locked'))
    session.check('unlock does not recapture the old clipboard', history() == [])
    focused()
    session.key('ctrl', 'q')
    session.wait('clipboard Calculator closes',
                 lambda: not any(c['class'] == app_class for c in session.snapshot()['clients']))


def launcher_popovers_and_locks(session):
    """Exercise dock launch, Super launcher, Quick Settings, Calendar, and lock triggers."""
    shell_log = session.shell_log
    settings_class = 'com.crowbaros.StudioSettings'
    session.check('fresh guest has no saved preferences', session.preferences() is None)
    session.click(680, 935)  # Terminal dock entry (Applications · Files · Chromium · Terminal · Settings).
    terminal = session.wait('terminal launched',
                            lambda: next((c for c in session.snapshot()['clients'] if c['class'] == 'foot'), None))
    session.check('Terminal launch through the shell', bool(terminal))
    session.wait('launched window focus', lambda: session.snapshot()['active']['address'] == terminal['address'])
    session.check('a window launched from the shell takes the keyboard',
                  session.snapshot()['active']['address'] == terminal['address'])
    session.key('meta_l')
    session.wait('Super opens the launcher', lambda: 'SHELL launcher open=true' in shell_log())
    session.wait('the launcher takes the keyboard without a click', lambda: not session.snapshot()['active']['address'])
    session.capture('01-launcher')
    session.key('meta_l')
    session.wait('Super closes the launcher', lambda: 'SHELL launcher open=false' in shell_log())
    session.check('Super tapped alone opens and closes the launcher',
                  'SHELL launcher open=true' in shell_log() and 'SHELL launcher open=false' in shell_log())
    session.wait('closing the launcher restores Terminal focus',
                 lambda: session.snapshot()['active']['address'] == terminal['address'])
    launcher_opens = shell_log().count('SHELL launcher open=true')
    session.key('meta_l')
    session.wait('Super reopens the launcher', lambda: shell_log().count('SHELL launcher open=true') > launcher_opens)
    session.wait('the launcher takes the keyboard without a click', lambda: not session.snapshot()['active']['address'])
    session.type('studiosettings')
    session.capture('01-launcher-filtered')
    # Chromium sorts ahead of Studio Settings when the query is empty.
    # Enter must launch Studio Settings from the filtered list.
    session.key('ret')
    settings = session.wait('the launcher query starts Studio Settings',
                            lambda: next((c for c in session.snapshot()['clients'] if c['class'] == settings_class), None))
    session.check('typing without a click filters the launcher to Studio Settings', bool(settings))
    session.wait('Studio Settings takes the keyboard',
                 lambda: session.snapshot()['active']['address'] == settings['address'])
    session.key('ctrl', 'q')
    session.wait('Studio Settings closes after the launcher check',
                 lambda: not any(c['class'] == settings_class for c in session.snapshot()['clients']))
    session.click(680, 935)  # Return focus to Terminal before checking the lock.
    session.wait('Terminal has the keyboard again',
                 lambda: session.snapshot()['active']['address'] == terminal['address'])
    # Quick Settings and Calendar popovers in Dark theme, verifying focus restoration.
    qs_opens = shell_log().count('SHELL quick-settings open=true')
    session.click(1259, 12)  # Top-right Quick Settings control
    session.wait('Quick Settings opens from the bar',
                 lambda: shell_log().count('SHELL quick-settings open=true') > qs_opens)
    session.wait('Quick Settings takes keyboard focus', lambda: not session.snapshot()['active']['address'])
    time.sleep(0.5)
    session.capture('01a-quick-settings-dark')
    session.key('esc')
    session.wait('Escape closes Quick Settings', lambda: 'SHELL quick-settings open=false' in shell_log())
    session.wait('closing Quick Settings restores Terminal focus',
                 lambda: session.snapshot()['active']['address'] == terminal['address'])
    session.check('Quick Settings opens from the bar and Escape returns focus to the previous window',
                  'SHELL quick-settings open=true' in shell_log()
                  and 'SHELL quick-settings open=false' in shell_log()
                  and session.snapshot()['active']['address'] == terminal['address'])
    cal_opens = shell_log().count('SHELL calendar open=true')
    session.click(640, 12)  # Center clock in the bar
    session.wait('Calendar opens from the bar clock',
                 lambda: shell_log().count('SHELL calendar open=true') > cal_opens)
    session.wait('Calendar takes keyboard focus', lambda: not session.snapshot()['active']['address'])
    session.key('right')
    session.key('left')
    time.sleep(0.3)
    session.capture('01b-calendar-dark')
    session.click(200, 500)  # Click outside popover to dismiss
    session.wait('clicking outside closes Calendar', lambda: 'SHELL calendar open=false' in shell_log())
    session.wait('closing Calendar restores Terminal focus',
                 lambda: session.snapshot()['active']['address'] == terminal['address'])
    session.check('Calendar opens from the bar clock, navigates months, and click-outside returns focus',
                  'SHELL calendar open=true' in shell_log()
                  and 'SHELL calendar open=false' in shell_log()
                  and session.snapshot()['active']['address'] == terminal['address'])
    session.key('meta_l', 'l')
    session.wait('Super+L locks', lambda: session.snapshot().get('locked') and 'SHELL lock open=true' in shell_log())
    session.capture('01-locked')
    session.check('Super+L locks the session and shows the lock screen',
                  session.snapshot()['locked'] and 'SHELL lock open=true' in shell_log())
    # With the right password typed, the chord's Enter would send it, if
    # it reached the lock screen.
    session.type('crowbar')
    session.key('ctrl', 'alt', 'ret')
    time.sleep(1)
    session.check('Ctrl+Alt+Enter does not unlock, nor send a typed password', session.snapshot()['locked'])
    session.key('esc')
    session.unlock()
    session.wait('the password unlocks', lambda: not session.snapshot().get('locked'))
    session.check('the lock screen unlocks, and the window has the keyboard back',
                  session.snapshot()['active']['address'] == terminal['address'])
    session.key('ctrl', 'alt', 'ret')
    time.sleep(1)
    session.check('Ctrl+Alt+Enter does not lock', not session.snapshot()['locked'])
    session.click(1232, 12)  # The bar's lock button.
    session.wait("the bar's lock button locks", lambda: session.snapshot().get('locked'))
    session.check("the bar's lock button locks the session", session.snapshot()['locked'])
    session.unlock()
    session.wait('the password unlocks after the lock button', lambda: not session.snapshot().get('locked'))
    session.run('/etc/zzz.d/suspend/50-crowbar-lock')
    session.wait('the suspend hook locks', lambda: session.snapshot().get('locked'))
    session.check('the suspend hook locks the session before the machine sleeps',
                  int(session.run("grep -c 'session locked by=authority' /var/log/crowbar-compositor.log || true").strip() or 0) > 0)
    session.unlock()
    session.wait('the password unlocks after the suspend hook', lambda: not session.snapshot().get('locked'))
    return terminal


def bar_follows_workspaces(session):
    """Super+1 to 9 show a workspace, and the bar draws it in the frame the
    workspace changes or the next (#273). Fulcrum logs how soon each
    layer drew after the workspaces changed."""
    drawn = []
    for workspace in ('2', '1', '2', '1'):
        seen = len(session.bar_drawn())
        session.key('meta_l', workspace)
        drawn.append(session.wait(f'the bar draws workspace {workspace}',
                                  lambda: session.bar_drawn()[seen:])[0])
    session.wait('workspace 1', lambda: session.snapshot()['workspace'] == 1)
    drawn.sort()
    median = (drawn[1] + drawn[2]) / 2
    session.check('the bar draws a workspace in the frame it changes or the next',
                  median <= desktop_session.BAR_FOLLOWS,
                  f'{", ".join(f"{ms:.1f}" for ms in drawn)} ms; at most {desktop_session.BAR_FOLLOWS:.1f} ms')


def shell_restart_check(session):
    """Restarting crowbar-shell keeps running apps alive and reconnects to Fulcrum."""
    before = session.run('pgrep -x crowbaros-shell; pgrep -x foot').splitlines()
    session.run('sv restart crowbar-shell')
    session.ready()
    after = session.run('pgrep -x crowbaros-shell; pgrep -x foot').splitlines()
    session.check('shell restarts without killing the app', before[0] != after[0] and before[1:] == after[1:])
    session.check('restarted shell still controls the compositor', session.snapshot()['connected'])


def reboot_persistence_and_light_popovers(session, saved):
    """Verify saved preferences/input/power/files across clean reboot, then Light popovers + OSD."""
    person, home = session.person()
    kept = f'{home}/kept-across-reboot'
    token = os.urandom(8).hex()
    session.run(f'chpst -u {person}:{person} sh -c {shlex.quote(f"echo {token} > {kept}")}')
    session.check("the person writes a file in their home",
                  session.run(f"stat -c %U {kept}").strip() == person)
    followed = session.shell_log().count('SHELL appearance theme=Light')
    # Persist non-default values without applying them. Only startup
    # restoration can make these live after the compositor is recreated.
    saved_input = {'schema_version': 1, 'layout': 'gb', 'repeat_rate': 40,
                   'repeat_delay': 300, 'pointer_speed': 4, 'natural_scroll': True}
    saved_power = {'schema_version': 1, 'lock_after_secs': 600, 'suspend_after_secs': 1800}
    original_input = session.displays({'op': 'input_config'})
    original_power = session.displays({'op': 'power_config'})
    # Kept in host memory rather than guest `/tmp` because reboot clears `/tmp`.
    original_files = json.loads(session.python(f"""
import json, pathlib
folder = pathlib.Path({home!r}) / '.config/crowbaros'
folder.mkdir(parents=True, exist_ok=True)
original = {{}}
for name, settings in {dict(input=saved_input, power=saved_power)!r}.items():
    path = folder / (name + '.json')
    original[name] = path.read_text() if path.exists() else None
    path.write_text(json.dumps(settings))
    path.chmod(0o600)
print(json.dumps(original))
""", person))
    boot_id = session.run('cat /proc/sys/kernel/random/boot_id').strip()
    session.run("nohup sh -c 'sleep 1; reboot' >/dev/null 2>&1 &")
    session.wait(
        'new boot ID after clean reboot',
        lambda: (r := session.guest.ssh('cat /proc/sys/kernel/random/boot_id', check=False, timeout=6)).returncode == 0
        and r.stdout.strip() != boot_id,
        timeout=180,
    )
    session.ready()
    for kind, expected, original in [('input', saved_input, original_input),
                                     ('power', saved_power, original_power)]:
        live = session.displays({'op': kind + '_config'})
        session.check(f'saved {kind} settings take effect after a clean reboot before Settings opens',
                      all(live.get(key) == value for key, value in expected.items()
                          if key != 'schema_version'))
        restore = {key: original[key] for key in expected if key != 'schema_version'}
        session.displays({'op': 'configure_' + kind, **restore})
    session.python(f"""
import pathlib
folder = pathlib.Path({home!r}) / '.config/crowbaros'
for name, original in {original_files!r}.items():
    path = folder / (name + '.json')
    if original is None:
        path.unlink(missing_ok=True)
    else:
        path.write_text(original)
""", person)
    session.wait('the session starts locked after reboot', lambda: session.snapshot().get('locked'))
    session.unlock()
    session.wait('the password unlocks after reboot', lambda: not session.snapshot().get('locked'))
    session.check('saved preferences survive clean reboot', session.preferences() == saved)
    session.wait('the shell follows the saved appearance after the reboot',
                 lambda: session.shell_log().count('SHELL appearance theme=Light') > followed)
    session.check('the shell follows the saved appearance after the reboot', True)
    session.check("the file in the person's home survives the reboot",
                  session.run(f'cat {kept}').strip() == token)
    # Verify Quick Settings, OSD auto-dismiss, Calendar, and zero idle frames in Light theme
    qs_light = session.shell_log().count('SHELL quick-settings open=true')
    session.click(1259, 12)
    session.wait('Quick Settings opens in Light theme',
                 lambda: session.shell_log().count('SHELL quick-settings open=true') > qs_light)
    time.sleep(0.5)
    session.capture('04a-quick-settings-light')
    osd_before = session.shell_log().count('SHELL osd show=true')
    osd_off_before = session.shell_log().count('SHELL osd show=false')
    session.click(964, 207)  # Quick Settings volume "-" button (-5% -> 95%)
    session.wait('Quick Settings volume adjustment triggers OSD pill',
                 lambda: session.shell_log().count('SHELL osd show=true') > osd_before)
    time.sleep(0.2)
    session.capture('04b-osd-light')
    session.wait('OSD pill auto-dismisses',
                 lambda: session.shell_log().count('SHELL osd show=false') > osd_off_before, timeout=10)
    qs_vol = session.run(f"su -s /bin/sh {person} -c 'XDG_RUNTIME_DIR=/run/user/1003 wpctl get-volume @DEFAULT_AUDIO_SINK@'").strip()
    session.check('Quick Settings volume control mutates PipeWire and shows auto-dismissing OSD pill',
                  'Volume: 0.95' in qs_vol, qs_vol)
    session.run(f"su -s /bin/sh {person} -c 'XDG_RUNTIME_DIR=/run/user/1003 wpctl set-volume @DEFAULT_AUDIO_SINK@ 1.00'")
    session.key('esc')
    session.wait('Quick Settings closes in Light theme',
                 lambda: session.shell_log().count('SHELL quick-settings open=false') > qs_light)
    cal_light = session.shell_log().count('SHELL calendar open=true')
    session.click(640, 12)
    session.wait('Calendar opens in Light theme',
                 lambda: session.shell_log().count('SHELL calendar open=true') > cal_light)
    time.sleep(0.3)
    session.capture('04c-calendar-light')
    session.key('esc')
    session.wait('Calendar closes in Light theme',
                 lambda: session.shell_log().count('SHELL calendar open=false') > cal_light)
    session.still('a still desktop after Quick Settings, Calendar, and OSD auto-dismiss commits nothing and draws nothing')
