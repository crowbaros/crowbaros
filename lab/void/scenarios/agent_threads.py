"""End-to-end Agent drawer thread scenarios driven against the local stub Model.

`StubModelSession` owns the stub Model process, test secrets, OpenCode config
helpers, Lever socket helpers, and teardown cleanup so each scenario function
stays focused on one workflow.
"""
import json
import os
import shlex
import time

import guest
from desktop_session import AGENT_SUMMON

void_base = guest.void_base


def chromium_page(title):
    """A page whose content a tree shows: its title, a heading, and a button."""
    return (f'data:text/html,<title>{title}</title><h1>{title} heading</h1>'
            f'<button>{title} button</button>')


def _default_stub_script(tmp, home, foot_id=None, non_foot_id=None):
    rules = [
            {
                'match': 'show-markdown',
                'reply': (
                    '## What I found\n\n'
                    'The check ran **twice** and `echo` printed its mark. See '
                    '[the lab guide](https://example.org/lab) for more.\n\n'
                    '1. Build the image\n'
                    '2. Boot a copy of it\n'
                    '   - under UEFI\n\n'
                    '```sh\nlab/void/desktop_check.py\n```\n\n'
                    '> A turn that ends folds its acts into one line.\n\n'
                    'MARKDOWN_OK'
                ),
            },
            {
                # Hold until the drawer is put away so the root ask arrives with it down (#566).
                'match': 'root-install',
                'tool_call': {
                    'name': 'crowbar_software_install',
                    'arguments': {'packages': ['tree']},
                },
                'hold_until': f'{tmp}/root-install-go',
                'after_tool': 'ROOT_INSTALL_DONE {tool_output}',
            },
            {
                'match': 'run-cmd',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': 'echo DRAWER_CMD_OK && id -un',
                        'description': 'Echo marker and current person',
                    },
                },
                'after_tool': 'Command finished on {model}: {tool_output}',
            },
            {
                'match': 'no-cmd',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': 'echo NO_CMD_RAN',
                        'description': 'A command the person refuses',
                    },
                },
                'after_tool': 'Should not run: {tool_output}',
            },
            {
                'match': 'slow-bg',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': 'sleep 4 && echo BG_DONE_OK',
                        'description': 'Run background sleep command',
                    },
                },
                'after_tool': 'Background finished: {tool_output}',
            },
            {
                'match': 'recovery-slow',
                'tool_call': {'name': 'shell', 'arguments': {
                    'command': 'sleep 15 && echo RECOVERY_DONE',
                    'description': 'Keep working across a desktop restart',
                }},
                'after_tool': 'Recovered: {tool_output}',
            },
            {
                'match': 'long-stop',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': "sh -c 'sleep 45 & wait'",
                        'description': 'Long command to be stopped',
                    },
                },
                'after_tool': 'Should not finish',
            },
            {
                'match': 'denied-cmd',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': 'echo DENIED_$((40 + 2))',
                        'description': "A command the person's own settings refuse",
                    },
                },
                'after_tool': 'Refused: {tool_output}',
            },
            {
                # Hold so the turn stays working when the person sends the steered follow-up.
                'match': 'steer-hold',
                'hold_until': f'{tmp}/steer-release',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': 'echo STEER_HELD_RAN',
                        'description': 'A command the turn is held on',
                    },
                },
                'after_tool': 'Should not answer: the person said more',
            },
            {
                'match': 'steer-also',
                'reply': 'STEER_TAKEN_OK after {tool_output}',
            },
            {
                'match': 'make-fail',
                'error': {
                    'status': 400,
                    'message': 'Stub model declined this turn',
                },
            },
            {
                'match': '<background-result',
                'reply': 'The subagent finished its work.',
            },
            {
                'match': 'subagent-child-read',
                # Hold until the parent turn finishes so the subagent outlives it before asking.
                'hold_until': f'{tmp}/subagent-parent-done',
                'tool_call': {
                    'name': 'read',
                    'arguments': {
                        'path': f'{home}/.env',
                    },
                },
                'after_tool': 'The env file says: {tool_output}',
            },
            {
                'match': 'subagent-check',
                'tool_call': {
                    'name': 'subagent',
                    'arguments': {
                        'agent': 'general',
                        'description': 'Inspect env file',
                        'prompt': 'Please run subagent-child-read to read the env file.',
                    },
                },
                'after_tool': 'Started a subagent to inspect the env file.',
            },
            {
                'match': 'hand-session-check',
                # Held, so the session is listed while its first turn works.
                'hold_until': f'{tmp}/hand-release',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': 'echo HAND_SESSION_CMD_OK',
                        'description': 'Echo marker from terminal session',
                    },
                },
                'after_tool': 'Terminal command output: {tool_output}',
            },
            {
                'match': 'hand-followup',
                'reply': 'Continued from drawer on {model}.',
            },
            {
                'match': 'project-request',
                'tool_call': {
                    'id': 'call_project_request',
                    'name': 'shell',
                    'arguments': {
                        'command': 'echo PROJECT_REQUEST_OK',
                        'description': 'Check the selected chapter',
                    },
                },
                'after_tool': 'Chapter checked: {tool_output}',
            },
            {
                'match': 'project-hold',
                'hold_until': f'{tmp}/project-release',
                'tool_call': {'name': 'shell', 'arguments': {
                    'command': 'pwd',
                    'description': 'Print the first thread working directory',
                }},
                'after_tool': 'PROJECT_PWD={tool_output}',
            },
            {
                'match': 'project-pwd-check',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': 'pwd',
                        'description': 'Print working directory in the project folder',
                    },
                },
                'after_tool': 'PROJECT_PWD={tool_output}',
            },
            {
                'match': 'project-seed-ctrl',
                'reply': 'SEED_CTRL_MEMORY_TOKEN',
            },
            {
                'match': 'project-tool-make',
                'tool_call': {
                    'name': 'crowbar_make_project',
                    'arguments': {
                        'name': 'tool-proj',
                        'place': '~/Code',
                    },
                },
                'after_tool': 'TOOL_MADE_PROJECT={tool_output}',
            },
            {
                'match': 'chromium-open',
                'tool_call': {
                    'name': 'shell',
                    'arguments': {
                        'command': (f"setsid -f chromium {shlex.quote(chromium_page('Agent Page'))} "
                                    "</dev/null >/dev/null 2>&1; echo CHROMIUM_STARTED"),
                        'description': 'Open a page in Chromium',
                    },
                },
                'after_tool': 'CHROMIUM_OPENED {tool_output}',
            },
            {
                # The window's ID is learned once it opens, and written here.
                'match': 'chromium-tree',
                'tool_call': {
                    'name': 'crowbar_read_tree',
                    'arguments': {'id': 'unknown'},
                    'arguments_file': f'{tmp}/chromium-tree-args.json',
                },
                'after_tool': 'CHROMIUM_TREE {tool_output}',
            },
    ]
    if foot_id:
        rules.extend([
            {
                'match': 'foot-use-type',
                'tool_call': {
                    'name': 'crowbar_type',
                    'arguments': {
                        'id': foot_id,
                        'text': f'echo FOOT_USE_OK > {tmp}/foot-use-marker\n',
                        'capture': False,
                    },
                },
                'after_tool': 'FOOT_TYPED={tool_output}',
            },
            {
                'match': 'foot-scrollback-seed',
                'tool_call': {
                    'name': 'crowbar_type',
                    'arguments': {
                        'id': foot_id,
                        'text': (
                            "printf '\\033[3J\\033[2J\\033[H'; "
                            "for i in $(seq 1 80); do echo FOOT_SCROLL_LINE_$i; done; "
                            f"echo FOOT_VISIBLE_TOKEN; touch {tmp}/foot-seed-done\n"
                        ),
                        'capture': False,
                    },
                },
                'after_tool': 'FOOT_SEEDED={tool_output}',
            },
            {
                'match': 'foot-read-visible',
                'tool_call': {
                    'name': 'crowbar_read_terminal',
                    'arguments': {
                        'id': foot_id,
                        'scope': 'visible',
                    },
                },
                'after_tool': 'FOOT_VISIBLE_READ={tool_output}',
            },
            {
                'match': 'foot-read-scrollback',
                'tool_call': {
                    'name': 'crowbar_read_terminal',
                    'arguments': {
                        'id': foot_id,
                        'scope': 'scrollback',
                    },
                },
                'after_tool': 'FOOT_SCROLLBACK_READ={tool_output}',
            },
            {
                'match': 'foot-step-in',
                'hold_until': f'{tmp}/foot-step-in-release',
                'tool_call': {
                    'name': 'crowbar_type',
                    'arguments': {
                        'id': foot_id,
                        'text': f'echo STEP_IN_SHOULD_NOT_RUN > {tmp}/foot-step-in-marker\n',
                        'capture': False,
                    },
                },
                'after_tool': 'STEPPED_IN_TOOL_ERROR={tool_output}',
            },
            {
                'match': 'foot-global-stop-mark',
                'hold_until': f'{tmp}/foot-stop-mark-hold',
                'tool_call': {
                    'name': 'crowbar_type',
                    'arguments': {
                        'id': foot_id,
                        'text': f'echo MARK_STOP_SHOULD_NOT_RUN > {tmp}/foot-stop-mark-marker\n',
                        'capture': False,
                    },
                },
                'after_tool': 'Should not finish after mark stop',
            },
            {
                'match': 'foot-after-stop',
                'tool_call': {
                    'name': 'crowbar_type',
                    'arguments': {
                        'id': foot_id,
                        'text': f'echo FOOT_AFTER_STOP_OK > {tmp}/foot-after-stop-marker\n',
                        'capture': False,
                    },
                },
                'after_tool': 'FOOT_AFTER_STOP={tool_output}',
            },
            {
                'match': 'foot-global-stop-key',
                'hold_until': f'{tmp}/foot-stop-key-hold',
                'tool_call': {
                    'name': 'crowbar_type',
                    'arguments': {
                        'id': foot_id,
                        'text': f'echo KEY_STOP_SHOULD_NOT_RUN > {tmp}/foot-stop-key-marker\n',
                        'capture': False,
                    },
                },
                'after_tool': 'Should not finish after key stop',
            },
        ])
    if non_foot_id:
        rules.append({
            'match': 'foot-read-non-foot',
            'tool_call': {
                'name': 'crowbar_read_terminal',
                'arguments': {
                    'id': non_foot_id,
                    'scope': 'visible',
                },
            },
            'after_tool': 'NON_FOOT_READ={tool_output}',
        })
    return {
        'models': ['stub-1', 'spare-1'],
        'rules': rules,
        'default_reply': 'Stub ({model}): {prompt}',
    }


