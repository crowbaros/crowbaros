"""Record the desktop from Super+Print and `crowbar record`, and read the files back."""
import base64
import json
import re
import shlex
import time

import guest
from desktop_session import service_log
from scenarios import screenshot

SCREEN = (1280, 960)
FOLDER = 'Videos/Recordings'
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
    session.key('meta_l', 'sysrq')
    path = recordings.new_file(before, f'Super+Print stops and saves in {theme}')
    recordings.plays(path, f'the display in {theme}', SCREEN)
    session.wait('a notification says the recording is saved',
                 lambda: 'SHELL notification show id=' in session.shell_log() and "app=\"Screen recording\"" in session.shell_log())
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


def lock(session, recordings):
    before = recordings.files()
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
    session.unlock()
    session.wait('unlock after a recording', lambda: not session.snapshot().get('locked'))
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
    recordings.crowbar('start')
    time.sleep(4)
    session.run('pkill -KILL -x crowbar-recorde')
    path = recordings.new_file(before, 'the next recorder keeps what a killed one left', timeout=30)
    seconds = recordings.plays(path, 'an interrupted recording', SCREEN)
    session.check('it holds the footage up to the end', seconds > 2.5, f'{seconds} s')
    session.wait('the mark clears after a crash',
                 lambda: differing(without, pixels(session, 'recording-after-kill'), mark) is None)
    session.wait('the recorder takes requests again', lambda: recordings.is_in('idle'))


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


def played(session, path):
    """The file opens in Viewer and in Chromium."""
    session.as_app(f'crowbaros-viewer {shlex.quote(path)}', '/tmp/recording-viewer.log')
    window = session.wait('Viewer opens the recording', lambda: next(
        (c for c in session.snapshot()['clients'] if c['class'] == 'com.crowbaros.Viewer'), None))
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
    return session.run('pgrep -x crowbaros-shell').strip()


def records(session, theme):
    shell = shell_process(session)
    found = from_the_picker(session, Recordings(session), theme)
    session.check(f'the shell runs on through a recording in {theme}', shell_process(session) == shell)
    return found


def endings(session, path, mark):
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
    played(session, path)
    session.check('the shell runs on through every ending', shell_process(session) == shell)
