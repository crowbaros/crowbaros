#!/usr/bin/env python3
"""The exploratory run: the Agent on a real Model, given things a person asks for.

Run: CROWBAROS_LAB_CLAUDE_CODE_OAUTH_TOKEN=... lab/void/exploratory_run.py [--only TASK] [--no-build]

A scored run, such as the desktop check, uses `stub_model.py`, so its result
moves only when CrowbarOS does. This run is the other kind. Nobody scores it.
It builds Base with the lab account and boots a new copy of its disk, as the
desktop check does. Then it installs Claude Code by its recipe and signs it
in with a token from the runner's environment. Each task in
`exploratory_tasks.json` is typed into a new thread on Claude Fable 5.2, and
the run says yes to every request, share, and ask, as the person who asked
would. Then it looks for what the task should have left behind. It writes
findings and shots for the hill-climb skill to file from.

The token is made once, outside the repo, with `claude setup-token`. The run
reads it from CROWBAROS_LAB_CLAUDE_CODE_OAUTH_TOKEN and hands it to the guest
on standard input alone. There it goes into the person's keyring as the
Claude Code instance's sensitive value, CLAUDE_CODE_OAUTH_TOKEN (ADR 0062),
and comes out again when the run ends. The run's log redacts it. Every file
the run keeps is searched for it, and any it is found in is named in the
findings with the token taken out. No shot is kept while the drawer shows it.
The guest's disk is always deleted, killed first if it will not stop: the lab
account's password is published, so a disk that ever held the token is not
kept.

Lever reads a sensitive value from the keyring only once #631 lands. Until
then the instance stays locked, and the run says so and stops before the
first task.
"""
import argparse
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import sys
import time

LAB = Path(__file__).resolve().parent
if str(LAB) not in sys.path:
    sys.path.insert(0, str(LAB))

import desktop_session  # noqa: E402
import evidence  # noqa: E402
import guest  # noqa: E402

void_base = guest.void_base

# Where the runner keeps the token, and the variable Claude Code reads it from.
# The lab has its own name so a person's own Claude Code token on the runner
# is never taken by mistake.
TOKEN_ENV = 'CROWBAROS_LAB_CLAUDE_CODE_OAUTH_TOKEN'
HARNESS_TOKEN_VAR = 'CLAUDE_CODE_OAUTH_TOKEN'
INSTANCE_ID = 'claude-code'
MODEL = 'claude-fable-5-2'
# New threads start in Ask first, so a command shows the person a request.
MODE = 'ask-first'
TASKS_PATH = LAB / 'exploratory_tasks.json'
RUNS_DIR = guest.ROOT / '.lab/void-exploratory-runs'
FINDINGS_FORMAT = 'crowbaros-exploratory-findings/1'
PERSON_UID = void_base.PERSON_UID
LEVER_PERSON_SOCKET = f'/run/user/{PERSON_UID}/crowbar-lever/person'
# The keyring item's attributes, as `secret-tool` takes them: key, value, ...
# #631 decides what Lever looks up. Change these to match it.
KEYRING_ATTRIBUTES = ('service', 'crowbaros-lever', 'instance', INSTANCE_ID, 'variable', HARNESS_TOKEN_VAR)
# What Fulcrum logs when a thread's ask waits for the person (ADR 0054).
ASK_WAITS = "a thread's ask waits"
# The states a turn ends in.
TURN_ENDS = ('done', 'failed', 'stopped', 'interrupted')
# What may be looked for after a task, and what each kind needs.
LEAVE_KINDS = {'answer': ('contains',), 'file': ('path',), 'window': ('app_id',),
               'snapshot': ('label',), 'command': ('run',)}
STEP_USERS = ('root', 'person', 'app')
# What each task's record in findings.json holds.
TASK_RECORD_KEYS = ('id', 'asked', 'should_leave', 'found', 'thread', 'model', 'answer', 'turn_end',
                    'requests', 'asks', 'shots', 'shots_withheld', 'error', 'seconds')


class MissingToken(Exception):
    """The runner's environment holds no token the run can use."""


class TaskError(ValueError):
    """The tasks file says something the run cannot do."""


