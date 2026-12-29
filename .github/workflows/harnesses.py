"""Test the latest release of a harness with Lever, with no account.

Usage: harnesses.py HARNESS [--record] [--result FILE]
       harnesses.py tested HARNESS

HARNESS is codex, opencode, claude or antigravity. The release is checked
against the hash its vendor publishes. Each time it starts, it has a new empty
home, no network but loopback, and only the files it needs to read. Lever's
own tests of the real program run on it, and what Lever depends on is compared
with `harness_releases.json`, the last release a person accepted. `--record`
accepts this one: it writes the file again unless a test failed. `tested`
prints the accepted version and its hash.
"""
import argparse
import contextlib
import hashlib
import http.client
import json
import os
from pathlib import Path
import pwd
import re
import secrets
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import tomllib
import urllib.request

ROOT = Path(__file__).resolve().parents[2]
RELEASES = Path(__file__).with_name('harness_releases.json')
FACTS = Path(__file__).with_name('harness_facts.py')
VERSION = re.compile(r'\d+(?:\.\d+)+(?:-[0-9A-Za-z.]+)?', re.ASCII)
GITHUB = {'codex': ('openai/codex', 'rust-v', 'codex-package-x86_64-unknown-linux-musl.tar.gz',
                    'codex-package_SHA256SUMS'),
          'opencode': ('anomalyco/opencode', 'v', 'opencode-linux-x64.tar.gz', 'SHA256SUMS')}
RECIPES = {'claude': 'claude-code', 'antigravity': 'antigravity-cli'}
PROGRAMS = {'codex': 'bin/codex', 'opencode': 'opencode', 'claude': 'claude', 'antigravity': 'antigravity'}
TESTS = {'codex': ('real_codex', 'CROWBAR_CODEX'), 'opencode': ('real_opencode', 'CROWBAR_OPENCODE'),
         'claude': ('real_claude', 'CROWBAR_CLAUDE')}
OFFERED = {
    'real_claude_limited_delegate_has_tools_that_only_read': 'Tools of a delegate limited to reading',
    'real_claude_limited_delegate_has_commands_that_cannot_write_or_connect':
        'Tools of a delegate limited to reading, with commands'}
SYSTEM = ('/usr', '/bin', '/sbin', '/lib', '/lib64', '/etc/alternatives', '/etc/ca-certificates', '/etc/ld.so.cache',
          '/etc/ssl')
HOME = '/home/harness'
RELEASE = Path('/release')
TOLD = '/told'
PRIVATE = re.compile(r'(?<![\w.>\]])/[\w.]')
TEST_SECONDS = 180
SHOWN = 800
MOST_TOLD = 16 * 1024 * 1024
TESTS_SECONDS = 25 * 60


class Refused(Exception):
    """The release cannot be tested, and why."""


class Result:
    """What failed so far, kept in a file in case the job ends first."""

    def __init__(self, harness, tested, path):
        self.harness, self.tested, self.path = harness, tested, path
        self.version, self.failures = '', []

    def add(self, ability, detail, changes=()):
        detail = str(detail).encode(errors='backslashreplace').decode()
        print(f'\n{self.harness} {self.version} failed: {ability}\n{detail}', flush=True)
        if len(detail) > SHOWN:
            half = SHOWN // 2 - 2
            detail = f'{detail[:half]}\n…\n{detail[-half:]}'
        changed = hashlib.sha256(json.dumps(changes).encode()).hexdigest() if changes else ''
        self.failures.append({'ability': ability, 'detail': detail, 'changed': changed})
        self.keep()

    def keep(self, done=False):
        rest = [] if done else [{'ability': 'Finishing the test', 'detail': 'The job ended before it was done.'}]
        if self.path:
            self.path.write_text(json.dumps({'version': self.version, 'tested': self.tested,
                                             'failures': self.failures + rest}))


class OnlyHttps(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, reply, code, reason, headers, url):
        secure(url)
        return super().redirect_request(request, reply, code, reason, headers, url)


OPENER = urllib.request.build_opener(OnlyHttps)


def secure(url):
    if not url.startswith('https://'):
        raise Refused(f'{url} is not an HTTPS address.')


def fetch(url):
    """The address a URL leads to, and what is there."""
    secure(url)
    for wait in (2, 8, 30, None):
        try:
            with OPENER.open(url, timeout=60) as reply:
                return reply.url, reply.read()
        except (OSError, http.client.HTTPException) as error:
            if wait is None:
                raise Refused(f'{url} could not be fetched: {error!r}') from error
            time.sleep(wait)


