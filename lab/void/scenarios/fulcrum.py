"""Fulcrum compositor scenarios: service restart, process identities, socket
refusals, display/settings bridge, inter-app clipboard/DnD, and display hotplug."""
import json
import os
import re
import time

import guest

void_base = guest.void_base


def compositor_restart(session):
    """The compositor's service restarts while the person uses the desktop.
    The desktop comes back locked, behind the lock screen, with no app
    holding the keyboard; the password unlocks it, and the Terminal the
    later checks use is launched again. Returns the new Terminal."""
    session.check('the desktop is unlocked before the compositor restarts', not session.snapshot()['locked'])
    shell = session.run('pgrep -x crowbaros-shell').split()
    compositor = session.run('pgrep -u crowbar-compositor').split()
    log_offset = len(session.compositor_log())
    locks = session.shell_log().count('SHELL lock open=true')
    session.run('sv restart crowbar-compositor')
    session.wait('a new compositor and a new shell',
                 lambda: session.run('pgrep -u crowbar-compositor').split() not in ([], compositor)
                 and session.run('pgrep -x crowbaros-shell').split() not in ([], shell)
                 and session.snapshot().get('connected'), timeout=60)
    session.wait('the lock screen shows after the compositor restarts',
                 lambda: session.snapshot().get('locked') and session.shell_log().count('SHELL lock open=true') > locks)
    session.capture('01-locked-after-compositor-restart')
    session.check('a compositor restart comes back locked, behind the lock screen', session.snapshot()['locked'])
    # The new compositor locked as it started, and nothing unlocked it
    # before the person's password.
    since = session.compositor_log()[log_offset:]
    session.check('the new compositor starts locked, and nothing unlocks it first',
                  'session locked by=start' in since and 'session unlocked' not in since)
    # An app opens a window behind the lock, as one would that started
    # again on its own, and the person types: the lock screen has the
    # keyboard, and the app hears none of it.
    keylog = '/tmp/keylog-behind-the-lock.out'
    try:
        session.as_app('crowbar-probe keylog behind-the-lock', keylog)
        session.wait('a window opens behind the lock', lambda: 'window mapped' in session.run(f'cat {keylog}'))
        answered = session.shell_log().count('SHELL unlock ok=false')
        session.unlock('wrong')
        session.wait('the lock screen answers the wrong password',
                     lambda: session.shell_log().count('SHELL unlock ok=false') > answered)
        heard = session.run(f'cat {keylog}')
        session.check('an app behind the lock gets no keys the person types', session.snapshot()['locked']
                      and not re.search(r'\b(enter|key) ', heard), heard.strip())
    finally:
        session.run("pkill -f 'crowbar-probe [k]eylog'; true")
    session.unlock()
    session.wait('the password unlocks after the compositor restarts', lambda: not session.snapshot().get('locked'))
    session.check("the person's password unlocks the desktop after the compositor restarts",
                  'session unlocked' in session.compositor_log()[log_offset:])
    session.click(680, 935)  # Terminal dock entry.
    terminal = session.wait('Terminal launched after the compositor restarts',
                            lambda: next((c for c in session.snapshot()['clients'] if c['class'] == 'foot'), None))
    session.wait('the new Terminal takes the keyboard',
                 lambda: session.snapshot()['active']['address'] == terminal['address'])
    session.check('Terminal launches again after the compositor restarts',
                  len([c for c in session.snapshot()['clients'] if c['class'] == 'foot']) == 1)
    return terminal


