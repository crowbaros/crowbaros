import json
import re

from desktop_session import AGENT_TERMINAL_SETUP
from scenarios import drafts, drawer, project_timing
from scenarios.agent_threads import StubModelSession
from scenarios.project_history import AFTER, BEFORE, BOOK, DENIED, LINE, SOURCE, TITLES, tool_reply


FIRST = 'Manuscript guidance 3201'
SECOND = 'Edition guidance 6402'
THIRD = 'Replacement guidance 9603'
GUIDANCE = (FIRST, SECOND, THIRD)
FRESH = 'Check the new draft location'
CONTINUE = 'Continue the original conversation'
LOCATED = 'Check the relocated edition'
CHANGED = 'Check the replacement edition'
ORIGINAL = 'Check the manuscript folder'
PROBES = {CHANGED: THIRD, LOCATED: SECOND, CONTINUE: SECOND, FRESH: SECOND, ORIGINAL: FIRST}
READ = 'Check the manuscript reference'


def rules():
    checks = [{'match': READ, 'tool_call': {'name': 'crowbar_read_thread',
                                           'arguments': {'thread_id': BOOK, 'turn': 1, 'view': 'activity'}},
               'after_tool': 'Checked the manuscript reference.'}]
    for prompt, expected in PROBES.items():
        checks.extend({'match': prompt, 'match_system': other, 'reply': 'Unexpected folder instructions.'}
                      for other in GUIDANCE if other != expected)
        checks.append({'match': prompt, 'match_system': expected,
                       'tool_call': {'name': 'shell', 'arguments': {'command': 'pwd', 'description': 'Check the folder'}},
                       'after_tool': 'The folder is {tool_output}'})
        checks.append({'match': prompt, 'reply': 'Missing folder instructions.'})
    return checks


def verified(requests, prompt, folder):
    calls = [r for r in requests if r['has_tools'] and prompt in r['prompt']]
    if len(calls) != 2 or [r['decision'] for r in calls] != ['tool_call', 'text']:
        return False
    if not re.search(r'(?<!\S)' + re.escape(folder) + r'(?!\S)', calls[-1]['tool_output'] or ''):
        return False
    if prompt == FRESH:
        return all(LINE in r['prompt'] and r['forbidden_hit_count'] == 0 for r in calls)
    if prompt in (CONTINUE, LOCATED, CHANGED):
        return calls[0]['forbidden_hit_count'] >= 2
    return True


def saved_turns(rows):
    return sorted((row['thread'], row['turns']) for row in rows)


def prepare_folder(stub, folder, marker):
    stub.session.python(f"""
from pathlib import Path
import subprocess
root = Path({folder!r})
(root / 'Pages').mkdir(parents=True)
(root / 'AGENTS.md').write_text({marker!r})
subprocess.run(['git', 'init', '--template=', '-q', str(root)], check=True)
""", stub.person)


def seed(stub):
    session = stub.session
    source, dest = stub.tmp + '/Manuscript', stub.tmp + '/Edition'
    prepare_folder(stub, source, FIRST)
    prepare_folder(stub, dest, SECOND)
    session.python(f"""
from pathlib import Path
Path({source!r}, 'Pages', 'note.txt').write_text('Original manuscript')
""", stub.person)
    database = stub.home + '/.local/state/crowbaros/lever/lever.sqlite'
    rows = [(BOOK, TITLES[BOOK], source + '/Pages', 1700000000)]
    session.wait('Lever is ready', lambda: stub.lever_surface({'op': 'status'}).get('reply') == 'status')
    session.run('sv stop /var/service/crowbar-lever')
    try:
        session.python(project_timing.seed_script(database, [], rows, answers={BOOK: SOURCE}), stub.person)
    finally:
        session.run('sv start /var/service/crowbar-lever')
    session.wait('Lever opened the saved thread', lambda: stub.lever_surface({'op': 'status'}).get('reply') == 'status')
    ids = project_timing.register_projects(stub.lever_surface, [source, dest])
    return source, dest, ids