class NotSignedIn(RuntimeError):
    """Claude Code is not signed in, so no task can run."""


def read_token(environ):
    """The token in the runner's environment, or MissingToken saying how to
    make one. Never Claude Code's own variable: that may be a person's."""
    value = (environ.get(TOKEN_ENV) or '').strip()
    if not value:
        raise MissingToken(
            f'{TOKEN_ENV} is not set. Make a token once, outside the repo, with '
            f'`claude setup-token`, and set it in the environment of the run.')
    if any(c.isspace() for c in value):
        raise MissingToken(f'{TOKEN_ENV} holds more than one word; it should hold the token alone.')
    return value


class Redactor:
    """Takes one secret out of text and files."""

    MARK = '[token removed]'

    def __init__(self, secret):
        self.secret = secret
        self.raw = secret.encode()

    def redact(self, text):
        text = '' if text is None else str(text)
        return text.replace(self.secret, self.MARK) if self.secret else text

    def holds(self, value):
        """Whether a value, or any JSON it is made of, holds the secret."""
        if not self.secret:
            return False
        text = value if isinstance(value, str) else json.dumps(value, default=str)
        return self.secret in text

    def scrub_tree(self, root):
        """Takes the secret out of every file under `root`, and returns the
        paths, relative to `root`, of those it was in."""
        found = []
        if not self.raw:
            return found
        root = Path(root)
        for path in sorted(root.rglob('*')):
            if path.is_symlink() or not path.is_file():
                continue
            data = path.read_bytes()
            if self.raw in data:
                path.write_bytes(data.replace(self.raw, self.MARK.encode()))
                found.append(path.relative_to(root).as_posix())
        return found


class RedactingLog(evidence.EvidenceLog):
    """The run's log, which never writes or prints the token."""

    def __init__(self, path, redactor):
        super().__init__(path, separator=' — ')
        self.redactor = redactor

    def log(self, message=''):
        super().log(self.redactor.redact(message))

    def record(self, name, condition, detail=''):
        return super().record(self.redactor.redact(name), condition, self.redactor.redact(detail))


def load_tasks(path):
    """The tasks in `path`, each checked for what the run needs of it."""
    tasks = json.loads(Path(path).read_text())['tasks']
    seen = set()
    for task in tasks:
        name = task.get('id')
        if not name or not isinstance(name, str):
            raise TaskError(f'a task has no id: {task!r}')
        if name in seen:
            raise TaskError(f'two tasks are called {name}')
        seen.add(name)
        try:
            desktop_session.qmp_keys_for_text(task.get('ask') or '')
        except ValueError as error:
            raise TaskError(f'{name}: QEMU cannot type its ask: {error}') from None
        if not task.get('ask'):
            raise TaskError(f'{name}: it asks nothing')
        if not task.get('leaves'):
            raise TaskError(f'{name}: it says nothing it should leave behind')
        for leave in task['leaves']:
            needs = LEAVE_KINDS.get(leave.get('kind'))
            if needs is None:
                raise TaskError(f'{name}: no kind of leave is called {leave.get("kind")!r}')
            for field in needs:
                if not leave.get(field):
                    raise TaskError(f'{name}: a {leave["kind"]} it leaves needs {field}')
        for step in task.get('setup', []) + task.get('teardown', []):
            if step.get('as') not in STEP_USERS or not step.get('run'):
                raise TaskError(f'{name}: a step must run as one of {STEP_USERS}: {step!r}')
        if not isinstance(task.get('minutes', 10), (int, float)) or task.get('minutes', 10) <= 0:
            raise TaskError(f'{name}: minutes must be more than none')
    return tasks


def lever_settings(home):
    """Lever's settings for the run: Claude Code on, signed in by a sensitive
    value Lever reads from the keyring, and new threads on Claude Fable 5.2.
    OpenCode is off, so no thread starts on another Model."""
    return {
        'version': 1,
        'instances': [
            {'id': 'opencode', 'kind': 'opencode', 'name': 'OpenCode', 'enabled': False,
             'program': '/usr/local/bin/opencode', 'args': ['acp']},
            {'id': INSTANCE_ID, 'kind': 'claude-code', 'name': 'Claude Code', 'enabled': True,
             'program': f'{home}/.local/bin/claude', 'sensitive_env': [HARNESS_TOKEN_VAR]},
        ],
        'new_thread': {'instance': INSTANCE_ID, 'model': MODEL, 'mode': MODE},
    }


