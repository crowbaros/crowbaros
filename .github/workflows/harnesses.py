"""Test the latest release of a harness with Lever, with no account.

Usage: harnesses.py HARNESS [--record] [--result FILE]
       harnesses.py tested HARNESS

HARNESS is codex, opencode, claude or antigravity. The release is checked
against the hash its vendor publishes, then runs with a throwaway home, no
network but loopback and nothing else it can write to. Lever's own tests of the real program run on it, and
what Lever depends on is compared with `harness_releases.json`, the last
release a person accepted. `--record` accepts this one: it writes the file
again unless a test failed. `tested` prints the accepted version and its hash.
"""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.request

ROOT = Path(__file__).resolve().parents[2]
RELEASES = Path(__file__).with_name('harness_releases.json')
FACTS = Path(__file__).with_name('harness_facts.py')
VERSION = re.compile(r'\d+(?:\.\d+)+(?:-[0-9A-Za-z.]+)?')
GITHUB = {'codex': ('openai/codex', 'rust-v', 'codex-package-x86_64-unknown-linux-musl.tar.gz',
                    'codex-package_SHA256SUMS'),
          'opencode': ('anomalyco/opencode', 'v', 'opencode-linux-x64.tar.gz', 'SHA256SUMS')}
RECIPES = {'claude': 'claude-code', 'antigravity': 'antigravity-cli'}
PROGRAMS = {'codex': 'bin/codex', 'opencode': 'opencode', 'claude': 'claude', 'antigravity': 'antigravity'}
TESTS = {'codex': ('real_codex', 'CROWBAR_CODEX'), 'opencode': ('real_opencode', 'CROWBAR_OPENCODE'),
         'claude': ('real_claude', 'CROWBAR_CLAUDE')}
OFFERED = 'Tools of a delegate '
TEST_SECONDS = 180
TESTS_SECONDS = 25 * 60


class Refused(Exception):
    """The release cannot be tested, and why."""


BROKEN = (Refused, subprocess.SubprocessError, OSError, ValueError, LookupError, TypeError, tarfile.TarError)


class Result:
    """What failed so far, kept in a file in case the job ends first."""

    def __init__(self, harness, tested, path):
        self.harness, self.tested, self.path = harness, tested, path
        self.version, self.failures = '', []

    def add(self, ability, detail, changes=()):
        print(f'\n{self.harness} {self.version} failed: {ability}\n{detail}', flush=True)
        self.failures.append({'ability': ability, 'detail': str(detail)[:3000], 'changes': list(changes)})
        self.keep()

    def keep(self, done=False):
        rest = [] if done else [{'ability': 'Finishing the test', 'detail': 'The job ended before it was done.'}]
        if self.path:
            self.path.write_text(json.dumps({'version': self.version, 'tested': self.tested,
                                             'failures': self.failures + rest}))


def fetch(url):
    """The address a URL leads to, and what is there."""
    if not url.startswith('https://'):
        raise Refused(f'{url} is not an HTTPS address.')
    for wait in (2, 8, 30, None):
        try:
            with urllib.request.urlopen(url, timeout=60) as reply:
                return reply.url, reply.read()
        except (OSError, http.client.HTTPException) as error:
            if wait is None:
                raise Refused(f'{url} could not be fetched: {error!r}') from error
            time.sleep(wait)


