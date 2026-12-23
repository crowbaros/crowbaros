"""Archive and delete threads whose windows are still open on the person's workspace."""
import base64
from datetime import datetime
import json
import re
import shlex
import time

from desktop_session import AGENT_SUMMON
from scenarios import drafts
from scenarios.agent_threads import StubModelSession


ROOT = '/tmp/crowbar-archive-windows'
EDITOR = 'com.crowbaros.Editor'
TEXT = 'The ferry leaves at dawn.\n'
ADDED = 'Bring the map. '
ROUTE = 'route.txt'
PACKING = 'packing.txt'
TIDES = 'tides.txt'
LOG = 'log.txt'
FILES = {ROUTE: 'Open the route notes', PACKING: 'Open the packing list', TIDES: 'Open the tide table',
         LOG: 'Open the log book'}
PROMPT = (140, 186)
DISCARD = {PACKING: (455, 186), LOG: (425, 186)}
BODY = (400, 400)
TERMINAL = 'Count the waves in a terminal'
COUNTING = 'sleep 4242'

WATCH = """
import json, socket, struct, time

def shell():
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(3)
        s.connect('/run/user/1001/crowbaros-shell/control.sock')
        s.sendall(b'snapshot')
        return json.loads(s.makefile('rb').read())

lever = socket.socket(socket.AF_UNIX)
lever.connect('/run/crowbar-lever/surface')
stream = lever.makefile('rb')

def read():
    return json.loads(stream.read(struct.unpack('>I', stream.read(4))[0]))

def send(message):
    body = json.dumps(message).encode()
    lever.sendall(struct.pack('>I', len(body)) + body)

send({'version': 1})
read()
last = None
while True:
    send({'op': 'list', 'archived': True})
    while 'threads' not in (reply := read()):
        pass
    row = {'windows': [[c.get('thread'), c['title'], c['workspace']['id']] for c in shell()['clients']],
           'threads': {t['thread']: [bool(t.get('archived')), t.get('closing')] for t in reply['threads']}}
    if row != last:
        print(json.dumps({'at': time.time(), **row}), flush=True)
        last = row
    time.sleep(0.03)
"""


def opens(command, described):
    return {'name': 'shell', 'arguments': {
        'command': f'setsid -f {command} </dev/null >/dev/null 2>&1; echo OPENED', 'description': described}}


def rules():
    documents = [{'match': message, 'tool_call': opens(f'crowbaros-editor "$PWD/{name}"', message),
                  'after_tool': f'{name} is open.'} for name, message in FILES.items()]
    return [*documents, {'match': TERMINAL, 'tool_call': opens(f'foot {COUNTING}', TERMINAL),
                         'after_tool': 'The terminal is counting.'}]


def windows(session, thread):
    return [w for w in session.snapshot()['clients'] if w.get('thread') == thread]


def requests(log, thread):
    """When Lever began to wait for a thread's windows, each time it did."""
    found = re.findall(rf'^(\S+)Z harness: the end of {re.escape(thread)} waits for', log, re.MULTILINE)
    return [datetime.fromisoformat(at + '+00:00').timestamp() for at in found]


def spans(rows, thread, asked):
    """Seconds from a request to its notice, and from the last window's end to the thread's.
    Either is None when it never came."""
    after = [r for r in rows if r['at'] > asked]
    told = next((r['at'] for r in after if r['threads'].get(thread, [False, None])[1]), None)
    gone = next((r['at'] for r in after if not any(owner == thread for owner, *_ in r['windows'])), None)
    ended = next((r['at'] for r in after if r['threads'].get(thread, [True])[0]), None)
    return told and told - asked, gone and ended and ended - gone


def noticed(rows, thread):
    return any(r['threads'].get(thread, [False, None])[1] for r in rows)


def names(closing, name):
    """Whether the notice names Editor's window on workspace 1 and says each part once."""
    return closing['count'] == 1 and closing['windows'] == [f'Workspace 1: Editor — {name}']