def keyring_command(person, verb):
    """The guest command that stores (reading the value from standard input)
    or clears the token's keyring item, as an app of the person's would."""
    attributes = ' '.join(shlex.quote(a) for a in KEYRING_ATTRIBUTES)
    app = f'chpst -u {shlex.quote(person)} /usr/local/bin/crowbar-launcher as-app timeout 20 secret-tool'
    if verb == 'store':
        return f"{app} store --label={shlex.quote('CrowbarOS lab: Claude Code sign-in')} {attributes}"
    if verb == 'clear':
        return f'{app} clear {attributes}'
    raise ValueError(verb)


def give_token(session, token):
    """Puts the token in the person's keyring, sent on standard input alone."""
    person, _ = session.person()
    result = session.guest.ssh(keyring_command(person, 'store'), check=False, timeout=60, input=token)
    if result.returncode:
        raise RuntimeError(f'secret-tool store exited {result.returncode}: '
                           f'{Redactor(token).redact(result.stderr).strip()}')
    session.log("The token is in the person's keyring as the Claude Code instance's sensitive value")


def take_token(session):
    """Takes the token's item out of the person's keyring."""
    person, _ = session.person()
    result = session.guest.ssh(keyring_command(person, 'clear'), check=False, timeout=60)
    session.log(f"The token's keyring item is cleared (secret-tool exited {result.returncode})")
    return result.returncode == 0


def instance_ready(session):
    """Asks Lever to look at the Claude Code instance, and returns its status
    when it is signed in. Otherwise NotSignedIn says why."""
    person, _ = session.person()
    ask = guest.ask_framed(LEVER_PERSON_SOCKET, {'op': 'check-instances', 'id': INSTANCE_ID},
                           timeout=60, strict=True)
    result = session.guest.ssh(f'chpst -u {shlex.quote(person)} {ask}', check=False, timeout=90)
    try:
        reply = json.loads(result.stdout)
    except ValueError:
        raise NotSignedIn(f'Lever gave no reply to check-instances: {result.stderr.strip()}') from None
    status = next((i for i in reply.get('instances', []) if i.get('id') == INSTANCE_ID), None)
    if status is None:
        raise NotSignedIn(f'Lever lists no {INSTANCE_ID} instance: {json.dumps(reply)[:400]}')
    state = status.get('state')
    if state == 'locked':
        raise NotSignedIn(
            'Lever holds the Claude Code instance locked. Lever does not yet read a sensitive value '
            'from the keyring (#631), so it cannot start Claude Code with the token. The run stops '
            'before its first task.')
    if state != 'signed-in':
        raise NotSignedIn(f'The Claude Code instance is {state}: {status.get("state_detail") or "no detail"}')
    return status


def sign_in_note(status):
    """What the sign-in took, for the findings. Never whose account it is:
    findings are filed as public issues."""
    return (f"{TOKEN_ENV} from the runner, given to Claude Code as {HARNESS_TOKEN_VAR}, the "
            f"instance's sensitive value in the person's keyring; Lever reports the instance "
            f"{status.get('state')}")


def describe(leave):
    """What a task should leave behind, in words."""
    kind = leave['kind']
    if kind == 'answer':
        return f"an answer that says {leave['contains']!r}"
    if kind == 'file':
        holding = f" holding {leave['contains']!r}" if leave.get('contains') else ''
        return f"the file {leave['path']}{holding}"
    if kind == 'window':
        where = " in the thread's Agent's workspace" if leave.get('in_agent_workspace') else ''
        return f"a {leave['app_id']} window{where}"
    if kind == 'snapshot':
        return f"a snapshot labelled {leave['label']}"
    return f"`{leave['run']}` exits 0 as root"