def latest(harness):
    """The latest release: its version, address and published hash."""
    if harness in GITHUB:
        repository, prefix, asset, sums = GITHUB[harness]
        page = f'https://github.com/{repository}/releases'
        tag = fetch(f'{page}/latest')[0].rpartition('/tag/')[2]
        listed = fetch(f'{page}/download/{tag}/{sums}')[1].decode()
        digest = next((line.split()[0] for line in listed.splitlines() if line.split()[1:] == [asset]), '')
        version, url, kind = tag.removeprefix(prefix), f'{page}/download/{tag}/{asset}', 'sha256'
    else:
        recipe = tomllib.loads((ROOT / f'libs/crowbar-actions/recipes/{RECIPES[harness]}.toml').read_text())
        origin, asset = recipe['origin'], recipe['assets']['x86_64']
        if harness == 'antigravity':
            manifest = json.loads(fetch(f'{origin["manifests"]}/{asset}')[1])
            version, url, kind, digest = manifest['version'], manifest['url'], 'sha512', manifest.get('sha512', '')
        else:
            version = fetch(f'{origin["url"]}/{origin["latest"]}')[1].decode().strip()
            url, kind = f'{origin["url"]}/{asset.format(version=version)}', 'sha256'
            digest = json.loads(fetch(f'{origin["url"]}/{recipe["checksum"]["file"].format(version=version)}')[1])
            for name in recipe['checksum']['field']['x86_64'].split('.'):
                digest = digest.get(name, {})
    if not VERSION.fullmatch(version):
        raise Refused('The vendor names no version Lever can read.')
    if not re.fullmatch({'sha256': '[0-9a-f]{64}', 'sha512': '[0-9a-f]{128}'}[kind], str(digest)):
        raise Refused(f'The vendor publishes no hash for {version}.')
    return version, url, f'{kind}:{digest}'


def unpack(harness, url, digest, folder):
    data = fetch(url)[1]
    kind, _, wanted = digest.partition(':')
    if hashlib.new(kind, data).hexdigest() != wanted:
        raise Refused(f'{url} does not have the hash its vendor publishes.')
    archive = folder / 'archive'
    archive.write_bytes(data)
    program = folder / 'release' / PROGRAMS[harness]
    program.parent.mkdir(parents=True)
    if url.endswith('.zst'):
        subprocess.run(['zstd', '-q', '-d', archive, '-o', program], check=True)
        program.chmod(0o755)
    else:
        with tarfile.open(archive) as files:
            files.extractall(folder / 'release', filter='data')
    return program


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


def alone(folder, command):
    """A command that sees no other process and no network, and can write only
    to its home and its temporary folder. What it started ends with it."""
    home, temporary = folder / 'home', folder / 'tmp'
    home.mkdir(exist_ok=True)
    temporary.mkdir(exist_ok=True)
    return ['bwrap', '--unshare-all', '--die-with-parent', '--new-session', '--ro-bind', '/', '/', '--dev', '/dev',
            '--proc', '/proc', '--tmpfs', '/run', '--bind', temporary, '/tmp', '--ro-bind', ROOT, ROOT,
            '--bind', home, home, '--', *command]


def environment(home, **extra):
    kept = {name: os.environ[name] for name in ('PATH', 'LANG') if name in os.environ}
    return {**kept, 'HOME': str(home), **extra}


def output(command, folder, **options):
    """What a program prints, run alone with a throwaway home."""
    done = subprocess.run(alone(folder, command), env=environment(folder / 'home'), cwd=folder / 'home',
                          capture_output=True, text=True, timeout=TEST_SECONDS, **options)
    if done.returncode:
        raise Refused(f'{Path(command[0]).name} ended with {done.returncode}.\n{done.stderr[-2000:]}')
    return done.stdout


def suite():
    """Lever's test program, built as CI builds it."""
    built = subprocess.run(['cargo', 'test', '--locked', '--all-features', '-p', 'crowbar-lever', '--no-run',
                            '--message-format=json-render-diagnostics'], cwd=ROOT, check=True, stdout=subprocess.PIPE)
    for line in built.stdout.splitlines():
        message = json.loads(line)
        if message.get('executable') and message['target']['name'] == 'suite':
            return message['executable']
    raise Refused('Lever’s tests could not be built.')