def named(version):
    if not isinstance(version, str) or not VERSION.fullmatch(version):
        raise Refused('The vendor names no version Lever can read.')
    return version


def latest(harness):
    """The latest release: its version, address and published hash."""
    if harness in GITHUB:
        repository, prefix, asset, sums = GITHUB[harness]
        page = f'https://github.com/{repository}/releases'
        tag = fetch(f'{page}/latest')[0].rpartition('/tag/')[2]
        version = named(tag[len(prefix):] if tag.startswith(prefix) else None)
        listed = fetch(f'{page}/download/{tag}/{sums}')[1].decode()
        digest = next((line.split()[0] for line in listed.splitlines() if line.split()[1:] == [asset]), '')
        url, kind = f'{page}/download/{tag}/{asset}', 'sha256'
    else:
        recipe = tomllib.loads((ROOT / f'libs/crowbar-actions/recipes/{RECIPES[harness]}.toml').read_text())
        origin, asset = recipe['origin'], recipe['assets']['x86_64']
        if harness == 'antigravity':
            manifest = json.loads(fetch(f'{origin["manifests"]}/{asset}')[1])
            version, url = named(manifest['version']), manifest['url']
            kind, digest = 'sha512', manifest.get('sha512')
        else:
            version = named(fetch(f'{origin["url"]}/{origin["latest"]}')[1].decode().strip())
            url, kind = f'{origin["url"]}/{asset.format(version=version)}', 'sha256'
            digest = json.loads(fetch(f'{origin["url"]}/{recipe["checksum"]["file"].format(version=version)}')[1])
            for name in recipe['checksum']['field']['x86_64'].split('.'):
                digest = digest.get(name) if isinstance(digest, dict) else None
    if not re.fullmatch({'sha256': '[0-9a-f]{64}', 'sha512': '[0-9a-f]{128}'}[kind], str(digest)):
        raise Refused(f'The vendor publishes no hash for {version}.')
    return version, url, f'{kind}:{digest}'


def unpack(harness, url, digest, folder):
    """The folder that holds a release, once its hash is checked."""
    data = fetch(url)[1]
    kind, _, wanted = digest.partition(':')
    if hashlib.new(kind, data).hexdigest() != wanted:
        raise Refused(f'{url} does not have the hash its vendor publishes.')
    archive = folder / 'archive'
    archive.write_bytes(data)
    release = folder / 'release'
    program = release / PROGRAMS[harness]
    program.parent.mkdir(parents=True)
    if url.endswith('.zst'):
        subprocess.run(['zstd', '-q', '-d', archive, '-o', program], check=True)
        program.chmod(0o755)
    else:
        with tarfile.open(archive) as files:
            files.extractall(release, filter='data')
    return release


def differences(tested, now, way=''):
    """What Lever relies on that changed. A list is everything there is of a
    kind, so only an addition counts. An object is what Lever reads, so only
    what it names counts."""
    if isinstance(tested, dict) and isinstance(now, dict):
        for name, fact in tested.items():
            path = f'{way} {name}'.strip()
            if name not in now:
                yield f'{path} is gone. It was {json.dumps(fact, ensure_ascii=False)}.'
            else:
                yield from differences(fact, now[name], path)
    elif isinstance(tested, list) and isinstance(now, list):
        for name in sorted(set(now) - set(tested)):
            yield f'{way} {name} is new.'.strip()
    elif tested != now:
        yield (f'{way} was {json.dumps(tested, ensure_ascii=False)} and is now '
               f'{json.dumps(now, ensure_ascii=False)}.').strip()


def compare(tested, now):
    """The failures between two releases, one for each ability."""
    for ability, facts in tested.items():
        if ability in now or isinstance(facts, dict):
            changes = list(differences(facts, now.get(ability, {})))
        else:
            changes = ['It could not be compared.']
        if changes:
            yield {'ability': ability, 'detail': '\n'.join(changes), 'changes': changes}


def alone(release, command, reads, made):
    """A command that sees no other process, no network and only the files it
    needs. What it writes and what it started end with it."""
    shown = [(release, RELEASE), (made / 'told', TOLD),
             (made / 'hosts', '/etc/hosts'), (made / 'passwd', '/etc/passwd'),
             *((path, path) for path in (*SYSTEM, *reads))]
    return ['bwrap', '--unshare-all', '--hostname', 'harness', '--die-with-parent', '--new-session',
            '--dev', '/dev', '--proc', '/proc', '--tmpfs', '/tmp', '--tmpfs', HOME, *(part for pair in shown for part in ('--ro-bind-try', *pair)),
            '--remount-ro', '/', '--chdir', HOME, '--', *command]