def _look(leave, looker, thread):
    kind = leave['kind']
    if kind == 'answer':
        text = looker.answer() or ''
        return leave['contains'].lower() in text.lower(), text[:500] or 'no answer'
    if kind == 'file':
        content = looker.file(leave['path'])
        if content is None:
            return False, f"no file at {leave['path']}"
        return (leave['contains'] in content if leave.get('contains') else True), content[:500]
    if kind == 'window':
        windows = [w for w in looker.windows() if w.get('class') == leave['app_id']]
        if not windows:
            return False, f"no {leave['app_id']} window is open"
        if not leave.get('in_agent_workspace'):
            return True, json.dumps(windows)[:500]
        if any(w.get('thread') == thread and thread for w in windows):
            return True, f"open in thread {thread}'s Agent's workspace"
        if all(not w.get('thread') for w in windows):
            return False, f"{leave['app_id']} is open on the person's workspace, not the Agent's"
        return False, f"{leave['app_id']} is open in another thread's workspace: {json.dumps(windows)[:400]}"
    if kind == 'snapshot':
        labels = [s.get('label') for s in looker.snapshots()]
        return leave['label'] in labels, ', '.join(map(str, labels)) or 'no snapshots'
    code = looker.command(leave['run'])
    return code == 0, f'exit {code}'


def check_leaves(leaves, looker, thread):
    """Looks for each thing a task should leave behind. Each is said seen or
    not, with what was found: a finding, not a score."""
    found = []
    for leave in leaves:
        try:
            seen, what = _look(leave, looker, thread)
        except Exception as error:  # A look that fails is itself a finding.
            seen, what = False, f'could not look: {error}'
        found.append({'expected': leave, 'seen': bool(seen), 'found': what})
    return found


class GuestLooker:
    """Looks in the guest for what a task left behind."""

    def __init__(self, session, answer):
        self.session = session
        self._answer = answer

    def answer(self):
        return self._answer

    def file(self, path):
        _, home = self.session.person()
        if path.startswith('~/'):
            path = home + path[1:]
        result = self.session.guest.ssh(f'cat {shlex.quote(path)}', check=False)
        return result.stdout if result.returncode == 0 else None

    def windows(self):
        return self.session.snapshot().get('clients', [])

    def snapshots(self):
        person, _ = self.session.person()
        listed = self.session.run(f'chpst -u {person}:{person} /usr/local/bin/crowbar snapshots list --json')
        return json.loads(listed).get('snapshots', [])

    def command(self, run):
        return self.session.guest.ssh(run, check=False, timeout=60).returncode


def run_steps(session, task, steps):
    """Runs a task's setup or teardown steps in the guest."""
    person, home = session.person()
    for step in steps:
        if step['as'] == 'root':
            session.run(step['run'], timeout=300)
        elif step['as'] == 'person':
            session.run(f'chpst -u {person}:{person} env HOME={home} sh -c {shlex.quote(step["run"])}',
                        timeout=300)
        else:
            session.as_app(step['run'], f'/tmp/exploratory-{task["id"]}.log')


def _control(view, cid):
    return next((c for c in view.get('controls', []) if c['id'] == cid), None)


def _waiting(turn, key):
    return [r for r in (turn or {}).get(key, []) if r.get('state') == 'waiting']


