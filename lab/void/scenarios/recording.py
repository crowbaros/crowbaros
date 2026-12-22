"""Record the desktop from Super+Print and `crowbar record`, and read the files back."""
import base64
import json
import re
import shlex
import time

import guest
from desktop_session import service_log
from scenarios import notifications, screenshot, windows as desktop_windows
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


def cost(session, recordings, seconds=10):
    """What a recording of a window that keeps drawing takes from the guest's processors."""
    session.probe_window('crowbar-probe animate "Recorded animation"', ANIMATED, '/tmp/animate.log')
    before = recordings.files()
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
        'names=("crowbar-recorde","ffmpeg","crowbar-composi")\n'
        f'print(json.dumps({{n: round((b.get(n,0)-a.get(n,0))/{seconds},1) for n in names}}))'))
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, 'a busy window is recorded')
    seen = recordings.plays(path, 'a recording of a busy window', SCREEN)
    session.check('a busy window keeps the recording on time', seen >= seconds, f'{seen} s')
    tally, _ = last_tally(session)
    session.log(f'Percent of one processor while recording: {json.dumps(used)}')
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
    session.run("ffmpeg -v error -y -f lavfi -i 'sine=2500:r=48000,volume=2' -t 60 -ac 2 /tmp/recording-tone.wav; "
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
    session.check(f'the shell runs on through a recording in {theme}', shell_process(session) == shell)
    return found


def endings(session, mark):
    recordings = Recordings(session)
    shell = shell_process(session)
    with_stop(session, recordings, mark)
    region(session, recordings)
    windows(session, recordings)
    screenshot_inside(session, recordings)
    fullscreen(session, recordings)
    cost(session, recordings)
    sound(session, recordings)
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