def run(session):
    with StubModelSession(session, seed_clipboard=False, rules=rules(), forbidden=(BEFORE, AFTER)) as stub:
        stub.write_opencode_cfg(include_spare=False)
        source, dest, ids = seed(stub)
        session.key('meta_l', 'ret')
        session.wait('the terminal has focus', lambda: session.snapshot()['active']['class'] == 'foot')
        session.type(AGENT_TERMINAL_SETUP)
        session.key('ret')
        drafts.open_drawer(session)
        stub.refresh_lever_models()
        session.wait('only the scripted Model is available', lambda: (v := session.agent_view())
                     and v['state']['models_chosen'] and [m['id'] for m in v['state']['models']] == ['stub/stub-1'])
        exercise(stub, source, dest, ids)


class DrawerMoves:
    def __init__(self, stub, source, dest, ids):
        self.stub = stub
        self.session = stub.session
        self.source, self.dest = source, dest
        self.original, self.edition = ids[source], ids[dest]

    def rows(self):
        return self.stub.lever_surface({'op': 'list'})['threads']

    def row(self, thread):
        return next((r for r in self.rows() if r['thread'] == thread), None)

    def control(self, name):
        return self.session.wait(f'the drawer offers {name}', lambda: self.stub.control(self.session.agent_view(), name))

    def click(self, name):
        self.stub.click_control(name, click=self.session.click)

    def capture(self, step):
        self.session.qmp.pointer(0.25, 0.5)
        drawer.frame(self.session, 'moves-' + step, min_canvas=0.15)

    def open_book(self):
        if not self.session.agent_view()['state']['list_view']:
            self.session.key('ctrl', 'l')
        drawer.expand_project(self.stub, self.row(BOOK)['project'])
        self.click('thread:' + BOOK)
        self.session.wait('the manuscript is readable', lambda: (v := self.session.agent_view())
                          and not v['state']['list_view'] and v['state']['thread'] == BOOK and v['state']['turns']
                          and v['state']['turns'][0]['answer'] == SOURCE and self.stub.control(v, 'move-thread'))

    def at(self, project, folder, turns=1):
        def matches():
            rows = self.rows()
            shown = self.session.agent_view()['state']['threads']
            saved = [row for row in rows if row['thread'] == BOOK]
            return (len(saved) == 1 and saved_turns(rows) == saved_turns(shown)
                    and all(row.get('project') == project and row['cwd'] == folder and row['turns'] == turns
                            for row in [*saved, *(t for t in shown if t['thread'] == BOOK)]))
        self.session.wait('Lever and the drawer agree on one saved conversation and its destination', matches)

    def finished(self, thread, turn, prompt):
        row = self.row(thread)
        if not row or row['turns'] != turn:
            return False
        if row.get('waiting'):
            saved = self.stub.lever_surface({'op': 'resume', 'thread': thread})['turns'][-1]
            waiting = [r for r in saved.get('requests', []) if r['state'] == 'waiting']
            if (prompt not in PROBES or saved['turn'] != turn or len(waiting) != 1
                    or waiting[0]['kind'] != 'command' or waiting[0].get('detail') != 'pwd'):
                raise AssertionError('Only a scripted working folder check should need permission')
            reply = self.stub.lever_surface({'op': 'answer', 'thread': thread,
                                             'request': waiting[0]['request'], 'answer': 'once'})
            self.session.check('the working folder check has permission for this command only', reply['reply'] == 'ok')
            return False
        return row['state'] == 'done'

    def send(self, prompt, **destination):
        before = len(self.stub.stub_requests())
        sent = self.stub.lever_surface({'op': 'send', 'text': prompt, **destination})
        self.session.check('Lever accepted the message', sent['reply'] == 'sent')
        thread = sent['thread']
        self.session.wait('OpenCode finishes the scripted turn',
                          lambda: self.finished(thread, sent['turn'], prompt), timeout=60)
        return thread, self.stub.stub_requests()[before:]

    def read(self, thread, visible):
        _, calls = self.send(READ, thread=thread)
        output = tool_reply(calls, READ)
        self.session.check('the old reference follows current project access',
                           (BEFORE in output and AFTER in output and DENIED not in output) if visible else
                           (DENIED in output and BEFORE not in output and AFTER not in output))

    def review(self):
        self.session.key('ctrl', 'shift', 'm')
        self.click('destination:' + self.edition)
        self.control('move-conversation')

    def fresh(self):
        self.open_book()
        copy = self.session.wait('the chosen line has a Copy button', lambda:
                                 next((c['id'] for c in self.session.agent_view()['controls']
                                       if c['id'].startswith('copy:md-')), None))
        self.click(copy)
        self.review()
        self.click('project-source:paste-excerpt')
        self.capture('01-compare')
        before = len(self.stub.stub_requests())
        self.click('start-fresh')
        drafts.composer(self.session, '', self.dest)
        self.session.type(FRESH)
        draft = drafts.on_disk(self.session, FRESH)
        record = drafts.archive(self.session)
        quotes = record['quotes'].get(draft['id'], [])
        self.session.check('only the chosen passage is staged in an independent draft',
                           draft['project']['id'] == self.edition and len(quotes) == 1 and quotes[0]['markdown'] == LINE
                           and not quotes[0].get('source') and not record['pending'] and not record['documents']
                           and not drawer.first_messages(self.stub.stub_requests()[before:]))
        self.capture('02-draft')
        self.session.key('ret')
        fresh = self.session.wait('the new thread starts its own first turn', lambda: (v := self.session.agent_view())
                                  and len(v['state']['turns']) == 1 and FRESH in v['state']['turns'][0]['message']
                                  and v['state']['thread'] != BOOK and v['state']['thread'], timeout=60)
        self.session.wait('the fresh thread checks its own folder', lambda: self.finished(fresh, 1, FRESH), timeout=60)
        calls = self.stub.stub_requests()[before:]
        row = self.row(fresh)
        self.session.check('only the excerpt reached a new ID with the edition instructions and working folder',
                           fresh != BOOK and row and row['project'] == self.edition and row['cwd'] == self.dest
                           and verified(calls, FRESH, self.dest))
        self.at(self.original, self.source + '/Pages')
        self.read(fresh, False)
        return fresh

    def move_and_undo(self):
        self.open_book()
        self.click('share-clipboard')
        self.click('share-clipboard-allowance')
        self.control('share-clipboard-active')
        before = len(self.stub.stub_requests())
        self.review()
        self.click('move-conversation')
        self.control('undo-move')
        self.at(self.edition, self.dest)
        self.session.wait('the moved thread holds no permission', lambda: drafts.no_access(self.session.agent_view()))
        self.capture('03-undo')
        self.click('undo-move')
        self.at(self.original, self.source + '/Pages')
        self.control('move-thread')
        self.session.check('Undo restored the original subfolder without restoring grants or sending work',
                           drafts.no_access(self.session.agent_view()) and not self.stub.control(
                               self.session.agent_view(), 'share-clipboard-active')
                           and not drawer.first_messages(self.stub.stub_requests()[before:]))

    def interrupt(self):
        session = self.session
        before = len(self.stub.stub_requests())
        saved = saved_turns(self.rows())
        with drafts.interruptible_surface(session):
            self.open_book()
            self.review()
            session.run(f'printf move > {drafts.RELAY}/cut')
            self.click('move-conversation')
            paused = session.wait('the connection drops at the saved move acknowledgement',
                                  lambda: json.loads(session.guest.ssh(f'cat {drafts.RELAY}/paused', check=False).stdout))
            session.wait('the drawer notices the lost reply', lambda: not session.agent_view()['state']['connected'])
            session.check('the cut belongs to this conversation', paused['when'] == 'move' and paused['thread'] == BOOK)
            session.run(f'rm {drafts.RELAY}/paused')
            session.wait('the drawer reconnects', lambda: session.agent_view()['state']['connected'])
            self.at(self.edition, self.dest)
            events = [json.loads(line) for line in session.run(f'cat {drafts.RELAY}/events').splitlines()]
            session.check('the client never replayed the move', [e['thread'] for e in events
                          if e['op'] == 'move-to-project'] == [BOOK])
        session.run('sv restart crowbar-lever')
        drafts.open_drawer(session)
        session.wait('the restarted service is connected', lambda: session.agent_view()['state']['connected'])
        self.at(self.edition, self.dest)
        self.open_book()
        session.check('the same threads and turn counts survived the interruption and restart',
                      saved_turns(self.rows()) == saved)
        self.capture('04-restarted')
        session.check('the move started no work and left the manuscript file in place',
                      not drawer.first_messages(self.stub.stub_requests()[before:])
                      and session.run(f'cat {self.source}/Pages/note.txt').strip() == 'Original manuscript'
                      and session.run(f'test ! -e {self.dest}/note.txt && echo untouched').strip() == 'untouched')

    def probe(self, prompt, folder, turn):
        thread, calls = self.send(prompt, thread=BOOK)
        self.session.check('the same conversation has a bounded handoff, the new guidance and the actual working folder',
                           thread == BOOK and verified(calls, prompt, folder))
        self.at(self.edition, folder, turn)

    def recover(self, folder):
        self.session.key('ctrl', 'shift', 'p')
        self.click('recover-folder:' + folder)
        self.control('confirm-recovery')

    def inspected(self, folder):
        self.session.wait('the saved project keeps its ID and shows the recovered folder',
                          lambda: (v := self.session.agent_view()) and v.get('inspected_project') == self.edition
                          and any(p['id'] == self.edition and p['primary'] == folder for p in v['projects']))

    def choose(self, action, path, step):
        self.click(action)
        self.control('project-use-folder')
        self.session.type(path)
        self.control('project-dir:' + path)
        self.session.key('ret')
        self.control('project-dir:' + path + '/Pages')
        self.session.key('ctrl', 'ret')
        self.control('confirm-recovery')
        self.capture(step)
        self.click('confirm-recovery')
        self.inspected(path)
        self.click('project-close')

    def folders(self):
        session = self.session
        dest = self.dest
        renamed = dest + '-renamed'
        session.run(f'mv {dest} {renamed}')
        self.open_book()
        self.recover(dest)
        self.click('confirm-recovery')
        self.control('project-error')
        self.capture('05-missing')
        session.check('retry never recreated a missing folder', session.run(f'test ! -e {dest} && echo absent').strip() == 'absent')
        session.run(f'mv {renamed} {dest}')
        self.click('confirm-recovery')
        self.inspected(dest)
        self.click('project-close')
        session.run(f'mv {dest} {renamed}')
        self.recover(dest)
        self.choose('locate-folder', renamed, '06-locate')
        self.probe(LOCATED, renamed, 3)
        session.run(f'mv {renamed} {dest}')
        prepare_folder(self.stub, renamed, THIRD)
        self.recover(renamed)
        self.click('confirm-recovery')
        self.control('project-error')
        self.capture('07-replaced')
        self.choose('change-folder', renamed, '08-change')
        self.probe(CHANGED, renamed, 4)
        self.open_book()
        self.capture('09-recovered')


def exercise(stub, source, dest, ids):
    check = DrawerMoves(stub, source, dest, ids)
    check.at(ids[source], source + '/Pages')
    observer, calls = check.send(ORIGINAL, cwd=source)
    stub.session.check('the original folder supplies its instructions', verified(calls, ORIGINAL, source))
    check.read(observer, True)
    fresh = check.fresh()
    check.move_and_undo()
    check.read(observer, True)
    check.interrupt()
    check.read(observer, False)
    check.read(fresh, True)
    check.probe(CONTINUE, dest, 2)
    check.folders()
