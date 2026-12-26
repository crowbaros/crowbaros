"""Exercise Software and the media player through their desktop entry points."""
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
    """Install, update and remove a package of an offline repository from the keyboard, each approved on the seat."""
    session.check('the transaction fixture starts absent', not package_version(session)
                  and session.guest.ssh(f'test ! -e {PAYLOAD}', check=False).returncode == 0)
    repo = session.run('mktemp -d /tmp/packages-check-XXXXXXXX').strip()
    try:
        publish(session, repo, 1)
        # Shadow Base's two mirror configs so XBPS queries only the local fixture.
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
        # Launch via the seat launcher because SSH-spawned processes carry a loginuid and hit the password path.
        opens = session.shell_log().count('SHELL launcher open=true')
        session.key('meta_l')
        session.wait('launcher opens', lambda: session.shell_log().count('SHELL launcher open=true') > opens)
        session.type('software')
        session.key('ret')
        session.wait('Software opens', lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Software')

        def press(*keys):
            for key in keys:
                session.key(*key.split('+'))
                time.sleep(0.4)

        def search():
            press('ctrl+l', 'ctrl+a')
            session.type(PACKAGE)
            time.sleep(0.8)

        def transaction(name, before, after, payload, act):
            session.capture('software-' + name + '-before')
            asks = session.count('root helper connected')
            audit = f'op=act:software.{act} outcome=ok'
            completed = session.count(audit, service='root-helper')
            press('ret')
            session.wait('Fulcrum receives the ' + name + ' request',
                         lambda: session.count('root helper connected') > asks)
            # Fulcrum requires an unchanged ask to be visible for half a second.
            time.sleep(1)
            session.capture('software-' + name + '-ask')
            session.check('before the yes, ' + name + ' leaves the installed version unchanged',
                          package_version(session) == before)
            session.key('ctrl', 'alt', 'ret')
            session.wait('the root helper finishes ' + name, lambda: session.count(audit, service='root-helper') > completed)
            session.wait('XBPS registers the expected version after ' + name,
                         lambda: package_version(session) == after)
            if payload is None:
                matches = session.guest.ssh(f'test ! -e {PAYLOAD}', check=False).returncode == 0
            else:
                matches = session.run(f'cat {PAYLOAD}').strip() == payload
            session.check('confirmed ' + name + ' changes the fixture payload',
                          matches, after or 'fixture removed')
            time.sleep(1.5)
            session.capture('software-' + name + '-result')

        first, second = PACKAGE + '-1_1', PACKAGE + '-2_1'
        search()
        session.capture('software-search')
        press('tab', 'tab')  # The row's name, then Install
        transaction('install', '', first, '1', 'install')
        publish(session, repo, 2)
        press('ctrl+3')
        time.sleep(8)
        press('ctrl+l', 'tab', 'ret')  # Check again
        time.sleep(8)
        press('ctrl+l', 'tab', 'tab')  # Update everything
        transaction('update', first, second, '2', 'update-everything')
        _, home = session.person()
        report = f'{home}/.local/state/crowbaros/software/update.json'
        session.wait('the update writes its result',
                     lambda: '"result"' in session.run(f'cat {report}'))
        search()
        press('tab', 'ret', 'tab', 'tab', 'tab', 'tab', 'ret', 'tab')  # Its page, Remove…, then Remove
        transaction('remove', second, '', None, 'remove')
    finally:
        if session.snapshot()['active'].get('class') == 'com.crowbaros.Software':
            session.key('ctrl', 'q')
        session.run(f"""set -eu
for pair in '00-repository-main main' '10-repository-nonfree nonfree'; do
    set -- $pair
    path=/etc/xbps.d/$1.conf
    if [ "$(readlink "$path")" = {repo}/$2.conf ]; then rm "$path"; fi
done
if xbps-query {PACKAGE} >/dev/null 2>&1; then xbps-remove -y {PACKAGE}; fi
rm -r {repo}""")


MPRIS = 'org.mpris.MediaPlayer2.crowbaros_viewer'


def bus_call(session, destination, path, method, *args):
    person, _ = session.person()
    return session.run(shlex.join(['chpst', '-u', person, 'crowbar-launcher', 'as-app',
                                   'dbus-send', '--session', '--print-reply=literal', '--reply-timeout=3000',
                                   '--dest=' + destination, path, method, *args])).strip()


def player_absent(session):
    result = bus_call(session, 'org.freedesktop.DBus', '/org/freedesktop/DBus',
                      'org.freedesktop.DBus.NameHasOwner', 'string:' + MPRIS)
    return result.split() == ['boolean', 'false']


def player_property(session, key):
    return bus_call(session, MPRIS, '/org/mpris/MediaPlayer2', 'org.freedesktop.DBus.Properties.Get',
                    'string:org.mpris.MediaPlayer2.Player', 'string:' + key)


def playback_sample(session, name):
    if name not in player_property(session, 'Metadata') or 'Playing' not in player_property(session, 'PlaybackStatus'):
        return None
    start = int(player_property(session, 'Position').split()[-1])
    time.sleep(0.7)
    end = int(player_property(session, 'Position').split()[-1])
    return (start, end) if 0 <= start < end else None


def playback(session):
    person, _ = session.person()
    with session.backup_config(('crowbaros/files.json',), prefix='media-check-') as work:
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
            session.as_app('crowbar-launcher as-app crowbaros-files ' + shlex.quote(folder), '/tmp/files-playback.log')
            # Files shortens paths under HOME in its title.
            session.wait('Files opens the media folder',
                         lambda: session.snapshot()['active'].get('title', '').endswith('/' + kind))
            session.key('ctrl', '2')
            session.key('meta_l', 'left')
            time.sleep(0.5)
            session.capture('files-' + kind)
            session.wait('No Viewer player before opening ' + name, lambda: player_absent(session))
            # Move pointer off-window first so pointer focus enters the tiled window before double-clicking row 1.
            session.qmp.pointer(0.75, 0.5)
            session.qmp.pointer(290 / 1280, 132 / 960)
            for down in (True, False, True, False):
                session.qmp.command('input-send-event', events=[
                    {'type': 'btn', 'data': {'down': down, 'button': 'left'}}])
                time.sleep(0.05)
            session.wait('Viewer opens ' + name,
                         lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Viewer')
            session.check(f'double-clicking {name} in Files opens Viewer as the default {kind} app',
                          session.snapshot()['active'].get('class') == 'com.crowbaros.Viewer')
            session.wait('Viewer loads ' + name, lambda: name in player_property(session, 'Metadata'))
            session.tap('spc')
            start, end = session.wait('Viewer plays ' + name, lambda: playback_sample(session, name))
            session.check(f'Viewer advances the selected {kind} track', end > start,
                          f'{start / 1e6:.2f}s to {end / 1e6:.2f}s')
            session.capture('viewer-' + kind + '-playback')
            session.key('ctrl', 'q')
            session.wait('Viewer releases MPRIS after ' + name, lambda: player_absent(session))
            session.wait('Files regains focus', lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.Files')
            session.key('ctrl', 'q')