def hear(listener, heard):
    """Keeps what the first to connect says, up to MOST_TOLD."""
    with listener.accept()[0] as first, first.makefile('rb') as said:
        heard.append(said.read(MOST_TOLD).decode(errors='replace'))


def run(release, command, reads=(), given='', **extra):
    """How a command ended alone, with what it printed, and what it said to
    TOLD. Only the first connection counts. The command makes that before it
    starts the harness, which cannot reach it then. Once it has ended, an empty
    connection stands for one that it never made."""
    heard = []
    with tempfile.TemporaryDirectory() as name, socket.socket(socket.AF_UNIX) as listener, \
            socket.socket(socket.AF_UNIX) as nobody:
        made = Path(name)
        (made / 'hosts').write_text('127.0.0.1 localhost\n')
        (made / 'passwd').write_text(f'harness:x:{os.getuid()}:{os.getgid()}::{HOME}:/bin/sh\n')
        listener.bind(str(made / 'told'))
        listener.listen()
        hearing = threading.Thread(target=hear, args=(listener, heard))
        hearing.start()
        try:
            done = subprocess.run(alone(release, command, reads, made), input=given, text=True, errors='replace',
                                  env={'HOME': HOME, 'PATH': '/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',
                                       'LANG': 'C.UTF-8', 'CROWBAR_TOLD': TOLD, **extra},
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=TEST_SECONDS)
        except subprocess.TimeoutExpired as late:
            printed = (late.stdout or b'').decode(errors='replace')
            raise Refused(f'It did not end in {TEST_SECONDS} seconds.\n{printed[-2000:]}'.strip()) from late
        finally:
            nobody.setblocking(False)
            with contextlib.suppress(BlockingIOError):
                nobody.connect(str(made / 'told'))
            nobody.close()
            hearing.join()
    return done, heard[0]


def output(release, command, reads=(), given=''):
    """What a command that ended well printed, and what it said to TOLD."""
    done, told = run(release, command, reads, given)
    if done.returncode:
        raise Refused(f'{Path(command[0]).name} ended with {done.returncode}.\n{done.stdout[-2000:]}')
    return done.stdout, told


def suite():
    """Lever's test program, built with the units CI builds, and the others it runs."""
    built = subprocess.run(['cargo', 'build', '--locked', '--all-features', '-p', 'crowbar-lever', '--profile', 'test',
                            '--examples', '--test', 'suite', '--message-format=json-render-diagnostics'],
                           cwd=ROOT, check=False, stdout=subprocess.PIPE)
    if built.returncode:
        raise Refused('Lever’s tests could not be built.')
    made = {}
    for message in map(json.loads, built.stdout.splitlines()):
        if message.get('executable'):
            [kind] = message['target']['kind']
            made[kind, message['target']['name']] = message['executable']
    examples = (path.stem for path in (ROOT / 'lever/examples').iterdir()
                if path.suffix == '.rs' or (path / 'main.rs').is_file())
    needed = {('test', 'suite'), ('bin', 'crowbar-lever'), *(('example', name) for name in examples)}
    missing = sorted(name for kind, name in needed if not Path(made.get((kind, name), '')).is_file())
    if missing:
        raise Refused(f'Cargo did not build what Lever’s tests run: {", ".join(missing)}.')
    return made['test', 'suite'], list(made.values())


def tools(told):
    listed = json.loads(told)
    if not isinstance(listed, list) or not all(isinstance(tool, str) for tool in listed):
        raise ValueError
    return listed


def passes(built, name, release, extra):
    """Whether one test passes, what it said if not, and the tools it saw a
    delegate offered."""
    program, others = built
    try:
        done, told = run(release, [program, '--ignored', '--exact', name], (ROOT / 'lever', *others), **extra)
    except Refused as late:
        return False, str(late), {}
    if done.returncode or ' 1 passed; 0 failed;' not in done.stdout:
        said = done.stdout.partition(' stdout ----\n')[2].partition('\nfailures:\n')[0] or done.stdout
        return False, said.strip(), {}
    ability = OFFERED.get(name.rpartition('::')[2])
    try:
        return True, '', {ability: tools(told)} if ability else {}
    except ValueError:
        return False, 'It did not say which tools the delegate was offered.', {}