class StubModelSession:
    """Context manager for the local stub Model + OpenCode + Lever test harness."""

    def __init__(self, session, tmp='/tmp/crowbar-drawer-check', *, seed_clipboard=True, rules=(), forbidden=()):
        self.rules = rules
        self.forbidden = forbidden
        self.seed_clipboard = seed_clipboard
        self.session = session
        self.tmp = tmp
        self.person, self.home = session.person()
        self.window_secret = 'WINSECRET_' + os.urandom(6).hex()
        self.clipboard_secret = 'CLIPSECRET_' + os.urandom(6).hex()
        self.foot = None
        self.studio = None
        self.non_foot = None
        self.port = None
        self.settings_before = None

    def __enter__(self):
        s = self.session
        try:
            s.run(f'rm -rf {self.tmp} && mkdir -p {self.tmp} && chmod 1777 {self.tmp}')
            # Seed unique secrets in foot and clipboard to verify neither leaks into desktop context or Model prompts.
            clients = s.snapshot()['clients']
            self.foot = next((c for c in clients if c['class'] == 'foot'), None)
            self.studio = next((c for c in clients if c['class'] == 'com.crowbaros.StudioSettings'), None)
            self.non_foot = self.studio or next((c for c in clients if c['class'] != 'foot'), None)
            stub_script = _default_stub_script(
                self.tmp,
                self.home,
                foot_id=self.foot['address'] if self.foot is not None else None,
                non_foot_id=self.non_foot['address'] if self.non_foot is not None else None,
            )
            stub_script['rules'][:0] = self.rules
            if self.foot is not None:
                s.click_v1(680, 935)
                s.wait('foot focused for window secret',
                       lambda: s.snapshot()['active']['address'] == self.foot['address'])
                s.type(f'echo {self.window_secret}')
                s.key('ret')
                time.sleep(0.3)
            if self.seed_clipboard:
                s.as_app(f'crowbar-probe copy {self.clipboard_secret}', f'{self.tmp}/clip.out')
                s.wait('clipboard secret copied',
                       lambda: 'copied' in s.guest.ssh(f'cat {self.tmp}/clip.out', check=False).stdout)
            if self.foot is not None:
                s.click_v1(680, 935)
                s.wait('foot refocused before summoning drawer',
                       lambda: s.snapshot()['active']['address'] == self.foot['address'])

            # Start stub Model early so tests can assert zero requests arrive before first-summon model choice.
            s.run(f"cat > {self.tmp}/script.json <<'EOF'\n{json.dumps(stub_script, indent=2)}\nEOF")
            sentinels = (self.window_secret, self.clipboard_secret, *self.forbidden)
            flags = ' '.join(f'--forbid {shlex.quote(term)}' for term in sentinels)
            s.run(
                f"setsid -f python3 /usr/local/lib/crowbar-lab/stub-model.py "
                f"--script {self.tmp}/script.json --port-file {self.tmp}/port --log {self.tmp}/stub.jsonl "
                f"{flags} "
                f">{self.tmp}/stub.out 2>&1 </dev/null"
            )
            self.port = s.wait('stub Model port ready',
                               lambda: s.guest.ssh(f'cat {self.tmp}/port', check=False).stdout.strip())
            return self
        except BaseException:
            self._cleanup()
            raise

    def _cleanup(self):
        s = self.session

        def safe_log(message):
            try:
                s.log(message)
            except Exception:
                pass

        # Save logs before teardown deletes state; catch errors so cleanup never skips teardown or masks failures.
        for name, path in [('agent-lever.log', f'{self.home}/.local/state/crowbaros/lever/lever.log'),
                           ('agent-model.jsonl', f'{self.tmp}/stub.jsonl')]:
            try:
                result = s.guest.ssh(f'cat {path}', check=False)
                (s.work / name).write_text(result.stdout)
            except Exception as error:
                safe_log(f'stub cleanup: could not save {name}: {error}')
        for command in (
            "pkill -f '[s]tub-model.py'; pkill -f '[c]rowbar-probe copy'; pkill -f '[s]leep 45'; true",
            f"sv stop /var/service/crowbar-lever >/dev/null 2>&1 || true; "
            f"pkill -x opencode 2>/dev/null || true; "
            f"rm -rf {self.home}/.config/opencode {self.home}/.local/share/opencode "
            f"{self.home}/.local/state/crowbaros/lever {self.home}/.env "
            f"{self.home}/Projects/drawer-proj {self.home}/Code/tool-proj {self.tmp}; "
            f"rmdir {self.home}/Projects {self.home}/Code 2>/dev/null || true; "
            f"sv start /var/service/crowbar-lever >/dev/null 2>&1 || true",
        ):
            try:
                s.guest.ssh(command, check=False)
            except Exception as error:
                safe_log(f'stub cleanup command failed: {error}')

    def __exit__(self, exc_type, exc, tb):
        self._cleanup()
        return False

    def lever_store(self):
        state = shlex.quote(f'{self.home}/.local/state/crowbaros/lever')
        return self.session.guest.ssh(
            f'python3 -c {shlex.quote(guest.OPEN_LEVER_STORE)} {state}').stdout.removesuffix('\n')

    @staticmethod
    def control(view, cid):
        return next((c for c in view.get('controls', []) if c['id'] == cid), None)

    def click_control(self, cid, timeout=20, *, click=None):
        c = self.session.wait(
            f'the drawer shows {cid}',
            lambda: self.control(self.session.agent_view(), cid),
            timeout=timeout,
        )
        press = click or self.session.click_v1
        press(c['x'] + c['w'] / 2, c['y'] + c['h'] / 2)

    @staticmethod
    def waiting_request(view):
        return next((r for t in view['state']['turns'] for r in t.get('requests', [])
                     if r['state'] == 'waiting'), None)

    @staticmethod
    def listed(view):
        """The list open above the drawer's message box, or none."""
        return view.get('list') or {}

    def arrow_to(self, key, target, what='highlighted'):
        """Presses an arrow key until the open list is on `target`."""
        for _ in range(24):
            if self.listed(self.session.agent_view()).get(what) == target:
                return True
            self.session.key(key)
            time.sleep(0.3)
        return self.listed(self.session.agent_view()).get(what) == target

    def empty_the_box(self):
        """Takes out what the message box holds, a character at a time."""
        for _ in self.session.agent_view().get('draft', ''):
            self.session.key('backspace')
        self.session.wait('the message box is empty', lambda: self.session.agent_view().get('draft') == '')

    def stub_requests(self):
        raw = self.session.guest.ssh(f'cat {self.tmp}/stub.jsonl 2>/dev/null || true', check=False).stdout
        return [json.loads(line) for line in raw.splitlines() if line.strip()]

    def refresh_lever_models(self):
        """Runs the exact `models` refresh `crowbar-agent login` sends on Lever's person socket."""
        return self.lever_person({'op': 'models', 'refresh': True}, timeout=60)

    def lever_person(self, request, timeout=10):
        """Send one framed request on Lever's person socket as the person."""
        return self.session.ask_framed(
            f'/run/user/{void_base.PERSON_UID}/crowbar-lever/person',
            request,
            user=self.person,
            timeout=timeout,
        )

    def lever_surface(self, request):
        """Send one framed request on Lever's surface socket as `crowbar-shell`."""
        return self.session.ask_framed(
            '/run/crowbar-lever/surface',
            request,
            user='crowbar-shell',
            timeout=10,
        )

    def write_opencode_cfg(self, include_spare, *, folder=None, allow_spare=False, images=False):
        stub = {'name': 'Stub One'}
        if images:
            stub |= {'attachment': True, 'modalities': {'input': ['text', 'image'], 'output': ['text']}}
        providers = {
            'stub': {
                'npm': '@ai-sdk/openai-compatible',
                'name': 'Stub',
                'options': {'baseURL': f'http://127.0.0.1:{self.port}/v1', 'apiKey': 'stub-key'},
                'models': {'stub-1': stub},
            },
        }
        enabled = ['stub']
        if include_spare:
            # A second provider, so the Model picker has a rail.
            providers['spare'] = {
                'npm': '@ai-sdk/openai-compatible',
                'name': 'Spare',
                'options': {'baseURL': f'http://127.0.0.1:{self.port}/v1', 'apiKey': 'stub-key'},
                'models': {'spare-1': {'name': 'Spare One'}},
            }
        if include_spare or allow_spare:
            enabled.append('spare')
        cfg = {
            'provider': providers,
            'model': 'stub/stub-1',
            'enabled_providers': enabled,
            # A refusal of the person's own, which Ask first must keep.
            'permission': {'bash': {'echo DENIED_*': 'deny'}},
        }
        if folder is None:
            folder = self.home + '/.config/opencode'
            self.session.run(f"install -d -o {self.person} -g {self.person} -m 700 {folder}")
        path = shlex.quote(folder + '/opencode.json')
        self.session.run(f"cat > {path} <<'EOF'\n{json.dumps(cfg, indent=2)}\nEOF")
        self.session.run(f"chown {self.person}:{self.person} {path}")

    def crowbar_agent(self, args):
        return self.session.run(
            f'chpst -u {self.person} env HOME={self.home} XDG_RUNTIME_DIR=/run/user/{void_base.PERSON_UID} '
            f'crowbar-agent {args}'
        )

    def lever_pids(self, root=None):
        """Compare live Lever/OpenCode processes, excluding zombies."""
        code = """
import json
from pathlib import Path
found = {'crowbar-lever': [], 'opencode': []}
parents = {}
for path in Path('/proc').glob('[0-9]*/stat'):
    try:
        stat = path.read_text()
        name = stat[stat.index('(') + 1:stat.rindex(')')]
        fields = stat[stat.rindex(')') + 2:].split()
        state = fields[0]
        parents[int(path.parent.name)] = int(fields[1])
        if name in found and state != 'Z':
            found[name].append(int(path.parent.name))
    except (OSError, ValueError):
        pass
root = ROOT_PID
if root is not None:
    family = {root}
    while True:
        children = {pid for pid, parent in parents.items() if parent in family} - family
        if not children:
            break
        family.update(children)
    found = {name: [pid for pid in ids if pid in family] for name, ids in found.items()}
print(json.dumps({name: sorted(ids) for name, ids in found.items()}))
""".replace('ROOT_PID', repr(root))
        return json.loads(self.session.python(code))

    def finish_pwd_turn(self, tid, expected_dir, label, *, first=False, click=None):
        deadline = time.monotonic() + 60
        answered = set()
        while time.monotonic() < deadline:
            v = self.session.agent_view()
            turns = v['state'].get('turns', [])
            if v['state'].get('thread') == tid and len(turns) >= (1 if first else 2):
                t2 = turns[-1]
                for r in t2.get('requests', []):
                    if r.get('state') == 'waiting' and r['request'] not in answered:
                        answered.add(r['request'])
                        self.click_control(f"answer:{r['request']}:once", click=click)
                kind = t2['state']['kind']
                if kind == 'done':
                    return v
                if kind in ('failed', 'stopped', 'interrupted'):
                    raise AssertionError(f'{label} ended {kind}: {t2}')
            time.sleep(0.25)
        raise AssertionError(f'timed out waiting for {label} in {expected_dir}')


def _first_summon_and_sign_in(stub):
    """0. First summon card (#629), Lever Settings launch, free-models toggle, sign-in in foot, and live catalog refresh."""
    s = stub.session
    s.key(*AGENT_SUMMON)
    first = s.wait(
        'first summon shows the single Lever Settings card',
        lambda: (v := s.agent_view()) and v['drawer_up']
        and stub.control(v, 'open-lever-settings') and v,
    )
    time.sleep(0.4)
    s.capture('18a-drawer-first-summon')
    s.type('hello before choice')
    s.key('ret')
    time.sleep(0.5)
    after_type = s.agent_view()
    s.check(
        'with no harness ready, the drawer shows one card for Lever Settings, sends nothing, and no request reaches the stub Model',
        first['state'].get('models_chosen') is False
        and not stub.control(first, 'send')
        and after_type['state'].get('turns') == []
        and not after_type['state'].get('sending')
        and after_type['state'].get('harness_started') is False
        and stub.stub_requests() == [],
        json.dumps({'state': after_type['state'], 'stub_requests': len(stub.stub_requests())}),
    )

    stub.click_control('open-lever-settings')
    settings_win = s.wait(
        'Open Lever Settings launches com.crowbaros.LeverSettings',
        lambda: next((c for c in s.snapshot()['clients']
                      if c.get('class') == 'com.crowbaros.LeverSettings'), None),
        timeout=20,
    )
    time.sleep(0.4)
    s.capture('18a-lever-settings')
    s.key('esc')
    s.wait(
        'Escape closes Lever Settings',
        lambda: not any(c.get('class') == 'com.crowbaros.LeverSettings'
                        for c in s.snapshot()['clients']),
        timeout=15,
    )
    s.check(
        'the first-run card opens Lever Settings and Escape closes it',
        bool(settings_win) and stub.stub_requests() == [],
        f'win={settings_win!r}',
    )

    stub.crowbar_agent('free-models on')
    free_on = s.wait(
        'enabling free hosted Models opens the composer live',
        lambda: (v := s.agent_view()) and v['state'].get('free_hosted_models') is True
        and v['state'].get('models_chosen') is True and stub.control(v, 'send') and v,
    )
    cli_free_on = stub.crowbar_agent('free-models').strip()
    s.type('/free-models off')
    s.key('ret')
    free_off = s.wait(
        'changing free hosted Models off from the drawer updates Lever and returns to the first-run card',
        lambda: (v := s.agent_view()) and v['state'].get('free_hosted_models') is False
        and v['state'].get('models_chosen') is False and stub.control(v, 'open-lever-settings') and v,
    )
    cli_free_off = stub.crowbar_agent('free-models').strip()
    s.check(
        "choosing free hosted Models is kept in Lever's settings and can be changed later from the drawer",
        free_on['state'].get('free_hosted_models') is True
        and 'on' in cli_free_on
        and free_off['state'].get('free_hosted_models') is False
        and 'off' in cli_free_off
        and stub.stub_requests() == [],
        f'on={cli_free_on!r} off={cli_free_off!r}',
    )

    lever_pid_before = s.run('pgrep -x crowbar-lever').strip()
    shell_pid_before = s.run('pgrep -x crowbaros-shell').strip()
    stub.crowbar_agent('free-models on')
    s.wait(
        'composer is ready for /sign-in',
        lambda: (v := s.agent_view()) and stub.control(v, 'send') and v,
    )
    s.type('/sign-in')
    s.key('ret')
    sign_in_win = s.wait(
        "Sign in opens Base's sign-in desktop entry in foot",
        lambda: next((c for c in s.snapshot()['clients']
                      if c.get('class') == 'com.crowbaros.AgentSignIn'), None),
        timeout=20,
    )
    sign_in_proc = s.wait(
        'OpenCode sign-in is running in foot',
        lambda: s.guest.ssh("pgrep -af 'crowbar-agent login|opencode auth login'", check=False).stdout.strip(),
        timeout=15,
    )
    time.sleep(0.5)
    s.capture('18b-drawer-sign-in-terminal')
    s.check(
        "/sign-in opens Base's desktop entry in foot on OpenCode's sign-in",
        bool(sign_in_win) and bool(sign_in_proc) and stub.stub_requests() == [],
        f'win={sign_in_win!r} proc={sign_in_proc[:120]!r}',
    )
    stub.crowbar_agent('free-models off')
    stub.write_opencode_cfg(include_spare=False)
    s.guest.ssh("pkill -f 'opencode auth login'; pkill -f 'crowbar-agent login'; true", check=False)
    s.wait(
        'sign-in terminal closes after sign-in ends',
        lambda: not any(c.get('class') == 'com.crowbaros.AgentSignIn'
                        for c in s.snapshot()['clients']),
        timeout=15,
    )
    stub.refresh_lever_models()
    after_first_signin = s.wait(
        'drawer shows the new Model live with no restart of Lever or the shell',
        lambda: (v := s.agent_view()) and v['state'].get('models_chosen') is True
        and [m['id'] for m in v['state'].get('models', [])] == ['stub/stub-1']
        and stub.control(v, 'send') and v,
        timeout=45,
    )
    stub.write_opencode_cfg(include_spare=True)
    stub.refresh_lever_models()
    after_second_signin = s.wait(
        'drawer shows the added provider live in its non-empty catalog',
        lambda: (v := s.agent_view())
        and {m['id'] for m in v['state'].get('models', [])} == {'stub/stub-1', 'spare/spare-1'} and v,
        timeout=45,
    )
    time.sleep(0.3)
    s.capture('18c-drawer-after-sign-in')
    lever_pid_after = s.run('pgrep -x crowbar-lever').strip()
    shell_pid_after = s.run('pgrep -x crowbaros-shell').strip()
    s.check(
        'when sign-in ends, the drawer shows the new Models with no restart of Lever or the shell',
        lever_pid_after == lever_pid_before
        and shell_pid_after == shell_pid_before
        and [m['id'] for m in after_first_signin['state'].get('models', [])] == ['stub/stub-1']
        and {m['id'] for m in after_second_signin['state'].get('models', [])} == {'stub/stub-1', 'spare/spare-1'}
        and stub.stub_requests() == [],
        f'lever={lever_pid_before}->{lever_pid_after} shell={shell_pid_before}->{shell_pid_after}',
    )
    stub.settings_before = s.run(f'sha256sum {stub.home}/.config/opencode/opencode.json').split()[0]
    stub.click_control('close')
    s.wait('drawer closes before thread check', lambda: not s.agent_view()['drawer_up'])
    if stub.foot is not None:
        s.click_v1(680, 935)
        s.wait('foot refocused before thread check',
               lambda: s.snapshot()['active']['address'] == stub.foot['address'])


