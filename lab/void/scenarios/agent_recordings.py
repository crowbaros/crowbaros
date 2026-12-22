"""The Agent records for its thread, asked by a scripted Model, and the person allows, refuses and ends it."""
import json
import shlex
import time

from desktop_session import AGENT_SUMMON, drawer_reached_lever_idle
from scenarios import recording
from scenarios.agent_threads import StubModelSession
from scenarios.recording import clip, in_step, listening, logged, menu

THREADS = '.local/state/crowbaros/threads'
CLIP_SIZE = (640, 480)


def rules(tmp, window):
    def records(name, *later, **arguments):
        return {'match': name, 'tool_call': {'name': 'crowbar_start_recording', 'arguments': arguments},
                'then': [{'name': 'crowbar_stop_recording', 'arguments': {}, 'hold_until': f'{tmp}/{name}'}, *later],
                'after_tool': 'Told: {tool_output}'}
    again = {'name': 'crowbar_start_recording', 'arguments': {'display': 'Virtual-1'}}
    return [records('window-once', window=window), records('window-refused', window=window),
            records('display-sound', display='Virtual-1', desktop_sound=True),
            records('window-heard', window=window, desktop_sound=True),
            records('display-revoked', display='Virtual-1', desktop_sound=True),
            records('display-overtaken', again, display='Virtual-1'),
            records('yolo-microphone', window=window, microphone=True),
            records('yolo-refused', window=window, microphone=True),
            records('display-locked', display='Virtual-1'), records('display-stopped', display='Virtual-1')]


class Desk:
    """A thread in the drawer, and the recordings made for it."""

    def __init__(self, stub, recordings):
        self.stub, self.session, self.recordings, self.thread = stub, stub.session, recordings, None
        self.turns = 0

    def view(self):
        return self.session.agent_view()

    def ask(self, name):
        place = {'thread': self.thread} if self.thread else {'cwd': self.stub.home}
        sent = self.stub.lever_surface({'op': 'send', 'text': name, **place})
        self.session.check(f'{name}: the turn starts', sent['reply'] == 'sent', json.dumps(sent))
        self.turns += 1
        if not self.thread:
            self.thread = sent['thread']
            self.session.key('ctrl', 'l')
            self.stub.click_control('thread:' + self.thread, click=self.session.click)
        self.session.wait(f'{name}: the drawer shows the turn', lambda: (v := self.view())
                          and v['state']['thread'] == self.thread and len(v['state']['turns']) == self.turns)

    def card(self, name):
        def answers():
            return [c['id'] for c in self.view()['controls'] if c['id'].startswith('share-answer:')]
        found = self.session.wait(f'{name}: a card asks the person', lambda: answers() if len(answers()) == 3 else None)
        time.sleep(.5)
        self.session.capture(f'agent-recording-{name}-card')
        self.session.check(f'{name}: nothing is recorded behind the card', self.recordings.is_in('idle'))
        return {control.rsplit(':', 1)[1]: control for control in found}

    def answer(self, name, answer):
        self.stub.click_control(self.card(name)[answer], click=self.session.click)

    def records(self, name):
        state = self.session.wait(f'{name}: it records', lambda: next(
            (found for found in [self.recordings.status()] if found['state'] == 'recording'), None), 60)
        self.session.check(f'{name}: the recorder names the thread', state.get('thread') == self.thread, json.dumps(state))
        return state

    def told(self, name):
        """What the Agent was told in the end, once it has asked for the file."""
        self.session.run(f'touch {self.stub.tmp}/{name}')
        turn = self.session.wait(f'{name}: the turn ends', lambda: next(
            (turn for turn in self.view()['state']['turns'][self.turns - 1:] if turn['state']['kind'] == 'done'), None), 90)
        self.session.log(turn['answer'])
        return turn['answer']

    def files(self):
        folder = f'{self.stub.home}/{THREADS}/{self.thread}/recordings'
        return {f'{folder}/{name}' for name in self.session.run(f'ls -A {folder} 2>/dev/null || true').split()}

    def made(self, name, before, words, answer):
        new = self.files() - before
        self.session.check(f'{name}: the Agent is told why it ended, and its file is in the thread',
                           words in answer and len(new) == 1 and new <= {line.removeprefix('File: ')
                                                                        for line in answer.splitlines()},
                           f'{answer} {sorted(new)}')
        path = new.pop()
        self.session.check(f'{name}: only the person can read it',
                           self.session.run(f'stat -c "%a %U" {shlex.quote(path)}').strip() == f'600 {self.stub.person}')
        return path


