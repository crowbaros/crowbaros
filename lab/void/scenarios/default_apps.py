"""Exercise the default package manager and media player through their desktop entry points."""
import json
import shlex
import subprocess
import time

PACKAGE = 'crowbar-lab-fixture'
PAYLOAD = '/usr/share/crowbar-lab-fixture/version'


def package_version(session):
    result = session.guest.ssh(f'xbps-query -p pkgver {PACKAGE}', check=False)
    if result.returncode == 2:  # XBPS ENOENT
        return ''
    result.check_returncode()
    return result.stdout.strip()


def publish(session, repo, version):
    session.run(f"""set -eu
cd {repo}
mkdir -p root/usr/share/{PACKAGE}
echo {version} >root{PAYLOAD}
xbps-create -q -A noarch -n {PACKAGE}-{version}_1 -s 'Desktop transaction fixture' -l MIT root
xbps-rindex -a {PACKAGE}-{version}_1.noarch.xbps""")


def packages(session):
    """Search an offline repository, review three transactions, then approve each on the seat."""
    session.check('the transaction fixture starts absent', not package_version(session)
                  and session.guest.ssh(f'test ! -e {PAYLOAD}', check=False).returncode == 0)
    repo = session.run('mktemp -d /tmp/packages-check-XXXXXXXX').strip()
    try:
        publish(session, repo, 1)
        # Shadow the two Base mirror configs. Refuse to overwrite a local override.
        session.run(f"""set -eu
chmod 755 {repo}
for conf in 00-repository-main 10-repository-nonfree; do
    test ! -e /etc/xbps.d/$conf.conf
done
echo repository={repo} >{repo}/main.conf
touch {repo}/nonfree.conf
ln -s {repo}/main.conf /etc/xbps.d/00-repository-main.conf
ln -s {repo}/nonfree.conf /etc/xbps.d/10-repository-nonfree.conf""")
        repos = session.run('xbps-query -L').splitlines()
        session.check('the only configured XBPS repository is the local fixture',
                      len(repos) == 1 and repos[0].split()[1:2] == [repo], str(repos))
        # Launch from the seat. Processes started through SSH have a login UID
        # and correctly take the helper's off-desktop password path.
        opens = session.shell_log().count('SHELL launcher open=true')
        session.key('meta_l')
        session.wait('launcher opens', lambda: session.shell_log().count('SHELL launcher open=true') > opens)
        session.type('packages')
        session.key('ret')
        session.wait('Packages opens', lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Software')

        # The lab display is 1280×960. Maximizing makes the controls land in
        # the same places even if another app is already on this workspace.
        session.key('meta_l', 'up')

        def click(x, y):
            session.click(x, y)
            time.sleep(0.6)

        def search():
            session.key('ctrl', 'l')
            session.key('ctrl', 'a')
            session.type(PACKAGE)
            session.key('ret')
            time.sleep(0.8)

        def transaction(name, before, after, payload):
            session.capture('packages-' + name + '-preview')
            asks = session.count('root helper connected')
            audit = f'op=act:software.{name} outcome=ok'
            log = '/var/log/crowbar-root-helper.log'
            completed = session.count(audit, log)
            click(632, 873)
            session.wait('Fulcrum receives the ' + name + ' request',
                         lambda: session.count('root helper connected') > asks)
            # Fulcrum requires an unchanged ask to be visible for half a second.
            time.sleep(1)
            session.capture('packages-' + name + '-ask')
            session.check(name + ' preview leaves the installed version unchanged', package_version(session) == before)
            session.key('ctrl', 'alt', 'ret')
            session.wait('the root helper finishes ' + name, lambda: session.count(audit, log) > completed)
            session.check('XBPS registers the expected version after ' + name, package_version(session) == after,
                          after or 'fixture absent')
            if payload is None:
                matches = session.guest.ssh(f'test ! -e {PAYLOAD}', check=False).returncode == 0
            else:
                matches = session.run(f'cat {PAYLOAD}').strip() == payload
            session.check('confirmed ' + name + ' changes the fixture payload',
                          matches, after or 'fixture removed')
            session.capture('packages-' + name + '-result')
            click(1220, 109)  # Installed

        first, second = PACKAGE + '-1_1', PACKAGE + '-2_1'
        click(74, 101)  # Repositories
        search()
        session.capture('packages-search')
        click(1220, 248)  # Details for the sole result
        click(205, 294)  # Preview install
        transaction('install', '', first, '1')
        publish(session, repo, 2)
        click(200, 101)  # Check updates
        transaction('update', first, second, '2')
        search()  # Filter the installed inventory
        click(1210, 351)  # Remove the selected row
        transaction('remove', second, '', None)
    finally:
        if session.snapshot()['active'].get('class') == 'com.crowbaros.Software':
            session.key('ctrl', 'q')
        # Only remove overrides installed by this run.
        session.run(f"""set -eu
for pair in '00-repository-main main' '10-repository-nonfree nonfree'; do
    set -- $pair
    path=/etc/xbps.d/$1.conf
    if [ "$(readlink "$path")" = {repo}/$2.conf ]; then rm "$path"; fi
done
if xbps-query {PACKAGE} >/dev/null 2>&1; then xbps-remove -y {PACKAGE}; fi
rm -r {repo}""")


def playback_sample(session, socket, path, kind):
    """Read the selected track and two positions from the player Files launched."""
    if socket not in session.guest.ssh('ss -xlH').stdout:
        return None
    output_property = 'current-ao' if kind == 'audio' else 'current-vo'
    result = session.python(f"""
import json, socket, time
sock = socket.socket(socket.AF_UNIX)
sock.settimeout(3)
sock.connect({socket!r})
stream = sock.makefile('rwb', buffering=0)
def command(*args):
    stream.write((json.dumps({{'command': args}}) + '\\n').encode())
    while True:
        reply = json.loads(stream.readline())
        if 'error' in reply:
            return reply.get('data')
path = command('get_property', 'path')
tracks = command('get_property', 'track-list') or []
driver = command('get_property', {output_property!r})
start = command('get_property', 'time-pos')
time.sleep(0.7)
end = command('get_property', 'time-pos')
ok = (path == {path!r} and driver and driver != 'null'
      and any(t['type'] == {kind!r} and t.get('selected') for t in tracks)
      and start is not None and end is not None and end > start)
if ok:
    stream.write(b'{{"command":["quit"]}}\\n')
print(json.dumps([bool(ok), start, end, driver]))
""", session.person()[0])
    ok, start, end, driver = json.loads(result)
    return (start, end, driver) if ok else None


def playback(session):
    person, home = session.person()
    with session.backup_config(('mpv/mpv.conf', 'crowbaros/files.json'), prefix='media-check-') as work:
        socket = work + '/mpv.sock'
        session.python(f"""
from pathlib import Path
conf = Path({home!r})/'.config/mpv/mpv.conf'
conf.parent.mkdir(parents=True, exist_ok=True)
with conf.open('a') as stream:
    print('\\ninput-ipc-server=' + {socket!r}, file=stream)
""", person)
        for kind, name, source, codec in (
            ('audio', 'Tone.wav', 'sine=frequency=440:sample_rate=16000', 'pcm_s16le'),
            ('video', 'Motion.webm', 'testsrc2=size=160x90:rate=12', 'libvpx'),
        ):
            folder = f'{work}/{kind}'
            path = f'{folder}/{name}'
            local = session.work / name
            subprocess.run(['ffmpeg', '-v', 'error', '-y', '-f', 'lavfi', '-i', source,
                            '-t', '30', '-c', codec, str(local)], check=True)
            session.python(f'import os; os.mkdir({folder!r})', person)
            with local.open('rb') as stream:
                subprocess.run(session.guest.ssh_args() + [f'chpst -u {person} tee {shlex.quote(path)} >/dev/null'],
                               stdin=stream, check=True)
            session.as_app('crowbaros-files ' + shlex.quote(folder), '/tmp/files-playback.log')
            # Files shortens paths under HOME in its title.
            session.wait('Files opens the media folder',
                         lambda: session.snapshot()['active'].get('title', '').endswith('/' + kind))
            session.key('ctrl', '2')
            session.key('meta_l', 'left')
            time.sleep(0.5)
            session.capture('files-' + kind)
            # Enter the new tiled window even when the last row was at the
            # same coordinates. Double-click the first row in List view.
            session.qmp.pointer(0.75, 0.5)
            session.qmp.pointer(290 / 1280, 94 / 960)
            for down in (True, False, True, False):
                session.qmp.command('input-send-event', events=[
                    {'type': 'btn', 'data': {'down': down, 'button': 'left'}}])
                time.sleep(0.05)
            positions = session.wait('mpv plays ' + name, lambda: playback_sample(session, socket, path, kind))
            session.check(f'double-clicking {name} in Files plays the selected {kind} track in mpv',
                          True, f'{positions[0]:.2f}s to {positions[1]:.2f}s via {positions[2]}')
            session.wait('mpv exits', lambda: socket not in session.guest.ssh('ss -xlH').stdout)
            session.key('ctrl', 'q')