class Threads:
    """The threads of this check, each with one window of its own."""

    def __init__(self, stub):
        self.stub, self.session, self.folder = stub, stub.session, stub.tmp + '/Notes'

    def row(self, thread):
        threads = self.stub.lever_surface({'op': 'list', 'archived': True})['threads']
        return next((t for t in threads if t['thread'] == thread), None)

    def saved(self, name):
        return base64.b64decode(self.session.run('base64 ' + shlex.quote(f'{self.folder}/{name}'))).decode()

    def runs(self, command):
        pattern = f'[{command[0]}]{command[1:]}'
        return bool(self.session.guest.ssh('pgrep -f ' + shlex.quote(pattern), check=False).stdout.strip())

    def timeline(self):
        return [json.loads(line) for line in self.session.run(f'cat {ROOT}/watch.jsonl').splitlines()]

    def spans(self, thread):
        log = self.session.run(f'cat {self.stub.home}/.local/state/crowbaros/lever/lever.log')
        return spans(self.timeline(), thread, requests(log, thread)[-1])

    def capture(self, step):
        time.sleep(0.6)
        self.session.capture('archive-windows-' + step)

    def click(self, control):
        self.stub.click_control(control, click=self.session.click)

    def control(self, name, there=True):
        return self.session.wait(f'the drawer {"offers" if there else "drops"} {name}', lambda: (
            v := self.session.agent_view()) and bool(self.stub.control(v, name)) == there and v)

    def threads(self):
        session = self.session
        if session.snapshot()['active']['address']:
            session.key(*AGENT_SUMMON)
        session.wait('the drawer has the keyboard', lambda: session.agent_view()['drawer_up']
                     and not session.snapshot()['active']['address'])
        if not session.agent_view()['state']['list_view']:
            session.key('ctrl', 'l')

    def start(self, message, title, app=EDITOR):
        session = self.session
        sent = self.stub.lever_surface({'op': 'send', 'cwd': self.folder, 'text': message,
                                        'model': 'stub/stub-1', 'mode': 'full-access'})
        session.check(f'Lever starts “{title}”', sent.get('reply') == 'sent', json.dumps(sent))
        thread = sent['thread']
        window = session.wait('its window opens in the Agent’s workspace', lambda: next((
            w['address'] for w in windows(session, thread) if w['class'] == app and w['workspace']['id'] == 0), None),
            timeout=60)
        session.wait('its turn is done', lambda: self.row(thread)['state'] == 'done')
        self.stub.lever_surface({'op': 'rename', 'thread': thread, 'title': title})
        return thread, window

    def bring(self, thread, window):
        """Visits the Agent's workspace and moves the window from there to workspace 1."""
        session = self.session
        self.threads()
        self.click('thread:' + thread)
        self.control('send')
        session.key('ctrl', 'shift', 'w')
        session.wait('the Agent’s workspace shows', lambda: session.snapshot().get('visiting') == thread)
        self.focus(window)
        session.key('meta_l', 'shift', '1')
        session.key('meta_l', '1')
        session.wait('the window is on the person’s workspace', lambda: not session.snapshot().get('visiting')
                     and [w['workspace']['id'] for w in windows(session, thread)] == [1])
        self.focus(window)

    def focus(self, window, at=BODY):
        self.session.click(*at)
        self.session.wait('the window has the keyboard', lambda: self.session.snapshot()['active']['address'] == window)

    def edited(self, name, title):
        thread, window = self.start(FILES[name], title)
        self.bring(thread, window)
        self.session.key('ctrl', 'home')
        self.session.type(ADDED)
        return thread, window

    def choose(self, thread, item):
        self.threads()
        row = self.stub.control(self.control('thread:' + thread), 'thread:' + thread)
        self.session.qmp.pointer((row['x'] + 60) / 1280, (row['y'] + row['h'] / 2) / 960)
        for down in (True, False):
            self.session.qmp.command('input-send-event', events=[
                {'type': 'btn', 'data': {'down': down, 'button': 'right'}}])
        self.click('thread-menu:' + item)

    def asked(self, thread, name, end='archive'):
        """Waits for the notice and checks that nothing has ended yet."""
        self.control('keep-thread:' + thread)
        self.control('end-windows:' + thread)
        row = self.row(thread)
        closing = row['closing']
        delay = self.spans(thread)[0]
        self.session.check(f'the notice names workspace 1, Editor and {name} once each after about two seconds',
                           closing['end'] == end and not closing.get('paused') and names(closing, name)
                           and 1.9 <= delay <= 3, f'{closing}, {delay:.2f} s')
        self.session.check('the thread, its window and the saved file are untouched', not row['archived']
                           and len(windows(self.session, thread)) == 1 and self.saved(name) == TEXT)

    def archived(self, thread, name, text):
        session = self.session
        session.wait('the window goes', lambda: not windows(session, thread))
        self.control('undo-organization')
        delay = self.spans(thread)[1]
        session.check('the thread is archived about half a second later', self.row(thread)['archived']
                      and 0.4 <= delay <= 1.5, f'{delay:.2f} s')
        session.check(f'Editor has ended and {name} holds what was saved',
                      not self.runs('crowbaros-editor') and self.saved(name) == text)


def run(session):
    with StubModelSession(session, tmp=ROOT, seed_clipboard=False, rules=rules()) as stub:
        stub.write_opencode_cfg(include_spare=False)
        session.python(f"""
from pathlib import Path
folder = Path({ROOT!r}) / 'Notes'
folder.mkdir()
for name in {list(FILES)!r}:
    (folder / name).write_text({TEXT!r})
""", stub.person)
        drafts.open_drawer(session)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (state := session.agent_view()['state'])
                     and state['models_chosen'] and [m['id'] for m in state['models']] == ['stub/stub-1'])
        session.guest.ssh(f'cat > {ROOT}/watch.py', input=WATCH)
        session.run(f'setsid -f chpst -u crowbar-shell:crowbar-shell python3 {ROOT}/watch.py '
                    f'>{ROOT}/watch.jsonl 2>{ROOT}/watch.err </dev/null')
        try:
            exercise(Threads(stub))
        finally:
            (session.work / 'archive-windows-timeline.jsonl').write_text(session.run(f'cat {ROOT}/watch.jsonl'))
            session.run(f"pkill -f '^python3 {ROOT}/watch.py$' || true")


