"""Exercise the clock and the time zone as a person changes them, and as a thread asks to."""
import json
import shlex
import time

from scenarios import notifications

CLOCK = (440, 0, 400, 28)
LOOKUPS = '/run/zone-lookups'
CARD_SHOWN = 'SHELL notification show'
SWITCH = (1000, 130)
THREAD_CGROUP = '/sys/fs/cgroup/crowbar-lever/threads/t-0123456789ab'


def zone(session):
    return session.run('readlink /etc/localtime').strip().removeprefix('/usr/share/zoneinfo/')


def crowbar(session, *args):
    person, home = session.person()
    return shlex.join(['chpst', '-u', f'{person}:{person}', 'env', '-i', f'HOME={home}',
                       'PATH=/usr/local/bin:/usr/bin:/bin', 'crowbar', *args])


def clock(session):
    return json.loads(session.run(crowbar(session, 'clock', 'status', '--json')))


def root_helper_log(session):
    return session.run('cat /var/log/crowbar-root-helper/current')


def clock_drawn(session, name):
    return session.region(name, *CLOCK)


def early_in_a_minute(session):
    """Wait until the bar shows this minute and has 15 seconds before the next, and say which it is."""
    def minute():
        now, seconds = divmod(int(session.run('date +%s')), 60)
        return now if 3 <= seconds < 45 else None
    return session.wait('the minute has room', minute, timeout=40)


def choose(session, name, search, wanted):
    """Open the picker from the launcher, search, and take the first match."""
    opens = session.shell_log().count('SHELL launcher open=true')
    session.key('meta_l', 'spc')
    session.wait('the launcher opens', lambda: session.shell_log().count('SHELL launcher open=true') > opens)
    session.type('time zone')
    time.sleep(0.8)
    session.capture(f'date-time-{name}-1-launcher')
    session.key('ret')
    session.wait('Settings has the keyboard',
                 lambda: session.snapshot()['active'].get('class') == 'com.crowbaros.StudioSettings')
    time.sleep(1.5)
    session.capture(f'date-time-{name}-2-picker')
    session.type(search)
    time.sleep(0.8)
    session.capture(f'date-time-{name}-3-search')
    minute = early_in_a_minute(session)
    before = clock_drawn(session, f'date-time-{name}-4-before')
    session.key('ret')
    chosen = time.monotonic()
    session.wait(f'the zone becomes {wanted}', lambda: zone(session) == wanted)
    session.wait('the bar shows the new zone with no restart',
                 lambda: before != clock_drawn(session, f'date-time-{name}-5-after'), timeout=10)
    session.log(f'the bar followed {wanted} in {time.monotonic() - chosen:.1f} s')
    session.check('no minute passed while the bar changed', int(session.run('date +%s')) // 60 == minute)
    session.capture(f'date-time-{name}-6-page')


def thread_waits(session):
    """A process in a thread's control group changes nothing until the person's yes."""
    was = zone(session)
    session.run(f'mkdir -p {THREAD_CGROUP}')
    command = f'echo $$ >{THREAD_CGROUP}/cgroup.procs; exec {crowbar(session, "time-zone", "set", "Asia/Tokyo")}'
    session.run(f'setsid -f sh -c {shlex.quote(command)} >/tmp/thread-zone.log 2>&1 </dev/null')
    time.sleep(4)
    waiting = session.run(f'cat {THREAD_CGROUP}/cgroup.procs').split()
    try:
        session.check("a thread's change of zone waits for the ask", bool(waiting) and zone(session) == was,
                      session.run('cat /tmp/thread-zone.log'))
    finally:
        if waiting:
            session.run(f'kill {" ".join(waiting)}')
            time.sleep(1)
        session.run(f'rmdir {THREAD_CGROUP}')
    session.check('a stopped caller changed nothing', zone(session) == was)


def resume_hook(session):
    pid = session.run('cat /var/service/chronyd/supervise/pid').strip()
    session.run('/etc/zzz.d/resume/50-crowbar-clock')
    session.wait('chrony starts again after the resume hook',
                 lambda: session.run('cat /var/service/chronyd/supervise/pid').strip() not in ('', pid))
    session.wait('chrony syncs again', lambda: clock(session)['synced'], timeout=90)


def suggestion(session):
    """A network in another time zone brings one card, and Switch changes the zone.

    A stand-in answers in place of curl, so nothing leaves the guest."""
    session.run(f"""set -eu
printf '#!/bin/sh\\necho "$*" >>{LOOKUPS}\\nprintf "Europe/Paris\\\\n200"\\n' >/tmp/stand-in-curl
chmod 755 /tmp/stand-in-curl
: >{LOOKUPS}
chmod 666 {LOOKUPS}
mount --bind /tmp/stand-in-curl /usr/bin/curl""")
    try:
        answer = session.run('/usr/bin/curl probe').strip()
        session.check('the stand-in answers in place of curl', answer == 'Europe/Paris\n200', repr(answer))
        session.run(f': >{LOOKUPS}')
        shown = session.shell_log().count(CARD_SHOWN)
        session.run(crowbar(session, 'zone-suggestions', 'set', 'on'))
        session.wait('the suggestion shows', lambda: session.shell_log().count(CARD_SHOWN) > shown)
        time.sleep(1)
        session.capture('date-time-suggestion-1-card')
        session.check('nothing changes until the person answers', zone(session) == 'Asia/Kolkata')
        session.click(*SWITCH)
        session.wait('Switch changes the zone', lambda: zone(session) == 'Europe/Paris')
        time.sleep(1.5)
        session.capture('date-time-suggestion-2-switched')
        lookups = session.run(f'cat {LOOKUPS}').splitlines()
        session.check('the network was looked up once', len(lookups) == 1, str(lookups))
        request = lookups[0] if lookups else ''
        session.check('the request names neither the person nor CrowbarOS',
                      request.endswith('-- https://ipapi.co/timezone/') and '--user-agent curl ' in request
                      and 'crowbar' not in request.lower(), request)
    finally:
        session.run(crowbar(session, 'zone-suggestions', 'set', 'off'))
        session.run('umount /usr/bin/curl')


def date_time(session):
    session.check('the image starts at UTC', zone(session) == 'UTC')
    session.wait('chrony syncs the clock', lambda: clock(session)['synced'], timeout=90)
    asks = root_helper_log(session).count('op=act:time-zone.set')
    choose(session, 'dark', 'sweden', 'Europe/Stockholm')
    log = root_helper_log(session)
    session.check("the person's change needed no ask",
                  log.count('op=act:time-zone.set outcome=ok:no-ask') == 1 and asks == 0)
    notifications.use_theme(session, 'light')
    choose(session, 'light', 'kolkata', 'Asia/Kolkata')
    thread_waits(session)
    session.check('a zone that is not there is refused',
                  session.guest.ssh(crowbar(session, 'time-zone', 'set', 'Mars/Olympus'), check=False).returncode != 0
                  and zone(session) == 'Asia/Kolkata')
    suggestion(session)
    resume_hook(session)
    session.capture('date-time-desktop')