def drive_task(session, task, redactor, poll=2.0, clock=time.monotonic, sleep=time.sleep):
    """Types one task into a new thread, plays the person who says yes, and
    returns what was asked, what should have been left, what was found, and
    the shots. Nothing it returns holds the token."""
    record = {'id': task['id'], 'asked': task['ask'], 'should_leave': task['leaves'], 'found': [],
              'thread': None, 'model': None, 'answer': '', 'turn_end': None, 'requests': [], 'asks': 0,
              'shots': [], 'shots_withheld': [], 'error': None, 'seconds': 0}
    started = clock()
    (Path(session.work) / 'shots').mkdir(exist_ok=True)

    def shot(what, view):
        name = f'shots/{task["id"]}-{len(record["shots"]) + len(record["shots_withheld"]) + 1:02d}-{what}'
        if redactor.holds(view):
            record['shots_withheld'].append(what)
            session.log(f'No shot of {what} for {task["id"]}: the drawer shows the token')
            return
        session.capture(name)
        record['shots'].append(name + '.png')

    def click(view, cid):
        if not view.get('drawer_up'):
            session.key('meta_l', 'spc')
            view = session.wait('the drawer opens for an answer', lambda: (v := session.agent_view())
                                and v['drawer_up'] and _control(v, cid) and v)
        c = _control(view, cid)
        session.click_v1(c['x'] + c['w'] / 2, c['y'] + c['h'] / 2)

    try:
        run_steps(session, task, task.get('setup', []))
        if not session.agent_view()['drawer_up']:
            session.key('meta_l', 'spc')
            session.wait('the drawer opens', lambda: session.agent_view()['drawer_up'])
        session.key('ctrl', 'n')
        session.wait('a new thread opens', lambda: (v := session.agent_view())
                     and not v['state']['list_view'] and v['state']['thread'] is None)
        asks_before = session.count(ASK_WAITS)
        session.type(task['ask'])
        session.key('ret')
        deadline = started + 60 * task.get('minutes', 10)
        answered = set()
        view, last, first = None, None, True
        while True:
            view = session.agent_view()
            state = view['state']
            record['thread'] = record['thread'] or state.get('thread')
            record['model'] = state.get('model') or record['model']
            if first:
                shot('asked', view)
                first = False
            turns = state.get('turns') or []
            last = turns[-1] if turns else None
            acted = False
            for request in _waiting(last, 'requests'):
                if request['request'] in answered:
                    continue
                answers = [a['answer'] for a in request.get('answers', [])]
                answer = 'once' if 'once' in answers else answers[0]
                click(view, f"answer:{request['request']}:{answer}")
                answered.add(request['request'])
                record['requests'].append({'kind': request.get('kind'),
                                           'detail': redactor.redact(request.get('detail', '')),
                                           'answered': answer})
                acted = True
            for share in _waiting(last, 'share_requests'):
                if share['request'] in answered:
                    continue
                click(view, f"share-answer:{share['request']}:once")
                answered.add(share['request'])
                record['requests'].append({'kind': share.get('kind'),
                                           'detail': redactor.redact(share.get('detail', '')),
                                           'answered': 'once'})
                acted = True
            if session.count(ASK_WAITS) > asks_before + record['asks']:
                # A thread's ask never brings the drawer up: the yes is given
                # over it, and counts only after half a second shown, unchanged.
                if not view.get('drawer_up'):
                    session.key('meta_l', 'spc')
                    view = session.wait('the drawer opens on the ask', lambda: (v := session.agent_view())
                                        and v['drawer_up'] and v)
                sleep(1.5)
                shot('ask', view)
                session.key('ctrl', 'alt', 'ret')
                record['asks'] += 1
                acted = True
            if last and not acted and last['state']['kind'] in TURN_ENDS:
                record['turn_end'] = last['state']['kind']
                break
            if clock() >= deadline:
                record['turn_end'] = 'timed out'
                break
            sleep(poll)
        record['answer'] = redactor.redact((last or {}).get('answer', ''))
        shot('ended', view)
        record['found'] = check_leaves(task['leaves'], GuestLooker(session, record['answer']), record['thread'])
    except Exception as error:
        record['error'] = redactor.redact(repr(error))
        session.log(f'{task["id"]} broke: {record["error"]}')
    finally:
        try:
            run_steps(session, task, task.get('teardown', []))
        except Exception as error:
            record['error'] = '; '.join(filter(None, [record['error'], f'teardown: {redactor.redact(repr(error))}']))
    record['model'] = redactor.redact(record['model']) if isinstance(record['model'], str) else record['model']
    record['seconds'] = round(clock() - started)
    return record