def finished(session):
    """How often the shell was told of a finished recording, and of a notification of the recorder's."""
    log = session.shell_log()
    return log.count('SHELL recording saved ending='), log.count('app="Screen recording"')


def once(desk):
    session = desk.session
    desk.ask('window-once')
    desk.answer('window-once', 'once')
    desk.records('window-once')
    time.sleep(2.5)
    session.capture('agent-recording-mark')
    menu(session)
    session.capture('agent-recording-menu')
    session.key('esc')
    path = desk.made('window-once', set(), 'It ended when you stopped it.', desk.told('window-once'))
    found = desk.recordings.probe(path)
    session.check('a window without sound is a video of that window with no sound track',
                  (found['width'], found['height'], found['nb_streams']) == (*CLIP_SIZE, 1), json.dumps(found))
    desk.recordings.frame(path, 'agent-recording-window-frame')
    session.capture('agent-recording-in-thread')
    offered = next(c['id'] for c in desk.view()['controls'] if c['id'].startswith('viewer-inspect:'))
    desk.stub.click_control(offered, click=session.click)
    name = path.rsplit('/', 1)[1]
    viewer = session.wait('the thread opens the recording in Viewer', lambda: next(
        (c for c in session.snapshot()['clients'] if c['class'] == 'com.crowbaros.Viewer' and name in c['title']), None))
    time.sleep(1)
    session.capture('agent-recording-in-viewer')
    session.run('pkill -x crowbaros-viewe')
    session.wait('Viewer closes', lambda: all(
        c['address'] != viewer['address'] for c in session.snapshot()['clients']))
    before = desk.files()
    desk.ask('window-refused')
    desk.answer('window-refused', 'no')
    answer = desk.told('window-refused')
    session.check('a share for once is used up, and a No records nothing',
                  desk.files() == before and 'Nothing is being recorded' in answer, answer)


def allowance(desk):
    session = desk.session
    before = desk.files()
    desk.ask('display-sound')
    desk.answer('display-sound', 'allowance')
    desk.records('display-sound')
    session.check('it listens to the desktop and to no microphone',
                  session.wait('the desktop is heard', lambda: listening(session, 'desktop'))
                  and not listening(session, 'microphone'))
    time.sleep(6)
    path = desk.made('display-sound', before, 'Desktop sound: heard for', desk.told('display-sound'))
    desk.recordings.plays(path, 'a display with sound', recording.SCREEN)
    desk.recordings.frame(path, 'agent-recording-display-frame', last=True)
    found = in_step(session, path)
    session.check('each flash has its beep', len(found['offsets']) >= found['flashes'] - 2 >= 3, json.dumps(found))
    silent = sum(ms for _, ms in found['gaps']) / 1000
    session.check('the microphone is not in it', silent > found['sound'] - .1, f"{silent} of {found['sound']} s")

    before = desk.files()
    desk.ask('window-heard')
    desk.answer('window-heard', 'once')
    asked = desk.view()['state']['turns'][-1]['share_requests'][-1]
    session.check('the card says the sound that is shared already, and shares it no second time',
                  asked.get('hears') == {'desktop': True, 'microphone': False} and not asked.get('desktop_sound'),
                  json.dumps(asked))
    desk.records('window-heard')
    session.wait('the desktop is heard in it', lambda: listening(session, 'desktop'))
    time.sleep(2)
    path = desk.made('window-heard', before, 'Desktop sound: heard for', desk.told('window-heard'))
    session.check('and is in its file', desk.recordings.probe(path)['nb_streams'] == 2)

    before = desk.files()
    desk.ask('display-revoked')
    desk.records('display-revoked')
    session.capture('agent-recording-allowed')
    time.sleep(2)
    desk.stub.click_control('share-sound-off', click=session.click)
    desk.recordings.wait_for('idle', 'taking back one share ends the whole recording')
    desk.made('display-revoked', before, 'because the person ended a share it needed', desk.told('display-revoked'))