def _ask_first_and_requests(stub):
    """1. Ask first request flow, lock survival, desktop context, answer no, and draft retention."""
    s = stub.session
    s.key(*AGENT_SUMMON)
    s.wait('drawer opens for thread check', lambda: s.agent_view()['drawer_up'])
    s.key('ctrl', 'n')
    s.wait('new thread composer opens', lambda: not s.agent_view()['state']['list_view'])
    s.type('/mode ask-first')
    s.key('ret')
    s.wait('the new draft uses Ask first for the command check',
           lambda: s.agent_view()['state'].get('pending_mode') == 'ask-first')
    s.type('please run-cmd')
    s.key('ret')
    asked = s.wait(
        'the command raises a request in the thread',
        lambda: (v := s.agent_view()) and stub.waiting_request(v)
        and stub.control(v, f"answer:{stub.waiting_request(v)['request']}:once") and v,
        timeout=45,
    )
    time.sleep(0.5)
    s.capture('19a-drawer-request-command')
    request = stub.waiting_request(asked)
    s.check(
        'the thread uses the selected Ask first mode, and its command waits on a request with the exact command and '
        'the answers once, always, and no',
        asked['state'].get('mode') == 'ask-first'
        and request['kind'] == 'command'
        and request['detail'] == 'echo DRAWER_CMD_OK && id -un'
        and [a['answer'] for a in request['answers']] == ['once', 'always', 'no']
        and not any(a.get('state') == 'done' for a in asked['state']['turns'][0].get('acts', []))
        and bool(stub.control(asked, f"answer:{request['request']}:once")),
        json.dumps(request),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer put away while the request waits', lambda: not s.agent_view()['drawer_up'])
    time.sleep(0.5)
    s.capture('19b-bar-mark-waiting')
    away = s.agent_view()
    s.check('with the drawer put away, the mark shows waiting',
            away['state']['mark'] == 'waiting' and not away['drawer_up'], away['state']['mark'])
    s.lock()
    s.wait('the desktop locks with a request waiting', lambda: s.snapshot().get('locked'))
    time.sleep(1.5)
    locked = s.agent_view()
    s.unlock()
    s.wait('the password unlocks', lambda: not s.snapshot().get('locked'))
    time.sleep(1)
    unlocked = s.agent_view()
    s.check(
        'a request waits through the drawer put away and the desktop locked, and the drawer does not come '
        'up on its own',
        stub.waiting_request(locked) and stub.waiting_request(unlocked)
        and stub.waiting_request(unlocked)['request'] == request['request']
        and not locked['drawer_up'] and not unlocked['drawer_up']
        and unlocked['state']['mark'] == 'waiting',
        json.dumps(unlocked['state']['mark']),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer opens on the waiting request',
           lambda: (v := s.agent_view()) and v['drawer_up']
           and stub.control(v, f"answer:{request['request']}:once"))
    time.sleep(0.5)
    s.capture('19c-drawer-request-after-lock')
    stub.click_control(f"answer:{request['request']}:once")
    view1 = s.wait(
        'turn 1 finishes with command output and answer',
        lambda: (v := s.agent_view())
        and len(v['state']['turns']) >= 1
        and v['state']['turns'][0]['state']['kind'] == 'done'
        and v,
        timeout=45,
    )
    time.sleep(0.5)
    s.capture('19-drawer-thread-answer')
    turn1 = view1['state']['turns'][0]
    thread_id = view1['state']['thread']
    stub_raw = s.run(f'cat {stub.tmp}/stub.jsonl')
    stub_entries = [json.loads(line) for line in stub_raw.splitlines() if line.strip()]
    tool_prompts = [e['prompt'] for e in stub_entries if e.get('has_tools') and 'please run-cmd' in e.get('prompt', '')]
    cmd_acts = [a for a in turn1.get('acts', []) if a.get('state') == 'done' and 'DRAWER_CMD_OK' in (a.get('detail') or '')]
    s.check(
        'drawer message reaches stub Model without ambient desktop context or window contents',
        bool(tool_prompts)
        and '<desktop-context>' not in tool_prompts[0]
        and '[Desktop context' not in tool_prompts[0]
        and 'id: 0x' not in tool_prompts[0]
        and 'Virtual-1' not in tool_prompts[0]
        and not any(e.get('forbidden_found') for e in stub_entries)
        and stub.window_secret not in stub_raw
        and stub.clipboard_secret not in stub_raw,
        f'prompts={len(tool_prompts)}',
    )
    s.check(
        'drawer shows the streamed answer and the command act output',
        bool(thread_id)
        and bool(cmd_acts)
        and stub.person in (cmd_acts[0].get('detail') or '')
        and 'DRAWER_CMD_OK' in turn1.get('answer', ''),
        json.dumps(turn1),
    )
    s.check(
        'answering once runs the command, and the thread records the request answered',
        (turn1.get('requests') or [{}])[0].get('state') == 'answered'
        and (turn1.get('requests') or [{}])[0].get('answer') == 'once',
        json.dumps(turn1.get('requests')),
    )

    s.type('please no-cmd')
    s.key('ret')
    s.wait('the second command raises a request',
           lambda: (v := s.agent_view()) and len(v['state']['turns']) >= 2
           and stub.waiting_request(v) and v, timeout=45)
    s.key('alt', '3')
    refused = s.wait(
        'turn 2 ends after the person said no',
        lambda: (v := s.agent_view()) and v['state']['turns'][1]['state']['kind'] != 'working' and v,
        timeout=30,
    )
    time.sleep(0.4)
    s.capture('19d-drawer-request-refused')
    turn2 = refused['state']['turns'][1]
    s.check(
        'no refuses the command: it does not run, and the thread says so',
        (turn2.get('requests') or [{}])[0].get('answer') == 'no'
        and turn2['state']['kind'] in ('stopped', 'done')
        and not any(a.get('state') == 'done' for a in turn2.get('acts', []))
        and 'Should not run' not in turn2.get('answer', ''),
        json.dumps(turn2),
    )

    s.type('line one')
    s.key('shift', 'ret')
    s.type('line two')
    held = s.wait('Shift+Enter begins a new line',
                  lambda: (v := s.agent_view()) and v.get('draft') == 'line one\nline two' and v)
    s.key(*AGENT_SUMMON)
    s.wait('drawer put away with words in the message box', lambda: not s.agent_view()['drawer_up'])
    s.key(*AGENT_SUMMON)
    kept = s.wait('the drawer comes back with the words',
                  lambda: (v := s.agent_view()) and v['drawer_up'] and v.get('draft') and v)
    time.sleep(0.4)
    s.capture('19e-drawer-draft-kept')
    s.check(
        'the message box holds many lines, Shift+Enter sends nothing, and what was typed and not sent is '
        'there when the drawer is summoned again',
        kept.get('draft') == 'line one\nline two' and len(held['state']['turns']) == 2
        and len(kept['state']['turns']) == 2,
        json.dumps(kept.get('draft')),
    )
    stub.empty_the_box()
    return thread_id


def _thread_act_as_root(stub):
    """A thread installs a package behind an ask over the Agent's surface
    (#566): the ask never brings the drawer up, the mark shows it
    waiting, and the person's confirm chord, through QEMU, lets it run."""
    s = stub.session
    s.run('xbps-remove -y tree >/dev/null 2>&1 || true', timeout=60)
    asks_before = s.count("a thread's ask waits")
    if not s.agent_view()['drawer_up']:
        s.key(*AGENT_SUMMON)
        s.wait('drawer opens for the act as root', lambda: s.agent_view()['drawer_up'])
    s.key('ctrl', 'n')
    s.wait('new thread composer opens for the act as root', lambda: not s.agent_view()['state']['list_view'])
    s.type('/mode ask-first')
    s.key('ret')
    s.wait('the new draft uses Ask first for the root and mode checks',
           lambda: s.agent_view()['state'].get('pending_mode') == 'ask-first')
    s.type('please root-install')
    s.key('ret')
    s.key(*AGENT_SUMMON)
    s.wait('drawer put away before the act as root asks', lambda: not s.agent_view()['drawer_up'])
    s.run(f'touch {stub.tmp}/root-install-go')
    s.wait("Fulcrum holds the thread's ask", lambda: s.count("a thread's ask waits") > asks_before, timeout=60)
    time.sleep(1)
    s.capture('19r-mark-waiting-thread-ask')
    away = s.agent_view()
    s.check(
        "a thread's ask to act as root waits with the drawer down, never bringing it up, and the mark shows it",
        not away['drawer_up'] and away['state']['mark'] == 'waiting'
        and s.guest.ssh('xbps-query tree', check=False).returncode != 0,
        json.dumps(away['state']['mark']),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer opens on the waiting ask', lambda: s.agent_view()['drawer_up'])
    # The ask counts a yes only after half a second shown, unchanged.
    time.sleep(1.5)
    s.capture('19s-thread-ask-over-drawer')
    s.key('ctrl', 'alt', 'ret')
    done = s.wait(
        'the act as root runs on the yes and the turn ends with its result',
        lambda: (v := s.agent_view()) and v['state']['turns']
        and v['state']['turns'][-1]['state']['kind'] == 'done'
        and 'ROOT_INSTALL_DONE' in v['state']['turns'][-1].get('answer', '') and v,
        timeout=240,
    )
    s.capture('19t-thread-act-as-root-done')
    answer = done['state']['turns'][-1]['answer']
    s.check(
        "the confirm chord, through QEMU, answers the thread's ask, and the package is installed",
        'The person said yes' in answer and s.guest.ssh('xbps-query tree', check=False).returncode == 0,
        answer[:400],
    )
    s.run('xbps-remove -y tree >/dev/null 2>&1 || true', timeout=60)


def _slash_commands_model_and_effort(stub):
    """1c-1d. Slash command list, /mode, /default-mode, /model rail/search, /effort, and Full access turn."""
    s = stub.session
    s.type('/rev')
    found = s.wait("typing finds a command of the harness's",
                   lambda: (v := s.agent_view()) and stub.listed(v).get('highlighted') == 'command:review'
                   and stub.control(v, 'command:review') and v, timeout=60)
    time.sleep(0.4)
    s.capture('20-drawer-harness-command')
    s.key('ret')
    filled = s.wait('taking it puts it in the message box',
                    lambda: (v := s.agent_view()) and v.get('draft') == '/review ' and v)
    s.check(
        "a command the harness offers is found by its name, and taking it puts it in the message box and "
        'sends nothing',
        stub.listed(found)['items'][0] == 'command:review' and not filled.get('list')
        and len(filled['state']['turns']) == 2 and not filled['state'].get('sending'),
        json.dumps({'found': stub.listed(found)['items'], 'draft': filled.get('draft')}),
    )
    stub.empty_the_box()
    s.type('/')
    commands = s.wait(
        "a slash lists the commands, the harness's among them",
        lambda: (v := s.agent_view()) and stub.listed(v).get('kind') == 'commands'
        and 'command:compact' in stub.listed(v).get('items', []) and stub.control(v, 'command:mode') and v,
        timeout=60,
    )
    time.sleep(0.4)
    s.capture('20a-drawer-commands')
    items = stub.listed(commands)['items']
    own = ['command:model', 'command:effort', 'command:mode', 'command:default-mode',
           'command:free-models', 'command:sign-in', 'command:settings', 'command:new',
           'command:threads', 'command:project', 'command:archive', 'command:delete']
    s.check(
        "a slash lists the drawer's commands, then the commands the harness offers, and the keys start "
        'on the first',
        items[:len(own)] == own
        and {'command:compact', 'command:review', 'command:init'} <= set(items[len(own):])
        and stub.listed(commands).get('highlighted') == 'command:model'
        and [c['name'] for c in commands['state'].get('thread_commands') or commands['state']['commands']]
        == [i.split(':', 1)[1] for i in items[len(own):]],
        json.dumps(items),
    )
    s.type('mo')
    narrowed = s.wait('typing narrows the list',
                      lambda: (v := s.agent_view()) and stub.listed(v).get('items', [])[:3]
                      == ['command:model', 'command:mode', 'command:default-mode'] and v)
    s.key('esc')
    closed = s.wait('Escape closes the list', lambda: (v := s.agent_view()) and not v.get('list') and v)
    s.check('typing narrows the list of commands, and Escape closes it and keeps what was typed',
            'command:new' not in stub.listed(narrowed)['items'] and closed.get('draft') == '/mo'
            and closed['drawer_up'],
            json.dumps({'narrowed': stub.listed(narrowed)['items'], 'draft': closed.get('draft')}))
    s.type('d')
    s.wait('the list comes back as the person types on',
           lambda: stub.listed(s.agent_view()).get('highlighted') == 'command:model')
    s.check('Down moves through the list of commands', stub.arrow_to('down', 'command:mode'))
    s.key('ret')
    modes = s.wait("/mode lists the harness's modes",
                   lambda: (v := s.agent_view()) and stub.listed(v).get('kind') == 'modes'
                   and len(stub.listed(v).get('items', [])) == 3 and stub.control(v, 'choice:full-access') and v,
                   timeout=60)
    time.sleep(0.4)
    s.capture('20b-drawer-mode-list')
    s.check(
        'taking /mode lists Ask first, Full access, and Plan, and no others, starting on the mode the '
        'thread is in',
        stub.listed(modes)['items'] == ['choice:ask-first', 'choice:full-access', 'choice:plan']
        and stub.listed(modes)['highlighted'] == 'choice:ask-first'
        and modes.get('draft') == '/mode '
        and [m['id'] for m in modes['state'].get('modes', [])] == ['ask-first', 'full-access', 'plan'],
        json.dumps(stub.listed(modes)),
    )
    s.check('Down moves through the list of choices', stub.arrow_to('down', 'choice:full-access'))
    s.key('ret')
    picked = s.wait('the thread is in Full access',
                    lambda: (v := s.agent_view()) and v['state'].get('mode') == 'full-access'
                    and not v.get('list') and v)
    s.check('picking a mode from the list sets the thread to it and empties the message box',
            picked.get('draft') == '' and not stub.control(picked, 'mode'), json.dumps(picked.get('draft')))
    s.type('/default-mode full-access')
    s.key('ret')
    s.wait('new threads start in Full access',
           lambda: s.agent_view()['state'].get('default_mode') == 'full-access')
    s.type('/mode nonesuch')
    s.key('ret')
    refused = s.wait('a mode the harness does not offer is refused',
                     lambda: (v := s.agent_view()) and v['state'].get('error') and v)
    s.check('a command the thread cannot take says why and changes nothing',
            'No mode by that name' in refused['state']['error']
            and refused['state'].get('mode') == 'full-access' and refused.get('draft') == '/mode nonesuch',
            refused['state']['error'])
    stub.empty_the_box()

    s.type('/settings')
    s.key('ret')
    slash_settings_win = s.wait(
        '/settings launches com.crowbaros.LeverSettings',
        lambda: next((c for c in s.snapshot()['clients']
                      if c.get('class') == 'com.crowbaros.LeverSettings'), None),
        timeout=20,
    )
    time.sleep(0.4)
    s.key('esc')
    s.wait(
        'Escape closes Lever Settings opened by /settings',
        lambda: not any(c.get('class') == 'com.crowbaros.LeverSettings'
                        for c in s.snapshot()['clients']),
        timeout=15,
    )
    s.key(*AGENT_SUMMON)
    after_settings = s.wait(
        '/settings cleared the message box',
        lambda: (v := s.agent_view()) and v['drawer_up'] and v.get('draft') == '' and v,
    )
    s.check(
        '/settings opens Lever Settings, empties the message box, and Escape closes it',
        bool(slash_settings_win) and after_settings.get('draft') == '',
        f'win={slash_settings_win!r} draft={after_settings.get("draft")!r}',
    )

    s.type('/model ')
    picker = s.wait(
        '/model lists the Models of the provider the thread is at',
        lambda: (v := s.agent_view()) and stub.listed(v).get('kind') == 'models'
        and stub.listed(v).get('items') == ['choice:stub/stub-1'] and stub.control(v, 'provider:spare') and v,
        timeout=60,
    )
    time.sleep(0.4)
    s.capture('20c-drawer-model-picker')
    s.check(
        "the Model picker opens on the thread's Model, with each provider on the rail and a Lever Settings link",
        stub.listed(picker).get('provider') == 'stub'
        and stub.listed(picker).get('highlighted') == 'choice:stub/stub-1'
        and bool(stub.control(picker, 'provider:stub'))
        and bool(stub.control(picker, 'picker-settings'))
        and {(m['id'], m['name'], m.get('provider')) for m in picker['state']['models']}
        == {('stub/stub-1', 'Stub One', 'stub'), ('spare/spare-1', 'Spare One', 'spare')},
        json.dumps({'list': stub.listed(picker), 'models': picker['state']['models']}),
    )
    stub.arrow_to('right', 'spare', 'provider')
    other = s.wait('Right moves to the next provider',
                   lambda: (v := s.agent_view()) and stub.listed(v).get('provider') == 'spare' and v)
    s.type('one')
    found = s.wait('a search looks through every provider',
                   lambda: (v := s.agent_view()) and len(stub.listed(v).get('items', [])) == 2 and v)
    time.sleep(0.4)
    s.capture('20d-drawer-model-search')
    s.check(
        'the rail moves between providers, and a search looks through all of them with no rail',
        stub.listed(other).get('items') == ['choice:spare/spare-1']
        and set(stub.listed(found)['items']) == {'choice:stub/stub-1', 'choice:spare/spare-1'}
        and not stub.control(found, 'provider:spare') and stub.listed(found).get('provider') is None,
        json.dumps({'other': stub.listed(other), 'found': stub.listed(found)}),
    )
    stub.empty_the_box()
    s.type('/model spare')
    s.wait('the search finds one Model', lambda: stub.listed(s.agent_view()).get('items') == ['choice:spare/spare-1'])
    s.key('ret')
    modeled = s.wait('the thread has the Model picked',
                     lambda: (v := s.agent_view()) and v['state'].get('model') == 'spare/spare-1' and v)
    levels = s.wait("the picked Model's effort levels are listed next",
                    lambda: (v := s.agent_view()) and stub.listed(v).get('kind') == 'efforts'
                    and stub.listed(v).get('items') and v, timeout=30)
    time.sleep(0.4)
    s.capture('20e-drawer-effort-list')
    s.check(
        'the drawer shows the thread on the Model picked as soon as Lever says so, and then lists that '
        "Model's effort levels, on the one the thread is at",
        modeled['state'].get('model') == 'spare/spare-1' and modeled['drawer_up']
        and levels.get('draft') == '/effort '
        and stub.listed(levels)['items'] == ['choice:low', 'choice:medium', 'choice:high', 'choice:default']
        and stub.listed(levels)['highlighted'] == 'choice:default'
        and levels['state'].get('effort') == 'default',
        json.dumps(stub.listed(levels)),
    )
    s.check('Up moves to the level before', stub.arrow_to('up', 'choice:high'))
    s.key('ret')
    s.wait('the thread is at the effort picked',
           lambda: (v := s.agent_view()) and v['state'].get('effort') == 'high' and not v.get('list'))
    s.type('please run-cmd again')
    s.key('ret')
    full = s.wait(
        'turn 3 runs the command in Full access',
        lambda: (v := s.agent_view()) and len(v['state']['turns']) >= 3
        and v['state']['turns'][2]['state']['kind'] == 'done' and v,
        timeout=45,
    )
    turn3 = full['state']['turns'][2]
    stub_after = stub.stub_requests()
    told = [e for e in stub_after if e.get('has_tools') and 'please run-cmd again' in e.get('prompt', '')]
    s.check(
        'in Full access the same command runs with no request, and the Model was told the person said no',
        not turn3.get('requests')
        and any('DRAWER_CMD_OK' in (a.get('detail') or '') for a in turn3.get('acts', []))
        and bool(told)
        and any('declined' in out for out in told[0].get('history_tool_outputs', [])),
        json.dumps({'turn': turn3, 'told': told[:1]}),
    )
    s.check('the turn after a Model and an effort are picked runs on that Model, at that effort',
            bool(told) and told[0].get('model') == 'spare-1' and 'spare-1' in turn3.get('answer', '')
            and told[0].get('effort') == 'high' and full['state'].get('effort') == 'high',
            json.dumps({'model': told[0].get('model') if told else None,
                        'effort': told[0].get('effort') if told else None,
                        'thread': full['state'].get('effort'), 'answer': turn3.get('answer')}))
    s.check("the drawer's choices stick: the thread is in Full access and so is the starting mode",
            full['state'].get('mode') == 'full-access' and full['state'].get('default_mode') == 'full-access')


def _background_mark_stop_and_errors(stub, thread_id):
    """2-5. Background mark over fullscreen, /stop, failed turn reason, and shell restart reconnect."""
    s = stub.session
    s.type('please slow-bg')
    s.key('ret')
    s.wait('turn 4 starts working',
           lambda: (v := s.agent_view()) and v['state']['mark'] == 'working' and len(v['state']['turns']) >= 4)
    s.key(*AGENT_SUMMON)
    s.wait('drawer put away while turn 4 works', lambda: not s.agent_view()['drawer_up'])
    bg_bar = s.agent_view()
    s.capture('20-bar-mark-working')
    s.check('putting the drawer away stops nothing and the bar mark shows working',
            not bg_bar['drawer_up'] and bg_bar['state']['mark'] == 'working',
            json.dumps(bg_bar['state']['mark']))

    def overlay_region(name):
        s.capture(name)
        _, _, rows = guest.png_pixels(s.work / f'{name}.png')
        return b''.join(rows[y][1150 * 3:1276 * 3] for y in range(4, 40))

    s.key('meta_l', 'f')
    fs_working = s.wait(
        'fullscreen mark overlay shows working',
        lambda: (v := s.agent_view()) and v['mark_overlay'] and v['state']['mark'] == 'working' and v,
        timeout=15,
    )
    time.sleep(0.3)
    working_overlay_px = overlay_region('21-fullscreen-mark-working')
    fs_done = s.wait(
        'turn 4 finishes behind the put-away drawer over fullscreen',
        lambda: (v := s.agent_view())
        and v['mark_overlay']
        and v['state']['mark'] == 'done'
        and len(v['state']['turns']) >= 4
        and v['state']['turns'][3]['state']['kind'] == 'done'
        and v,
        timeout=45,
    )
    done_overlay_repainted = s.wait(
        'fullscreen mark overlay repaints from Working to Done',
        lambda: overlay_region('22-fullscreen-mark-done') != working_overlay_px,
        timeout=5,
    )
    s.check(
        'the mark shows working and done over a fullscreen window while the drawer is put away',
        bool(fs_working) and fs_done['mark_overlay'] and fs_done['state']['mark'] == 'done'
        and bool(done_overlay_repainted)
        and 'BG_DONE_OK' in fs_done['state']['turns'][3].get('answer', ''),
        json.dumps(fs_done['state']['turns'][3]),
    )
    s.key('meta_l', 'f')
    s.wait('mark overlay hides after leaving fullscreen', lambda: not s.agent_view()['mark_overlay'])
    time.sleep(0.3)
    s.capture('22b-bar-mark-done')
    s.key(*AGENT_SUMMON)
    reopened = s.wait('drawer reopens and acknowledges done mark',
                      lambda: (v := s.agent_view()) and v['drawer_up'] and v['state']['mark'] == 'idle' and v)
    s.check('summoning the drawer clears the done mark to idle', reopened['state']['mark'] == 'idle')

    s.type('please long-stop')
    s.key('ret')
    s.wait(
        'long command is running for Stop check',
        lambda: s.guest.ssh("pgrep -af '[s]leep 45'", check=False).stdout.strip()
        and s.agent_view()['state']['mark'] == 'working',
        timeout=30,
    )
    time.sleep(0.3)
    s.capture('23-drawer-working-stop')
    working = s.agent_view()
    s.type('/stop')
    s.key('ret')
    stopped_view = s.wait(
        'turn 5 ends as stopped after /stop',
        lambda: (v := s.agent_view())
        and len(v['state']['turns']) >= 5
        and v['state']['turns'][4]['state']['kind'] == 'stopped'
        and v['state']['mark'] == 'idle'
        and v,
        timeout=20,
    )
    time.sleep(0.5)
    s.capture('24-drawer-stopped')
    leftover = s.guest.ssh("pgrep -af '[s]leep 45'", check=False).stdout.strip()
    s.check(
        '/stop ends the turn as stopped and kills every command it started, and the Stop control was '
        'there while it worked',
        stopped_view['state']['turns'][4]['state']['kind'] == 'stopped' and not leftover
        and bool(stub.control(working, 'stop')) and stopped_view.get('draft') == '',
        f'leftover={leftover!r}',
    )

    s.type('please make-fail')
    s.key('ret')
    failed_view = s.wait(
        'turn 6 ends as failed with reason',
        lambda: (v := s.agent_view())
        and len(v['state']['turns']) >= 6
        and v['state']['turns'][5]['state']['kind'] == 'failed'
        and v,
        timeout=30,
    )
    time.sleep(0.4)
    s.capture('25-drawer-failed')
    fail_reason = failed_view['state']['turns'][5]['state'].get('message', '')
    s.check('a failed turn shows why it failed in the drawer',
            'Stub model declined this turn' in fail_reason, fail_reason)

    s.key(*AGENT_SUMMON)
    s.wait('drawer put away before shell restart', lambda: not s.agent_view()['drawer_up'])
    old_shell_pid = s.run('pgrep -x crowbaros-shell').strip()
    s.run('sv restart crowbar-shell')
    s.wait(
        'restarted shell reconnects and restores the thread from Lever',
        lambda: s.guest.ssh('pgrep -x crowbaros-shell', check=False).stdout.strip() not in ('', old_shell_pid)
        and (v := s.agent_view())
        and v['state'].get('connected')
        and v['state'].get('thread') == thread_id
        and len(v['state'].get('turns', [])) == 6
        and v,
        timeout=30,
    )
    s.key(*AGENT_SUMMON)
    restored = s.wait('drawer opens with restored thread after shell restart',
                      lambda: (v := s.agent_view()) and v['drawer_up'] and v)
    time.sleep(0.5)
    s.capture('26-drawer-after-shell-restart')
    s.check(
        'after the shell restarts, the drawer reconnects and redraws the thread from Lever',
        restored['state']['thread'] == thread_id
        and len(restored['state']['turns']) == 6
        and 'DRAWER_CMD_OK' in restored['state']['turns'][0].get('answer', '')
        and not restored['state']['turns'][0].get('context')
        and (restored['state']['turns'][0].get('requests') or [{}])[0].get('answer') == 'once'
        and (restored['state']['turns'][1].get('requests') or [{}])[0].get('answer') == 'no'
        and restored['state'].get('mode') == 'full-access'
        and restored['state']['turns'][4]['state']['kind'] == 'stopped'
        and restored['state']['turns'][5]['state']['kind'] == 'failed',
        json.dumps(restored['state']['thread']),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer closed after restart check', lambda: not s.agent_view()['drawer_up'])


def _opencode_isolation(stub):
    """6-7. Person's own deny rule preserved in Ask first, and by-hand OpenCode config untouched."""
    s = stub.session
    denied = s.guest.ssh(
        f"cd {stub.home} && timeout 60 su -s /bin/sh {stub.person} -c "
        f"\"/usr/local/bin/crowbar-agent --mode ask-first 'please denied-cmd'\"",
        check=False,
        timeout=90,
    )
    s.log(f'denied-cmd rc={denied.returncode}\n{denied.stdout}{denied.stderr}')
    s.check(
        "in Ask first, a command the person's own settings refuse is refused, with no request to allow it",
        denied.returncode == 0
        and '[request]' not in denied.stderr
        and 'DENIED_42' not in denied.stdout
        and 'Refused:' in denied.stdout,
        f'rc={denied.returncode} out={denied.stdout.strip()[:200]!r} err={denied.stderr.strip()[:300]!r}',
    )
    settings_after = s.run(f'sha256sum {stub.home}/.config/opencode/opencode.json').split()[0]
    by_hand = s.run(
        f'cd {stub.home} && chpst -u {stub.person}:{stub.person} env -i HOME={stub.home} '
        'PATH=/usr/local/bin:/usr/bin:/bin OPENCODE_DISABLE_MODELS_FETCH=1 opencode debug config',
        timeout=60,
    )
    s.check(
        "the person's own OpenCode settings are unchanged, and a session started by hand gets none of "
        "Lever's additions",
        settings_after == stub.settings_before
        and '"stub"' in by_hand
        and 'crowbar-ask-first' not in by_hand,
        f'before={stub.settings_before[:12]} after={settings_after[:12]} ask-first-in-hand-config='
        f'{"crowbar-ask-first" in by_hand}',
    )


def _concurrent_threads_and_lifecycle(stub, thread_id):
    """8. Concurrent terminal/drawer threads, Markdown, harness /init, steering, archive, and delete."""
    s = stub.session
    s.wait('drawer hidden before terminal thread', lambda: not s.agent_view()['drawer_up'])
    s.as_app('sh -c ' + shlex.quote('cd /tmp && crowbar-agent "please long-stop terminal"'),
             f'{stub.tmp}/terminal-thread.out')
    terminal_view = s.wait(
        'terminal-started thread drives hidden Mark',
        lambda: (v := s.agent_view()) and v['state']['mark'] == 'working'
        and any(t['cwd'] == '/tmp' and t['working'] for t in v['state']['threads']) and v,
        timeout=30,
    )
    terminal_id = next(t['thread'] for t in terminal_view['state']['threads'] if t['cwd'] == '/tmp' and t['working'])
    s.check('terminal-started work drives the Mark with the drawer hidden', not terminal_view['drawer_up'])
    s.key(*AGENT_SUMMON)
    s.wait('drawer summoned before list', lambda: s.agent_view()['drawer_up'])
    s.key('ctrl', 'l')
    s.wait('thread list opens', lambda: s.agent_view()['state']['list_view'])
    s.capture('27-thread-list-working')
    s.key(*AGENT_SUMMON)
    s.wait('list put away', lambda: not s.agent_view()['drawer_up'])
    s.key(*AGENT_SUMMON)
    s.wait('summon returns to thread list', lambda: s.agent_view()['drawer_up'])
    s.check('summon preserves the thread-list view', s.agent_view()['state']['list_view'])
    s.key('ctrl', 'n')
    s.wait('new composer while another thread works',
           lambda: not s.agent_view()['state']['list_view'] and s.agent_view()['state']['thread'] is None)
    s.type('please run-cmd second')
    s.key('ret')
    second = s.wait(
        'second drawer thread finishes alongside terminal work',
        lambda: (v := s.agent_view()) and len(v['state']['turns']) == 1
        and v['state']['turns'][0]['state']['kind'] == 'done' and v,
        timeout=30,
    )
    second_id = second['state']['thread']
    act_id = second['state']['turns'][0]['acts'][0]['id']
    burst_id = f'burst:{act_id}'
    folded = s.wait('the ended turn folds its acts',
                    lambda: (v := s.agent_view()) and stub.control(v, burst_id) and v)
    stub.click_control(burst_id)
    opened = s.wait('the fold opens', lambda: (v := s.agent_view()) and stub.control(v, f'act:{act_id}') and v)
    turn = second['state']['turns'][0]
    s.check(
        'a new thread starts with the Model last picked, and an ended turn folds its acts into one line '
        'that opens',
        second['state'].get('model') == 'spare/spare-1'
        and not stub.control(folded, f'act:{act_id}') and bool(stub.control(opened, f'act:{act_id}'))
        and isinstance(turn.get('started'), int) and turn.get('ended', 0) >= turn['started'],
        json.dumps({'model': second['state'].get('model'), 'started': turn.get('started'), 'ended': turn.get('ended')}),
    )
    s.type('please show-markdown')
    s.key('ret')
    marked = s.wait('the answer in Markdown arrives',
                    lambda: (v := s.agent_view()) and len(v['state']['turns']) == 2
                    and v['state']['turns'][1]['state']['kind'] == 'done' and v, timeout=30)
    time.sleep(0.5)
    s.capture('28a-thread-markdown')
    s.check('an answer written in Markdown is kept as it was written, for the drawer to lay out',
            'MARKDOWN_OK' in marked['state']['turns'][1].get('answer', '')
            and '```sh' in marked['state']['turns'][1]['answer'],
            marked['state']['turns'][1].get('answer', '')[:80])
    stub_count_before_cmd = len(stub.stub_requests())
    s.type('/in')
    s.wait('typing /in finds OpenCode /init',
           lambda: (v := s.agent_view()) and stub.listed(v).get('highlighted') == 'command:init' and v,
           timeout=30)
    s.key('ret')
    s.wait('taking /init puts it in the message box', lambda: s.agent_view().get('draft') == '/init ')
    s.key('ret')
    ran_cmd = s.wait('the harness slash command turn finishes in the thread',
                     lambda: (v := s.agent_view()) and len(v['state']['turns']) == 3
                     and v['state']['turns'][2]['state']['kind'] == 'done' and v, timeout=45)
    stub_after_cmd = stub.stub_requests()[stub_count_before_cmd:]
    cmd_prompts = [e.get('prompt', '') for e in stub_after_cmd if e.get('has_tools')]
    s.check(
        'sending a harness slash command from the drawer executes it as a command and shows its turn',
        ran_cmd['state']['turns'][2].get('message') == '/init'
        and bool(cmd_prompts)
        and any('AGENTS.md' in p and p.strip() != '/init' for p in cmd_prompts),
        json.dumps({'turn': ran_cmd['state']['turns'][2], 'prompts': [p[:120] for p in cmd_prompts]}),
    )
    s.type('/model')
    s.wait('the Model picker opens', lambda: stub.listed(s.agent_view()).get('kind') is not None)
    s.key('esc')
    stub.empty_the_box()
    s.wait('Lever says the harness can steer a turn',
           lambda: s.agent_view()['state'].get('steering') is True)
    s.type('please steer-hold')
    s.key('ret')
    s.wait('the Model is held on the command the turn calls',
           lambda: any('steer-hold' in e.get('prompt', '') and e.get('decision') == 'tool_call'
                       for e in stub.stub_requests()), timeout=45)
    working = s.wait('turn 4 works', lambda: (v := s.agent_view()) and len(v['state']['turns']) == 4
                     and v['state']['turns'][3]['state']['kind'] == 'working' and v)
    s.check('the drawer takes a message while the turn works', working['state'].get('steering') is True)
    s.type('please steer-also')
    s.key('ret')
    taken = s.wait('the message is steered into turn 4',
                   lambda: (v := s.agent_view()) and len(v['state']['turns']) == 4
                   and v['state']['turns'][3].get('steered') and v, timeout=30)
    time.sleep(0.4)
    s.capture('27c-drawer-message-steered')
    s.run(f'touch {stub.tmp}/steer-release')
    steered = s.wait('turn 4 ends with the steered message answered',
                     lambda: (v := s.agent_view()) and v['state']['turns'][3]['state']['kind'] == 'done'
                     and v, timeout=45)
    turn4 = steered['state']['turns'][3]
    heard = [e for e in stub.stub_requests() if e.get('has_tools') and 'please steer-also' in e.get('prompt', '')]
    s.check(
        'a message sent while the turn works is taken into that turn, shown where it was taken, and the '
        'Model hears it in the same turn, after the command it called',
        len(steered['state']['turns']) == 4
        and [m['text'] for m in turn4.get('steered', [])] == ['please steer-also']
        and taken.get('draft') == ''
        and 'STEER_TAKEN_OK' in turn4.get('answer', '')
        and 'Should not answer' not in turn4.get('answer', '')
        and bool(heard) and any('STEER_HELD_RAN' in out for out in heard[0].get('history_tool_outputs', [])),
        json.dumps({'turn': turn4, 'heard': heard[:1]}),
    )
    s.check('new drawer thread starts at home while terminal thread keeps its cwd',
            second_id != terminal_id and second['state']['mark'] == 'working'
            and any(t['thread'] == second_id and t['cwd'] == stub.home for t in second['state']['threads'])
            and any(t['thread'] == terminal_id and t['working'] for t in second['state']['threads']))
    s.key('ctrl', 'l')
    s.wait('list shows both threads', lambda: s.agent_view()['state']['list_view'])
    s.capture('28-thread-list-concurrent')
    s.check('thread list shows both concurrent states',
            {t['thread']: t['state'] for t in s.agent_view()['state']['threads']}.get(second_id) == 'done'
            and {t['thread']: t['state'] for t in s.agent_view()['state']['threads']}.get(terminal_id) == 'working')
    s.key('down')
    s.key('ret')
    s.wait('keyboard opens newest thread record',
           lambda: not s.agent_view()['state']['list_view'] and s.agent_view()['state']['thread'] == second_id)
    s.capture('29-thread-opened-from-list')
    s.type('/archive')
    s.key('ret')
    s.wait('archive returns to list and hides the thread', lambda: s.agent_view()['state']['list_view']
           and any(t['thread'] == second_id and t['archived'] for t in s.agent_view()['state']['threads']))
    s.check('drawer archive hides the thread while keeping its record',
            'DRAWER_CMD_OK' in stub.crowbar_agent(f'--resume {second_id} </dev/null'))
    s.key(*AGENT_SUMMON)
    s.wait('list hidden while terminal thread stops', lambda: not s.agent_view()['drawer_up'])
    stub.crowbar_agent(f'--stop {terminal_id}')
    s.wait('terminal Stop drives hidden Mark to Done', lambda: s.agent_view()['state']['mark'] == 'done', timeout=20)
    s.check('terminal Stop updates the hidden Mark and list state',
            any(t['thread'] == terminal_id and t['state'] == 'stopped' for t in s.agent_view()['state']['threads']))
    stub.crowbar_agent(f'--delete {terminal_id}')
    s.wait('terminal delete removes thread from live list',
           lambda: not any(t['thread'] == terminal_id for t in s.agent_view()['state']['threads']))
    s.check('terminal delete removes the record and updates the drawer list',
            terminal_id not in stub.crowbar_agent('--list'))
    s.key(*AGENT_SUMMON)
    s.wait('list reopens after terminal deletion',
           lambda: s.agent_view()['drawer_up'] and s.agent_view()['state']['list_view'])
    stub.click_control(f'thread:{thread_id}')
    s.wait('remaining record opens',
           lambda: not s.agent_view()['state']['list_view'] and s.agent_view()['state']['thread'] == thread_id)
    s.type('/delete')
    s.key('ret')
    s.wait('/delete asks before it deletes', lambda: stub.control(s.agent_view(), 'confirm-delete'))
    time.sleep(0.3)
    s.capture('30-thread-delete-confirmation')
    s.key('esc')
    s.check('canceling drawer deletion retains the thread', s.agent_view()['state']['thread'] == thread_id)
    s.type('/delete')
    s.key('ret')
    s.wait('/delete asks again', lambda: stub.control(s.agent_view(), 'confirm-delete'))
    s.key('tab')
    s.key('tab')
    s.key('ret')
    s.wait('confirmed drawer deletion removes the record', lambda: s.agent_view()['state']['list_view']
           and not any(t['thread'] == thread_id for t in s.agent_view()['state']['threads']), timeout=20)
    s.capture('31-thread-list-after-delete')
    s.check('drawer deletion asks first and removes the confirmed record',
            thread_id not in stub.crowbar_agent('--list'))


def _subagents(stub):
    """8b. Subagents (#380): outliving parent turn, live mode switch, request, and harness follow-up turn."""
    s = stub.session
    active_before = len([t for t in s.agent_view()['state']['threads'] if not t.get('archived')])
    list_before = len([line for line in stub.crowbar_agent('--list').splitlines() if line.strip()])
    s.run(
        f"printf 'SUBAGENT_ENV_CHECK=crowbar_subagent_ok\\n' > {stub.home}/.env "
        f"&& chown {stub.person}:{stub.person} {stub.home}/.env && chmod 600 {stub.home}/.env"
    )
    s.key('ctrl', 'n')
    s.wait('new thread composer for subagent check',
           lambda: not s.agent_view()['state']['list_view'] and s.agent_view()['state']['thread'] is None)
    s.type('please subagent-check')
    s.key('ret')
    s.wait(
        'subagent outlives its turn',
        lambda: (v := s.agent_view())
        and len(v['state']['turns']) >= 1
        and v['state']['turns'][0]['state']['kind'] == 'done'
        and bool(v['state']['turns'][0].get('subagents'))
        and v['state']['turns'][0]['subagents'][0]['state']['kind'] == 'working',
        timeout=60,
    )
    mode_thread = s.agent_view()['state']['thread']
    mode_took = []
    for mode in ('full-access', 'ask-first'):
        began = time.monotonic()
        stub.crowbar_agent(f'--resume {mode_thread} --mode {mode}')
        mode_took.append(round(time.monotonic() - began, 2))
        s.wait(f'the drawer shows {mode} while the subagent works',
               lambda: s.agent_view()['state']['mode'] == mode, timeout=10)
    mode_after = s.agent_view()
    s.check(
        'a mode change while a subagent works is taken by the live session at once and stops nothing',
        all(took < 3 for took in mode_took)
        and mode_after['state']['mode'] == 'ask-first'
        and mode_after['state']['turns'][0]['subagents'][0]['state']['kind'] == 'working',
        json.dumps({'took': mode_took, 'mode': mode_after['state']['mode']}),
    )
    s.run(f'touch {stub.tmp}/subagent-parent-done')
    sub_waiting = s.wait(
        'subagent outlives its turn and raises a request in the thread',
        lambda: (v := s.agent_view())
        and len(v['state']['turns']) >= 1
        and v['state']['turns'][0]['state']['kind'] == 'done'
        and bool(v['state']['turns'][0].get('subagents'))
        and v['state']['turns'][0]['subagents'][0]['state']['kind'] == 'working'
        and (r := stub.waiting_request(v)) is not None
        and r.get('subagent') == v['state']['turns'][0]['subagents'][0]['subagent']
        and stub.control(v, f"answer:{r['request']}:once")
        and stub.control(v, f"subagent:{v['state']['turns'][0]['subagents'][0]['subagent']}")
        and v,
        timeout=60,
    )
    time.sleep(0.5)
    s.capture('31a-subagent-request')
    sub_thread_id = sub_waiting['state']['thread']
    sub_before = sub_waiting['state']['turns'][0]['subagents'][0]
    sub_id = sub_before['subagent']
    sub_req = stub.waiting_request(sub_waiting)
    s.key(*AGENT_SUMMON)
    s.wait('drawer put away while subagent waits', lambda: not s.agent_view()['drawer_up'])
    sub_away = s.agent_view()
    s.key(*AGENT_SUMMON)
    s.wait('drawer returns to waiting subagent',
           lambda: (v := s.agent_view()) and v['drawer_up']
           and stub.control(v, f"answer:{sub_req['request']}:once"))
    sub_list_out = stub.crowbar_agent('--list')
    active_threads = [t for t in sub_waiting['state']['threads'] if not t.get('archived')]
    sub_thread_entry = next((t for t in active_threads if t['thread'] == sub_thread_id), None)
    sub_turn_blob = json.dumps({
        'turn': sub_waiting['state']['turns'][0],
        'threads': active_threads,
    })
    s.check(
        'a subagent outliving its turn keeps the thread working and the mark waiting, is not listed as a '
        'thread, and exposes no harness names',
        sub_waiting['state']['turns'][0]['state']['kind'] == 'done'
        and sub_before['state']['kind'] == 'working'
        and sub_req.get('subagent') == sub_id
        and sub_away['state']['mark'] == 'waiting'
        and len(active_threads) == active_before + 1
        and sub_thread_entry is not None
        and sub_thread_entry['working'] is True
        and sub_thread_entry.get('subagents') == 1
        and sub_thread_id in sub_list_out
        and '1 subagent' in sub_list_out
        and len([line for line in sub_list_out.splitlines() if line.strip()]) == list_before + 1
        and 'ses_' not in sub_turn_blob
        and 'childSessionId' not in sub_turn_blob
        and 'opencode' not in sub_turn_blob.lower(),
        json.dumps({'active_threads': active_threads, 'list': sub_list_out.strip(), 'subagent': sub_before}),
    )
    stub.click_control(f"answer:{sub_req['request']}:once")
    sub_done = s.wait(
        'subagent finishes after its request is answered in the drawer',
        lambda: (v := s.agent_view())
        and len(v['state']['turns']) >= 1
        and bool(v['state']['turns'][0].get('subagents'))
        and v['state']['turns'][0]['subagents'][0]['state']['kind'] == 'done'
        and not any(t['thread'] == sub_thread_id and t['working'] for t in v['state']['threads'])
        and v,
        timeout=60,
    )
    sub_after = sub_done['state']['turns'][0]['subagents'][0]
    sub_act_id = sub_after['acts'][0]['id'] if sub_after.get('acts') else None
    stub.click_control(f'subagent:{sub_id}')
    if sub_act_id:
        s.wait('the subagent folds its acts',
               lambda: (v := s.agent_view()) and stub.control(v, f'burst:{sub_act_id}') and v, timeout=20)
        stub.click_control(f'burst:{sub_act_id}')
    sub_opened = s.wait(
        'opening the subagent line and its fold shows its act in the drawer',
        lambda: (v := s.agent_view())
        and (sub_act_id is None or stub.control(v, f'act:{sub_act_id}'))
        and v,
        timeout=20,
    )
    time.sleep(0.5)
    s.capture('31b-subagent-opened')
    sub_resume_out = stub.crowbar_agent(f'--resume {sub_thread_id} </dev/null 2>&1')
    sub_answers = '\n'.join(m['text'] for m in sub_after.get('messages', []) if m.get('role') != 'prompt')
    sub_prompts = '\n'.join(m['text'] for m in sub_after.get('messages', []) if m.get('role') == 'prompt')
    sub_done_req = next(
        (r for r in sub_done['state']['turns'][0].get('requests', []) if r['request'] == sub_req['request']),
        {},
    )
    s.check(
        'answering a subagent request lets it finish, opening it in the drawer shows its work, and '
        'crowbar-agent shows the subagent',
        sub_after['title'] == 'Inspect env file'
        and sub_after['state']['kind'] == 'done'
        and sub_done_req.get('state') == 'answered'
        and sub_done_req.get('answer') == 'once'
        and 'subagent-child-read' in sub_prompts
        and 'crowbar_subagent_ok' in sub_answers
        and bool(sub_act_id)
        and bool(stub.control(sub_opened, f'act:{sub_act_id}'))
        and 'Inspect env file' in sub_resume_out
        and 'crowbar_subagent_ok' in sub_resume_out,
        json.dumps({'subagent': sub_after, 'req': sub_done_req, 'resume': sub_resume_out[:300]}),
    )
    woke = s.wait(
        "the harness's own turn after the subagent reported ends on its own",
        lambda: (v := s.agent_view())
        and len(v['state']['turns']) >= 2
        and v['state']['turns'][1].get('from_harness')
        and v['state']['turns'][1]['state']['kind'] == 'done'
        and not any(t['thread'] == sub_thread_id and t['working'] for t in v['state']['threads'])
        and v,
        timeout=60,
    )
    time.sleep(0.5)
    s.capture('31c-harness-turn')
    woke_turns = woke['state']['turns']
    s.check(
        "the harness's answer after a subagent reported is a turn of its own, apart from the person's",
        woke_turns[0]['answer'] == 'Started a subagent to inspect the env file.'
        and 'The subagent finished its work.' in woke_turns[1]['answer']
        and woke_turns[1]['message'] == '',
        json.dumps([{k: t.get(k) for k in ('turn', 'message', 'answer', 'from_harness')} for t in woke_turns]),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer closed after lifecycle checks', lambda: not s.agent_view()['drawer_up'])


def _hand_started_session(stub):
    """8c. Terminal session started by hand (`opencode run`, #382) discovered and continued from drawer."""
    s = stub.session
    hand_dir = f'{stub.tmp}/hand-session'
    s.run(f'install -d -o {stub.person} -g {stub.person} {hand_dir}')
    s.run("ps -eo pid,ppid,args | grep '[o]pencode'; pkill -KILL -x opencode; true")
    s.wait("Lever's own OpenCode stopped before the hand-started session",
           lambda: not s.guest.ssh("ps -eo stat=,comm= | awk '$2 == \"opencode\" && $1 !~ /^Z/'",
                                   check=False).stdout.strip())
    threads_before_hand = list(s.agent_view()['state']['threads'])
    s.run(
        f'cd {hand_dir} || exit 1; nohup chpst -u {stub.person}:{stub.person} env -i HOME={stub.home} '
        f'XDG_CONFIG_HOME={stub.home}/.config XDG_DATA_HOME={stub.home}/.local/share '
        f'XDG_CACHE_HOME={stub.home}/.cache XDG_STATE_HOME={stub.home}/.local/state '
        f'PATH=/usr/local/bin:/usr/bin:/bin '
        f'OPENCODE_DISABLE_MODELS_FETCH=1 OPENCODE_DISABLE_FREE_MODELS=1 '
        f'opencode run --model stub/stub-1 "please hand-session-check" '
        f'</dev/null >{stub.tmp}/hand-run.log 2>&1 &'
    )
    hand_started = time.monotonic()
    s.wait(
        'session started by hand with opencode run appears in Lever thread list while its turn works',
        lambda: (v := s.agent_view())
        and any(t.get('cwd') == hand_dir for t in v['state']['threads'])
        and v,
        timeout=20,
    )
    hand_listed_after = time.monotonic() - hand_started
    turn_still_held = s.guest.ssh(f'test -e {stub.tmp}/hand-release', check=False).returncode != 0
    s.run(f'touch {stub.tmp}/hand-release')
    s.wait('opencode run started by hand finishes',
           lambda: not s.guest.ssh("pgrep -f '[o]pencode run --model stub/stub-1'",
                                   check=False).stdout.strip(),
           timeout=90)
    s.log('opencode run output:\n' + s.guest.ssh(f'cat {stub.tmp}/hand-run.log', check=False).stdout)
    time.sleep(5)
    listing_pids = json.loads(s.python("""
import json, time
from pathlib import Path
def stats():
    for path in Path('/proc').glob('[0-9]*/stat'):
        try:
            stat = path.read_text()
        except OSError:
            continue
        yield path.parent.name, stat[stat.index('(') + 1:stat.rindex(')')], stat[stat.rindex(')') + 2:].split()[1]
seen = set()
end = time.monotonic() + 8
while time.monotonic() < end:
    found = list(stats())
    levers = {pid for pid, name, _ in found if name == 'crowbar-lever'}
    seen.update(pid for pid, name, ppid in found if name == 'opencode' and ppid in levers)
    time.sleep(0.05)
print(json.dumps(sorted(seen)))
"""))
    threads_after_hand = s.agent_view()['state']['threads']
    hand_entry = next(t for t in threads_after_hand if t.get('cwd') == hand_dir)
    hand_thread_id = hand_entry['thread']
    s.check(
        'a session started by hand with opencode run becomes a thread in its folder while its turn '
        'works, without duplicating Lever threads, listing subagents, or starting OpenCode again on a '
        'quiet store',
        hand_thread_id.startswith('t-')
        and turn_still_held
        and 'ses_' not in json.dumps(threads_after_hand)
        and len(threads_after_hand) == len(threads_before_hand) + 1
        and not listing_pids,
        json.dumps({
            'before': len(threads_before_hand),
            'after': len(threads_after_hand),
            'entry': hand_entry,
            'listed_after_s': round(hand_listed_after, 1),
            'turn_still_held': turn_still_held,
            'listings_on_quiet_store': listing_pids,
        }),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer opens for hand-started session check', lambda: s.agent_view()['drawer_up'])
    s.key('ctrl', 'l')
    s.wait('thread list opens showing hand-started session', lambda: s.agent_view()['state']['list_view'])
    time.sleep(0.3)
    s.capture('31d-hand-session-listed')
    stub.click_control(f'thread:{hand_thread_id}')
    s.wait(
        'opening the hand-started thread imports its history into Lever and the drawer',
        lambda: (v := s.agent_view())
        and not v['state']['list_view']
        and v['state']['thread'] == hand_thread_id
        and len(v['state'].get('turns', [])) >= 1
        and 'HAND_SESSION_CMD_OK' in v['state']['turns'][0].get('answer', '')
        and v,
        timeout=30,
    )
    time.sleep(0.4)
    s.capture('31e-hand-session-opened')
    s.type('please hand-followup')
    s.key('ret')
    hand_continued = s.wait(
        'follow-up sent from the drawer on the hand-started thread completes',
        lambda: (v := s.agent_view())
        and v['state']['thread'] == hand_thread_id
        and len(v['state'].get('turns', [])) >= 2
        and v['state']['turns'][1]['state']['kind'] == 'done'
        and v,
        timeout=45,
    )
    hand_turns = hand_continued['state']['turns']
    hand_resume_out = stub.crowbar_agent(f'--resume {hand_thread_id} </dev/null 2>&1')
    followup_reqs = [r for r in stub.stub_requests() if 'hand-followup' in (r.get('prompt') or '')]
    followup_saw_terminal_act = any(
        'HAND_SESSION_CMD_OK' in out
        for r in followup_reqs
        for out in (r.get('history_tool_outputs') or [])
    )
    s.check(
        'opening a hand-started thread imports its turn and acts into Lever, keeps the mode it was '
        'listed with, and sending from the drawer continues the same session',
        'hand-session-check' in hand_turns[0].get('message', '')
        and 'HAND_SESSION_CMD_OK' in hand_turns[0].get('answer', '')
        and len(hand_turns[0].get('acts') or []) >= 1
        and 'Continued from drawer' in hand_turns[1].get('answer', '')
        and followup_saw_terminal_act
        and 'ses_' not in json.dumps(hand_turns)
        and 'HAND_SESSION_CMD_OK' in hand_resume_out
        and 'Continued from drawer' in hand_resume_out
        and hand_continued['state'].get('mode') == hand_entry.get('mode'),
        json.dumps({
            'turns': [{k: t.get(k) for k in ('turn', 'message', 'answer', 'state')} for t in hand_turns],
            'acts0': len(hand_turns[0].get('acts') or []),
            'followup_saw_terminal_act': followup_saw_terminal_act,
            'listed_mode': hand_entry.get('mode'),
            'opened_mode': hand_continued['state'].get('mode'),
        }),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer closed after hand-started session check', lambda: not s.agent_view()['drawer_up'])


def _make_project(stub):
    """8d. Thread becomes a project (#383): drawer control and MCP `make_project` tool."""
    s = stub.session
    s.key(*AGENT_SUMMON)
    s.wait('drawer opens for project check', lambda: s.agent_view()['drawer_up'])
    threads_before_ctrl = len(s.agent_view()['state']['threads'])
    s.key('ctrl', 'n')
    s.wait('new thread opens for control project check',
           lambda: (v := s.agent_view()) and not v['state']['list_view'] and v['state']['thread'] is None)
    s.type('please project-seed-ctrl')
    s.key('ret')
    ctrl_seeded = s.wait(
        'seed turn finishes before making project from drawer',
        lambda: (v := s.agent_view())
        and v['state'].get('thread')
        and len(v['state'].get('turns', [])) >= 1
        and v['state']['turns'][0]['state']['kind'] == 'done'
        and v,
        timeout=45,
    )
    ctrl_tid = ctrl_seeded['state']['thread']
    ctrl_proj_dir = f'{stub.home}/Projects/drawer-proj'
    time.sleep(0.3)
    s.capture('31f-before-make-project')
    if not stub.control(s.agent_view(), 'make-project'):
        stub.click_control('thread-more')
    stub.click_control('make-project')
    s.wait(
        'Make this a project popup opens in drawer with its two ways',
        lambda: (v := s.agent_view())
        and stub.control(v, 'project-source:new')
        and stub.control(v, 'project-source:folder'),
        timeout=15,
    )
    stub.click_control('project-source:new')
    s.wait(
        'the popup asks for the new project\'s name',
        lambda: (v := s.agent_view())
        and stub.control(v, 'project-name')
        and stub.control(v, 'confirm-make-project'),
        timeout=15,
    )
    stub.click_control('project-name')
    s.type('drawer-proj')
    time.sleep(0.3)
    s.capture('31g-make-project-form')
    stub.click_control('confirm-make-project')
    ctrl_moved = s.wait(
        'thread moves to ~/Projects/drawer-proj after confirming form',
        lambda: (v := s.agent_view())
        and v['state'].get('thread') == ctrl_tid
        and v['state'].get('cwd') == ctrl_proj_dir
        and any(t['thread'] == ctrl_tid and t.get('cwd') == ctrl_proj_dir for t in v['state']['threads'])
        and v,
        timeout=20,
    )
    ctrl_dir_ok = s.guest.ssh(f'test -d {ctrl_proj_dir}', check=False).returncode == 0
    ctrl_count = sum(1 for t in ctrl_moved['state']['threads'] if t['thread'] == ctrl_tid)
    ctrl_total_after_move = len(ctrl_moved['state']['threads'])
    s.type('please project-pwd-check')
    s.key('ret')
    ctrl_after = stub.finish_pwd_turn(ctrl_tid, ctrl_proj_dir, 'control project pwd turn')
    ctrl_turn2_answer = ctrl_after['state']['turns'][-1].get('answer', '')
    ctrl_total_after_turn = len(ctrl_after['state']['threads'])
    ctrl_pwd_reqs = [
        r for r in stub.stub_requests()
        if 'project-pwd-check' in (r.get('prompt') or '')
        and 'SEED_CTRL_MEMORY_TOKEN' in (r.get('prompt') or '')
    ]
    s.key('ctrl', 'l')
    listed = s.wait('thread list opens showing project folder',
                    lambda: (v := s.agent_view()) and v['state']['list_view']
                    and any(t['thread'] == ctrl_tid and t.get('project') for t in v['state']['threads']) and v)
    project = next(t['project'] for t in listed['state']['threads'] if t['thread'] == ctrl_tid)
    stub.click_control('project-disclosure:' + project)
    s.wait('the project reveals its current thread', lambda: stub.control(s.agent_view(), 'thread:' + ctrl_tid))
    time.sleep(0.3)
    s.capture('31h-project-in-thread-list')
    s.check(
        'Make this a project control creates ~/Projects/<name>, keeps one thread under the project folder, '
        'and runs the next command in the project folder with prior history',
        ctrl_dir_ok
        and ctrl_count == 1
        and ctrl_total_after_move == threads_before_ctrl + 1
        and ctrl_total_after_turn == threads_before_ctrl + 1
        and f'PROJECT_PWD={ctrl_proj_dir}' in ctrl_turn2_answer
        and bool(ctrl_pwd_reqs),
        json.dumps({
            'dir_ok': ctrl_dir_ok,
            'thread_count': ctrl_count,
            'threads_before': threads_before_ctrl,
            'threads_after_move': ctrl_total_after_move,
            'threads_after_turn': ctrl_total_after_turn,
            'cwd': ctrl_moved['state'].get('cwd'),
            'answer': ctrl_turn2_answer,
            'saw_history': bool(ctrl_pwd_reqs),
        }),
    )

    threads_before_tool = len(s.agent_view()['state']['threads'])
    s.key('ctrl', 'n')
    s.wait('new thread opens for MCP project check',
           lambda: (v := s.agent_view()) and not v['state']['list_view'] and v['state']['thread'] is None)
    s.type('/mode ask-first')
    s.key('ret')
    s.wait('new thread set to Ask first for MCP check',
           lambda: s.agent_view()['state'].get('pending_mode') == 'ask-first'
           or s.agent_view()['state'].get('mode') == 'ask-first')
    tool_proj_dir = f'{stub.home}/Code/tool-proj'
    s.type('please project-tool-make')
    s.key('ret')
    mcp_wait = s.wait(
        'Ask first pauses for approval before MCP make_project runs',
        lambda: (v := s.agent_view())
        and v['state'].get('thread')
        and len(v['state'].get('turns', [])) >= 1
        and any(r.get('state') == 'waiting' for r in v['state']['turns'][0].get('requests', []))
        and v,
        timeout=45,
    )
    tool_tid = mcp_wait['state']['thread']
    mcp_req = next(r for r in mcp_wait['state']['turns'][0]['requests'] if r.get('state') == 'waiting')
    not_created_before_approval = s.guest.ssh(f'test -e {tool_proj_dir}', check=False).returncode != 0
    time.sleep(0.3)
    s.capture('31i-mcp-make-project-request')
    stub.click_control(f"answer:{mcp_req['request']}:once")
    tool_moved = s.wait(
        'approved MCP make_project creates ~/Code/tool-proj and moves the thread',
        lambda: (v := s.agent_view())
        and v['state'].get('thread') == tool_tid
        and v['state'].get('cwd') == tool_proj_dir
        and len(v['state'].get('turns', [])) >= 1
        and v['state']['turns'][0]['state']['kind'] == 'done'
        and any(t['thread'] == tool_tid and t.get('cwd') == tool_proj_dir for t in v['state']['threads'])
        and v,
        timeout=45,
    )
    tool_dir_ok = s.guest.ssh(f'test -d {tool_proj_dir}', check=False).returncode == 0
    lever_ports = json.loads(s.python("""
import json
from pathlib import Path
inet_inodes = set()
for table in ('/proc/net/tcp', '/proc/net/tcp6', '/proc/net/udp', '/proc/net/udp6'):
    p = Path(table)
    if p.exists():
        for line in p.read_text().splitlines()[1:]:
            parts = line.split()
            if len(parts) >= 10:
                inet_inodes.add(parts[9])
found = []
for proc in Path('/proc').glob('[0-9]*'):
    try:
        comm = (proc / 'comm').read_text().strip()
    except OSError:
        continue
    if comm != 'crowbar-lever':
        continue
    for fd in (proc / 'fd').glob('*'):
        try:
            target = fd.readlink().as_posix()
        except OSError:
            continue
        if target.startswith('socket:[') and target.endswith(']'):
            inode = target[8:-1]
            if inode in inet_inodes:
                found.append(f'{proc.name}:{inode}')
print(json.dumps(found))
"""))
    s.type('please project-pwd-check')
    s.key('ret')
    tool_after = stub.finish_pwd_turn(tool_tid, tool_proj_dir, 'MCP project pwd turn')
    tool_turn2_answer = tool_after['state']['turns'][-1].get('answer', '')
    tool_total_after_move = len(tool_moved['state']['threads'])
    tool_total_after_turn = len(tool_after['state']['threads'])
    tool_pwd_reqs = [
        r for r in stub.stub_requests()
        if 'project-pwd-check' in (r.get('prompt') or '')
        and 'TOOL_MADE_PROJECT=' in (r.get('prompt') or '')
    ]
    s.check(
        'MCP make_project tool respects Ask first, opens no network port, creates ~/Code/<name>, '
        'and runs the next command in the new folder with prior history',
        not_created_before_approval
        and tool_dir_ok
        and not lever_ports
        and tool_total_after_move == threads_before_tool + 1
        and tool_total_after_turn == threads_before_tool + 1
        and '~/Code/tool-proj' in (mcp_req.get('detail') or '')
        and f'PROJECT_PWD={tool_proj_dir}' in tool_turn2_answer
        and bool(tool_pwd_reqs),
        json.dumps({
            'not_created_before_approval': not_created_before_approval,
            'req_detail': mcp_req.get('detail'),
            'tool_dir_ok': tool_dir_ok,
            'lever_ports': lever_ports,
            'threads_before': threads_before_tool,
            'threads_after_move': tool_total_after_move,
            'threads_after_turn': tool_total_after_turn,
            'answer': tool_turn2_answer,
            'saw_history': bool(tool_pwd_reqs),
        }),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer closed after project checks', lambda: not s.agent_view()['drawer_up'])


def _restart_recovery(stub):
    """Exercise process deaths (shell, Fulcrum, Lever, OpenCode) during real OpenCode work."""
    s = stub.session

    def open_drawer():
        if not s.agent_view()['drawer_up']:
            s.key(*AGENT_SUMMON)
            s.wait('recovery drawer opens', lambda: s.agent_view()['drawer_up'])

    def finished(thread, count):
        v = s.agent_view()
        return (v['state']['thread'] == thread and len(v['state']['turns']) == count
                and v['state']['turns'][-1]['state']['kind'] == 'done' and v)

    def send_text(text):
        s.type(text)
        s.key('ret')

    open_drawer()
    s.key('ctrl', 'n')
    s.wait('new recovery composer', lambda: s.agent_view()['state']['thread'] is None)
    send_text('please run-cmd recovery seed')
    seeded = s.wait('recovery seed finishes', lambda: (v := s.agent_view())
                    and len(v['state']['turns']) == 1
                    and v['state']['turns'][0]['state']['kind'] == 'done' and v, timeout=45)
    thread = seeded['state']['thread']
    processes = stub.lever_pids()
    s.check('recovery seed records an act and its answer',
            'DRAWER_CMD_OK' in seeded['state']['turns'][0]['answer'])
    send_text('please recovery-slow shell')
    s.wait('work starts before shell death', lambda: s.agent_view()['state']['mark'] == 'working'
           and 'sleep 15' in s.guest.ssh("pgrep -af '[s]leep 15'", check=False).stdout)
    s.capture('32-recovery-working-before-shell-restart')
    old_shell = s.run('pgrep -x crowbaros-shell').strip()
    s.run('sv restart crowbar-shell')
    restored = s.wait('new shell restores the working turn', lambda: (v := s.agent_view())
                      and v['state']['connected'] and v['state']['thread'] == thread
                      and len(v['state']['turns']) == 2
                      and s.run('pgrep -x crowbaros-shell').strip() != old_shell and v)
    s.check('a shell restart leaves Lever and OpenCode running and restores the same thread',
            stub.lever_pids() == processes and restored['state']['turns'][0] == seeded['state']['turns'][0])
    completed = s.wait('work finishes after shell restart', lambda: finished(thread, 2), timeout=45)
    s.check('the shell redraws the completed turn with no fresh-session warning',
            'RECOVERY_DONE' in completed['state']['turns'][-1]['answer']
            and not completed['state']['turns'][-1]['notes'])
    open_drawer()
    s.capture('33-recovery-shell-restored')

    send_text('please recovery-slow compositor')
    s.wait('work starts before Fulcrum stops', lambda: s.agent_view()['state']['mark'] == 'working'
           and 'sleep 15' in s.guest.ssh("pgrep -af '[s]leep 15'", check=False).stdout)
    locks = s.shell_log().count('SHELL lock open=true')
    old_shell = s.run('pgrep -x crowbaros-shell').strip()
    s.run('sv down crowbar-compositor')
    try:
        away = stub.lever_surface({'op': 'send', 'text': 'message while Fulcrum is away', 'cwd': stub.home})
        s.check('the surface accepts a message while Fulcrum is away', away.get('reply') == 'sent', json.dumps(away))
        record = s.wait('the away message finishes',
                        lambda: (r := stub.lever_surface({'op': 'resume', 'thread': away['thread']}))
                        and r.get('turns') and r['turns'][-1]['state'] == 'done' and r)
        s.check('a message while Fulcrum is away has no desktop context',
                record['turns'][0].get('context') is None, json.dumps(record))
        s.check('Fulcrum stopping leaves Lever and OpenCode running', stub.lever_pids() == processes)
    finally:
        s.run('sv up crowbar-compositor')
    s.ready()
    s.wait('restarted Fulcrum locks the desktop', lambda: s.snapshot()['locked']
           and s.run('pgrep -x crowbaros-shell').strip() != old_shell
           and s.shell_log().count('SHELL lock open=true') > locks)
    time.sleep(0.5)
    s.key('esc')
    s.unlock()
    s.wait('desktop unlocks for recovery', lambda: not s.snapshot()['locked'])
    places = {o['name']: (o['x'], o['y']) for o in s.displays({'op': 'outputs'})['outputs']}
    s.check('after Fulcrum restarts, each display is back in its own place',
            places == {'Virtual-1': (0, 0), 'Virtual-2': (1280, 0)}, str(places))
    s.wait('work finishes across Fulcrum restart', lambda: finished(thread, 3), timeout=45)
    open_drawer()
    s.capture('34-recovery-compositor-restored')
    s.check('the same thread finishes after Fulcrum restarts',
            stub.lever_pids() == processes and 'RECOVERY_DONE' in s.agent_view()['state']['turns'][-1]['answer']
            and not s.agent_view()['state']['turns'][-1]['notes'])

    for target in ['Lever', 'OpenCode']:
        reply = stub.lever_surface({'op': 'set-mode', 'thread': thread, 'mode': 'ask-first'})
        s.check('recovery thread can use Ask first', reply.get('reply') != 'error', json.dumps(reply))
        s.wait('recovery thread uses Ask first', lambda: s.agent_view()['state']['mode'] == 'ask-first')
        count = len(s.agent_view()['state']['turns'])
        send_text(f'please run-cmd before {target} death')
        waiting = s.wait('recovery request waits', lambda: (v := s.agent_view())
                         and len(v['state']['turns']) == count + 1
                         and any(r['state'] == 'waiting' for r in v['state']['turns'][-1]['requests']) and v,
                         timeout=45)
        request = next(r for r in waiting['state']['turns'][-1]['requests'] if r['state'] == 'waiting')
        before = stub.lever_surface({'op': 'list', 'archived': True})['threads']
        old_lever = s.run('pgrep -x crowbar-lever').strip()
        old_harness = int(s.run(f'pgrep -P {old_lever} -x opencode').strip())
        old_harnesses = stub.lever_pids(root=old_harness)['opencode']
        s.check('the running harness is in its captured process tree', old_harness in old_harnesses)
        s.capture(f'35-recovery-before-{target.lower()}-death')
        if target == 'Lever':
            s.run('sv once crowbar-lever')
            s.run(f'kill -KILL {old_lever}')
            s.wait('OpenCode dies with Lever', lambda: not set(stub.lever_pids()['opencode']) & set(old_harnesses))
            s.run('sv up crowbar-lever')
        else:
            s.run(f'kill -KILL {old_harness}')
        recovered = s.wait(f'{target} death is shown as interrupted', lambda: (v := s.agent_view())
                           and v['state']['connected'] and v['state']['thread'] == thread
                           and len(v['state']['turns']) == count + 1
                           and v['state']['turns'][-1]['state']['kind'] == 'interrupted' and v, timeout=45)
        s.check(f'{target} death withdraws the request and never repeats the turn',
                all(r['state'] == 'withdrawn' for r in recovered['state']['turns'][-1]['requests'])
                and not stub.lever_surface({'op': 'status'})['harness_started'])
        s.check(f'{target} death leaves every recorded thread readable',
                all((r := stub.lever_surface({'op': 'resume', 'thread': t['thread']})).get('reply') == 'resumed'
                    and len(r['turns']) == t['turns'] for t in before))
        s.check(f'an old request cannot run after {target} death',
                stub.lever_surface({'op': 'answer', 'thread': thread, 'request': request['request'], 'answer': 'once'}).get('code') == 'no-request')
        open_drawer()
        s.capture(f'36-recovery-after-{target.lower()}-death')
        send_text(f'continue after {target} restart')
        continued = s.wait(f'next message answers after {target} restart', lambda: finished(thread, count + 2), timeout=45)
        entries = stub.stub_requests()
        prompts = [e for e in entries if e.get('has_tools') and e.get('prompt', '').endswith(f'continue after {target} restart')]
        s.check(f'OpenCode loads the original session after {target} death, including earlier act output',
                bool(prompts) and any('DRAWER_CMD_OK' in out for out in prompts[0].get('history_tool_outputs', []))
                and not continued['state']['turns'][-1].get('notes'), json.dumps(prompts[:1]))
        s.check(f'{target} restarts on demand with no duplicate turns',
                not set(stub.lever_pids()['opencode']) & set(old_harnesses)
                and (target == 'Lever' or s.run('pgrep -x crowbar-lever').strip() == old_lever))
    s.key(*AGENT_SUMMON)
    s.wait('recovery drawer closes', lambda: not s.agent_view()['drawer_up'])


def _unreachable_and_no_model(stub):
    """9. Unreachable Model failure reporting and empty Model catalog refusal."""
    s = stub.session
    s.guest.ssh("pkill -f '[s]tub-model.py'; true", check=False)
    s.wait('stub Model stopped for unreachable check',
           lambda: not s.guest.ssh("pgrep -f '[s]tub-model.py'", check=False).stdout.strip())
    s.key(*AGENT_SUMMON)
    s.wait('drawer opens for unreachable Model check', lambda: s.agent_view()['drawer_up'])
    s.key('ctrl', 'n')
    s.wait('new thread opens for unreachable Model check', lambda: not s.agent_view()['state']['list_view'])
    s.type('hello unreachable')
    s.key('ret')
    unreachable = s.wait(
        'unreachable Model reports failure reason in the drawer',
        lambda: (v := s.agent_view()) and v['state'].get('turns')
        and v['state']['turns'][0]['state']['kind'] == 'failed' and v,
        timeout=45,
    )
    time.sleep(0.3)
    s.capture('37-drawer-model-unreachable')
    failure = unreachable['state']['turns'][0].get('failure') or {}
    s.check(
        'with no Model reachable, the drawer reports why the message could not be answered',
        failure.get('cause') == 'unreachable',
        json.dumps(unreachable['state']['turns'][0]['state']),
    )
    s.run(f'rm -f {stub.home}/.config/opencode/opencode.json')
    stub.refresh_lever_models()
    s.wait(
        'drawer receives empty Model catalog',
        lambda: (v := s.agent_view()) and v['state'].get('offer_known')
        and v['state'].get('models') == [],
        timeout=45,
    )
    turns_before = len(s.agent_view()['state']['turns'])
    s.type('hello with no model')
    s.key('ret')
    refused_view = s.wait(
        'message with no Model available is refused in the drawer',
        lambda: (v := s.agent_view()) and v['state'].get('missing_model') and v,
        timeout=15,
    )
    time.sleep(0.3)
    s.capture('37b-drawer-no-model-refused')
    s.check(
        'with no Model available, a message is refused and the drawer says why',
        len(refused_view['state']['turns']) == turns_before
        and 'No Model is available' in (refused_view['state'].get('missing_model') or ''),
        json.dumps({'turns': len(refused_view['state']['turns']),
                    'missing': refused_view['state'].get('missing_model')}),
    )
    s.key(*AGENT_SUMMON)
    s.wait('drawer closed after unreachable Model checks', lambda: not s.agent_view()['drawer_up'])


def _foot_use_step_in_and_stop(stub):
    """8b. Real foot window use, person step-in hold, and global stop (mark Stop + Super+Escape)."""
    s = stub.session
    if stub.foot is None:
        s.check('foot window is present for real-terminal use check', False, 'no foot window in snapshot')
        return
    foot_addr = stub.foot['address']
    s.key(*AGENT_SUMMON)
    s.wait('drawer opens for foot use check', lambda: s.agent_view()['drawer_up'])
    s.key('ctrl', 'n')
    s.wait('new thread opens for foot use check', lambda: not s.agent_view()['state']['list_view'])

    s.type('please foot-use-type')
    s.key('ret')
    share_req = s.wait(
        'inline use_window share request appears for foot',
        lambda: (v := s.agent_view()) and v['state'].get('turns') and next(
            (r for r in v['state']['turns'][-1].get('share_requests', [])
             if r.get('state') == 'waiting' and r.get('kind') == 'use_window'),
            None,
        ),
        timeout=45,
    )
    stub.click_control(f"share-answer:{share_req['request']}:allowance")
    used = s.wait(
        'foot use turn finishes after granting use_window allowance',
        lambda: (v := s.agent_view()) and v['state'].get('turns')
        and v['state']['turns'][-1]['state']['kind'] == 'done' and v,
        timeout=45,
    )
    thread_id = used['state']['thread']
    marker = s.wait(
        'command typed by Agent ran inside real foot',
        lambda: 'FOOT_USE_OK' in s.guest.ssh(f'cat {stub.tmp}/foot-use-marker 2>/dev/null', check=False).stdout,
        timeout=15,
    )
    s.check('Agent types and executes a command in real foot once use_window is shared', bool(marker))

    s.run(f'rm -f {stub.tmp}/foot-seed-done')
    turns_so_far = len(used['state'].get('turns', []))
    s.type('please foot-scrollback-seed')
    s.key('ret')
    turns_so_far += 1
    s.wait(
        'foot scrollback seed turn finishes',
        lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns_so_far
        and v['state']['turns'][-1]['state']['kind'] == 'done' and v,
        timeout=45,
    )
    seeded = s.wait(
        'seeded scrollback command finishes in real foot',
        lambda: bool(s.guest.ssh(f'test -f {stub.tmp}/foot-seed-done && echo YES', check=False).stdout.strip()),
        timeout=20,
    )
    s.check('seeded scrollback command completed in real foot', bool(seeded))

    s.type('please foot-read-visible')
    s.key('ret')
    turns_so_far += 1
    vis_view = s.wait(
        'read_terminal visible turn finishes on real foot',
        lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns_so_far
        and v['state']['turns'][-1]['state']['kind'] == 'done' and v,
        timeout=45,
    )
    vis_answer = vis_view['state']['turns'][-1].get('answer', '')
    s.check(
        'read_terminal visible returns fenced visible text from real foot without scrolled-off top lines',
        '<shared-terminal>' in vis_answer
        and 'FOOT_VISIBLE_TOKEN' in vis_answer
        and 'FOOT_SCROLL_LINE_1\n' not in vis_answer,
        vis_answer[:400],
    )

    s.type('please foot-read-scrollback')
    s.key('ret')
    turns_so_far += 1
    scr_view = s.wait(
        'read_terminal scrollback turn finishes on real foot',
        lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns_so_far
        and v['state']['turns'][-1]['state']['kind'] == 'done' and v,
        timeout=45,
    )
    scr_answer = scr_view['state']['turns'][-1].get('answer', '')
    # Re-scan stub.jsonl to verify \033[3J in foot-scrollback-seed cleared setup WINSECRET from scrollback.
    stub_raw_after = s.run(f'cat {stub.tmp}/stub.jsonl')
    stub_entries_after = [json.loads(line) for line in stub_raw_after.splitlines() if line.strip()]
    s.check(
        'read_terminal scrollback returns fenced scrollback and visible text from real foot',
        '<shared-terminal>' in scr_answer
        and 'FOOT_SCROLL_LINE_1' in scr_answer
        and 'FOOT_VISIBLE_TOKEN' in scr_answer
        and not any(e.get('forbidden_found') for e in stub_entries_after)
        and stub.window_secret not in stub_raw_after,
        scr_answer[:400],
    )

    db_act_details = s.guest.ssh(
        'python3 -c '
        + shlex.quote(
            'import json, sqlite3, sys; '
            'conn = sqlite3.connect(sys.argv[1]); '
            'rows = conn.execute("SELECT title, detail FROM acts WHERE thread_id = ?", (sys.argv[2],)).fetchall(); '
            'print(json.dumps(rows))'
        )
        + f' {shlex.quote(stub.lever_store())} {shlex.quote(thread_id)}',
        check=False,
    ).stdout.strip()
    try:
        db_acts = json.loads(db_act_details) if db_act_details else []
    except json.JSONDecodeError:
        db_acts = []
    term_details = [d or '' for t, d in db_acts if 'read_terminal' in (t or '').lower()]
    s.check(
        'Lever SQLite stores lightweight ShareAudit metadata and never raw foot terminal text',
        len(term_details) >= 2
        and any('text/plain;scope=visible' in d for d in term_details)
        and any('text/plain;scope=scrollback' in d for d in term_details)
        and all('FOOT_SCROLL_LINE_1' not in d and 'FOOT_VISIBLE_TOKEN' not in d for d in term_details),
        json.dumps(db_acts)[:400],
    )

    if stub.non_foot is None:
        s.check(
            'read_terminal refuses a non-foot window and directs the Agent to use capture',
            False,
            'no non-foot window was open when StubModelSession started',
        )
    else:
        s.type('please foot-read-non-foot')
        s.key('ret')
        turns_so_far += 1
        nf_view = s.wait(
            'read_terminal on non-foot window finishes with refusal',
            lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns_so_far
            and v['state']['turns'][-1]['state']['kind'] == 'done' and v,
            timeout=45,
        )
        nf_answer = nf_view['state']['turns'][-1].get('answer', '').lower()
        s.check(
            'read_terminal refuses a non-foot window and directs the Agent to use capture',
            'not a foot terminal' in nf_answer and 'capture' in nf_answer,
            nf_answer[:300],
        )

    s.run(f'rm -f {stub.tmp}/foot-step-in-release {stub.tmp}/foot-step-in-marker')
    s.type('please foot-step-in')
    s.key('ret')
    turns_so_far += 1
    s.wait('foot-step-in turn starts working', lambda: s.agent_view()['state']['mark'] in ('working', 'using'))
    s.key(*AGENT_SUMMON)
    s.wait('drawer closes before stepping in on foot', lambda: not s.agent_view()['drawer_up'])
    s.click_v1(680, 935)
    s.wait('foot focused for person step-in', lambda: s.snapshot()['active']['address'] == foot_addr)
    s.type('# person')
    s.run(f'touch {stub.tmp}/foot-step-in-release')

    def stepped_in_turn_done():
        # Keep sending spacebars so the 2 s step-in hold stays active even on a slow guest.
        s.key('spc')
        v = s.agent_view()
        return v and len(v['state'].get('turns', [])) >= turns_so_far and v['state']['turns'][-1]['state']['kind'] == 'done' and v

    stepped = s.wait('foot-step-in turn finishes with stepped_in tool error', stepped_in_turn_done, timeout=45)
    stepped_answer = stepped['state']['turns'][-1].get('answer', '').lower()
    marker_absent = not s.guest.ssh(f'test -f {stub.tmp}/foot-step-in-marker && echo YES', check=False).stdout.strip()
    s.check(
        'stepping in on real foot refuses Agent input and surfaces stepped-in guidance to look again',
        'stepped in' in stepped_answer and 'look again' in stepped_answer and marker_absent,
        stepped_answer,
    )
    # Clear typed text and let the 2 s step-in hold expire before testing Mark Stop.
    s.key('ctrl', 'u')
    time.sleep(2.4)

    s.key(*AGENT_SUMMON)
    s.wait('drawer opens for mark Stop check', lambda: s.agent_view()['drawer_up'])
    s.run(f'rm -f {stub.tmp}/foot-stop-mark-hold {stub.tmp}/foot-stop-mark-marker {stub.tmp}/foot-after-stop-marker')
    s.type('please foot-global-stop-mark')
    s.key('ret')
    turns_so_far += 1
    mark_stop = s.wait(
        'bar mark exposes mark_stop control while working',
        lambda: (v := s.agent_view()) and v['state']['mark'] in ('working', 'using') and v.get('mark_stop'),
        timeout=30,
    )
    s.click_v1(mark_stop['x'] + mark_stop['w'] / 2, mark_stop['y'] + mark_stop['h'] / 2)
    stopped_view = s.wait(
        'clicking Stop on the bar mark interrupts the working turn',
        lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns_so_far
        and v['state']['turns'][-1]['state']['kind'] == 'stopped' and v,
        timeout=30,
    )
    s.run(f'touch {stub.tmp}/foot-stop-mark-hold')
    has_foot_allowance = any(
        a.get('thread') == thread_id and a.get('kind') == 'use_window' and a.get('target') == foot_addr
        for a in stopped_view['state'].get('active_allowances', [])
    )
    s.check('clicking Stop on the bar mark halts the turn while preserving the foot use_window allowance',
            has_foot_allowance, json.dumps(stopped_view['state'].get('active_allowances', [])))
    # Wait briefly after releasing the gate so any leaked tool call would create the marker.
    time.sleep(2)
    s.check('nothing the stopped turn would type reaches foot after the mark Stop',
            not s.guest.ssh(f'test -f {stub.tmp}/foot-stop-mark-marker && echo YES', check=False).stdout.strip())

    s.type('please foot-after-stop')
    s.key('ret')
    turns_so_far += 1
    s.wait(
        'next message after mark Stop finishes using preserved allowance',
        lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns_so_far
        and v['state']['turns'][-1]['state']['kind'] == 'done' and v,
        timeout=45,
    )
    after_stop_marker = s.wait(
        'Agent types into foot after Stop without re-sharing',
        lambda: 'FOOT_AFTER_STOP_OK' in s.guest.ssh(f'cat {stub.tmp}/foot-after-stop-marker 2>/dev/null', check=False).stdout,
        timeout=15,
    )
    s.check('next message after global Stop continues in foot without re-sharing', bool(after_stop_marker))

    s.run(f'rm -f {stub.tmp}/foot-stop-key-hold {stub.tmp}/foot-stop-key-marker')
    s.type('please foot-global-stop-key')
    s.key('ret')
    turns_so_far += 1
    s.wait('foot-global-stop-key turn starts working', lambda: s.agent_view()['state']['mark'] in ('working', 'using'))
    s.key('meta_l', 'esc')
    key_stopped = s.wait(
        'Super+Escape interrupts the working turn',
        lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns_so_far
        and v['state']['turns'][-1]['state']['kind'] == 'stopped' and v,
        timeout=30,
    )
    s.run(f'touch {stub.tmp}/foot-stop-key-hold')
    still_shared = any(
        a.get('thread') == thread_id and a.get('kind') == 'use_window' and a.get('target') == foot_addr
        for a in key_stopped['state'].get('active_allowances', [])
    )
    s.check('Super+Escape halts the active turn and preserves the foot use_window allowance',
            still_shared, json.dumps(key_stopped['state'].get('active_allowances', [])))
    time.sleep(2)
    s.check('nothing the stopped turn would type reaches foot after Super+Escape',
            not s.guest.ssh(f'test -f {stub.tmp}/foot-stop-key-marker && echo YES', check=False).stdout.strip())

    s.key(*AGENT_SUMMON)
    s.wait('drawer closes after foot use and stop checks', lambda: not s.agent_view()['drawer_up'])


def _agent_chromium_tree(stub):
    """8c. A Chromium a thread starts is the thread's, in its Agent's
    workspace, with each page's content in its tree; the person's own
    Chromium runs without the flag before and after; and the thread's
    profile goes when the thread is deleted (#545)."""
    s = stub.session
    flag = '--force-renderer-accessibility'
    profiles = f'{stub.home}/.local/state/crowbaros/threads'
    as_launched = (f'cd {stub.home} && setsid -f chpst -u "{stub.person}:$(id -Gn {stub.person} | tr " " :)" '
                   '/usr/local/bin/crowbar-launcher as-app')

    def browsers():
        """Each Chromium browser process's command line, not its renderers' or helpers'."""
        out = s.guest.ssh("for p in $(pgrep -x chromium); do c=$(tr '\\0' ' ' </proc/$p/cmdline); "
                          "case \"$c\" in ''|*--type=*) ;; *) echo \"$c\";; esac; done", check=False).stdout
        return out.splitlines()

    def window(title):
        return next((c for c in s.snapshot()['clients'] if c['title'] == f'{title} - Chromium'), None)

    s.run(f'{as_launched} chromium {shlex.quote(chromium_page("Person Page"))} '
          f'>{stub.tmp}/person-chromium.out 2>&1 </dev/null')
    person_page = s.wait("the person's Chromium opens", lambda: window('Person Page'), timeout=60)
    before = browsers()
    s.check("before a thread starts one, the person's Chromium runs without the flag, on the person's workspace",
            bool(person_page) and not person_page.get('thread') and len(before) == 1 and flag not in before[0],
            json.dumps([person_page, before]))

    s.key(*AGENT_SUMMON)
    s.wait('drawer opens for the Chromium check', lambda: s.agent_view()['drawer_up'])
    s.key('ctrl', 'n')
    s.wait('new thread opens for the Chromium check',
           lambda: (v := s.agent_view()) and not v['state']['list_view'] and v['state']['thread'] is None)
    # New threads are in Full access since /default-mode above: this one asks.
    s.type('/mode ask-first')
    s.key('ret')
    s.wait('new thread set to Ask first for the Chromium check',
           lambda: s.agent_view()['state'].get('pending_mode') == 'ask-first'
           or s.agent_view()['state'].get('mode') == 'ask-first')
    s.type('please chromium-open')
    s.key('ret')
    request = s.wait('the thread asks before it starts Chromium',
                     lambda: stub.waiting_request(s.agent_view()), timeout=45)
    stub.click_control(f"answer:{request['request']}:once")
    opened = s.wait(
        'the chromium-open turn finishes',
        lambda: (v := s.agent_view()) and v['state'].get('turns')
        and v['state']['turns'][-1]['state']['kind'] == 'done' and v,
        timeout=45,
    )
    thread_id = opened['state']['thread']
    agent = s.wait("the thread's Chromium opens", lambda: window('Agent Page'), timeout=60)
    s.check("a Chromium the thread starts is the thread's window, in its Agent's workspace",
            bool(agent) and agent.get('thread') == thread_id and agent['workspace']['id'] == 0,
            json.dumps(agent))
    profile = f'{profiles}/{thread_id}/chromium'
    theirs = [c for c in browsers() if f'--user-data-dir={profile} ' in c]
    s.check("Base's wrapper starts it as a process of its own, with the thread's profile and the flag",
            len(theirs) == 1 and flag in theirs[0], json.dumps(browsers()))

    turns = len(opened['state']['turns'])
    if agent:
        s.run(f"printf '%s' {shlex.quote(json.dumps({'id': agent['address']}))} > {stub.tmp}/chromium-tree-args.json")

    # Match role-prefixed lines so the data: URL in the address bar cannot produce a false positive.
    def gives_page(text):
        return '- heading "Agent Page heading"' in text and '- button "Agent Page button"' in text

    # Retry read_tree because Chromium populates its accessibility tree shortly after mapping.
    answer = ''
    for attempt in range(3):
        s.type('please chromium-tree')
        s.key('ret')
        turns += 1
        read = s.wait(
            'the read_tree turn on the thread\'s Chromium finishes',
            lambda: (v := s.agent_view()) and len(v['state'].get('turns', [])) >= turns
            and v['state']['turns'][-1]['state']['kind'] in ('done', 'failed') and v,
            timeout=60,
        )
        turns = len(read['state']['turns'])
        answer = read['state']['turns'][-1].get('answer', '')
        if gives_page(answer):
            break
        if attempt < 2:
            time.sleep(2)
    s.check("the Agent's tree tool returns the page the thread's Chromium shows, with no share",
            'CHROMIUM_TREE' in answer and gives_page(answer), answer[:800])
    s.key(*AGENT_SUMMON)
    s.wait('drawer closes after the Chromium tree check', lambda: not s.agent_view()['drawer_up'])

    # Wait for the handed-over Chromium launch to exit so browsers() does not double-count it.
    s.run(f'{as_launched.replace("setsid -f ", "", 1)} timeout -k 5 30 '
          f'chromium {shlex.quote(chromium_page("Person Again"))} '
          f'>{stub.tmp}/person-again.out 2>&1 </dev/null; true', timeout=40)
    s.run(f'{as_launched} chromium --user-data-dir={stub.tmp}/person-after '
          f'{shlex.quote(chromium_page("Person After"))} >{stub.tmp}/person-after.out 2>&1 </dev/null')
    again = s.wait("the person's next page opens", lambda: window('Person Again'), timeout=30)
    after_page = s.wait("the person's new Chromium opens", lambda: window('Person After'), timeout=60)
    persons = [c for c in browsers() if f'{profiles}/' not in c]
    s.check("after a thread has started one, the person's Chromium, running and started anew, has no flag "
            "and its windows are the person's",
            bool(again) and not again.get('thread') and bool(after_page) and not after_page.get('thread')
            and len(persons) == 2 and all(flag not in c for c in persons),
            json.dumps([again, after_page, browsers()]))

    s.run("pkill -f '[c]hromium .*Person' || true; pkill -f '[c]rowbar-drawer-check/person-after' || true")
    stub.crowbar_agent(f'--delete {thread_id}')
    gone = s.wait("the deleted thread's Chromium profile is removed",
                  lambda: s.guest.ssh(f'test -e {profiles}/{thread_id} || echo GONE', check=False).stdout.strip(),
                  timeout=20)
    s.check("deleting the thread ends its Chromium and removes its profile",
            bool(gone) and not [c for c in browsers() if f'{profiles}/{thread_id}/' in c], json.dumps(browsers()))
    s.run("pkill -x chromium || true")


def agent_drawer_thread(session):
    """End-to-end drawer thread suite on Lever + OpenCode against the local stub Model."""
    with StubModelSession(session) as stub:
        _first_summon_and_sign_in(stub)
        thread_id = _ask_first_and_requests(stub)
        _thread_act_as_root(stub)
        _slash_commands_model_and_effort(stub)
        _background_mark_stop_and_errors(stub, thread_id)
        _opencode_isolation(stub)
        _concurrent_threads_and_lifecycle(stub, thread_id)
        _subagents(stub)
        _hand_started_session(stub)
        _make_project(stub)
        _foot_use_step_in_and_stop(stub)
        _agent_chromium_tree(stub)
        _restart_recovery(stub)
        _unreachable_and_no_model(stub)
