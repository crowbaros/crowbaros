"""Record the desktop from Super+Print and `crowbar record`, and read the files back."""
import base64
import json
import math
import re
import shlex
import time

import guest
import void_base
from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle, service_log
from scenarios import compact_notifications, notifications, screenshot, windows as desktop_windows
from scenarios.agent_threads import StubModelSession

SCREEN = (1280, 960)
FOLDER = 'Videos/Recordings'
CARD = (888, 832, 384, 72)
CARD_PICTURE = (900, 842, 72, 50)
ACTIONS = {'Open': (1014, 886), 'Copy': (1069, 886), 'Trim': (1125, 886), 'Ask': (1181, 886), 'Delete': (1236, 886)}
VIEWER = 'com.crowbaros.Viewer'
TRIM_PICTURE = (48, 72, 1000, 573)
FILES = 'com.crowbaros.Files'
COVERED, ABOVE, ANIMATED = 'org.crowbaros.ProbeCopy', 'org.crowbaros.ProbeDrop', 'org.crowbaros.Probe'


class Recordings:
    def __init__(self, session):
        self.session = session
        self.person, self.home = session.person()
        self.folder = f'{self.home}/{FOLDER}'

    def crowbar(self, arguments, *, check=True):
        command = (f'chpst -u {self.person}:{self.person} env -i HOME={self.home} PATH=/usr/local/bin:/usr/bin:/bin '
                   f'crowbar record {arguments} --json')
        self.session.log('guest$ ' + command)
        result = self.session.guest.ssh(command, check=False, timeout=90)
        self.session.log((result.stdout + result.stderr).rstrip())
        if check and result.returncode:
            raise RuntimeError(f'crowbar record {arguments} exited {result.returncode}')
        return result

    def status(self):
        return json.loads(self.crowbar('status').stdout)

    def is_in(self, state):
        return self.status()['state'] == state

    def wait_for(self, state, name):
        self.session.wait(name, lambda: self.is_in(state))

    def files(self):
        return set(self.session.run(f'ls -A {self.folder} 2>/dev/null || true').split())

    def new_file(self, before, name, *, timeout=40):
        found = self.session.wait(name, lambda: {f for f in self.files() - before if not f.startswith('.')},
                                  timeout)
        self.session.check(f'{name}: one file and no leftovers', len(found) == 1 and len(self.files() - before) == 1,
                           str(sorted(self.files() - before)))
        return f'{self.folder}/{found.pop()}'

    def probe(self, path):
        out = self.session.run('ffprobe -v error -count_frames -select_streams v -show_entries '
                               'stream=codec_name,profile,width,height,pix_fmt,r_frame_rate,nb_read_frames:format=duration,nb_streams '
                               f'-of json {shlex.quote(path)}', timeout=120)
        document = json.loads(out)
        return document['streams'][0] | document['format']

    def frame(self, path, name, *, last=False):
        """A frame from the first second of a recording, or its last, as a capture named `name`."""
        seek = '-sseof -0.2' if last else '-ss 0.8'
        encoded = self.session.guest.ssh(f'ffmpeg -v error {seek} -i {shlex.quote(path)} -frames:v 1 '
                                         '-f image2pipe -c:v png - | base64 -w0', timeout=60).stdout
        picture = self.session.work / f'{name}.png'
        picture.write_bytes(base64.b64decode(encoded))
        return guest.png_pixels(picture)

    def plays(self, path, name, size):
        found = self.probe(path)
        self.session.check(f'{name}: H.264 at 60 fps, {size[0]} by {size[1]}, and a sound track',
                           (found['codec_name'], found['r_frame_rate'], found['width'], found['height'], found['nb_streams'])
                           == ('h264', '60/1', *size, 2), json.dumps(found))
        frames, seconds = int(found['nb_read_frames']), float(found['duration'])
        self.session.check(f'{name}: every second has its frames', abs(frames - 60 * seconds) <= 2, f'{frames} in {seconds} s')
        return seconds


def close(a, b, tolerance=24):
    return all(abs(x - y) <= tolerance for x, y in zip(a, b))


def pixel(rows, x, y):
    return tuple(rows[y][3 * x:3 * x + 3])


def share(rows, box, colour, tolerance=24):
    """How much of a box in a picture is one colour."""
    left, top, width, height = box
    pixels = [pixel(rows, x, y) for y in range(top, top + height) for x in range(left, left + width)]
    return sum(close(found, colour, tolerance) for found in pixels) / len(pixels)


def differing(before, after, box):
    """The bounds of what differs between two pictures inside a box."""
    left, top, width, height = box
    spots = [(x, y) for y in range(top, top + height) for x in range(left, left + width)
             if not close(pixel(before, x, y), pixel(after, x, y), 60)]
    if not spots:
        return None
    xs, ys = [x for x, _ in spots], [y for _, y in spots]
    return min(xs), min(ys), max(xs) - min(xs) + 1, max(ys) - min(ys) + 1


def pixels(session, name):
    session.capture(name)
    return guest.png_pixels(session.work / f'{name}.png')[2]


def logged(session, text, act):
    offset = len(session.shell_log())
    act()
    session.wait(text, lambda: text in session.shell_log()[offset:])


def picker(session):
    logged(session, 'SHELL recording picker=true', lambda: session.key('meta_l', 'sysrq'))
    time.sleep(.4)


def notify(session, summary):
    person, home = session.person()
    session.run(f'chpst -u {person}:{person} env HOME={home} DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1003/bus '
                f'notify-send -t 5000 {shlex.quote(summary)} "It stays out of a recording."')


def cards_leave(session):
    def ids(word):
        return set(re.findall(rf'SHELL notification {word} id=(\d+)', session.shell_log()))
    session.wait('the notification cards leave', lambda: not ids('show') - ids('hide'), 60)
    time.sleep(.6)


def told(session):
    """How often the person was told of a saved recording, by a card and by a notification."""
    log = session.shell_log()
    return (log.count('SHELL recording card=true'),
            len(re.findall(r'SHELL notification show .*app="Screen recording"', log)))


def carded(session, act, name, *, hold=True):
    """Does what ends a recording, waits for its card to be read, and rests the pointer on it."""
    before = len(session.shell_log())
    act()
    session.wait(f'{name}: the card opens', lambda: 'SHELL recording card=true' in session.shell_log()[before:], 60)
    if hold:
        session.qmp.pointer((CARD[0] + 300) / 1280, (CARD[1] + 14) / 960)
    line = session.wait(f'{name}: the card is read', lambda: next(
        (line for line in session.shell_log()[before:].splitlines() if 'SHELL recording card length=' in line), None))
    session.check(f'{name}: the card has a length and a picture', 'length=true picture=true' in line, line)
    time.sleep(.3)


def record(session, recordings, seconds=1.5, arguments=''):
    """Records from a terminal, stops, and returns the file with its card held open."""
    before = recordings.files()
    recordings.crowbar(f'start {arguments}')
    time.sleep(seconds)
    carded(session, lambda: session.key('meta_l', 'sysrq'), 'a recording')
    return recordings.new_file(before, 'a recording for its card')


def act(session, action):
    session.click(*ACTIONS[action])


def from_the_picker(session, recordings, theme):
    cards_leave(session)
    before = recordings.files()
    session.qmp.pointer(640 / 1280, 700 / 960)
    picker(session)
    session.capture(f'recording-{theme}-region')
    session.key('w')
    session.capture(f'recording-{theme}-window')
    session.key('d')
    session.capture(f'recording-{theme}-display')
    logged(session, 'SHELL recording countdown=true', lambda: session.key('ret'))
    session.capture(f'recording-{theme}-countdown')
    session.check('nothing is recorded during the countdown', recordings.is_in('idle'))
    logged(session, 'SHELL recording countdown=false', lambda: session.key('esc'))
    time.sleep(1)
    session.check('Escape cancels the countdown', recordings.is_in('idle') and recordings.files() == before)

    without = pixels(session, f'recording-{theme}-before')
    picker(session)
    session.key('ctrl', 'a')
    session.wait('the countdown runs out by itself', lambda: recordings.is_in('recording'), 15)
    notify(session, 'A card')
    time.sleep(2.5)
    shown = pixels(session, f'recording-{theme}-mark')
    mark = differing(without, shown, (700, 2, 260, 24))
    session.check('the bar shows the mark', mark is not None and mark[2] > 60 and mark[3] > 10, str(mark))
    card = differing(without, shown, (820, 40, 440, 200))
    session.check('a notification card shows on the display', card is not None and card[2] > 200, str(card))
    cards, notices = told(session)
    carded(session, lambda: session.key('meta_l', 'sysrq'), f'a recording in {theme}')
    saved = pixels(session, f'recording-{theme}-card')
    seen = {pixel(saved, x, y) for x in range(CARD_PICTURE[0], CARD_PICTURE[0] + CARD_PICTURE[2], 2)
            for y in range(CARD_PICTURE[1], CARD_PICTURE[1] + CARD_PICTURE[3], 2)}
    session.check(f'the card shows a frame of the desktop in {theme}', len(seen) > 20, f'{len(seen)} colours')
    path = recordings.new_file(before, f'Super+Print stops and saves in {theme}')
    session.check('the card tells of the recording and no notification repeats it',
                  told(session) == (cards + 1, notices), str(told(session)))
    recordings.plays(path, f'the display in {theme}', SCREEN)
    _, _, rows = recordings.frame(path, f'recording-{theme}-frame', last=True)
    session.check('the recording has the bar without the mark',
                  share(rows, mark, pixel(rows, mark[0] + 1, mark[1] + 1)) > .98)
    session.check('the recording has no notification card', differing(without, rows, card) is None,
                  str(differing(without, rows, card)))
    session.wait('the mark clears', lambda: differing(
        without, pixels(session, f'recording-{theme}-after'), (mark[0], mark[1], mark[2], mark[3])) is None)
    session.capture(f'recording-{theme}-saved')
    return path, mark


def asked_through_the_bus(session, recordings):
    """A program that a thread has the person's bus start is refused as the thread is, and the person is not."""
    checks = void_base.boot_checks_mod
    cards_leave(session)
    before = recordings.files()
    try:
        out = session.run(checks.BUS_ASK_FROM_A_THREAD, timeout=150)
        session.check('a program the bus started for a thread is refused every request of the recorder',
                      checks.bus_started_program_refused(out), out)
        session.check('nothing is recorded for it', recordings.is_in('idle') and recordings.files() == before)
    finally:
        recordings.crowbar('discard', check=False)
        session.run(f'rm -f {recordings.home}/.local/share/dbus-1/services/{checks.BUS_ASK_NAME}.service '
                    f'{checks.BUS_ASK_PROGRAM} {checks.BUS_ASK_OUT} {checks.BUS_ASK_OUT}.tmp; '
                    f'! [ -d {checks.BUS_ASK_CGROUP} ] || rmdir {checks.BUS_ASK_CGROUP}')
    shown = session.shell_log().count('SHELL notification show')
    notify(session, 'Started by the bus')
    session.wait('the notification service, which the bus starts, still shows a card',
                 lambda: session.shell_log().count('SHELL notification show') > shown)
    cards_leave(session)
    recordings.crowbar('start')
    time.sleep(1.5)
    recordings.crowbar('stop')
    recordings.new_file(before, "the person's own crowbar record still saves a recording")
    cards_leave(session)