def yolo_mode(desk):
    session = desk.session
    session.key('meta_l', 'spc')
    session.wait('the launcher opens', lambda: not session.snapshot()['active']['address'])
    session.type('>yolo')
    logged(session, 'SHELL yolo-menu open=true', lambda: [time.sleep(.5), session.key('ret')])
    time.sleep(.5)
    session.key('down')
    session.key('ret')
    time.sleep(1.5)
    session.capture('agent-recording-yolo-ask')
    session.key('ctrl', 'alt', 'ret')
    session.wait('YOLO mode is on', lambda: desk.view()['state'].get('yolo_mode'))
    time.sleep(1)
    session.check('the drawer has the keyboard again',
                  desk.view()['drawer_up'] and not session.snapshot()['active']['address'])
    before = desk.files()
    desk.ask('yolo-microphone')
    session.wait('the microphone still asks', lambda: desk.thread in desk.view()['state'].get('ask_threads', []), 40)
    time.sleep(1.5)
    session.capture('agent-recording-microphone-ask')
    session.key('ret')
    time.sleep(1)
    session.check('nothing records or listens before the yes',
                  desk.recordings.is_in('idle') and not listening(session, 'microphone'))
    session.key('ctrl', 'alt', 'ret')
    desk.records('yolo-microphone')
    session.wait('the microphone is heard', lambda: listening(session, 'microphone'))
    time.sleep(5)
    session.capture('agent-recording-microphone-mark')
    menu(session)
    session.capture('agent-recording-microphone-menu')
    session.key('esc')
    path = desk.made('yolo-microphone', before, 'Microphone: heard for', desk.told('yolo-microphone'))
    session.check('nothing listens once it is over', not listening(session, 'microphone'))
    found = in_step(session, path)
    missing = sum(ms for at, ms in found['gaps'] if at > .5) / 1000
    session.check('the microphone is in the file, and the desktop is not',
                  missing < 1 and not found['offsets'], json.dumps(found))

    before = desk.files()
    desk.ask('yolo-refused')
    session.wait('the next recording asks again', lambda: desk.thread in desk.view()['state'].get('ask_threads', []), 40)
    time.sleep(1)
    session.key('esc')
    answer = desk.told('yolo-refused')
    session.check('a No to the microphone records nothing',
                  desk.files() == before and desk.recordings.is_in('idle') and 'Nothing is being recorded' in answer, answer)
    session.ask_framed('/run/crowbar-trusted/compositor/control', {'op': 'yolo_mode_off'}, user='crowbar-shell')
    session.wait('YOLO mode is off', lambda: not desk.view()['state'].get('yolo_mode'))


def ends(desk):
    session = desk.session
    before = desk.files()
    desk.ask('display-locked')
    desk.records('display-locked')
    time.sleep(2)
    session.lock()
    session.wait('the lock screen hides the desktop', session.lock_screen_shown)
    session.wait('the lock saves it', lambda: len(desk.files() - before) == 1)
    session.unlock()
    session.wait('unlock after the recording', lambda: not session.snapshot().get('locked'))
    path = desk.made('display-locked', before, 'because the desktop locked', desk.told('display-locked'))
    desk.recordings.frame(path, 'agent-recording-lock-last-frame', last=True)

    before = desk.files()
    desk.ask('display-stopped')
    desk.records('display-stopped')
    session.key(*AGENT_SUMMON)
    session.wait('the drawer is away', lambda: not desk.view()['drawer_up'])
    time.sleep(2)
    session.capture('agent-recording-mark-named')
    session.key('meta_l', 'sysrq')
    desk.recordings.wait_for('idle', "Super+Print stops the Agent's recording")
    session.capture('agent-recording-stopped')
    session.key(*AGENT_SUMMON)
    session.wait('the drawer is back', lambda: desk.view()['drawer_up'])
    desk.made('display-stopped', before, 'The person stopped it.', desk.told('display-stopped'))
    session.check('and opened no picker', 'recording picker=true' not in session.shell_log().split('yolo-menu')[-1])