def exercise(threads):
    session = threads.session
    route, window = threads.edited(ROUTE, 'Route notes')
    threads.capture('01-edited')
    threads.choose(route, 'archive')
    threads.asked(route, ROUTE)
    threads.capture('02-asked')
    threads.focus(window, PROMPT)
    session.key('esc')
    threads.capture('03-canceled')
    session.key('ctrl', 'a')
    session.key('ctrl', 'c')
    session.check('Cancel keeps the typed text', session.clipboard(
        'text/plain;charset=utf-8', EDITOR, refocus=BODY).decode() == ADDED + TEXT)
    session.check('Cancel keeps the window and the thread', len(windows(session, route)) == 1
                  and not threads.row(route)['archived'])
    threads.click('keep-thread:' + route)
    threads.control('keep-thread:' + route, there=False)
    session.check('Keep thread leaves nothing waiting', not threads.row(route).get('closing')
                  and not threads.row(route)['archived'] and len(windows(session, route)) == 1)
    threads.capture('04-kept')

    threads.choose(route, 'archive')
    threads.asked(route, ROUTE)
    threads.focus(window, PROMPT)
    session.key('esc')
    session.key('ctrl', 's')
    session.wait('Editor saves the text', lambda: threads.saved(ROUTE) == ADDED + TEXT)
    threads.capture('05-saved')
    session.key('ctrl', 'w')
    threads.archived(route, ROUTE, ADDED + TEXT)
    threads.capture('06-archived')
    threads.click('undo-organization')
    session.wait('Undo brings the thread back', lambda: not threads.row(route)['archived'])

    packing, _ = threads.edited(PACKING, 'Packing list')
    threads.choose(packing, 'archive')
    threads.asked(packing, PACKING)
    session.click(*DISCARD[PACKING])
    threads.archived(packing, PACKING, TEXT)
    threads.capture('07-discarded')

    tides, _ = threads.edited(TIDES, 'Tide table')
    threads.choose(tides, 'archive')
    threads.asked(tides, TIDES)
    threads.capture('08-end-anyway')
    threads.click('end-windows:' + tides)
    session.wait('End anyway archives the thread', lambda: threads.row(tides)['archived'])
    session.check('End anyway ends Editor and leaves the saved file as it was',
                  not windows(session, tides) and not threads.runs('crowbaros-editor') and threads.saved(TIDES) == TEXT)
    threads.control('undo-organization')
    threads.capture('09-ended')

    log, _ = threads.start(FILES[LOG], 'Log book')
    threads.choose(log, 'archive')
    session.wait('a thread with its window in the Agent’s workspace is archived', lambda: threads.row(log)['archived'])
    session.check('it is archived with no notice and its Editor ends', not noticed(threads.timeline(), log)
                  and not windows(session, log) and not threads.runs('crowbaros-editor'))
    threads.capture('10-no-window')

    waves, window = threads.start(TERMINAL, 'Wave counter', 'foot')
    threads.bring(waves, window)
    session.check('the terminal’s command runs', threads.runs(COUNTING))
    threads.choose(waves, 'delete')
    threads.click('confirm-delete')
    session.wait('the thread with the terminal is deleted', lambda: threads.row(waves) is None)
    session.check('the terminal closes with no notice and its command ends', not noticed(threads.timeline(), waves)
                  and not windows(session, waves) and not threads.runs(COUNTING))
    threads.capture('11-terminal')

    last, _ = threads.edited(LOG, 'Log book')
    threads.choose(last, 'delete')
    threads.control('confirm-delete')
    session.key('shift', 'tab')
    session.key('ret')
    threads.asked(last, LOG, end='delete')
    for _ in ('Lever Settings', 'End anyway', 'Keep thread'):
        session.key('shift', 'tab')
    threads.capture('12-delete-asked')
    session.key('ret')
    threads.control('keep-thread:' + last, there=False)
    kept = threads.row(last)
    session.check('Keep thread answers a delete from the keyboard', kept and not kept.get('closing')
                  and len(windows(session, last)) == 1 and threads.saved(LOG) == TEXT)
    threads.capture('13-delete-kept')
    threads.choose(last, 'delete')
    threads.click('confirm-delete')
    threads.asked(last, LOG, end='delete')
    session.click(*DISCARD[LOG])
    session.wait('Discard deletes the thread', lambda: threads.row(last) is None)
    session.check('the saved file outlives the thread', threads.saved(LOG) == TEXT and not windows(session, last))
    threads.capture('14-deleted')