def with_stop(session, recordings, mark):
    before = recordings.files()
    recordings.crowbar('start')
    second = recordings.crowbar('start', check=False)
    session.check('a second start is refused and says why',
                  second.returncode != 0 and 'already running' in second.stdout + second.stderr)
    time.sleep(1.5)
    session.capture('recording-from-a-terminal')
    session.click(mark[0] + mark[2] - 24, mark[1] + mark[3] // 2)
    path = recordings.new_file(before, 'Stop on the mark saves a recording from a terminal')
    recordings.plays(path, 'a recording from a terminal', SCREEN)


def region(session, recordings):
    before = recordings.files()
    picker(session)
    screenshot.drag(session, (300, 300), (700, 540))
    session.capture('recording-region-drawn')
    session.key('ret')
    session.wait('the countdown shows', lambda: 'countdown=true' in session.shell_log().splitlines()[-1]
                 or recordings.is_in('recording'))
    session.key('ret')
    session.wait('Enter skips the countdown', lambda: recordings.is_in('recording'), 2.5)
    time.sleep(1.5)
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a region is saved')
    found = recordings.probe(path)
    session.check('the region has the size drawn', abs(found['width'] - 400) <= 2 and abs(found['height'] - 240) <= 2,
                  json.dumps(found))


def windows(session, recordings):
    """A covered window's recording holds that window alone, and closing it ends the recording."""
    below = session.probe_window('crowbar-probe copy recorded', COVERED, '/tmp/recorded.log')
    session.probe_window('crowbar-probe drop', ABOVE, '/tmp/above.log')
    session.capture('recording-window-covered')
    before = recordings.files()
    recordings.crowbar(f"start --window {below['address']} --no-pointer")
    time.sleep(2)
    session.run('pkill -f "crowbar-probe copy"')
    path = recordings.new_file(before, 'closing the window saves its recording')
    _, _, rows = recordings.frame(path, 'recording-window-frame')
    width, height = len(rows[0]) // 3, len(rows)
    session.check('a covered window is recorded alone',
                  share(rows, (4, 4, width - 8, height - 8), (0x2e, 0x7d, 0x32)) > .99)
    session.run('pkill -f "crowbar-probe drop"')
    session.wait('the window says why it ended', lambda: 'ending=WindowClosed' in session.shell_log())


def cost(session, recordings, seconds=10, *, camera=False):
    """What a recording of a window that keeps drawing takes from the guest's processors, without a camera
    or with one."""
    session.probe_window('crowbar-probe animate "Recorded animation"', ANIMATED, '/tmp/animate.log')
    before = recordings.files()
    if camera:
        recording_with_the_camera(session, recordings)
        time.sleep(1)
    else:
        recordings.crowbar('start')
    used = json.loads(session.python(
        'import json,time\n'
        'def used():\n'
        ' found={}\n'
        ' import glob\n'
        ' for path in glob.glob("/proc/[0-9]*/stat"):\n'
        '  try: text=open(path).read()\n'
        '  except OSError: continue\n'
        '  name=text[text.index("(")+1:text.rindex(")")]; row=text[text.rindex(")")+2:].split()\n'
        '  found[name]=found.get(name,0)+int(row[11])+int(row[12])\n'
        ' return found\n'
        f'a=used(); time.sleep({seconds}); b=used()\n'
        'names=("crowbar-recorde","ffmpeg","crowbar-composi","crowbaros-shell")\n'
        f'print(json.dumps({{n: round((b.get(n,0)-a.get(n,0))/{seconds},1) for n in names}}))'))
    session.key('meta_l', 'sysrq')
    what = 'a busy window with a camera' if camera else 'a busy window'
    path = recordings.new_file(before, f'{what} is recorded')
    seen = recordings.plays(path, f'a recording of {what}', SCREEN)
    session.check(f'{what} keeps the recording on time', seen >= seconds, f'{seen} s')
    tally, _ = last_tally(session)
    session.log(f'Percent of one processor while recording {what}: {json.dumps(used)}')
    session.log(tally)
    session.run('pkill -f "crowbar-probe animate"')


def last_tally(session):
    """What the recorder said of its last recording, and the seconds from one captured picture to the next."""
    line = [line for line in session.run(service_log('recorder')).splitlines() if 'Recorded ' in line][-1]
    frames, captured = map(int, re.search(r'Recorded (\d+) frames: (\d+) pictures captured', line).groups())
    return line, frames / 60 / max(1, captured)


CLIP = '/tmp/recording-clip.mkv'
SPEAKERS, MICROPHONE = 'recording-speakers', 'recording-microphone'
# Prints how many seconds after each flash of a recording its beep begins, when the microphone's tone
# is missing and for how many milliseconds, and the highest sample.
IN_STEP = """
import array, json, math, subprocess, sys
path = sys.argv[1]
def raw(*words):
    return subprocess.run(['ffmpeg', '-v', 'error', '-i', path, *words, '-'], capture_output=True, check=True).stdout
light = raw('-map', '0:v', '-vf', 'scale=1:1:flags=area,format=gray', '-f', 'rawvideo')
half = (min(light) + max(light)) / 2
flashes = [n / 60 for n in range(1, len(light)) if light[n - 1] < half <= light[n]]
sound = array.array('f', raw('-map', '0:a', '-ac', '2', '-ar', '48000', '-f', 'f32le'))[0::2]
def tone(start, length, hertz):
    part = sound[start:start + length]
    turn = 2 * math.pi * hertz / 48000
    along = sum(x * math.cos(turn * n) for n, x in enumerate(part))
    across = sum(x * math.sin(turn * n) for n, x in enumerate(part))
    return 2 * math.hypot(along, across) / max(1, len(part))
offsets = []
for flash in flashes:
    middle = int(flash * 48000)
    loud = [(at, tone(at, 240, 1000)) for at in range(max(0, middle - 9600), middle + 9600, 96)]
    most = max((level for _, level in loud), default=0)
    begins = next((at for at, level in loud if most > .05 and level > most / 2), None)
    if begins is not None:
        offsets.append((round(flash, 3), round((begins + 120) / 48000 - flash, 4)))
level = [tone(part * 480, 480, 2500) for part in range(len(sound) // 480)]
gaps, since = [], None
for part, loud in enumerate(level + [1]):
    if loud < .03 and since is None:
        since = part
    elif loud >= .03 and since is not None:
        gaps.append((since / 100, (part - since) * 10))
        since = None
print(json.dumps({'offsets': offsets, 'flashes': len(flashes), 'gaps': gaps, 'picture': len(light) / 60,
                  'sound': len(sound) / 48000, 'highest': round(max(map(abs, sound), default=0), 3)}))
"""


def person_runs(session, command, log='/dev/null'):
    """Start something of the person's that stays, with their PipeWire."""
    person, home = session.person()
    session.run(f'nohup chpst -u {person}:{person}:audio env HOME={home} XDG_RUNTIME_DIR=/run/user/1003 '
                f'{command} > {log} 2>&1 < /dev/null &')


def a_node(session, name, kind):
    person_runs(session, 'pw-cli -m create-node adapter ' + shlex.quote(
        f'{{ factory.name=support.null-audio-sink node.name={name} node.description={name} media.class={kind} '
        'object.linger=false audio.position=[FL FR] priority.session=3000 priority.driver=3000 }'))
    person, _ = session.person()
    session.wait(f'the guest has {name}', lambda: name in session.run(
        f'chpst -u {person} env XDG_RUNTIME_DIR=/run/user/1003 pw-cli ls Node'))


def clip(session, seconds):
    """Speakers, a microphone with a tone in it, and a video that flashes and beeps each second."""
    a_node(session, SPEAKERS, 'Audio/Sink')
    a_node(session, MICROPHONE, 'Audio/Source/Virtual')
    session.run("ffmpeg -v error -y -f lavfi -i \"color=c=black:s=640x480:r=60,"
                "drawbox=c=white:t=fill:enable='lt(mod(t,1),0.1)'\" -f lavfi -i "
                "\"aevalsrc='if(lt(mod(t,1),0.1),0.5*sin(2*PI*1000*t),0)':s=48000\" "
                f"-t {seconds} -c:v libx264 -preset ultrafast -c:a pcm_s16le {CLIP}; chmod 644 {CLIP}", timeout=600)
    session.run("ffmpeg -v error -y -f lavfi -i 'sine=2500:r=48000,volume=2' -t 300 -ac 2 /tmp/recording-tone.wav; "
                'chmod 644 /tmp/recording-tone.wav')
    # Unlinked at first, so that the tone is never heard from the speakers.
    person_runs(session, "pw-play -P '{ node.name=recording-tone node.autoconnect=false }' /tmp/recording-tone.wav")
    person, _ = session.person()
    link = f'chpst -u {person} env XDG_RUNTIME_DIR=/run/user/1003 pw-link'
    session.wait('the tone plays', lambda: 'recording-tone:output_FR' in session.run(f'{link} -o'))
    for side in ('FL', 'FR'):
        session.run(f'{link} recording-tone:output_{side} {MICROPHONE}:input_{side}')
    session.as_app(f'mpv --no-config --vo=wlshm --ao=pipewire --keep-open=yes --title=recording-clip --geometry=640x480 --no-osc {CLIP}',
                   '/tmp/recording-mpv.log')
    session.wait('the clip plays', lambda: next(
        (c for c in session.snapshot()['clients'] if c['title'] == 'recording-clip'), None))
    time.sleep(2)


def in_step(session, path):
    session.run(f'cat > /tmp/in_step.py <<\'END\'\n{IN_STEP}\nEND')
    found = json.loads(session.run(f'python3 /tmp/in_step.py {shlex.quote(path)}', timeout=900))
    session.log(json.dumps(found))
    return found


def listening(session, source):
    return session.guest.ssh(f'pgrep -f crowbar-recorder-{source}', check=False).returncode == 0


def menu(session, *keys):
    logged(session, 'SHELL recording menu=true', lambda: session.key('meta_l', 'shift', 'sysrq'))
    time.sleep(.3)
    for key in keys:
        session.key(key)


def sound(session, recordings):
    """Desktop sound and the microphone, a pause from the menu, a lost microphone, and Discard."""
    cards_leave(session)
    clip(session, 60)
    before = recordings.files()
    picker(session)
    session.key('v')
    session.capture('recording-sound-picker')
    session.key('ctrl', 'a')
    session.wait('the countdown shows', lambda: 'countdown=true' in session.shell_log().splitlines()[-1]
                 or recordings.is_in('recording'))
    session.key('ret')
    state = session.wait('both sources are recorded', lambda: next(
        (found for found in [recordings.status()] if found.get('microphone') == 'on' == found.get('desktop_sound')), None))
    session.check('a recording starts out unpaused', state['paused'] is False, json.dumps(state))
    time.sleep(4)
    session.capture('recording-sound-microphone-on')
    menu(session)
    session.capture('recording-sound-menu')
    logged(session, 'SHELL recording menu=false', lambda: [session.key('down'), session.key('ret')])
    paused = session.wait('the menu pauses by keyboard', lambda: next(
        (found for found in [recordings.status()] if found['paused']), None))
    session.check('no source is held while paused',
                  not listening(session, 'microphone') and not listening(session, 'desktop'))
    time.sleep(3)
    session.capture('recording-sound-paused')
    session.check('the time stands still while paused', recordings.status()['elapsed_ms'] == paused['elapsed_ms'])
    menu(session)
    session.capture('recording-sound-paused-menu')
    session.key('down')
    session.key('ret')
    session.wait('the menu resumes', lambda: not recordings.status()['paused'])
    time.sleep(4)
    session.run(f"pkill -f '[n]ode.name={MICROPHONE}'")
    session.wait('the recording says its microphone is lost', lambda: recordings.status()['microphone'] == 'lost')
    session.wait('and goes on', lambda: recordings.is_in('recording'))
    session.wait('a notification says which source was lost',
                 lambda: 'app="Screen recording"' in session.shell_log().split('menu=false')[-1])
    menu(session)
    session.capture('recording-sound-microphone-lost')
    session.key('esc')
    time.sleep(3)
    length = recordings.status()['elapsed_ms'] / 1000
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a recording with sound is saved', timeout=60)
    recordings.plays(path, 'a recording with sound', SCREEN)
    found = in_step(session, path)
    late = sorted(offset for _, offset in found['offsets'])
    session.check('each flash has its beep', len(late) >= found['flashes'] - 3 >= 8, f"{len(late)} of {found['flashes']}")
    middle = late[len(late) // 2]
    tally, capture = last_tally(session)
    session.log(tally)
    # A change can wait for the capture under way and then for its own.
    most = min(.08, max(.04, 2 * capture))
    session.check('sound is usually within 40 ms of the picture, or two captures up to 80 ms where those take longer',
                  -most < middle < .04, f'{middle} s, with a capture each {capture:.4f} s')
    halves = [sorted(offset for flash, offset in found['offsets'] if (flash < length / 2) == first) for first in (True, False)]
    before_pause, after = (half[len(half) // 2] for half in halves)
    session.check('a pause moves neither against the other', abs(before_pause - after) < .02, f'{before_pause} and {after} s')
    session.check('the pause is in neither', abs(found['picture'] - length) < 1 and abs(found['sound'] - found['picture']) < .1,
                  f"{found['picture']} and {found['sound']} of {length}")
    session.log('The microphone is missing at, for ms: ' + json.dumps(found['gaps']))
    missing = [ms for at, ms in found['gaps'] if at > .5 and at + ms / 1000 < found['sound'] - .2]
    session.check('the microphone is gone at the end', bool(found['gaps']), str(found['gaps']))
    lost = found['gaps'][-1][0]
    session.check('the microphone is in the recording but for moments', lost > 8 and sum(missing) < 1500,
                  f'{missing}, and from {lost} s')
    session.check('and not once it is lost', found['gaps'][-1][0] + found['gaps'][-1][1] / 1000 > found['sound'] - .1
                  and found['gaps'][-1][1] > 500, str(found['gaps'][-1]))
    session.check('nothing clips', found['highest'] < 1, str(found['highest']))
    discard(session, recordings)
    session.run("pkill -x mpv; pkill -f '[n]ode.name=recording-' || true")


def discard(session, recordings):
    before = recordings.files()
    before_told = told(session)
    trash = f'{recordings.home}/.local/share/Trash/files'
    trashed = set(session.run(f'ls -A {trash} 2>/dev/null || true').split())
    recordings.crowbar('start')
    time.sleep(1.5)
    menu(session)
    logged(session, 'SHELL recording menu=false', lambda: [session.key('up'), session.key('ret')])
    recordings.wait_for('idle', 'Discard ends the recording')
    session.capture('recording-discarded')
    now = set(session.run(f'ls -A {trash}').split())
    session.check('a discarded recording is in the Trash and not in its folder',
                  recordings.files() == before and len(now - trashed) == 1, str(sorted(now - trashed)))
    time.sleep(1)
    session.check('a discarded recording has no card and no notification', told(session) == before_told, str(told(session)))


CAMERA, SECOND = 'Lab Camera', 'Second Camera'
ORANGE, VIOLET = (255, 128, 0), (128, 0, 255)


# The one picture OpenCode keeps of what its tools gave, as base64.
PICTURE_GIVEN = r"""
import os, pwd, re, sqlite3
kept = sqlite3.connect(pwd.getpwuid(os.getuid()).pw_dir + '/.local/share/opencode/opencode.db')
tables = [name for name, in kept.execute("select name from sqlite_master where type = 'table'")]
rows = (str(value) for table in tables for row in kept.execute(f'select * from "{table}"') for value in row)
pictures = {found for row in rows for found in re.findall('iVBORw0KGgo[A-Za-z0-9+/=]+', row)}
assert len(pictures) == 1, len(pictures)
print(pictures.pop())
"""


class Bubble:
    """The camera's round picture in a picture of the display or in a frame of a recording. The camera sees
    orange on its left and violet on its right, and the person sees that mirrored."""

    def __init__(self, rows):
        near = {level: bytes(abs(value - level) <= 40 for value in range(256)) for level in (0, 128, 255)}
        self.area = 0
        self.box = None
        middles = {'orange': [], 'violet': []}
        for y, row in enumerate(rows):
            channels = [bytes(row[channel::3]) for channel in range(3)]
            for name, colour in (('orange', ORANGE), ('violet', VIOLET)):
                masks = [int.from_bytes(channel.translate(near[level])) for channel, level in zip(channels, colour)]
                found = (masks[0] & masks[1] & masks[2]).to_bytes(len(channels[0]))
                count = found.count(1)
                if count:
                    first, last = found.find(1), found.rfind(1) + 1
                    self.area += count
                    middles[name].append((first + last) / 2)
                    left, top, right, _ = self.box or (first, y, last, y)
                    self.box = (min(left, first), top, max(right, last), y + 1)
        self.middle = {name: sum(found) / len(found) for name, found in middles.items() if found}

    @property
    def orange_is_left(self):
        return self.middle['orange'] < self.middle['violet']

    def is_one_disc(self):
        """Whether all of it is one circle. A second bubble anywhere would make its bounds too large for
        what they hold."""
        if not self.box:
            return False
        left, top, right, bottom = self.box
        across, down = right - left, bottom - top
        return abs(across - down) <= 3 and abs(self.area / (math.pi / 4 * across * down) - 1) < .06

    def is_at(self, box, off=(0, 0)):
        return bool(self.box) and all(abs(a - b - off[index % 2]) <= 3 for index, (a, b) in enumerate(zip(self.box, box)))


def bubble_on_display(session, name):
    return Bubble(pixels(session, name))


def bubble_in(session, recordings, path, at, name):
    encoded = session.guest.ssh(f'ffmpeg -v error -ss {at} -i {shlex.quote(path)} -frames:v 1 -f image2pipe -c:v png - | base64 -w0',
                                timeout=60).stdout
    picture = session.work / f'{name}.png'
    picture.write_bytes(base64.b64decode(encoded))
    return Bubble(guest.png_pixels(picture)[2])


def plug(session, name, port, *more):
    """Plug in a camera that is a program, and wait for its node."""
    session.run(f'nohup python3 /tmp/usb_camera.py {shlex.quote(name)} {port} {" ".join(more)} '
                f'> /tmp/camera-{port}.log 2>&1 < /dev/null &')
    session.wait(f'{name} is plugged in', lambda: session.guest.ssh(
        f"grep -ls '^{name}' /sys/class/video4linux/video*/name", check=False).stdout.strip())


def unplug(session, name):
    session.run(f"pkill -f '[u]sb_camera.py {name}'")


def is_on(session, port=0):
    """Whether the camera itself is asked for pictures, which is when its light is on."""
    return session.run(f'grep -E " (on|off)$" /tmp/camera-{port}.log | tail -1 || true').strip().endswith(' on')


def seconds(recordings):
    return recordings.status()['elapsed_ms'] / 1000


def steady(session, recordings, name):
    """The bubble on the display while nothing moves it, and when in the recording that was."""
    time.sleep(.8)
    before = seconds(recordings)
    seen = bubble_on_display(session, name)
    at = (before + seconds(recordings)) / 2
    time.sleep(.8)
    session.check(f'{name}: the person sees themselves once, round and mirrored',
                  seen.is_one_disc() and not seen.orange_is_left, f'{seen.box}, {seen.area} pixels')
    return seen, at


def compare(session, recordings, path, seen, off=(0, 0)):
    """Each place the bubble had on the display, beside the frame of the recording from then."""
    for name, (shown, at) in seen.items():
        found = bubble_in(session, recordings, path, at, f'{name}-frame')
        session.check(f'{name}: it is in the video once, where it was on the display, and not mirrored',
                      found.is_one_disc() and found.orange_is_left and found.is_at(shown.box, off),
                      f'{found.box} at {at:.2f} s, and {shown.box} on the display')


def camera_plugged_in(session):
    script = (void_base.HERE / 'checks/usb_camera.py').read_text()
    session.run(f"cat > /tmp/usb_camera.py <<'END'\n{script}\nEND")
    session.run('mkdir -p /tmp/camera; ffmpeg -v error -nostdin -y -f lavfi -i "color=c=0xff8000:s=1280x720,'
                'drawbox=x=640:w=640:h=720:c=0x8000ff:t=fill" -frames:v 1 -q:v 2 -pix_fmt yuvj444p /tmp/camera/1.jpg')
    plug(session, CAMERA, 0, '/tmp/camera')


def camera(session, recordings):
    """The person in a recording of the display: the picker, the count, moves, a pause, a lost camera."""
    cards_leave(session)
    picker(session)
    without = pixels(session, 'recording-camera-none')
    session.key('esc')
    camera_plugged_in(session)
    picker(session)
    one = pixels(session, 'recording-camera-one')
    session.check('the picker has a switch for a camera once there is one', differing(without, one, (100, 860, 1080, 90)) is not None)
    session.key('esc')
    plug(session, SECOND, 1, '--plain')
    picker(session)
    session.key('shift', 'b')
    time.sleep(.4)
    session.capture('recording-camera-choice')
    session.key('esc')
    session.key('b')
    session.capture('recording-camera-switched-on')
    before = recordings.files()
    session.key('ctrl', 'a')
    count = []
    counting = True
    while len(count) < 12 and counting:
        name = f'recording-camera-count-{len(count)}'
        session.capture(name)
        counting = recordings.is_in('idle')
        count.append((name, counting and is_on(session)))
    session.check('the person sees themselves before the countdown is over', any(
        counts and Bubble(guest.png_pixels(session.work / f'{name}.png')[2]).is_one_disc() for name, counts in count), str(count))
    session.wait('the countdown runs out', lambda: recordings.is_in('recording'), 15)
    session.check('the camera chosen is the one in use', is_on(session) and not is_on(session, 1))
    session.wait('the recording says the camera is on', lambda: recordings.status()['camera'] == 'on')
    seen = {'recording-camera-corner': steady(session, recordings, 'recording-camera-corner')}
    menu(session)
    session.capture('recording-camera-menu')
    for _ in range(4):
        session.key('down')
    session.key('ret')
    time.sleep(.3)
    for _ in range(3):
        session.key('shift', 'left')
    session.key('shift', 'up')
    for _ in range(3):
        session.key('minus')
    session.capture('recording-camera-keys')
    session.key('ret')
    session.qmp.pointer(.02, .5)
    seen['recording-camera-by-keyboard'] = steady(session, recordings, 'recording-camera-by-keyboard')
    left, top, right, bottom = seen['recording-camera-by-keyboard'][0].box
    middle = ((left + right) // 2, (top + bottom) // 2)
    steady_drag(session, middle, (300, 420))
    session.qmp.pointer(.02, .5)
    seen['recording-camera-by-pointer'] = steady(session, recordings, 'recording-camera-by-pointer')
    left, top, right, bottom = seen['recording-camera-by-pointer'][0].box
    session.check('a drag takes it as far as the pointer went', abs((left + right) / 2 - 300) <= 2 and abs((top + bottom) / 2 - 420) <= 2,
                  str(seen['recording-camera-by-pointer'][0].box))
    screenshot.drag(session, ((left + right) // 2, bottom - 4), ((left + right) // 2, bottom + 60))
    session.qmp.pointer(.02, .5)
    seen['recording-camera-larger'] = steady(session, recordings, 'recording-camera-larger')
    larger = seen['recording-camera-larger'][0].box
    session.check('its edge makes it larger', larger[2] - larger[0] > right - left + 90, str(larger))
    menu(session, 'down', 'ret')
    session.wait('the recording pauses', lambda: recordings.status()['paused'])
    session.check('a pause lets go of the camera', not is_on(session))
    session.check('and the person sees themselves no more', not bubble_on_display(session, 'recording-camera-paused').box)
    menu(session, 'down', 'ret')
    session.wait('the recording goes on', lambda: not recordings.status()['paused'])
    session.wait('and the person is back', lambda: bubble_on_display(session, 'recording-camera-resumed').is_one_disc(), 10)
    seen['recording-camera-after-a-pause'] = steady(session, recordings, 'recording-camera-after-a-pause')
    unplug(session, CAMERA)
    session.wait('the recording says its camera is lost', lambda: recordings.status()['camera'] == 'lost')
    session.wait('a notification says so', lambda: 'app="Screen recording"' in session.shell_log().split('menu=false')[-1])
    session.check('the bubble goes', not bubble_on_display(session, 'recording-camera-lost').box)
    menu(session)
    session.capture('recording-camera-lost-menu')
    session.key('esc')
    gone = seconds(recordings) - .2
    time.sleep(1.5)
    session.check('and the recording goes on', recordings.is_in('recording') and seconds(recordings) > gone + 1)
    plug(session, CAMERA, 0, '/tmp/camera')
    menu(session, 'down', 'down', 'down', 'ret', 'esc')
    session.wait('the menu turns the camera on again', lambda: is_on(session))
    seen['recording-camera-tried-again'] = steady(session, recordings, 'recording-camera-tried-again')
    menu(session, 'down', 'down', 'down', 'ret', 'esc')
    session.wait('the menu turns it off', lambda: recordings.status()['camera'] == 'off')
    session.check('and it is let go of', not is_on(session))
    off = seconds(recordings) + .4
    time.sleep(1)
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a recording with a camera is saved', timeout=60)
    recordings.plays(path, 'a recording with a camera', SCREEN)
    compare(session, recordings, path, seen)
    for name, at in (('recording-camera-none-once-lost', gone), ('recording-camera-none-once-off', off)):
        found = bubble_in(session, recordings, path, at, name)
        session.check(f'{name}: the video has no bubble', not found.box, str(found.box))
    session.log(last_tally(session)[0])
    unplug(session, SECOND)


def steady_drag(session, start, end):
    """Drags the bubble, and sees it under the pointer at each step."""
    session.qmp.pointer(start[0] / 1280, start[1] / 960)
    session.button(True)
    away = []
    try:
        for step in range(1, 9):
            x, y = (round(a + (b - a) * step / 8) for a, b in zip(start, end))
            session.qmp.pointer(x / 1280, y / 960)
            box = bubble_on_display(session, f'recording-camera-drag-{step}').box
            away.append(max(abs((box[0] + box[2]) / 2 - x), abs((box[1] + box[3]) / 2 - y)))
    finally:
        session.button(False)
    session.check('the bubble is under the pointer at each step of a drag', max(away) <= 3, str(away))


def camera_in_a_region(session, recordings):
    before = recordings.files()
    session.key('meta_l', 'sysrq')
    session.wait('the picker opens', lambda: 'picker=true' in session.shell_log().splitlines()[-1])
    time.sleep(.4)
    session.key('b')
    screenshot.drag(session, (200, 200), (840, 560))
    session.key('ret')
    session.wait('the region is recorded', lambda: recordings.is_in('recording'), 15)
    session.wait('with the camera', lambda: recordings.status()['camera'] == 'on')
    seen = {'recording-camera-region': steady(session, recordings, 'recording-camera-region')}
    left, top, right, bottom = seen['recording-camera-region'][0].box
    session.check('the bubble is inside the region', left >= 200 and top >= 200 and right <= 840 and bottom <= 560,
                  str((left, top, right, bottom)))
    screenshot.drag(session, ((left + right) // 2, (top + bottom) // 2), (5, 5))
    session.qmp.pointer(.02, .9)
    seen['recording-camera-region-edge'] = steady(session, recordings, 'recording-camera-region-edge')
    session.check('and does not leave it', seen['recording-camera-region-edge'][0].is_at((200, 200, 200 + right - left, 200 + bottom - top)),
                  str(seen['recording-camera-region-edge'][0].box))
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a region with a camera is saved')
    compare(session, recordings, path, seen, (-200, -200))


def camera_in_a_window(session, recordings):
    """A window that moves and takes another size while it is recorded. One that is smaller than the video
    is in the middle of it."""
    session.probe_window('crowbar-probe copy filmed', COVERED, '/tmp/filmed.log')
    session.key('meta_l', 'f')
    session.key('meta_l', 'f')
    before = recordings.files()
    session.qmp.pointer(.5, .5)
    picker(session)
    session.key('b')
    session.key('w')
    session.key('ret')
    session.wait('the window is recorded', lambda: recordings.is_in('recording'), 15)
    session.wait('with the camera', lambda: recordings.status()['camera'] == 'on')
    seen, windows_at = {}, {}

    def look(name):
        seen[name] = steady(session, recordings, name)
        windows_at[name] = window_bounds(session)

    look('recording-camera-window')
    left, top, width, height = windows_at['recording-camera-window']
    grip = (left + width // 2, top + height // 2)
    with_super(session, 'left', grip, (grip[0] + 90, grip[1] + 60))
    look('recording-camera-window-moved')
    left, top, width, height = windows_at['recording-camera-window-moved']
    corner = (left + width - 30, top + height - 30)
    with_super(session, 'right', corner, (corner[0] - 160, corner[1] - 120))
    look('recording-camera-window-resized')
    session.check('the window moved and then took another size',
                  windows_at['recording-camera-window'][:2] != windows_at['recording-camera-window-moved'][:2]
                  and windows_at['recording-camera-window-moved'][2:] != windows_at['recording-camera-window-resized'][2:], str(windows_at))
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a window with a camera is saved')
    video = recordings.probe(path)
    for name, (shown, at) in seen.items():
        left, top, width, height = windows_at[name]
        off = ((video['width'] - width) // 2 - left, (video['height'] - height) // 2 - top)
        compare(session, recordings, path, {name: (shown, at)}, off)
    session.run('pkill -f "crowbar-probe copy"')


def window_bounds(session):
    """Where Fulcrum has the topmost window on the display."""
    reply = session.ask_framed('/run/crowbar-trusted/compositor/control', '{"op":"prepare_screenshot"}', user='crowbar-shell')
    return reply['windows'][0]


def with_super(session, button, start, end):
    session.qmp.pointer(start[0] / 1280, start[1] / 960)
    session.qmp.key('meta_l', True)

    def press(down):
        session.qmp.command('input-send-event', events=[{'type': 'btn', 'data': {'down': down, 'button': button}}])

    press(True)
    try:
        for step in range(1, 5):
            session.qmp.pointer(*((a + (b - a) * step / 4) / whole for a, b, whole in zip(start, end, SCREEN)))
    finally:
        press(False)
        session.qmp.key('meta_l', False)
    session.qmp.pointer(.02, .9)


def camera_let_go(session, recordings):
    """A lock in the countdown, a lock in a recording, and a recorder that is killed."""
    before = recordings.files()
    picker(session)
    session.key('b')
    session.key('ctrl', 'a')
    session.wait('the camera is on in the countdown', lambda: is_on(session), 3)
    session.check('nothing is recorded yet', recordings.is_in('idle'))
    locked_with_the_camera(session, 'the countdown')
    session.check('and there is no recording', recordings.is_in('idle') and recordings.files() == before)
    recording_with_the_camera(session, recordings)
    locked_with_the_camera(session, 'a recording')
    recordings.new_file(before, 'a lock saves the recording with the camera')
    before = recordings.files()
    recording_with_the_camera(session, recordings)
    session.run('pkill -KILL -x crowbar-recorde')
    session.wait('a killed recorder lets go of the camera', lambda: not is_on(session), 3)
    # The card's small picture of the recording has the bubble too, in far fewer pixels than the smallest one.
    session.wait('and nobody sees themselves', lambda: bubble_on_display(session, 'recording-camera-killed').area < 1000, 5)
    recordings.new_file(before, 'the next recorder keeps the recording with the camera')


def camera_in_use(session, recordings):
    """A camera that another program has is said to be in use, and the recording goes on without it."""
    cards_leave(session)
    session.run("nohup ffmpeg -v error -nostdin -f v4l2 -i \"$(grep -ls '^Lab Camera' /sys/class/video4linux/video*/name "
                "| head -1 | sed 's|.*/\\(video[0-9]*\\)/name|/dev/\\1|')\" -f null - > /tmp/taken.log 2>&1 < /dev/null &")
    session.wait('another program has the camera', lambda: is_on(session))
    before = recordings.files()
    cards = session.shell_log().count('SHELL notification show')
    picker(session)
    session.key('b')
    session.key('ctrl', 'a')
    session.wait('the recording goes on without it', lambda: recordings.status().get('camera') == 'lost', 15)
    session.check('a notification says why', session.shell_log().count('SHELL notification show') > cards)
    session.capture('recording-camera-in-use')
    session.check('the person does not see themselves', not bubble_on_display(session, 'recording-camera-not-shown').box)
    session.key('meta_l', 'sysrq')
    recordings.new_file(before, 'a recording whose camera was in use is saved')
    session.run("pkill -f 'nostdin -f [v]4l2 -i'")
    session.wait('the other program lets go of the camera', lambda: not is_on(session))


def recording_with_the_camera(session, recordings):
    session.wait('the recorder is there', lambda: recordings.is_in('idle'))
    picker(session)
    session.key('b')
    session.key('ctrl', 'a')
    session.wait('the countdown shows', lambda: 'countdown=true' in session.shell_log()[-400:] or recordings.is_in('recording'))
    session.key('ret')
    session.wait('the camera is recorded', lambda: recordings.status().get('camera') == 'on' and is_on(session), 15)


def locked_with_the_camera(session, what):
    """By the time the lock screen is seen, the camera's own log says that it was let go of."""
    session.lock()
    session.wait('the lock screen hides the desktop', session.lock_screen_shown)
    session.check(f'a lock in {what} lets go of the camera', not is_on(session))
    session.capture(f'recording-camera-locked-{what.split()[-1]}')
    session.unlock()
    session.wait('unlock after the camera', lambda: not session.snapshot().get('locked'))
    time.sleep(.5)


def camera_in_the_theme(session, recordings, theme):
    """The camera's own surfaces, for a person to look at in another theme."""
    cards_leave(session)
    camera_plugged_in(session)
    before = recordings.files()
    picker(session)
    session.key('b')
    session.capture(f'recording-{theme}-camera-picker')
    session.key('ctrl', 'a')
    session.wait(f'the camera is on in {theme}', lambda: is_on(session), 3)
    time.sleep(.6)
    session.capture(f'recording-{theme}-camera-count')
    session.wait('the countdown runs out', lambda: recordings.is_in('recording'), 15)
    seen = {f'recording-{theme}-camera': steady(session, recordings, f'recording-{theme}-camera')}
    menu(session)
    session.capture(f'recording-{theme}-camera-menu')
    for _ in range(4):
        session.key('down')
    session.key('ret')
    time.sleep(.3)
    session.capture(f'recording-{theme}-camera-keys')
    unplug(session, CAMERA)
    session.wait('the recording says its camera is lost', lambda: recordings.status()['camera'] == 'lost')
    time.sleep(.6)
    session.capture(f'recording-{theme}-camera-lost')
    session.key('esc')
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, f'a recording with a camera in {theme} is saved', timeout=60)
    compare(session, recordings, path, seen)


def camera_that_is_slow(session, recordings):
    """A camera that answers nobody for a while: the count waits for it with its sign up, Enter skips the wait,
    and the camera joins the recording."""
    def stands_still(still):
        session.run(f"pkill -{'STOP' if still else 'CONT'} -f '[u]sb_camera.py {CAMERA}'")

    cards_leave(session)
    before = recordings.files()
    nothing = pixels(session, 'recording-camera-slow-before')
    signs = (700, 2, 260, 20)
    picker(session)
    session.key('b')
    stands_still(True)
    try:
        session.key('ctrl', 'a')
        time.sleep(3.4)
        idle = recordings.is_in('idle')
        session.capture('recording-camera-slow-waits')
        session.key('ret')
        session.wait('Enter starts the recording without it', lambda: recordings.is_in('recording'), 3)
        session.capture('recording-camera-slow-begun')
    finally:
        stands_still(False)
    waits, begun = (guest.png_pixels(session.work / f'recording-camera-slow-{name}.png')[2] for name in ('waits', 'begun'))
    session.check('the count is over and nothing is recorded', idle)
    session.check('the sign is up while the camera opens', differing(nothing, waits, signs) is not None)
    session.check('nobody is seen yet', not Bubble(begun).box)
    session.wait('the camera joins the recording', lambda: bubble_on_display(session, 'recording-camera-slow-joins').is_one_disc(), 15)
    session.key('meta_l', 'sysrq')
    recordings.new_file(before, 'a recording whose camera was slow is saved')


def camera_and_a_shell_that_stands_still(session, recordings):
    """A shell that draws nothing more loses the camera, and a pause that ends meanwhile opens none."""
    def times_on():
        return int(session.run("grep -c ' on$' /tmp/camera-0.log || true"))

    def shell(signal):
        session.run(f'pkill -{signal} -x crowbaros-shell')

    cards_leave(session)
    before = recordings.files()
    recording_with_the_camera(session, recordings)
    time.sleep(.5)
    shell('STOP')
    try:
        session.wait('the camera is let go of', lambda: not is_on(session), 10)
        session.check('and the recording goes on', recordings.is_in('recording'))
    finally:
        shell('CONT')
    session.wait('the recording says that it is lost', lambda: recordings.status()['camera'] == 'lost')
    session.wait('nobody sees themselves', lambda: not bubble_on_display(session, 'recording-camera-shell-stood').box)
    menu(session, 'down', 'down', 'down', 'ret', 'esc')
    session.wait('the menu turns the camera on again', lambda: is_on(session))
    recordings.crowbar('pause')
    session.wait('a pause lets go of it', lambda: not is_on(session))
    opened = times_on()
    shell('STOP')
    try:
        recordings.crowbar('resume')
        session.wait('the camera is lost', lambda: recordings.status()['camera'] == 'lost', 6)
        session.check('it was not opened with no sign', times_on() == opened, f'{times_on()} times, and {opened} before')
    finally:
        shell('CONT')
    session.key('meta_l', 'sysrq')
    recordings.new_file(before, 'a recording whose shell stood still is saved')


def camera_under_the_mark(session, recordings, mark):
    """The bubble may be dragged onto the mark, which stays in sight and takes its clicks."""
    cards_leave(session)
    before = recordings.files()
    recording_with_the_camera(session, recordings)
    seen, _ = steady(session, recordings, 'recording-camera-before-the-mark')
    left, top, right, bottom = seen.box
    stop = (mark[0] + mark[2] - 24, mark[1] + mark[3] // 2)
    session.qmp.pointer((left + right) / 2 / 1280, (top + bottom) / 2 / 960)
    session.button(True)
    for step in range(1, 9):
        session.qmp.pointer(((left + right) / 2 * (8 - step) + stop[0] * step) / 8 / 1280,
                            ((top + bottom) / 2 * (8 - step) + 60 * step) / 8 / 960)
        time.sleep(.05)
    session.button(False)
    session.qmp.pointer(.02, .5)
    time.sleep(.5)
    under = bubble_on_display(session, 'recording-camera-under-the-mark')
    session.check('the bubble is where the mark is', under.box[1] <= 24 and under.box[0] < mark[0] + mark[2] / 2 < under.box[2], str(under.box))
    session.click(*stop)
    recordings.new_file(before, 'Stop works through the bubble')


def camera_on_a_display_that_changes(session, recordings):
    """The display's scale goes up while it is recorded, and the bubble stays on it and in its place in the video."""
    cards_leave(session)
    before = recordings.files()
    display = compact_notifications.output(session)
    settings = {name: display[name] for name in ('name', 'width', 'height', 'refresh', 'x', 'y', 'scale')}
    recording_with_the_camera(session, recordings)
    seen = {'recording-camera-at-100': steady(session, recordings, 'recording-camera-at-100')}
    compact_notifications.configure(session, {**settings, 'scale': 180})
    try:
        session.wait('the bubble is larger with all else', lambda: Bubble(
            pixels(session, 'recording-camera-scales')).area > 1.8 * seen['recording-camera-at-100'][0].area)
        seen['recording-camera-at-150'] = steady(session, recordings, 'recording-camera-at-150')
        session.key('meta_l', 'sysrq')
        path = recordings.new_file(before, 'a recording whose display changed is saved', timeout=60)
    finally:
        compact_notifications.configure(session, settings)
    compare(session, recordings, path, seen)
    time.sleep(1)


def camera_on_a_narrow_display(session, recordings):
    """The countdown on a display too narrow for its words, for a person to look at."""
    cards_leave(session)
    display = compact_notifications.output(session)
    settings = {name: display[name] for name in ('name', 'width', 'height', 'refresh', 'x', 'y', 'scale')}
    small = next(mode for mode in display['modes'] if (mode['width'], mode['height']) == (640, 480))
    compact_notifications.configure(session, {**settings, **small, 'scale': 240})
    time.sleep(1.5)
    try:
        picker(session)
        session.key('b')
        session.run(f"pkill -STOP -f '[u]sb_camera.py {CAMERA}'")
        session.key('ctrl', 'a')
        time.sleep(1.2)
        session.capture('recording-camera-narrow-count')
        time.sleep(2.4)
        session.check('it waits for the camera', recordings.is_in('idle'))
        session.capture('recording-camera-narrow-waits')
        session.key('esc')
    finally:
        session.run(f"pkill -CONT -f '[u]sb_camera.py {CAMERA}'")
        compact_notifications.configure(session, settings)
    time.sleep(1.5)


# A root helper that holds one ask of a thread's open for ten seconds.
THREADS_ASK = r"""
import json, socket, struct, time
s = socket.socket(socket.AF_UNIX); s.connect('/run/crowbar-trusted/root-helper/compositor')
def send(message):
    words = json.dumps(message).encode(); s.sendall(struct.pack('>I', len(words)) + words)
send({'version': 2})
s.recv(struct.unpack('>I', s.recv(4, socket.MSG_WAITALL))[0], socket.MSG_WAITALL)
send({'op': 'ask', 'id': 'beside-the-camera', 'caller': 'thread', 'thread': 't-0123456789ab', 'act': {
    'title': 'Install software', 'rows': [{'label': 'Packages', 'value': 'ripgrep', 'machine': True}]}})
time.sleep(10)
"""


def drawer_edge(session):
    """How far from the left the open drawer begins."""
    return next((control['x'] for control in session.agent_view()['controls'] if control['id'] == 'resize'), None)


def camera_beside_the_drawer(session, recordings):
    """The usual width, a region that the drawer lies over, and a width the person chose."""
    beside_the_drawer(session, recordings, 'usual')
    beside_the_drawer(session, recordings, 'usual-region', region=((500, 200), (1100, 700)))
    beside_the_drawer(session, recordings, 'chosen', wider=4)


def beside_the_drawer(session, recordings, name, region=None, wider=0):
    """With the drawer open from before, the person sees all of themselves beside it, and the bubble stays
    there once the drawer goes."""
    name = f'recording-camera-beside-drawer-{name}'
    cards_leave(session)
    session.key(*AGENT_SUMMON)
    usual = session.wait('the drawer opens', lambda: session.agent_view()['drawer_up'] and drawer_edge(session))
    for _ in range(wider):
        session.key('ctrl', 'alt', 'left')
    session.wait('the drawer has its width', lambda: drawer_edge(session) <= usual - 40 * wider)
    time.sleep(.5)
    edge = drawer_edge(session)
    before = recordings.files()
    picker(session)
    session.key('b')
    if region:
        screenshot.drag(session, *region)
        session.key('ret')
    else:
        session.key('ctrl', 'a')
    session.wait('the person sees all of themselves beside the drawer',
                 lambda: bubble_on_display(session, f'{name}-count').is_one_disc(), 10)
    session.wait('the camera is recorded', lambda: recordings.status().get('camera') == 'on', 15)
    session.check('the drawer is open still', session.agent_view()['drawer_up'] and drawer_edge(session) == edge)
    seen = {name: steady(session, recordings, name)}
    box = seen[name][0].box
    lowest = region[1][1] if region else SCREEN[1]
    session.check('the bubble is in the corner that the drawer leaves clear',
                  abs(edge - box[2] - 24) <= 3 and abs(lowest - box[3] - 24) <= 3, f'{box} beside {edge}')
    for _ in range(wider):
        session.key('ctrl', 'alt', 'right')
    session.wait('the drawer has its usual width', lambda: drawer_edge(session) == usual)
    session.key(*AGENT_SUMMON)
    session.wait('the drawer closes', lambda: not session.agent_view()['drawer_up'])
    seen[f'{name}-gone'] = steady(session, recordings, f'{name}-gone')
    session.check('the bubble stays when the drawer changes its width and goes', seen[f'{name}-gone'][0].is_at(box),
                  str(seen[f'{name}-gone'][0].box))
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a recording beside the drawer is saved', timeout=60)
    compare(session, recordings, path, seen, tuple(-at for at in region[0]) if region else (0, 0))


def camera_beside_a_threads_ask(session, recordings):
    """With the drawer open over the bubble, an ask of a thread's shows on it."""
    cards_leave(session)
    before = recordings.files()
    recording_with_the_camera(session, recordings)
    seen, _ = steady(session, recordings, 'recording-camera-before-an-ask')
    session.key(*AGENT_SUMMON)
    session.wait('the drawer opens', lambda: session.agent_view()['drawer_up'])
    time.sleep(1)
    drawer = pixels(session, 'recording-camera-drawer')
    session.check('the drawer is where the bubble was', not Bubble(drawer).box and seen.box[0] > 854)
    session.run(f'nohup python3 -c {shlex.quote(THREADS_ASK)} > /tmp/threads-ask.log 2>&1 < /dev/null &')

    def ask_shows(name='recording-camera-ask'):
        changed = differing(drawer, pixels(session, name), (860, 40, 410, 900))
        return changed is not None and changed[2] > 250 and changed[3] > 120

    session.wait('the ask shows on the drawer', ask_shows, 6)
    session.wait('the ask goes with who asked', lambda: not ask_shows('recording-camera-ask-gone'), 15)
    session.key(*AGENT_SUMMON)
    session.wait('the drawer closes', lambda: not session.agent_view()['drawer_up'])
    session.key('meta_l', 'sysrq')
    recordings.new_file(before, 'a recording with an ask beside it is saved')


def camera_kept_from_a_thread(session, recordings):
    """A thread the display is shared with is given the desktop and not the camera's preview."""
    look = 'Look at the display'
    rules = [{'match': look, 'tool_call': {'name': 'crowbar_capture_display', 'arguments': {'name': 'Virtual-1'}},
              'after_tool': 'I looked at it.'}]
    cards_leave(session)
    with StubModelSession(session, seed_clipboard=False, rules=rules) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the Agent reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False, allow_spare=True, images=True)
        stub.refresh_lever_models()
        session.wait('the scripted Model can be sent to', lambda: stub.control(session.agent_view(), 'send'))
        session.key(*AGENT_SUMMON)
        session.wait('the drawer closes', lambda: not session.agent_view()['drawer_up'])
        before = recordings.files()
        recording_with_the_camera(session, recordings)
        time.sleep(.8)
        session.check('the person sees themselves', bubble_on_display(session, 'recording-camera-not-shared').is_one_disc())
        session.key(*AGENT_SUMMON)
        session.wait('the drawer opens', lambda: session.agent_view()['drawer_up'])
        session.type(look)
        session.key('ret')
        def asked_for():
            asks = [ask for turn in session.agent_view()['state']['turns'] for ask in turn.get('share_requests', [])]
            return next((ask for ask in asks if ask['state'] == 'waiting'), None)

        ask = session.wait('the thread asks for the display', asked_for, timeout=45)
        session.check('it asks for the display alone', (ask['kind'], ask['target']) == ('display', 'Virtual-1'), str(ask))
        time.sleep(1)
        session.capture('recording-camera-share-asked')
        stub.click_control(f"share-answer:{ask['request']}:once", click=session.click)
        session.wait('the thread looked at the display',
                     lambda: session.agent_view()['state']['turns'][-1]['state']['kind'] == 'done', timeout=20)
        got = session.work / 'recording-camera-shared.png'
        got.write_bytes(base64.b64decode(session.python(PICTURE_GIVEN, stub.person)))
        desktop = pixels(session, 'recording-camera-shared-desktop')
        _, _, given = guest.png_pixels(got)
        session.check('it was given the display, with the dock', differing(desktop, given, (560, 922, 160, 24)) is None)
        session.key(*AGENT_SUMMON)
        session.wait('the drawer closes over the camera', lambda: not session.agent_view()['drawer_up'])
        session.check('the person sees themselves still', bubble_on_display(session, 'recording-camera-shared-after').is_one_disc())
        found = Bubble(given)
        session.check('the picture the thread was given holds nothing of the camera', not found.box, str(found.box))
        session.key('meta_l', 'sysrq')
        recordings.new_file(before, 'a recording with a thread that looked on is saved')


def camera_beside_sound(session, recordings):
    """The camera costs the guest's processors time, and sound and picture stay as near as they must."""
    cards_leave(session)
    clip(session, 60)
    before = recordings.files()
    recording_with_the_camera(session, recordings)
    time.sleep(12)
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a recording with sound and a camera is saved', timeout=60)
    found = in_step(session, path)
    late = sorted(offset for _, offset in found['offsets'])
    tally, capture = last_tally(session)
    session.log(tally)
    session.check('each flash has its beep beside a camera', len(late) >= found['flashes'] - 3 >= 6, f"{len(late)} of {found['flashes']}")
    middle, most = late[len(late) // 2], min(.08, max(.04, 2 * capture))
    session.check('sound is as near to the picture with a camera as without', -most < middle < .04,
                  f'{middle} s, with a capture each {capture:.4f} s')
    session.run("pkill -x mpv; pkill -f '[n]ode.name=recording-' || true")


def lock(session, recordings):
    before = recordings.files()
    cards, notices = told(session)
    a_node(session, MICROPHONE, 'Audio/Source/Virtual')
    recordings.crowbar('start --microphone')
    session.wait('the microphone is heard before the lock', lambda: listening(session, 'microphone'))
    time.sleep(1.5)
    session.check('and still is as the desktop locks', listening(session, 'microphone'))
    session.lock()
    session.wait('the lock screen hides the desktop', session.lock_screen_shown)
    session.check('nothing listens behind the lock screen',
                  not listening(session, 'microphone') and not listening(session, 'desktop'))
    path = recordings.new_file(before, 'locking saves the recording')
    refused = recordings.crowbar('start', check=False)
    session.check('no recording starts while locked', refused.returncode != 0 and recordings.is_in('idle'))
    session.run(f"pkill -f '[n]ode.name={MICROPHONE}' || true")
    session.capture('recording-locked')
    session.check('no card opens over the lock screen', told(session) == (cards, notices), str(told(session)))
    carded(session, session.unlock, 'a recording the lock ended')
    session.capture('recording-locked-card')
    session.check('unlocking shows its card once', told(session) == (cards + 1, notices), str(told(session)))
    recordings.plays(path, 'a recording the lock ended', SCREEN)
    session.wait('the lock is the reason', lambda: 'ending=Locked' in session.shell_log())
    _, _, last = recordings.frame(path, 'recording-lock-last-frame', last=True)
    desktop = pixels(session, 'recording-after-unlock')
    session.check('its last frame is the desktop and not the lock screen',
                  differing(desktop, last, (100, 640, 500, 200)) is None)


def killed(session, recordings, mark):
    cards_leave(session)
    before = recordings.files()
    without = pixels(session, 'recording-before-kill')
    before_told = told(session)
    recordings.crowbar('start')
    time.sleep(4)
    session.run('pkill -KILL -x crowbar-recorde')
    path = recordings.new_file(before, 'the next recorder keeps what a killed one left', timeout=30)
    seconds = recordings.plays(path, 'an interrupted recording', SCREEN)
    session.check('it holds the footage up to the end', seconds > 2.5, f'{seconds} s')
    session.wait('the mark clears after a crash',
                 lambda: differing(without, pixels(session, 'recording-after-kill'), mark) is None)
    session.wait('the recorder takes requests again', lambda: recordings.is_in('idle'))
    session.wait('the person is told of the footage', lambda: told(session) != before_told)
    time.sleep(6)
    session.check('the person is told of it once', sum(told(session)) == sum(before_told) + 1, f'{before_told} {told(session)}')


def full_disk(session, recordings):
    session.run(f'install -d -o {recordings.person} {recordings.folder}')
    free = int(session.run(f'df --output=avail -B1 {recordings.folder} | tail -1'))
    filler = f'{recordings.home}/filler'
    before = recordings.files()
    try:
        session.run(f'fallocate -l {free - (700 << 20)} {filler}', timeout=60)
        refused = recordings.crowbar('start', check=False)
        session.check('too little disk refuses a start', refused.returncode != 0 and recordings.files() == before,
                      refused.stdout + refused.stderr)
        session.run(f'rm {filler}; sync')
        recordings.crowbar('start')
        time.sleep(1)
        session.run(f'fallocate -l {free - (300 << 20)} {filler}', timeout=60)
        recordings.new_file(before, 'running low on disk stops and saves')
    finally:
        session.run(f'rm -f {filler}; sync')


def screenshot_inside(session, recordings):
    """Screenshot freezes the display with its notification cards. A recording holds neither."""
    cards_leave(session)
    without = pixels(session, 'recording-before-print')
    before = recordings.files()
    recordings.crowbar('start')
    notify(session, 'A private card')
    session.wait('the card is on the display', lambda: differing(
        without, pixels(session, 'recording-print-card'), (820, 40, 440, 200)))
    screenshot.opened(session, 'sysrq')
    time.sleep(1.5)
    session.capture('recording-print-overlay')
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a recording with the screenshot overlay open')
    _, _, rows = recordings.frame(path, 'recording-print-frame', last=True)
    session.check('neither the screenshot overlay nor the card in it is recorded', differing(
        without, rows, (820, 40, 440, 200)) is None and differing(without, rows, (400, 880, 480, 70)) is None)
    session.key('esc')
    time.sleep(.5)


def fullscreen(session, recordings):
    before = recordings.files()
    cards_leave(session)
    session.probe_window('crowbar-probe drop', ABOVE, '/tmp/full.log')
    session.key('meta_l', 'f')
    time.sleep(1)
    without = pixels(session, 'recording-fullscreen-before')
    recordings.crowbar('start')
    time.sleep(2)
    shown = pixels(session, 'recording-fullscreen-mark')
    floating = differing(without, shown, (440, 0, 400, 80))
    session.check('a floating mark shows over a fullscreen window', floating is not None, str(floating))
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'Super+Print stops over a fullscreen window')
    _, _, rows = recordings.frame(path, 'recording-fullscreen-frame', last=True)
    session.check('the floating mark is in no recording', differing(without, rows, (440, 0, 400, 80)) is None)
    session.run('pkill -f "crowbar-probe drop"')


def copied(session, recordings):
    """Copy on the card pastes the file in Files and in Chromium."""
    person, home = session.person()
    target = f'{home}/Pasted'
    session.run(f'install -d -o {person} -g {person} {target}')
    session.as_app(f'crowbaros-files {target}', '/tmp/recording-files.log')
    files = session.wait('Files opens an empty folder', lambda: next(
        (c for c in session.snapshot()['clients'] if c['class'] == FILES), None))
    session.wait('Files takes the keyboard', lambda: session.snapshot()['active'].get('address') == files['address'])
    path = record(session, recordings)
    session.check('the card leaves the keyboard with Files', session.snapshot()['active'].get('address') == files['address'])
    act(session, 'Copy')
    time.sleep(.5)
    session.capture('recording-card-copied')
    session.check('Copy leaves the keyboard with Files', session.snapshot()['active'].get('address') == files['address'])
    session.key('ctrl', 'v')
    pasted = f'{target}/{path.rsplit("/", 1)[1]}'
    session.wait('Files pastes the recording', lambda: session.guest.ssh(
        f'cmp {shlex.quote(path)} {shlex.quote(pasted)}', check=False).returncode == 0)
    session.capture('recording-pasted-in-files')
    session.key('ctrl', 'q')
    session.wait('Files closes', lambda: all(c['class'] != FILES for c in session.snapshot()['clients']))
    size = int(session.run(f'stat -c %s {shlex.quote(path)}'))
    page = ('<title>waiting</title><body style="background:#fff">Paste here<script>document.onpaste=e=>{'
            'const f=e.clipboardData.files[0];document.title=f?"pasted "+f.name+" "+f.size:"no file"}</script>')
    encoded = base64.b64encode(page.encode()).decode()
    session.run(f'echo {encoded} | base64 -d > {home}/paste.html; chown {person} {home}/paste.html')
    session.as_app(f'chromium --no-first-run --user-data-dir=/tmp/recording-chromium file://{home}/paste.html',
                   '/tmp/recording-paste.log')
    session.wait('Chromium opens the page', lambda: any(
        c['title'].startswith('waiting') for c in session.snapshot()['clients']), 60)
    session.click(640, 600)
    time.sleep(.5)
    session.key('ctrl', 'v')
    title = session.wait('Chromium is given a paste', lambda: next(
        (c['title'] for c in session.snapshot()['clients'] if c['title'].startswith(('pasted', 'no file'))), None))
    session.check('Chromium pastes the recording as a file', title.startswith(f'pasted {path.rsplit("/", 1)[1]} {size}'), title)
    session.run('pkill chromium || true')
    session.wait('Chromium closes', lambda: all('hromium' not in c['class'] for c in session.snapshot()['clients']))


def deleted(session, recordings):
    path = record(session, recordings)
    digest = session.run(f'sha256sum < {shlex.quote(path)}')
    act(session, 'Delete')
    trash = f'{recordings.home}/.local/share/Trash'
    name = path.rsplit('/', 1)[1]
    session.wait('Delete takes the file from its folder', lambda: name not in recordings.files())
    session.check('the file is whole in the Trash', session.run(f'sha256sum < {trash}/files/{name}') == digest)
    session.check('the Trash knows where it came from', path in session.run(f'cat {trash}/info/{name}.trashinfo'))
    session.capture('recording-card-deleted')


TRIMMED = r"""
import json, subprocess, sys
old, new, first, last = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
def frames(path, *words, size):
    raw = subprocess.run(['ffmpeg', '-v', 'error', *words, '-i', path, '-map', '0:v', '-vf', 'scale=64:48:flags=area,format=gray',
                          '-fps_mode', 'passthrough', '-f', 'rawvideo', '-'], capture_output=True, check=True).stdout
    return [raw[at:at + size] for at in range(0, len(raw), size)]
def apart(a, b):
    return sum(abs(x - y) for x, y in zip(a, b)) / len(a)
whole, kept = frames(old, size=3072), frames(new, size=3072)
hidden = frames(new, '-ignore_editlist', '1', size=3072)
near = {at: apart(kept[0], whole[at]) for at in range(max(0, first - 4), first + 5)}
streams = json.loads(subprocess.run(['ffprobe', '-v', 'error', '-show_entries', 'stream=codec_name,duration', '-of', 'json', new],
                                    capture_output=True, check=True).stdout)['streams']
print(json.dumps({'whole': len(whole), 'kept': len(kept), 'hidden': len(hidden) - len(kept),
                  'first': near[first] <= min(near.values()) + .5, 'last': apart(kept[-1], whole[last]) < 1, 'copied': sum(a == b for a, b in zip(kept, whole[first:last + 1])),
                  'most': max(map(apart, kept, whole[first:last + 1])), 'streams': streams}))
"""


def trimming(session, act):
    """Does what opens Trim, and waits for its window."""
    act()
    window = session.wait('Trim has its window', lambda: next(
        (c for c in session.snapshot()['clients'] if c['class'] == VIEWER and c['title'].startswith('Trim ')), None))
    session.wait('Trim has the keyboard', lambda: session.snapshot()['active'].get('address') == window['address'])
    time.sleep(2)
    return window


def viewer_closes(session):
    session.key('ctrl', 'q')
    session.wait('Viewer closes', lambda: all(c['class'] != VIEWER for c in session.snapshot()['clients']))


def presses(session, *strokes):
    for stroke in strokes:
        session.key(*stroke)
        time.sleep(.6)


def holds_the_rest(session, old, new, first, from_end, name):
    session.run(f'cat > /tmp/trimmed.py <<\'END\'\n{TRIMMED}\nEND')
    frames = int(recordings_frames(session, old))
    last = frames - 1 - from_end
    found = json.loads(session.run(f'python3 /tmp/trimmed.py {shlex.quote(old)} {shlex.quote(new)} {first} {last}', timeout=300))
    session.log(json.dumps(found))
    session.check(f'{name}: it has the chosen frames and no other', (found['kept'], found['hidden']) == (last - first + 1, 0), str(found))
    session.check(f'{name}: it begins and ends with the frames at the handles', found['first'] and found['last'], str(found))
    session.check(f'{name}: every frame is the recording\'s', found['most'] < 4, str(found['most']))
    session.check(f'{name}: a recording encoded on the CPU is copied from its next key frame on',
                  found['copied'] >= found['kept'] - 120, str(found['copied']))
    video, sound = (float(stream['duration']) for stream in found['streams'])
    session.check(f'{name}: the sound is as long as the picture', abs(video - sound) < .04, f'{video} {sound}')


def recordings_frames(session, path):
    return session.run('ffprobe -v error -select_streams v -count_packets -show_entries stream=nb_read_packets '
                       f'-of csv=p=0 {shlex.quote(path)}').strip().strip(',')


def whole_picture(session, recordings, path, capture):
    """Trim shows the recording's frame from edge to edge, as large as fits over the controls."""
    left, top, room, height = TRIM_PICTURE
    frame = recordings.frame(path, f'{capture}-whole')[2]
    shown = guest.png_pixels(session.work / f'{capture}.png')[2]
    width = height * SCREEN[0] // SCREEN[1]
    left += (room - width) // 2
    grid = [(x, y) for x in range(2, 99, 4) for y in range(1, 100, 2)]
    alike = [close(pixel(shown, left + width * x // 100, top + height * y // 100),
                   pixel(frame, SCREEN[0] * x // 100, SCREEN[1] * y // 100), 40) for x, y in grid]
    lowest = [same for same, (_, y) in zip(alike, grid) if y > 85]
    session.check('Trim shows the whole frame', sum(alike) > len(alike) * .7 and sum(lowest) > len(lowest) * .8,
                  f'{sum(alike)} of {len(alike)} alike, {sum(lowest)} of {len(lowest)} at the bottom')


def trimmed(session, recordings, theme):
    """Trim from the card cuts both ends by keyboard, saves beside the original, replaces it, and can be stopped."""
    cards_leave(session)
    session.probe_window('crowbar-probe animate "Recorded animation"', ANIMATED, '/tmp/animate.log')
    path = record(session, recordings, 5)
    session.run('pkill -f "crowbar-probe animate"')
    stem = path.removesuffix('.mp4')
    digest = session.run(f'sha256sum < {shlex.quote(path)}')
    trimming(session, lambda: act(session, 'Trim'))
    session.capture(f'recording-{theme}-trim-opened')
    whole_picture(session, recordings, path, f'recording-{theme}-trim-opened')
    presses(session, ('shift', 'right'), ('right',), ('right',), ('right',))
    session.capture(f'recording-{theme}-trim-start')
    presses(session, ('tab',), ('shift', 'left'), ('left',), ('left',))
    session.capture(f'recording-{theme}-trim-end')
    for other in ('dark', theme):
        notifications.use_theme(session, other)
        time.sleep(1.5)
        if other != theme:
            session.capture(f'recording-{other}-trim')
    before = recordings.files()
    session.key('ctrl', 's')
    session.wait('Save makes a new file', lambda: f'{stem.rsplit("/", 1)[1]}-trimmed.mp4' in recordings.files(), 60)
    time.sleep(1)
    session.capture(f'recording-{theme}-trim-saved')
    session.check('Save adds one file and leaves nothing else', len(recordings.files() - before) == 1,
                  str(recordings.files() - before))
    session.check('the original is as it was', session.run(f'sha256sum < {shlex.quote(path)}') == digest)
    holds_the_rest(session, path, f'{stem}-trimmed.mp4', 63, 62, 'Save')

    trimming(session, lambda: session.key('ctrl', 'shift', 't'))
    presses(session, ('shift', 'right'), ('esc',))
    session.capture(f'recording-{theme}-trim-asks')
    presses(session, ('esc',), ('tab',), ('left',), ('tab',), ('tab',), ('tab',))
    session.capture(f'recording-{theme}-trim-replace')
    session.run(f'cp {shlex.quote(path)} /tmp/original.mp4; chmod 644 /tmp/original.mp4')
    session.key('ret')
    trash = f'{recordings.home}/.local/share/Trash/files/{path.rsplit("/", 1)[1]}'
    session.wait('Replace moves the original to the Trash', lambda: session.guest.ssh(
        f'test -e {shlex.quote(trash)}', check=False).returncode == 0, 60)
    session.check('the original is whole in the Trash', session.run(f'sha256sum < {shlex.quote(trash)}') == digest)
    session.wait('the new file takes its name', lambda: session.run(f'sha256sum < {shlex.quote(path)} || true') != digest)
    time.sleep(2)
    session.capture(f'recording-{theme}-trim-replaced')
    holds_the_rest(session, '/tmp/original.mp4', path, 60, 1, 'Replace')
    viewer_closes(session)
    hidden_opening(session, theme)
    stopped_trim(session, recordings, theme)


def small(session, name):
    """Makes the window as small as it gets with Super and the right button."""
    left, top, width, height = desktop_windows._frame(desktop_windows._focused(session, VIEWER))
    x, y = left + width - 60, top + height - 60

    def press(down):
        events = [{'type': 'key', 'data': {'down': down, 'key': {'type': 'qcode', 'data': 'meta_l'}}},
                  {'type': 'btn', 'data': {'down': down, 'button': 'right'}}]
        for event in events if down else reversed(events):
            session.qmp.command('input-send-event', events=[event])
            time.sleep(.15)

    session.qmp.pointer(x / 1280, y / 960)
    press(True)
    for step in range(1, 9):
        session.qmp.pointer((x - 50 * step) / 1280, (y - 45 * step) / 960)
        time.sleep(.05)
    press(False)
    time.sleep(1)
    session.capture(name)
    sized = desktop_windows._frame(desktop_windows._focused(session, VIEWER))[2:]
    session.check('the window is at its smallest', sized[0] <= 730 and sized[1] <= 540, str(sized))


def numbered(session, path, *words):
    """The number that each frame of a video shows in black and white bars."""
    bars = session.run(f'ffmpeg -v error {" ".join(words)} -i {shlex.quote(path)} -vf scale=6:1:flags=area,format=gray '
                       '-fps_mode passthrough -f rawvideo - | od -An -v -tu1 -w6')
    return [sum((int(bar) > 127) << bit for bit, bar in enumerate(line.split())) for line in bars.splitlines()]


def number_shown(session, name):
    left, top, room, height = TRIM_PICTURE
    width = height * SCREEN[0] // SCREEN[1]
    left += (room - width) // 2
    shown = pixels(session, name)
    return sum((pixel(shown, left + width * (2 * bit + 1) // 12, top + height // 2)[1] > 127) << bit for bit in range(6))


def hidden_opening(session, theme):
    """A video whose opening is hidden, as phones write them, shows the frame at the handle and is cut there."""
    person, home = session.person()
    folder = f'{home}/Phone'
    path, log = f'{folder}/phone.mp4', '/tmp/recording-phone.log'
    session.run(f'install -d -o {person} -g {person} {folder}; ffmpeg -v error -y -f lavfi -i '
                f'"color=black:s={SCREEN[0]}x{SCREEN[1]}:r=300,geq=lum=\'if(mod(floor(N/pow(2,floor(X*6/W))),2),235,16)\''
                ':cb=128:cr=128,trim=end_frame=60" -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 30 /tmp/phone.mp4; '
                f'ffmpeg -v error -y -ss 0.0335 -i /tmp/phone.mp4 -c copy {path}; chown {person}:{person} {path}', timeout=120)
    frames = numbered(session, path)
    session.check('the video hides its opening', frames == list(range(11, 60)), str(frames))
    trimming(session, lambda: session.as_app(f'crowbaros-viewer --trim {path}', log))
    first = number_shown(session, f'recording-{theme}-trim-hidden')
    session.check('Trim opens on the first frame that is not hidden', first == frames[0], f'shown {first}, wanted {frames[0]}')
    presses(session, ('right',), ('right',), ('right',))
    moved = number_shown(session, f'recording-{theme}-trim-hidden-start')
    session.check('Trim shows the frame at the handle', moved == frames[3], f'shown {moved}, wanted {frames[3]}')
    session.key('ctrl', 's')
    saved = path.replace('.mp4', '-trimmed.mp4')
    session.wait('Save makes a new file from it', lambda: session.guest.ssh(f'test -e {saved}', check=False).returncode == 0, 60)
    kept = numbered(session, saved, '-ignore_editlist', '1')
    session.check('nothing hidden or cut is in the new file', kept == frames[3:], str(kept))
    time.sleep(1)
    viewer_closes(session)


def stopped_trim(session, recordings, theme):
    """A save that takes long shows how far it is and stops at a key, with nothing left behind."""
    person, home = session.person()
    folder = f'{home}/Long'
    long = f'{folder}/long.mp4'
    session.run(f'install -d -o {person} -g {person} {folder}; ffmpeg -v error -y -f lavfi -i testsrc2=s=1920x1080:r=60:d=4 '
                f'-c:v libx264 -preset ultrafast -bf 2 -g 60 /tmp/part.mp4; ffmpeg -v error -y -stream_loop 29 -i /tmp/part.mp4 '
                f'-c copy {long}; chown {person}:{person} {long}', timeout=300)
    digest = session.run(f'sha256sum < {long}')
    session.as_app(f'crowbaros-viewer --trim {long}', '/tmp/recording-long.log')
    session.wait('Trim opens a long video', lambda: session.count('VIEWER trim=opened', '/tmp/recording-long.log') > 0)
    time.sleep(3)
    presses(session, ('shift', 'right'))
    session.key('ctrl', 's')
    time.sleep(9)
    session.capture(f'recording-{theme}-trim-saving')
    small(session, f'recording-{theme}-trim-small')
    session.check('the video is being written', session.guest.ssh('pgrep -x ffmpeg', check=False).returncode == 0)
    session.key('ret')
    session.wait('Cancel ends the writer', lambda: session.guest.ssh('pgrep -x ffmpeg', check=False).returncode != 0, 5)
    time.sleep(1)
    session.capture(f'recording-{theme}-trim-stopped')
    session.check('Cancel leaves only the original', session.run(f'ls -A {folder}').split() == ['long.mp4']
                  and session.run(f'sha256sum < {long}') == digest)
    session.key('esc')
    time.sleep(.5)
    session.capture(f'recording-{theme}-trim-small-asks')
    session.key('tab')
    session.key('ret')
    time.sleep(1)
    viewer_closes(session)


def larger_card(session, recordings):
    """The card's five actions keep their whole names at the largest text."""
    session.run(session.appearance_command('set', '--text-size', '20'))
    session.wait('20 px is saved', lambda: (session.preferences() or {}).get('text_size') == 20)
    time.sleep(1.5)
    before = recordings.files()
    recordings.crowbar('start')
    time.sleep(1.5)
    carded(session, lambda: session.key('meta_l', 'sysrq'), 'a card with large text', hold=False)
    session.capture('recording-large-text-card')
    recordings.new_file(before, 'a recording with large text')
    session.run(session.appearance_command('set', '--text-size', '13'))
    session.wait('13 px is saved', lambda: (session.preferences() or {}).get('text_size') == 13)
    cards_leave(session)


def asked(session, recordings, theme):
    """Ask shows the file, its length and stills, and sends them only once the person does."""
    with StubModelSession(session, seed_clipboard=False) as stub:
        stub.write_opencode_cfg(include_spare=False, images=True)
        stub.refresh_lever_models()
        session.key('meta_l', 'l')
        session.wait('the stub Model is there to ask', lambda: (v := session.agent_view()) and v['drawer_up']
                     and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        session.key('meta_l', 'l')
        session.wait('the drawer is put away', lambda: not session.agent_view()['drawer_up'])
        path = record(session, recordings, 3)
        frame = 'first frame shown: layer crowbaros-global-quote '
        before = session.count(frame)
        act(session, 'Ask')
        session.wait('Ask opens Quote', lambda: session.count(frame) > before, 30)
        time.sleep(1)
        session.capture(f'recording-{theme}-ask')
        session.key('ctrl', 'ret')
        session.wait('the quote is in a draft', lambda: (v := session.agent_view())
                     and v['drawer_up'] and stub.control(v, 'staged-quote:1'))
        time.sleep(1)
        session.capture(f'recording-{theme}-ask-draft')
        session.check('nothing reaches the Model before the person sends it', not stub.stub_requests())
        session.type('What happens here?')
        session.key('ret')
        sent = session.wait('the Model gets the question', lambda: next(
            (r for r in stub.stub_requests() if r['has_tools'] and 'What happens here?' in r['prompt']), None), 60)
        session.check('the Model gets the path of the file, its length and four stills',
                      path in sent['prompt'] and '00:03' in sent['prompt'] and sent['images'] == 4,
                      f"{sent['images']} images: {sent['prompt'][-600:]}")
        session.key('meta_l', 'l')
        session.wait('the drawer closes after the question', lambda: not session.agent_view()['drawer_up'])


def shell_gone(session, recordings):
    """A shell that goes while its card waits for the unlock leaves the telling to a notification."""
    before = recordings.files()
    cards, notices = told(session)
    recordings.crowbar('start')
    time.sleep(1.5)
    session.lock()
    session.wait('the lock screen hides the desktop again', session.lock_screen_shown)
    recordings.new_file(before, 'locking saves a recording before the shell goes')
    old = shell_process(session)
    locks = session.shell_log().count('SHELL lock open=true')
    session.run('pkill -KILL -x crowbaros-shell')
    session.wait('another shell starts', lambda: shell_process(session) not in ('', old))
    session.wait('it puts the lock screen up', lambda: session.shell_log().count('SHELL lock open=true') > locks)
    time.sleep(1.5)
    session.check('nothing is said while the desktop is locked', told(session) == (cards, notices), str(told(session)))
    session.unlock()
    session.wait('the desktop unlocks for the new shell', lambda: not session.snapshot().get('locked'))
    session.wait('the notification comes in place of the card', lambda: told(session)[1] > notices)
    time.sleep(6)
    session.check('the person is told once though the shell went', told(session) == (cards, notices + 1), str(told(session)))
    session.capture('recording-shell-gone')


def elsewhere(session, recordings):
    """The card of a recording of a second, narrow display opens there, wherever the pointer is."""
    session.guest.plug_monitor(1, 360, 640)
    session.wait('a narrow display connects', lambda: len(session.displays({'op': 'outputs'})['outputs']) == 2)
    time.sleep(1.5)
    session.qmp.pointer(640 / (1280 + 360), 480 / 960)
    for theme in ('dark', 'light'):
        notifications.use_theme(session, theme)
        before = recordings.files()
        session.capture(f'recording-{theme}-narrow-before', 1)
        session.capture(f'recording-{theme}-wide-before')
        recordings.crowbar('start --display Virtual-2')
        time.sleep(1.5)
        carded(session, lambda: session.key('meta_l', 'sysrq'), f'the narrow display in {theme}', hold=False)
        session.capture(f'recording-{theme}-narrow-card', 1)
        session.capture(f'recording-{theme}-wide-without')
        recordings.new_file(before, f'the narrow display is saved in {theme}')
        of = {name: guest.png_pixels(session.work / f'recording-{theme}-{name}.png')[2]
              for name in ('narrow-before', 'narrow-card', 'wide-before', 'wide-without')}
        box = differing(of['narrow-before'], of['narrow-card'], (0, 480, 360, 100))
        session.check(f'the card is on the narrow display and fits it in {theme}',
                      box is not None and 340 <= box[2] <= 352 and box[0] + box[2] <= 352, str(box))
        session.check(f'no card is on the pointer\'s display in {theme}',
                      differing(of['wide-before'], of['wide-without'], CARD) is None)
        time.sleep(5)
    moved(session, recordings, 1280 + 360)


def moved(session, recordings, across):
    """The card of a window's recording opens where it was started, though the window went to the other display."""
    def window():
        listed = json.loads(session.run(f'chpst -u {recordings.person}:{recordings.person} env -i HOME={recordings.home} '
                                        'PATH=/usr/local/bin:/usr/bin:/bin crowbar windows list --json'))
        return next((w for w in listed['windows'] if w['app_id'] == 'com.crowbaros.Calc'), None)

    session.as_app('crowbaros-calc', '/tmp/recording-calc.log')
    found = session.wait('Calculator opens', window)
    session.check('Calculator opens on the wide display', found['display'] == 'Virtual-1', json.dumps(found))
    time.sleep(1)
    before = recordings.files()
    recordings.crowbar(f"start --window {found['id']} --no-pointer")
    time.sleep(1.5)
    x, y = found['geometry']['x'] + 60, found['geometry']['y'] + 39
    session.qmp.pointer(x / across, y / 960)
    session.button(True)
    for along in (700, 1200, 1280 + 80):
        session.qmp.pointer(along / across, y / 960)
    session.button(False)
    session.wait('the window is on the narrow display', lambda: window()['display'] == 'Virtual-2')
    recordings.crowbar('pause')
    session.qmp.pointer(640 / across, 480 / 960)
    time.sleep(1)
    session.capture('recording-moved-narrow-before', 1)
    session.capture('recording-moved-wide-before')
    carded(session, lambda: session.key('meta_l', 'sysrq'), 'a window that moved', hold=False)
    session.capture('recording-moved-narrow-without', 1)
    session.capture('recording-moved-card')
    recordings.new_file(before, 'a window that moved is saved')
    of = {name: guest.png_pixels(session.work / f'recording-moved-{name}.png')[2]
          for name in ('narrow-before', 'narrow-without', 'wide-before', 'card')}
    box = differing(of['wide-before'], of['card'], CARD)
    session.check('the card is on the display the recording was started from',
                  box is not None and box[2] > 340 and box[3] > 50, str(box))
    session.check('no card is on the display the window went to',
                  differing(of['narrow-before'], of['narrow-without'], (0, 480, 360, 160)) is None)
    session.run('pkill -x crowbaros-calc')


def opened(session, recordings):
    """Open on the card shows the file in Viewer, which starts paused."""
    path = record(session, recordings, 3)
    act(session, 'Open')
    played(session, path, started=True)


def played(session, path, *, started=False):
    """The file opens in Viewer and in Chromium."""
    if not started:
        session.as_app(f'crowbaros-viewer {shlex.quote(path)}', '/tmp/recording-viewer.log')
    window = session.wait('Viewer opens the recording', lambda: next(
        (c for c in session.snapshot()['clients'] if c['class'] == VIEWER), None))
    time.sleep(4)
    shown = pixels(session, 'recording-in-viewer')
    middle = [pixel(shown, x, y) for x in range(200, 900, 10) for y in range(200, 640, 10)]
    session.check('Viewer shows the picture', len(set(middle)) > 200, f'{len(set(middle))} colours')
    session.run('pkill -x crowbaros-viewe')
    session.wait('Viewer closes', lambda: all(c['address'] != window['address'] for c in session.snapshot()['clients']))
    page = ('<video id=v muted autoplay src="file://%s"></video><script>v.onerror=()=>document.title="failed";'
            'v.ontimeupdate=()=>{if(v.currentTime>.5)document.title="plays "+v.videoWidth+"x"+v.videoHeight+" "'
            '+Number.isFinite(v.duration)}</script>' % path)
    encoded = base64.b64encode(page.encode()).decode()
    person, home = session.person()
    session.run(f'echo {encoded} | base64 -d > {home}/recording.html; chown {person} {home}/recording.html')
    session.as_app(f'chromium --no-first-run --user-data-dir=/tmp/recording-chromium file://{home}/recording.html',
                   '/tmp/recording-chromium.log')
    title = session.wait('Chromium says what became of the video', lambda: next(
        (c['title'] for c in session.snapshot()['clients'] if c['title'].startswith(('plays', 'failed'))), None), 60)
    session.capture('recording-in-chromium')
    session.check('Chromium plays the recording and knows its length', title.startswith('plays 1280x960 true'), title)
    session.run('pkill chromium || true')


def shell_process(session):
    return session.run('pgrep -x crowbaros-shell || true').strip()


def records(session, theme):
    shell = shell_process(session)
    found = from_the_picker(session, Recordings(session), theme)
    if theme == 'dark':
        camera_in_the_theme(session, Recordings(session), theme)
    session.check(f'the shell runs on through a recording in {theme}', shell_process(session) == shell)
    return found


def endings(session, mark):
    recordings = Recordings(session)
    shell = shell_process(session)
    asked_through_the_bus(session, recordings)
    with_stop(session, recordings, mark)
    region(session, recordings)
    windows(session, recordings)
    screenshot_inside(session, recordings)
    fullscreen(session, recordings)
    cost(session, recordings)
    sound(session, recordings)
    camera(session, recordings)
    camera_in_a_region(session, recordings)
    camera_in_a_window(session, recordings)
    camera_beside_sound(session, recordings)
    cost(session, recordings, camera=True)
    camera_in_use(session, recordings)
    camera_that_is_slow(session, recordings)
    camera_and_a_shell_that_stands_still(session, recordings)
    camera_under_the_mark(session, recordings, mark)
    camera_on_a_display_that_changes(session, recordings)
    camera_on_a_narrow_display(session, recordings)
    camera_beside_the_drawer(session, recordings)
    camera_beside_a_threads_ask(session, recordings)
    camera_kept_from_a_thread(session, recordings)
    camera_let_go(session, recordings)
    unplug(session, CAMERA)
    lock(session, recordings)
    killed(session, recordings, mark)
    full_disk(session, recordings)
    copied(session, recordings)
    deleted(session, recordings)
    trimmed(session, recordings, 'light')
    larger_card(session, recordings)
    asked(session, recordings, 'light')
    opened(session, recordings)
    session.check('the shell runs on through every ending', shell_process(session) == shell)
    shell_gone(session, recordings)
    shell = shell_process(session)
    elsewhere(session, recordings)
    session.check('the shell runs on through a card on another display', shell_process(session) == shell)