def overtaken(desk):
    """The Agent's recording begins while the person picks, and ends when theirs starts, with their camera."""
    session, recordings = desk.session, desk.recordings
    before, persons, told = desk.files(), recordings.files(), finished(session)
    recording.camera_plugged_in(session)
    recording.picker(session)
    session.key('b')
    offset = len(session.shell_log())
    desk.ask('display-overtaken')
    desk.records('display-overtaken')
    time.sleep(1.5)
    session.capture('agent-recording-beside-picker')
    session.check('the picker stays open', 'recording picker=false' not in session.shell_log()[offset:])
    logged(session, 'SHELL recording countdown=true', lambda: session.key('ctrl', 'a'))
    session.capture('agent-recording-beside-countdown')
    session.check("the camera is off beside the Agent's recording", not recording.is_on(session))
    session.wait("the person's own begins", lambda: (now := recordings.status())['state'] == 'recording'
                 and not now.get('thread'), 20)
    session.capture('agent-recording-made-way')
    session.wait('and the person is in it', lambda: recordings.status()['camera'] == 'on' and recording.is_on(session))
    session.key(*AGENT_SUMMON)
    session.wait('the drawer is away again', lambda: not desk.view()['drawer_up'])
    session.wait('and sees themselves', lambda: recording.bubble_on_display(
        session, 'agent-recording-made-way-camera').is_one_disc(), 15)
    session.key(*AGENT_SUMMON)
    session.wait('the drawer is up again', lambda: desk.view()['drawer_up'])
    session.check("the Agent's is saved first", len(desk.files() - before) == 1)
    answer = desk.told('display-overtaken')
    session.check('the Agent begins no other in that turn', len(desk.files() - before) == 1
                  and 'Ask them what they want before you record again' in answer, answer)
    state = recordings.status()
    session.check("the person's own goes on", state['state'] == 'recording' and not state.get('thread'), json.dumps(state))
    recording.carded(session, lambda: session.key('meta_l', 'sysrq'), "the person's own", hold=False)
    recordings.new_file(persons, "the person's own is saved")
    session.check('and its camera is let go of', not recording.is_on(session))
    recording.unplug(session, recording.CAMERA)
    session.check('only that one is told of', finished(session) == (told[0] + 1, told[1]), str(finished(session)))
    time.sleep(6)


def run(session):
    recordings = recording.Recordings(session)
    persons = recordings.files()
    recording.cards_leave(session)
    told = finished(session)
    clip(session, 600)
    window = next(c for c in session.snapshot()['clients'] if c['title'] == 'recording-clip')
    tmp = '/tmp/crowbar-drawer-check'
    with StubModelSession(session, tmp, seed_clipboard=False, rules=rules(tmp, window['address'])) as stub:
        session.key(*AGENT_SUMMON)
        session.wait('the drawer reaches idle Lever', lambda: drawer_reached_lever_idle(session.agent_view()))
        stub.write_opencode_cfg(include_spare=False)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (v := session.agent_view())
                     and stub.control(v, 'send') and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        desk = Desk(stub, recordings)
        once(desk)
        allowance(desk)
        yolo_mode(desk)
        ends(desk)
        session.check("none of them is among the person's own", recordings.files() == persons)
        session.check('no card and no notification told of any', finished(session) == told,
                      f'{told} before and {finished(session)} after')
        overtaken(desk)
        desk.stub.lever_surface({'op': 'delete', 'thread': desk.thread})
        session.wait("the thread's recordings go with it", lambda: not desk.files(), 60)
        session.key(*AGENT_SUMMON)
    session.run("pkill -x mpv; pkill -f '[n]ode.name=recording-' || true")