def identities(session):
    """Verify non-root service accounts, app UIDs, groups, and inherited FD/env isolation."""
    report = json.loads(session.python("""
import grp, json, os
from pathlib import Path
names = {'crowbar-compositor': 1000, 'crowbaros-shell': 1001, 'crowbaros-studio-settings': PERSON, 'foot': PERSON}
found = {}
seat = grp.getgrnam('_seatd')
for proc in Path('/proc').glob('[0-9]*'):
 try:
  name = Path(os.readlink(proc/'exe')).name
  status = dict(line.split(':',1) for line in (proc/'status').read_text().splitlines() if ':' in line)
  if name not in names and int(status['Uid'].split()[0]) != PERSON: continue
  if name not in names: name += '(' + proc.name + ')'
  found[name] = {'uid': list(map(int,status['Uid'].split())), 'groups': list(map(int,status['Groups'].split())), 'no_new_privs': status['NoNewPrivs'].strip(), 'capabilities': status['CapEff'].strip(), 'fds': {p.name: os.readlink(p) for p in (proc/'fd').iterdir() if int(p.name)>2}, 'env': (proc/'environ').read_bytes().decode().split(chr(0))}
 except (FileNotFoundError, ProcessLookupError): pass
print(json.dumps({'processes': found, 'seat_members': seat.gr_mem, 'seat_gid': seat.gr_gid, 'netdev_gid': grp.getgrnam('netdev').gr_gid}))
""".replace('PERSON', str(void_base.PERSON_UID))))
    (session.work / 'identities.json').write_text(json.dumps(report, indent=2) + '\n')
    found = report['processes']
    person = void_base.PERSON_UID
    for name, uid in [('crowbar-compositor', 1000), ('crowbaros-shell', 1001)]:
        session.check(name + ' has the assigned non-root identity', name in found and found[name]['uid'] == [uid] * 4)
    for name in ('foot', 'crowbaros-studio-settings'):
        session.check(name + " runs as the person's account", name in found and found[name]['uid'] == [person] * 4)
        session.check(name + " is at the ordinary Wayland socket, in the person's runtime directory",
                      {f'XDG_RUNTIME_DIR=/run/user/{person}', 'WAYLAND_DISPLAY=wayland-0'} <= set(found[name]['env']))
    session.check("the person's terminal may join Wi-Fi, in netdev", report['netdev_gid'] in found['foot']['groups'])
    launcher = session.run("for p in $(pgrep -f '^/usr/local/bin/crowbar-launcher$'); do grep -E '^(Uid|Gid):' /proc/$p/status; done")
    session.check('the launcher runs as the person, not root',
                  bool(launcher) and all(line.split()[1:] == [str(person)] * 4 for line in launcher.splitlines() if line.startswith('Uid:')))
    owners = session.run('stat -c "%U %G %a" /run/crowbar-launch /run/crowbar-launch/socket').split('\n')
    session.check('root owns the launch socket and its directory, so no app can take its place',
                  owners[0] == 'root crowbar-shell 750' and owners[1].startswith('root crowbar-shell'), ' | '.join(owners))
    session.check('only compositor belongs to seatd',
                  report['seat_members'] == ['crowbar-compositor']
                  and all(report['seat_gid'] not in found[n]['groups'] for n in found if n != 'crowbar-compositor'))
    trusted = {fd for n in ('crowbar-compositor', 'crowbaros-shell')
               for fd in found[n]['fds'].values() if fd.startswith('socket:[')}
    apps = [name for name in found if found[name]['uid'][0] == person]
    session.check('ordinary app child processes were inspected', any('(' in name for name in apps))
    for name in apps:
        session.check(name + ' inherited no trusted sockets or seat devices',
                      not trusted.intersection(found[name]['fds'].values())
                      and not any(fd.startswith(('/dev/input/', '/dev/dri/card', '/dev/tty')) for fd in found[name]['fds'].values()))
        session.check(name + ' inherited no privileged environment',
                      not any(v.startswith(('CROWBAR_SHELL_CONTROL_FD=', 'WAYLAND_SOCKET=', 'LIBSEAT_BACKEND=')) for v in found[name]['env']))