def passes(command, folder, extra):
    """Whether one test passes, and what it said if not."""
    try:
        done = subprocess.run(alone(folder, command), cwd=ROOT / 'lever', env=environment(folder / 'home', **extra),
                              text=True, errors='replace', stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, timeout=TEST_SECONDS)
    except subprocess.TimeoutExpired:
        return False, f'It did not end in {TEST_SECONDS} seconds.'
    said = done.stdout.partition(' stdout ----\n')[2].partition('\nfailures:\n')[0] or done.stdout
    return done.returncode == 0 and ' 1 passed; 0 failed;' in done.stdout, said.strip()


def run_tests(program, folder, result):
    """Runs Lever's tests of the real program, each twice before it counts as
    failed, and gives the tools its delegates were offered."""
    prefix, variable = TESTS[result.harness]
    built = suite()
    listed = subprocess.run([built, '--ignored', '--list', '--format=terse', prefix], check=True,
                            capture_output=True, text=True).stdout
    names = [line.removesuffix(': test') for line in listed.splitlines() if line.endswith(': test')]
    if not names:
        raise Refused(f'Lever has no test named {prefix}.')
    offered = folder / 'home/offered'
    extra = {variable: str(program), 'CROWBAR_OFFERED': str(offered), 'CROWBAR_OUTSIDE': str(folder / 'home')}
    end = time.monotonic() + TESTS_SECONDS
    while names and time.monotonic() < end:
        name = names.pop(0)
        command = [built, '--ignored', '--exact', name]
        passed, said = passes(command, folder, extra)
        again = not passed
        if again:
            passed, said = passes(command, folder, extra)
        print(f'{"passed" if passed else "FAILED"}{" the second time" if again else ""}  {name}', flush=True)
        if not passed:
            result.add(name.rpartition('::')[2].removeprefix('real_').replace('_', ' '), said)
    if names:
        result.add('Finishing Lever’s tests', '\n'.join(['The time for them ran out. These did not run:', *names]))
    notes = map(json.loads, offered.read_text().splitlines()) if offered.is_file() else []
    return {OFFERED + note['delegate']: note['tools'] for note in notes}


def test(program, folder, tested, record, result):
    """Adds every failure of a release to its result, and gives the facts to
    accept it with."""
    try:
        printed = output([program, '--version'], folder)
        if not {result.version, f'v{result.version}'} & set(printed.split()):
            result.add('Starting and naming its version', printed)
    except BROKEN as error:
        result.add('Starting and naming its version', error)

    def read(ability, reader, offered):
        try:
            facts = reader()
            if not record:
                for failure in compare({name: fact for name, fact in tested.items()
                                        if name.startswith(OFFERED) == offered}, facts):
                    result.add(**failure)
            return facts
        except BROKEN as error:
            result.add(ability, error)
            return {}
    facts = read('Comparing it with the last tested release', lambda: json.loads(output(
        [sys.executable, '-I', FACTS, result.harness, program, *['--record'] * record], folder,
        input=json.dumps(tested))), False)
    if result.harness in TESTS:
        facts.update(read('Running Lever’s tests on it', lambda: run_tests(program, folder, result), True))
    return facts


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
    last = releases[args.harness]
    result = Result(args.harness, last['version'], args.result)
    (ROOT / 'target').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f'{args.harness}-', dir=ROOT / 'target',
                                     ignore_cleanup_errors=True) as name:
        folder = Path(name)
        try:
            result.version, url, digest = latest(args.harness)
            result.keep()
            print(f'{args.harness} {result.version}, last tested {last["version"]}', flush=True)
            program = unpack(args.harness, url, digest, folder)
        except BROKEN as error:
            result.add('Fetching a release its vendor vouches for', error)
        else:
            facts = test(program, folder, last['facts'], args.record, result)
            if args.record and not result.failures:
                releases = json.loads(RELEASES.read_text())
                releases[args.harness] = {'version': result.version, 'hash': digest, 'facts': facts}
                RELEASES.write_text(json.dumps(releases, indent=1, ensure_ascii=False) + '\n')
    result.keep(done=True)
    return int(bool(result.failures))


if __name__ == '__main__':
    sys.exit(main())