class Findings:
    """What the run found, for a person or a skill to read: findings.json,
    and the same in findings.md. Nothing in it is a score."""

    def __init__(self, work, run):
        self.work = Path(work)
        self.run = {'kind': 'exploratory', 'harness': 'Claude Code', 'model': MODEL, **run, 'scored': False}
        self.tasks = []

    def add(self, record):
        self.tasks.append(record)

    def write(self):
        path = self.work / 'findings.json'
        path.write_text(json.dumps({'format': FINDINGS_FORMAT, 'run': self.run, 'tasks': self.tasks},
                                   indent=2) + '\n')
        (self.work / 'findings.md').write_text(self.markdown())
        return path

    def markdown(self):
        run = self.run
        lines = ['# Exploratory run', '',
                 'Nobody scores this run. Each task says what was asked, what it should have left behind, '
                 'what was found, and the shots.', '',
                 f"- Revision: {run.get('revision', 'unknown')}{' (with changes not committed)' if run.get('dirty') else ''}",
                 f"- Harness: {run['harness']} {run.get('harness_version') or ''}".rstrip(),
                 f"- Model: {run['model']}",
                 f"- Sign-in: {run.get('sign_in') or 'not reached'}"]
        if run.get('stopped'):
            lines.append(f"- Stopped: {run['stopped']}")
        if run.get('token_found_in'):
            lines.append(f"- The token was found, and taken out, in: {', '.join(run['token_found_in'])}")
        for task in self.tasks:
            lines += ['', f"## {task['id']}", '', f"Asked: {task['asked']}", '', 'Should leave:', '']
            lines += [f'- {describe(leave)}' for leave in task['should_leave']]
            lines += ['', 'Found:', '']
            lines += [f"- {'Seen' if f['seen'] else 'Not seen'}: {describe(f['expected'])}. "
                      f"{' '.join(str(f['found']).split())[:300]}" for f in task['found']] or ['- Nothing was looked at.']
            lines += ['', f"The turn ended {task['turn_end'] or 'unknown'} after {task['seconds']} s, "
                          f"on {task.get('model') or 'an unknown Model'}, in thread {task.get('thread')}."]
            if task['requests'] or task['asks']:
                lines.append(f"The person said yes to {len(task['requests'])} requests and shares "
                             f"and {task['asks']} asks.")
            if task['answer']:
                lines += ['', 'Answer:', '', *[f'> {line}' for line in task['answer'].splitlines()]]
            if task['error']:
                lines += ['', f"Broke: {task['error']}"]
            if task['shots_withheld']:
                lines += ['', f"Shots not kept, as the drawer showed the token: {', '.join(task['shots_withheld'])}"]
            lines += [''] + [f'![{shot}]({shot})' for shot in task['shots']]
        return '\n'.join(lines) + '\n'


class SignedInGuest(guest.Guest):
    """A guest whose disk holds a sign-in, so it can be killed."""

    def kill(self):
        try:
            os.kill(int(self.pidfile.read_text().strip()), signal.SIGKILL)
        except (OSError, ValueError):
            pass
        for _ in range(50):
            if not self.running():
                break
            time.sleep(0.2)
        shutil.rmtree(self.sockets, ignore_errors=True)


def finish(vm, log, redactor):
    """Stops the guest, killing it if it will not stop, deletes its disk
    whatever happened, and takes the token out of every file the run keeps.
    Returns the files it was in."""
    try:
        if vm.running():
            vm.stop()
    except Exception as error:
        log.log(f'Stopping the guest failed: {error}')
    if vm.running():
        vm.kill()
        log.log('The guest did not stop, so it was killed: a disk that held the token is not kept.')
    if vm.discard_disk():
        log.log("The guest's disk is deleted.")
    else:
        log.log("The guest's disk could not be deleted. Delete it by hand: " + str(vm.disk))
    return redactor.scrub_tree(vm.work)


def install_claude_code(session):
    """Installs Claude Code by its recipe, as the person, and returns its version."""
    person, home = session.person()
    as_person = f'su -s /bin/sh {shlex.quote(person)} -c '
    session.run(as_person + shlex.quote(
        f'PATH={home}/.local/bin:/usr/local/bin:/usr/bin:/bin /usr/local/bin/crowbar-install claude-code'),
        timeout=600)
    return session.run(as_person + shlex.quote(f'{home}/.local/bin/claude --version'), timeout=60).strip()


def set_up_lever(session):
    """Writes Lever's settings for the run and restarts Lever on them."""
    person, home = session.person()
    settings = json.dumps(lever_settings(home), indent=2)
    path = f'{home}/.config/crowbaros/lever.json'
    session.run(f"install -d -o {person} -g {person} -m 700 {home}/.config/crowbaros && "
                f"cat > {path} <<'EOF'\n{settings}\nEOF\n"
                f"chown {person}:{person} {path} && chmod 0600 {path}")