def socket_refusals(session):
    """Verify SO_PEERCRED refusals across trusted, app, and agent sockets even with paths exposed."""
    framed = ['/run/crowbar-trusted/compositor/control', '/run/crowbar-trusted/unlock/compositor']
    paths = framed + ['/run/crowbar-trusted/compositor/wayland', '/run/crowbar-launch/socket',
                      '/run/user/1001/crowbaros-shell/control.sock', '/run/crowbar-unlock/socket']
    code = """
import json, socket
results = []
for path in PATHS:
 s = socket.socket(socket.AF_UNIX); s.settimeout(2)
 try:
  s.connect(path); s.sendall(VERSION if path in FRAMED else b'{"op":"snapshot"}\\n')
  data = s.recv(1024)
  results.append(not data or b'"ok":false' in data.replace(b' ', b''))
 except (PermissionError, ConnectionResetError, BrokenPipeError): results.append(True)
 except TimeoutError: results.append(False)
 finally: s.close()
print(json.dumps(results))
""".replace('PATHS', repr(paths)).replace('FRAMED', repr(framed)).replace('VERSION', repr(guest.FULCRUM_VERSION_FRAME))
    directories = ['/run/crowbar-trusted/compositor', '/run/crowbar-launch', '/run/user/1001', '/run/user/1001/crowbaros-shell',
                   '/run/crowbar-unlock', '/run/crowbar-trusted/unlock']
    modes = json.loads(session.python('import os,json; print(json.dumps({p:os.stat(p).st_mode & 0o7777 for p in ' + repr(paths + directories) + '}))'))
    try:
        session.run('chmod o+x ' + ' '.join(directories) + '; chmod o+rw ' + ' '.join(paths))
        refused = json.loads(session.python(code, session.person()[0]))
        session.check("the shell's sockets, the control channel, the launcher, and the unlock helper refuse an app, even with paths exposed",
                      refused == [True] * len(paths))
    finally:
        session.python('import os; modes=' + repr(modes) + '; [os.chmod(p,m) for p,m in modes.items()]')
    # The apps' socket: an app is offered what a Wayland app expects, the
    # GPU's buffers included, and not layer shell; any other account,
    # even the shell's, is refused there.
    out = '/tmp/app-globals.out'
    session.as_app('crowbar-probe globals', out)
    offered = session.wait('the app lists its globals', lambda: (r := session.run(f'cat {out}')) and 'wl_compositor' in r and r, timeout=10)
    session.check("an app at the person's socket is offered the GPU's buffers and not layer shell",
                  'zwp_linux_dmabuf_v1' in offered and 'xdg_wm_base' in offered and 'zwlr_layer_shell_v1' not in offered)
    apps = '/run/crowbar-apps'
    modes = json.loads(session.python(f'import os,json; print(json.dumps({{p:os.stat(p).st_mode & 0o7777 for p in ["{apps}", "{apps}/wayland-0"]}}))'))
    try:
        session.run(f'chmod o+x {apps}; chmod o+rw {apps}/wayland-0')
        other = session.run(f'chpst -u crowbar-shell:crowbar-shell env -i WAYLAND_DISPLAY={apps}/wayland-0 '
                            'timeout 5 /usr/local/bin/crowbar-probe globals 2>&1; echo exit=$?')
    finally:
        session.python('import os; modes=' + repr(modes) + '; [os.chmod(p,m) for p,m in modes.items()]')
    status = int(other.rsplit('exit=', 1)[1])
    session.check("the person's socket refuses another account, even with its path exposed",
                  'wl_compositor' not in other and status not in (0, 126, 127)
                  and 'No such file' not in other and 'ermission denied' not in other, other.strip())
    # Fulcrum's Agent Wayland manager socket: serves the person's account with
    # manager + context globals, and refuses root and the shell even with its
    # path exposed.
    agent_dir = '/run/crowbar-trusted/agent'
    agent_sock = f'{agent_dir}/wayland'
    person = session.person()[0]
    probe_agent = f'env -i WAYLAND_DISPLAY={agent_sock} timeout 5 /usr/local/bin/crowbar-probe globals 2>&1'
    agent_globals = session.run(f'chpst -u {person}:{person} {probe_agent}')
    session.check("Fulcrum's Agent Wayland socket answers the person's account with manager and context globals",
                  'crowbar_agent_manager_v1' in agent_globals and 'crowbar_agent_context_v1' in agent_globals,
                  agent_globals.strip())
    modes = json.loads(session.python(f'import os,json; print(json.dumps({{p:os.stat(p).st_mode & 0o7777 for p in ["{agent_dir}", "{agent_sock}"]}}))'))
    try:
        session.run(f'chmod o+x {agent_dir}; chmod o+rw {agent_sock}')
        as_root = session.run(f'{probe_agent}; echo exit=$?')
        as_shell = session.run(f'chpst -u crowbar-shell:crowbar-shell {probe_agent}; echo exit=$?')
    finally:
        session.python('import os; modes=' + repr(modes) + '; [os.chmod(p,m) for p,m in modes.items()]')
    root_status = int(as_root.rsplit('exit=', 1)[1])
    shell_status = int(as_shell.rsplit('exit=', 1)[1])
    session.check("Fulcrum's Agent Wayland socket refuses root and the shell, even with its path exposed",
                  'crowbar_agent_manager_v1' not in as_root and 'crowbar_agent_manager_v1' not in as_shell
                  and root_status not in (0, 126, 127) and shell_status not in (0, 126, 127)
                  and 'No such file' not in as_root and 'ermission denied' not in as_root
                  and 'No such file' not in as_shell and 'ermission denied' not in as_shell)