def run_tests(release, result):
    """Runs Lever's tests of the real program, each twice before it counts as
    failed, and gives the tools its delegates were offered."""
    prefix, variable = TESTS[result.harness]
    built = suite()
    listed = subprocess.run([built[0], '--ignored', '--list', '--format=terse', prefix], check=True,
                            capture_output=True, text=True).stdout
    names = [line.removesuffix(': test') for line in listed.splitlines() if line.endswith(': test')]
    if not names:
        raise Refused(f'Lever has no test named {prefix}.')
    extra = {variable: str(RELEASE / PROGRAMS[result.harness]), 'CROWBAR_OUTSIDE': HOME}
    facts = {}
    end = time.monotonic() + TESTS_SECONDS
    while names and time.monotonic() < end:
        name = names.pop(0)
        passed, said, offered = passes(built, name, release, extra)
        again = not passed
        if again:
            passed, said, offered = passes(built, name, release, extra)
        print(f'{"passed" if passed else "FAILED"}{" the second time" if again else ""}  {name}', flush=True)
        facts.update(offered)
        if not passed:
            result.add(name.rpartition('::')[2].removeprefix('real_').replace('_', ' '), said)
    if names:
        result.add('Finishing Lever’s tests', '\n'.join(['The time for them ran out. These did not run:', *names]))
    return facts


def test(release, tested, record, result):
    """Adds every failure of a release to its result, and gives the facts to
    accept it with."""
    program = RELEASE / PROGRAMS[result.harness]
    try:
        printed = output(release, [program, '--version'])[0]
        if not {result.version, f'v{result.version}'} & set(printed.split()):
            result.add('Starting and naming its version', printed)
    except Exception as error:
        result.add('Starting and naming its version', error)

    def read(ability, reader, offered):
        try:
            facts = reader()
            if not record:
                for failure in compare({name: fact for name, fact in tested.items()
                                        if (name in OFFERED.values()) == offered}, facts):
                    result.add(**failure)
            return facts
        except Exception as error:
            result.add(ability, error)
            return {}
    facts = read('Comparing it with the last tested release', lambda: json.loads(output(
        release, ['/usr/bin/python3', '-I', FACTS, result.harness, program, *['--record'] * record],
        (FACTS, ROOT / 'lever/src'), json.dumps(tested))[1]), False)
    if result.harness in TESTS:
        facts.update(read('Running Lever’s tests on it', lambda: run_tests(release, result), True))
    return facts


def texts(facts):
    if isinstance(facts, dict):
        facts = [*facts, *facts.values()]
    if isinstance(facts, list):
        for fact in facts:
            yield from texts(fact)
    else:
        yield str(facts)


def private(facts):
    """What names a file on this machine or the person who uses it."""
    login = re.compile(rf'(?<!\w){re.escape(pwd.getpwuid(os.getuid()).pw_name)}(?!\w)', re.I)
    return [text for text in texts(facts) if PRIVATE.search(text) or login.search(text)]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('harness', choices=[*PROGRAMS, 'tested'])
    parser.add_argument('of', nargs='?', choices=[*PROGRAMS])
    parser.add_argument('--record', action='store_true')
    parser.add_argument('--result', type=Path)
    args = parser.parse_args()
    releases = json.loads(RELEASES.read_text())
    if args.harness == 'tested':
        print(releases[args.of]['version'], releases[args.of]['hash'].partition(':')[2])
        return 0
    if os.environ.get('GITHUB_ACTIONS'):
        print(f'::stop-commands::{secrets.token_hex(16)}', flush=True)
    last = releases[args.harness]
    result = Result(args.harness, last['version'], args.result)
    (ROOT / 'target').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f'{args.harness}-', dir=ROOT / 'target') as folder:
        try:
            result.version, url, digest = latest(args.harness)
            result.keep()
            print(f'{args.harness} {result.version}, last tested {last["version"]}', flush=True)
            release = unpack(args.harness, url, digest, Path(folder))
        except Exception as error:
            result.add('Fetching a release its vendor vouches for', error)
        else:
            facts = test(release, last['facts'], args.record, result)
            if args.record and (found := private(facts)):
                result.add('Recording it',
                           '\n'.join(['This may be about your machine, so nothing was written:', *found]))
            if args.record and not result.failures:
                releases = json.loads(RELEASES.read_text())
                releases[args.harness] = {'version': result.version, 'hash': digest, 'facts': facts}
                RELEASES.write_text(json.dumps(releases, indent=1, ensure_ascii=False) + '\n')
    result.keep(done=True)
    return int(bool(result.failures))


if __name__ == '__main__':
    sys.exit(main())