def restart_lever(session):
    session.run('sv restart /var/service/crowbar-lever >/dev/null')
    person, _ = session.person()
    ask = guest.ask_framed(LEVER_PERSON_SOCKET, {'op': 'status'}, timeout=3, strict=True)
    session.wait("Lever's person socket answers",
                 lambda: '"reply"' in session.guest.ssh(f'chpst -u {person} {ask}', check=False).stdout,
                 timeout=60)


def main(argv=None, environ=None, preflight=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    guest.add_arguments(parser)
    parser.add_argument('--tasks', type=Path, default=TASKS_PATH, help='the tasks file (default: %(default)s)')
    parser.add_argument('--only', action='append', metavar='TASK', help='run this task alone; may be given again')
    args = parser.parse_args(argv)
    try:
        token = read_token(os.environ if environ is None else environ)
    except MissingToken as error:
        print(error, file=sys.stderr)
        return 2
    tasks = load_tasks(args.tasks)
    if args.only:
        unknown = set(args.only) - {t['id'] for t in tasks}
        if unknown:
            print(f'No task is called {", ".join(sorted(unknown))}', file=sys.stderr)
            return 2
        tasks = [t for t in tasks if t['id'] in args.only]
    (preflight or (lambda: void_base.preflight(vm=True, build=True)))()

    redactor = Redactor(token)
    vm = SignedInGuest.create(RUNS_DIR, 'crowbaros-exploratory-run')
    log = RedactingLog(vm.work / 'run.log', redactor)
    session = desktop_session.DesktopSession(vm, evidence=log)
    findings = Findings(vm.work, {'revision': vm.revision, 'dirty': vm.dirty, 'built': args.build})
    session.log(f'Findings, shots, and a new guest disk: {vm.work}')
    gave = False
    try:
        if not args.build:
            session.log(guest.NOT_EVIDENCE)
        guest.build_base(vm.work / 'build.log', build=args.build)
        vm.start()
        vm.wait_ssh()
        session.qmp = vm.qmp()
        session.ready()
        session.wait('the session starts locked', lambda: session.snapshot().get('locked'))
        session.unlock()
        session.wait('the session unlocks', lambda: not session.snapshot().get('locked'))
        findings.run['harness_version'] = install_claude_code(session)
        session.log(f"Claude Code installed: {findings.run['harness_version']}")
        set_up_lever(session)
        give_token(session, token)
        gave = True
        restart_lever(session)
        status = instance_ready(session)
        findings.run['sign_in'] = sign_in_note(status)
        for task in tasks:
            session.log(f"Task {task['id']}: {task['ask']}")
            record = drive_task(session, task, redactor)
            findings.add(record)
            seen = sum(f['seen'] for f in record['found'])
            session.log(f"Task {task['id']}: the turn ended {record['turn_end']}; "
                        f"{seen} of {len(record['found'])} things it should leave were seen")
    except NotSignedIn as error:
        findings.run['stopped'] = str(error)
        session.log(f'STOPPED: {error}')
    except BaseException as error:
        findings.run['stopped'] = redactor.redact(repr(error))
        session.log(f'STOPPED: {findings.run["stopped"]}')
        if not isinstance(error, Exception):
            raise
    finally:
        if gave:
            try:
                take_token(session)
            except Exception as error:
                session.log(f'Clearing the keyring item failed: {error}')
        if vm.running():
            try:
                session.diagnostics()
            except Exception as error:
                session.log(f'Diagnostics failed: {error}')
        if session.qmp is not None:
            try:
                session.qmp.close()
            except Exception:
                pass
            session.qmp = None
        leaked = finish(vm, log, redactor)
        findings.run['token_found_in'] = leaked
        if leaked:
            session.log('The token was found, and taken out, in: ' + ', '.join(leaked))
        path = findings.write()
        session.log(f'Findings: {path}')
        log.close()
        redactor.scrub_tree(vm.work)
    return 1 if findings.run.get('stopped') else 0


if __name__ == '__main__':
    raise SystemExit(main())