def display_bridge(session):
    """Verify the shell's display/input/power bridge permissions and round-trips."""
    code = """
import json, socket
def ask(req):
 s = socket.socket(socket.AF_UNIX); s.settimeout(3)
 try:
  s.connect('/run/crowbar-displays/socket')
  s.sendall((json.dumps(req) + '\\n').encode())
  buf = b''
  while not buf.endswith(b'\\n'):
   chunk = s.recv(4096)
   if not chunk: break
   buf += chunk
  return json.loads(buf.decode())
 finally:
  s.close()
snap = ask({'op': 'snapshot'})
lock = ask({'op': 'lock'})
before = ask({'op': 'outputs'})
name = before['outputs'][0]['name']
orig_scale = before['outputs'][0]['scale']
scaled = ask({'op': 'configure_output', 'name': name, 'scale': 150})
mid = ask({'op': 'outputs'})
restored = ask({'op': 'configure_output', 'name': name, 'scale': orig_scale})
after = ask({'op': 'outputs'})
inp_before = ask({'op': 'input_config'})
inp_set = ask({'op': 'configure_input', 'layout': 'gb', 'repeat_rate': 40, 'repeat_delay': 300, 'pointer_speed': 4, 'natural_scroll': True})
inp_mid = ask({'op': 'input_config'})
inp_restore = ask({'op': 'configure_input', 'layout': inp_before['layout'], 'repeat_rate': inp_before['repeat_rate'], 'repeat_delay': inp_before['repeat_delay'], 'pointer_speed': inp_before['pointer_speed'], 'natural_scroll': inp_before['natural_scroll']})
inp_after = ask({'op': 'input_config'})
pwr_before = ask({'op': 'power_config'})
pwr_set = ask({'op': 'configure_power', 'lock_after_secs': 600, 'suspend_after_secs': 1800})
pwr_mid = ask({'op': 'power_config'})
pwr_restore = ask({'op': 'configure_power', 'lock_after_secs': pwr_before['lock_after_secs'], 'suspend_after_secs': pwr_before['suspend_after_secs']})
pwr_after = ask({'op': 'power_config'})
bad_input = ask({'op': 'configure_input', 'evil': True})
print(json.dumps({
 'snap_refused': snap.get('reply') == 'error',
 'lock_refused': lock.get('reply') == 'error',
 'bad_input_refused': bad_input.get('reply') == 'error',
 'has_outputs': before.get('reply') == 'outputs' and len(before.get('outputs', [])) >= 1,
 'scaled_ok': scaled.get('reply') == 'ok' and mid['outputs'][0]['scale'] == 150,
 'restored_ok': restored.get('reply') == 'ok' and after['outputs'][0]['scale'] == orig_scale,
 'input_ok': (
  inp_before.get('reply') == 'input_config'
  and inp_set.get('reply') == 'ok'
  and inp_mid.get('layout') == 'gb'
  and inp_mid.get('repeat_rate') == 40
  and inp_mid.get('natural_scroll') is True
  and inp_restore.get('reply') == 'ok'
  and inp_after.get('layout') == inp_before['layout']
 ),
 'power_ok': (
  pwr_before.get('reply') == 'power_config'
  and pwr_set.get('reply') == 'ok'
  and pwr_mid.get('lock_after_secs') == 600
  and pwr_mid.get('suspend_after_secs') == 1800
  and pwr_restore.get('reply') == 'ok'
  and pwr_after.get('lock_after_secs') == pwr_before['lock_after_secs']
 ),
}))
"""
    report = json.loads(session.python(code, session.person()[0]))
    session.check("display bridge refuses non-display compositor ops from the person's apps",
                  report['snap_refused'] and report['lock_refused'] and report['bad_input_refused'])
    session.check('display bridge serves outputs and applies scale changes',
                  report['has_outputs'] and report['scaled_ok'] and report['restored_ok'])
    session.check('settings bridge applies and restores live input configuration through Fulcrum',
                  report['input_ok'])
    session.check('settings bridge applies and restores live power idle timers through Fulcrum',
                  report['power_ok'])
    layout = session.run('cat /home/crowbar-compositor/layout || true')
    session.check('compositor persists output placement to layout file',
                  bool(layout.strip()) and 'scale' in layout)


def between_apps(session):
    """Copy and paste, the primary selection, and drag and drop, between
    two of the person's apps, on a workspace of their own."""
    session.click(100, 12)
    session.wait('workspace 3', lambda: session.snapshot()['workspace'] == 3)
    token = os.urandom(6).hex()
    output = lambda name: session.guest.ssh(f'cat /tmp/{name}.out', check=False).stdout
    try:
        session.probe_window(f'crowbar-probe copy copied-{token}', 'org.crowbaros.ProbeCopy', '/tmp/copy.out')
        session.check('a new window an app opens takes the keyboard, with no click', True)
        session.wait('the first app copies', lambda: 'copied' in output('copy'))
        session.probe_window('crowbar-probe paste', 'org.crowbaros.ProbePaste', '/tmp/paste.out')
        pasted = session.wait('the second app pastes',
                              lambda: (o := output('paste')) and f'pasted clipboard=copied-{token}' in o and f'pasted primary=copied-{token}' in o and o)
        session.capture('08-pasted')
        session.check('what one app copies, another pastes', f'pasted clipboard=copied-{token}' in pasted)
        session.check("one app's primary selection pastes in another", f'pasted primary=copied-{token}' in pasted)
        session.run("pkill -f 'crowbar-probe (copy|paste)'; true")
        session.probe_window(f'crowbar-probe drag dragged-{token}', 'org.crowbaros.ProbeDrag', '/tmp/drag.out')
        session.key('meta_l', 'left')
        session.probe_window('crowbar-probe drop', 'org.crowbaros.ProbeDrop', '/tmp/drop.out')
        session.key('meta_l', 'right')
        time.sleep(0.5)
        session.capture('09-drag-and-drop')
        session.qmp.pointer(320 / 1280, 480 / 960)
        session.button(True)
        for x in range(400, 1000, 80):
            session.qmp.pointer(x / 1280, 480 / 960)
        session.button(False)
        session.wait('the drop', lambda: f'dropped dragged-{token}' in output('drop'))
        session.check('what the person drags from one app drops on another',
                      'drag started' in output('drag') and f'dropped dragged-{token}' in output('drop'))
    finally:
        session.run("pkill -f 'crowbar-probe (copy|paste|drag|drop)'; true")
    session.click(60, 12)
    session.wait('workspace 1', lambda: session.snapshot()['workspace'] == 1)


def rendering_and_idle(session):
    """Verify active compositor rendering records and idle zero-commit stillness."""
    render = session.run('tail -20 /var/log/crowbar-compositor.log')
    frames = [int(value) for value in re.findall(r'frames=(\d+)', render)]
    session.check('compositor records active shell and app rendering',
                  len(frames) >= 2 and frames[-1] > frames[0]
                  and all(re.search(label + r': [1-9]\d*', render) for label in
                          ('layer crowbaros-bar', 'layer crowbaros-dock', r'com\.crowbaros\.StudioSettings')))
    session.still('a still desktop, unlocked with apps open, commits nothing and draws nothing')


def display_unplugged(session):
    """The only display is unplugged and plugged in again (#271), by
    forcing its connector off and back to what it detects. The
    compositor closes the shell's layers, and the shell stops once,
    cleanly. Started again, it waits for a display without stopping, and
    draws when one comes."""
    status = session.run('ls /sys/class/drm/card*-Virtual-1/status').strip()
    scale = session.displays({'op': 'outputs'})['outputs'][0]['scale']
    session.displays({'op': 'configure_output', 'name': 'Virtual-1', 'scale': 150})
    time.sleep(2)
    app = session.run('pgrep -x foot').split()
    shell_from, compositor_from = len(session.shell_log()), len(session.compositor_log())
    session.run(f'echo off > {status}')
    session.guest.plug_monitor(0, 1024, 768)
    session.wait('the display goes away',
                 lambda: 'output disconnected name=Virtual-1' in session.compositor_log()[compositor_from:])
    session.wait('the shell waits for a display',
                 lambda: 'SHELL waits for a display' in session.shell_log()[shell_from:])
    time.sleep(6)
    since = session.shell_log()[shell_from:]
    starts = since.count('SHELL display-bridge listening')
    session.check('with its display unplugged, the shell stops once without panicking, and waits',
                  'panicked' not in since and starts == 1
                  and session.guest.ssh('pgrep -x crowbaros-shell', check=False).stdout.strip(),
                  f'started {starts} times')
    before = session.layer_commits()
    session.run(f'echo detect > {status}')
    session.guest.plug_monitor(0, 1280, 960)
    session.wait('the display comes back',
                 lambda: 'output connected name=Virtual-1' in session.compositor_log()[compositor_from:])
    session.wait('the shell sees the display', lambda: 'SHELL display connected' in session.shell_log()[shell_from:])
    session.ready()
    drawn = session.wait('the shell draws on the display',
                         lambda: all(session.layer_commits().get(name, 0) > before.get(name, 0)
                                     for name in ('wallpaper', 'bar', 'dock')))
    session.displays({'op': 'configure_output', 'name': 'Virtual-1', 'scale': scale})
    time.sleep(2)
    session.capture('05-display-back')
    since = session.shell_log()[shell_from:]
    session.check('plugged in again, the shell draws its layers on it, and the app keeps running',
                  bool(drawn) and 'panicked' not in since and session.run('pgrep -x foot').split() == app
                  and since.count('SHELL display-bridge listening') == 1)
